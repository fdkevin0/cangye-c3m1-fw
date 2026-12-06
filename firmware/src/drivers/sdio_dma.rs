//! STM32F103ZET6 4-bit SDIO + `DMA2_Channel4` block device driver for C3M1.
//!
//! Hardware invariants explicitly enforced:
//! - **`STM32F10x` Errata ES0340 §2.13.1**: `SDIO->CLKCR.HWFC_EN` (bit 14) is
//!   unconditionally cleared (`0`) in every `CLKCR` configuration to prevent
//!   `SDIO_CK` glitches and write corruption.
//! - **SD Card ID Clock (`<= 400 kHz`)**: During identification, `CLKDIV` is set
//!   to [`SDIO_INIT_CLKDIV`] (`180 >= 178`), yielding `72 MHz / 182 = 395.6 kHz`.
//! - **Hardware Card Detect (`PB7` / `SDOK`)**: Checked before init and every
//!   block transfer; missing or hot-removed cards return
//!   [`SdioError::CardNotPresent`] without hanging or latching permanent failure.
//! - **`DMA2_Channel4` Transfers**: Supports single-block (`CMD17`/`CMD24`) and
//!   multi-block (`CMD18`/`CMD25` + `CMD12` stop + `CMD13` ready wait) DMA transfers
//!   to eliminate CPU FIFO overruns/underruns (`RXOVERR`/`TXUNDERR`).

use core::fmt;
use core::sync::atomic::{compiler_fence, Ordering};

use c3m1_storage::{BlockDevice, Sector, StorageError};
use stm32f1::stm32f103 as pac;

use crate::board::{self, HCLK_HZ};

/// Standard SD block size in bytes.
pub const SD_BLOCK_SIZE: usize = 512;
const SD_BLOCK_SIZE_U32: u32 = 512;

/// Number of 32-bit words in one 512-byte SD block.
const WORDS_PER_BLOCK: usize = SD_BLOCK_SIZE / 4;
const WORDS_PER_BLOCK_U16: u16 = 128;

/// Maximum blocks transferred in a single `CMD18`/`CMD25` DMA burst (64 * 128 = 8192 words <= `u16::MAX`).
const MAX_MULTI_BLOCKS: usize = 64;

/// SDIO clock divider during card identification (`>= 178` required at 72 MHz).
///
/// `72 MHz / (180 + 2) = 395.6 kHz <= 400 kHz` (SD physical layer specification max).
pub const SDIO_INIT_CLKDIV: u8 = 180;

/// SDIO clock divider during 4-bit data transfers (`72 MHz / (4 + 2) = 12 MHz`).
pub const SDIO_DATA_CLKDIV: u8 = 4;

// Compile-time guard enforcing the 400 kHz card-ID clock ceiling at 72 MHz HCLK.
const _: () = {
    assert!(
        SDIO_INIT_CLKDIV >= 178,
        "SDIO_INIT_CLKDIV must be >= 178 for <= 400 kHz at 72 MHz"
    );
    assert!(
        HCLK_HZ / (SDIO_INIT_CLKDIV as u32 + 2) <= 400_000,
        "SDIO card identification clock exceeds 400 kHz"
    );
    assert!(
        MAX_MULTI_BLOCKS * WORDS_PER_BLOCK <= u16::MAX as usize,
        "DMA2 NDTR word count must fit in u16"
    );
};

/// Bounded SDIO hardware data timeout (~500 ms per burst at 12 MHz `SDIO_CK` = 6,000,000 clocks).
const SDIO_DATA_TIMEOUT_CLKS: u32 = 6_000_000;

/// Bounded CPU spin limit waiting for a short SD command completion.
const CMD_WAIT_ITERS: u32 = 200_000;

/// Bounded CPU spin limit waiting for a single-block DMA transfer completion.
const DATA_WAIT_ITERS_PER_BLOCK: u32 = 2_000_000;

/// Maximum `ACMD41` polling attempts during card power-up (~1 s total).
const ACMD41_MAX_ATTEMPTS: u32 = 1_000;

/// Maximum `CMD13` status polling attempts waiting for card programming completion.
const CARD_READY_MAX_ATTEMPTS: u32 = 2_000;

/// SDIO bus width selector written to `SDIO->CLKCR.WIDBUS`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum BusWidth {
    OneBit = 0b00,
    FourBit = 0b01,
}

/// SD command response expectations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ResponseType {
    None,
    ShortCrc,
    ShortNoCrc,
    LongNoCrc,
}

/// DMA transfer direction on `DMA2_Channel4`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DmaDir {
    FromPeripheral,
    FromMemory,
}

/// Card block addressing mode determined from `ACMD41` OCR bit 30 (`CCS`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
enum CardAddressing {
    /// Standard-capacity SDSC card (byte-addressed: `lba * 512`).
    ByteSdsc,
    /// High/extended-capacity SDHC/SDXC card (block-addressed: `lba`).
    BlockSdhc,
}

/// Errors produced by the STM32F103 SDIO + DMA2 block driver.
#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum SdioError {
    /// No card detected on `PB7` (`SDOK` high) or card removed mid-operation.
    CardNotPresent,
    /// Card has not been initialized yet (call [`SdioDmaBlockDevice::init_card`]).
    NotInitialized,
    /// SDIO command timed out waiting for a response.
    CommandTimeout { cmd: u8 },
    /// SDIO command response failed CRC check.
    CommandCrcFail { cmd: u8 },
    /// Card did not finish power-up (`ACMD41`) within timeout.
    InitTimeout,
    /// Card reported an unsupported voltage window or invalid `CMD8` check pattern.
    UnsupportedCard,
    /// Card status register reported an error or failed to return to `TRAN` state.
    CardBusyOrError { status: u32 },
    /// Data block transfer failed due to CRC, timeout, overrun, underrun, or start-bit error.
    DataTransferError { sdio_sta: u32 },
    /// `DMA2_Channel4` signaled a bus transfer error or timed out.
    DmaError,
    /// Caller buffer length is not a multiple of 512 bytes or LBA is out of range.
    InvalidTransferBounds,
}

impl fmt::Display for SdioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CardNotPresent => f.write_str("no SD card detected on PB7"),
            Self::NotInitialized => f.write_str("SD card not initialized"),
            Self::CommandTimeout { cmd } => write!(f, "SDIO CMD{cmd} timed out"),
            Self::CommandCrcFail { cmd } => write!(f, "SDIO CMD{cmd} CRC failure"),
            Self::InitTimeout => f.write_str("SD card ACMD41 initialization timed out"),
            Self::UnsupportedCard => f.write_str("unsupported SD card voltage or protocol"),
            Self::CardBusyOrError { status } => {
                write!(f, "SD card error or busy timeout (R1=0x{status:08X})")
            }
            Self::DataTransferError { sdio_sta } => {
                write!(f, "SDIO data transfer error (STA=0x{sdio_sta:08X})")
            }
            Self::DmaError => f.write_str("DMA2_Channel4 transfer error or timeout"),
            Self::InvalidTransferBounds => {
                f.write_str("SD transfer buffer not 512-byte aligned in length or LBA out of range")
            }
        }
    }
}

impl core::error::Error for SdioError {}

/// Initialized card metadata cached after [`SdioDmaBlockDevice::init_card`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
struct CardInfo {
    rca: u16,
    addressing: CardAddressing,
    num_blocks: u32,
}

/// STM32F103ZET6 4-bit SDIO + `DMA2_Channel4` block device driver.
pub struct SdioDmaBlockDevice {
    sdio: pac::SDIO,
    dma2: pac::DMA2,
    card: Option<CardInfo>,
    /// 32-bit-aligned 512-byte bounce buffer used for single-block or unaligned transfers.
    dma_buf: [u32; WORDS_PER_BLOCK],
}

impl SdioDmaBlockDevice {
    /// Constructs an uninitialized SDIO + DMA2 driver handle without touching the card.
    ///
    /// Call [`Self::init_card`] when [`Self::is_card_present`] is `true`.
    #[must_use]
    pub const fn new(sdio: pac::SDIO, dma2: pac::DMA2) -> Self {
        Self {
            sdio,
            dma2,
            card: None,
            dma_buf: [0; WORDS_PER_BLOCK],
        }
    }

    /// Reads the hardware card-detect pin (`PB7` `SDOK`, active-low).
    #[must_use]
    #[expect(
        clippy::unused_self,
        reason = "matches BlockDevice::is_card_present receiver"
    )]
    pub fn is_card_present(&self) -> bool {
        board::is_sd_card_present()
    }

    /// Clears cached card state and shuts down the SDIO clock (e.g. upon card removal).
    pub fn reset_state(&mut self) {
        self.card = None;
        self.disable_dma_channel();
        self.sdio.dctrl.reset();
        self.sdio.clkcr.modify(|_, w| w.clken().clear_bit());
        // SAFETY: `pwrctrl = 0b00` powers off the SDIO bus per RM0008 §21.8.1.
        self.sdio.power.write(|w| unsafe { w.pwrctrl().bits(0b00) });
    }

    /// Returns the card capacity in 512-byte blocks if initialized, or `0` otherwise.
    #[must_use]
    pub const fn capacity_blocks(&self) -> u32 {
        match self.card {
            Some(info) => info.num_blocks,
            None => 0,
        }
    }

    /// Initializes a seated SD/SDHC/SDXC card at `<= 400 kHz` (`CLKDIV = 180`),
    /// reads CSD v1/v2 capacity, switches to 4-bit bus width, and raises `SDIO_CK` to
    /// 12 MHz with **`HWFC_EN = 0`** (ES0340 §2.13.1).
    ///
    /// Never latches failure: if called with no card seated, returns
    /// [`SdioError::CardNotPresent`] and remains ready for a subsequent insertion.
    ///
    /// # Errors
    ///
    /// Returns [`SdioError`] if no card is seated or any SD protocol step fails.
    pub fn init_card(&mut self) -> Result<u32, SdioError> {
        self.card = None;
        if !self.is_card_present() {
            return Err(SdioError::CardNotPresent);
        }

        // Power on SDIO peripheral and start 1-bit identification clock (<= 400 kHz, HWFC_EN = 0).
        // SAFETY: `pwrctrl = 0b11` is Power-On per RM0008 §21.8.1.
        self.sdio.power.write(|w| unsafe { w.pwrctrl().bits(0b11) });
        self.configure_clkcr(SDIO_INIT_CLKDIV, BusWidth::OneBit);

        // SD spec requires >= 74 clock cycles before CMD0 (~187 us at 395 kHz).
        board::delay_ms(2);

        // CMD0: GO_IDLE_STATE
        self.send_command(0, 0, ResponseType::None)?;

        // CMD8: SEND_IF_COND (2.7..3.6 V, check pattern 0xAA)
        let is_v2 = match self.send_command(8, 0x0000_01AA, ResponseType::ShortCrc) {
            Ok(resp) => {
                if (resp & 0x0FFF) != 0x01AA {
                    return Err(SdioError::UnsupportedCard);
                }
                true
            }
            Err(SdioError::CommandTimeout { .. }) => false,
            Err(err) => return Err(err),
        };

        // ACMD41: SD_SEND_OP_COND (3.2..3.4 V window + HCS=1 for SD v2.0+ SDHC/SDXC)
        let acmd41_arg: u32 = if is_v2 { 0x4030_0000 } else { 0x0030_0000 };
        let mut ocr = 0u32;
        let mut powered_up = false;
        for _ in 0..ACMD41_MAX_ATTEMPTS {
            if !self.is_card_present() {
                return Err(SdioError::CardNotPresent);
            }
            self.send_command(55, 0, ResponseType::ShortCrc)?;
            ocr = self.send_command(41, acmd41_arg, ResponseType::ShortNoCrc)?;
            if (ocr & 0x8000_0000) != 0 {
                powered_up = true;
                break;
            }
            board::delay_ms(1);
        }
        if !powered_up {
            return Err(SdioError::InitTimeout);
        }

        let addressing = if is_v2 && (ocr & 0x4000_0000) != 0 {
            CardAddressing::BlockSdhc
        } else {
            CardAddressing::ByteSdsc
        };

        // CMD2: ALL_SEND_CID
        let _ = self.send_command(2, 0, ResponseType::LongNoCrc)?;

        // CMD3: SEND_RELATIVE_ADDR
        let r6 = self.send_command(3, 0, ResponseType::ShortCrc)?;
        let rca = (r6 >> 16) as u16;
        if rca == 0 {
            return Err(SdioError::UnsupportedCard);
        }

        // CMD9: SEND_CSD -> decode CSD v1.0 / v2.0 512-byte block count
        let _ = self.send_command(9, u32::from(rca) << 16, ResponseType::LongNoCrc)?;
        let csd = [
            self.sdio.respi1.read().bits(),
            self.sdio.resp2().read().bits(),
            self.sdio.resp3().read().bits(),
            self.sdio.resp4().read().bits(),
        ];
        let num_blocks = parse_csd_num_blocks(csd).ok_or(SdioError::UnsupportedCard)?;

        // CMD7: SELECT_CARD
        check_r1(self.send_command(7, u32::from(rca) << 16, ResponseType::ShortCrc)?)?;

        // CMD16: SET_BLOCKLEN = 512 (mandatory for SDSC, accepted by SDHC)
        check_r1(self.send_command(16, SD_BLOCK_SIZE_U32, ResponseType::ShortCrc)?)?;

        // Switch card to 4-bit bus width: CMD55(RCA) + ACMD6(2)
        check_r1(self.send_command(55, u32::from(rca) << 16, ResponseType::ShortCrc)?)?;
        check_r1(self.send_command(6, 2, ResponseType::ShortCrc)?)?;

        // Raise SDIO_CK to 12 MHz, 4-bit wide bus, HWFC_EN = 0 (ES0340 §2.13.1).
        self.configure_clkcr(SDIO_DATA_CLKDIV, BusWidth::FourBit);

        self.card = Some(CardInfo {
            rca,
            addressing,
            num_blocks,
        });
        Ok(num_blocks)
    }

    /// Configures `SDIO->CLKCR` with **`HWFC_EN` unconditionally cleared (`0`)**.
    fn configure_clkcr(&mut self, clkdiv: u8, bus_width: BusWidth) {
        let widbus = bus_width as u8;
        // SAFETY: `clkdiv` is 8-bit and `widbus` is 2-bit per RM0008 §21.8.2.
        // ES0340 §2.13.1: `hwfc_en` MUST remain disabled (0).
        self.sdio.clkcr.write(|w| unsafe {
            w.clkdiv()
                .bits(clkdiv)
                .pwrsav()
                .clear_bit()
                .bypass()
                .clear_bit()
                .widbus()
                .bits(widbus)
                .negedge()
                .clear_bit()
                .hwfc_en()
                .clear_bit()
                .clken()
                .set_bit()
        });
    }

    /// Sends one SDIO command and returns `RESP1` (or `0` for `ResponseType::None`).
    fn send_command(
        &mut self,
        cmd_index: u8,
        arg: u32,
        response: ResponseType,
    ) -> Result<u32, SdioError> {
        // Clear command status flags before issuing command (W1C bits in SDIO_ICR).
        self.sdio.icr.write(|w| {
            w.ccrcfailc()
                .set_bit()
                .ctimeoutc()
                .set_bit()
                .cmdrendc()
                .set_bit()
                .cmdsentc()
                .set_bit()
        });

        // SAFETY: `arg` is an arbitrary 32-bit SD command argument.
        self.sdio.arg.write(|w| unsafe { w.cmdarg().bits(arg) });

        let waitresp = match response {
            ResponseType::None => 0b00u8,
            ResponseType::ShortCrc | ResponseType::ShortNoCrc => 0b01u8,
            ResponseType::LongNoCrc => 0b11u8,
        };

        // SAFETY: `cmdindex` fits 6 bits, `waitresp` fits 2 bits per RM0008 §21.8.4.
        self.sdio.cmd.write(|w| unsafe {
            w.cmdindex()
                .bits(cmd_index & 0x3F)
                .waitresp()
                .bits(waitresp)
                .waitint()
                .clear_bit()
                .waitpend()
                .clear_bit()
                .cpsmen()
                .set_bit()
        });

        for _ in 0..CMD_WAIT_ITERS {
            let sta = self.sdio.sta.read();
            if sta.ctimeout().bit_is_set() {
                self.sdio.icr.write(|w| w.ctimeoutc().set_bit());
                return Err(SdioError::CommandTimeout { cmd: cmd_index });
            }
            match response {
                ResponseType::None => {
                    if sta.cmdsent().bit_is_set() {
                        self.sdio.icr.write(|w| w.cmdsentc().set_bit());
                        return Ok(0);
                    }
                }
                ResponseType::ShortCrc => {
                    if sta.ccrcfail().bit_is_set() {
                        self.sdio.icr.write(|w| w.ccrcfailc().set_bit());
                        return Err(SdioError::CommandCrcFail { cmd: cmd_index });
                    }
                    if sta.cmdrend().bit_is_set() {
                        self.sdio.icr.write(|w| w.cmdrendc().set_bit());
                        return Ok(self.sdio.respi1.read().bits());
                    }
                }
                ResponseType::ShortNoCrc | ResponseType::LongNoCrc => {
                    if sta.cmdrend().bit_is_set() || sta.ccrcfail().bit_is_set() {
                        self.sdio
                            .icr
                            .write(|w| w.cmdrendc().set_bit().ccrcfailc().set_bit());
                        return Ok(self.sdio.respi1.read().bits());
                    }
                }
            }
        }

        Err(SdioError::CommandTimeout { cmd: cmd_index })
    }

    /// Reads a single 512-byte block via `CMD17` + `DMA2_Channel4` (peripheral-to-memory).
    fn read_single_block_dma(
        &mut self,
        info: CardInfo,
        lba: u32,
        dst: &mut [u8; SD_BLOCK_SIZE],
    ) -> Result<(), SdioError> {
        let addr = card_address(info.addressing, lba)?;

        self.clear_data_flags();
        self.sdio.dctrl.reset();
        let mem_addr = self.dma_buf.as_mut_ptr() as u32;
        self.start_dma(mem_addr, WORDS_PER_BLOCK_U16, DmaDir::FromPeripheral);
        self.arm_dpsm(SD_BLOCK_SIZE_U32, DmaDir::FromPeripheral);

        if let Err(err) = self.send_command(17, addr, ResponseType::ShortCrc) {
            self.abort_data_dma();
            return Err(err);
        }

        let xfer_res = self.wait_data_and_dma(1);
        self.abort_data_dma();
        xfer_res?;

        compiler_fence(Ordering::Acquire);
        for (word, out_chunk) in self.dma_buf.iter().zip(dst.chunks_exact_mut(4)) {
            out_chunk.copy_from_slice(&word.to_le_bytes());
        }
        Ok(())
    }

    /// Reads 2..=[`MAX_MULTI_BLOCKS`] contiguous 512-byte blocks via `CMD18` + `DMA2_Channel4`
    /// + `CMD12` (`STOP_TRANSMISSION`) directly into a 4-byte-aligned sector slice.
    fn read_multi_blocks_dma_aligned(
        &mut self,
        info: CardInfo,
        start_lba: u32,
        dst: &mut [Sector],
    ) -> Result<(), SdioError> {
        let block_count = dst.len();
        let total_bytes = u32::try_from(block_count * SD_BLOCK_SIZE)
            .map_err(|_| SdioError::InvalidTransferBounds)?;
        let total_words = u16::try_from(block_count * WORDS_PER_BLOCK)
            .map_err(|_| SdioError::InvalidTransferBounds)?;
        let addr = card_address(info.addressing, start_lba)?;

        self.clear_data_flags();
        self.sdio.dctrl.reset();
        let mem_addr = dst.as_mut_ptr() as u32;
        self.start_dma(mem_addr, total_words, DmaDir::FromPeripheral);
        self.arm_dpsm(total_bytes, DmaDir::FromPeripheral);

        if let Err(err) = self.send_command(18, addr, ResponseType::ShortCrc) {
            self.abort_data_dma();
            return Err(err);
        }

        let xfer_res = self.wait_data_and_dma(block_count);
        self.abort_data_dma();

        // Always issue CMD12 (STOP_TRANSMISSION) to return the card to TRAN state.
        let stop_res = self.send_command(12, 0, ResponseType::ShortCrc);
        compiler_fence(Ordering::Acquire);

        xfer_res?;
        check_r1(stop_res?)?;
        Ok(())
    }

    /// Writes a single 512-byte block via `CMD24` + `DMA2_Channel4`, then waits via `CMD13`.
    fn write_single_block_dma(
        &mut self,
        info: CardInfo,
        lba: u32,
        src: &[u8; SD_BLOCK_SIZE],
    ) -> Result<(), SdioError> {
        let addr = card_address(info.addressing, lba)?;

        for (word, in_chunk) in self.dma_buf.iter_mut().zip(src.chunks_exact(4)) {
            *word = u32::from_le_bytes([in_chunk[0], in_chunk[1], in_chunk[2], in_chunk[3]]);
        }
        compiler_fence(Ordering::Release);

        self.clear_data_flags();
        self.sdio.dctrl.reset();

        check_r1(self.send_command(24, addr, ResponseType::ShortCrc)?)?;

        let mem_addr = self.dma_buf.as_ptr() as u32;
        self.start_dma(mem_addr, WORDS_PER_BLOCK_U16, DmaDir::FromMemory);
        self.arm_dpsm(SD_BLOCK_SIZE_U32, DmaDir::FromMemory);

        let xfer_res = self.wait_data_and_dma(1);
        self.abort_data_dma();
        xfer_res?;

        self.wait_card_ready_for_data(info.rca)
    }

    /// Writes 2..=[`MAX_MULTI_BLOCKS`] contiguous 512-byte blocks via `CMD25` + `DMA2_Channel4`
    /// followed by `CMD12` (`STOP_TRANSMISSION`) and `CMD13` (`SEND_STATUS` ready wait) directly
    /// from a 4-byte-aligned sector slice.
    fn write_multi_blocks_dma_aligned(
        &mut self,
        info: CardInfo,
        start_lba: u32,
        src: &[Sector],
    ) -> Result<(), SdioError> {
        let block_count = src.len();
        let total_bytes = u32::try_from(block_count * SD_BLOCK_SIZE)
            .map_err(|_| SdioError::InvalidTransferBounds)?;
        let total_words = u16::try_from(block_count * WORDS_PER_BLOCK)
            .map_err(|_| SdioError::InvalidTransferBounds)?;
        let addr = card_address(info.addressing, start_lba)?;

        compiler_fence(Ordering::Release);

        self.clear_data_flags();
        self.sdio.dctrl.reset();

        check_r1(self.send_command(25, addr, ResponseType::ShortCrc)?)?;

        let mem_addr = src.as_ptr() as u32;
        self.start_dma(mem_addr, total_words, DmaDir::FromMemory);
        self.arm_dpsm(total_bytes, DmaDir::FromMemory);

        let xfer_res = self.wait_data_and_dma(block_count);
        self.abort_data_dma();

        // Always issue CMD12 (STOP_TRANSMISSION) to terminate multi-block write cleanly.
        let stop_res = self.send_command(12, 0, ResponseType::ShortCrc);
        xfer_res?;
        check_r1(stop_res?)?;

        self.wait_card_ready_for_data(info.rca)
    }

    /// Arms the SDIO Data Path State Machine (DPSM) for a 512-byte block DMA transfer.
    fn arm_dpsm(&mut self, total_bytes: u32, dir: DmaDir) {
        // SAFETY: `SDIO_DATA_TIMEOUT_CLKS`, `total_bytes`, and `dblocksize = 9` (512 B)
        // fit RM0008 §21.8.10-12.
        self.sdio
            .dtimer
            .write(|w| unsafe { w.datatime().bits(SDIO_DATA_TIMEOUT_CLKS) });
        self.sdio
            .dlen
            .write(|w| unsafe { w.datalength().bits(total_bytes) });
        let dtdir_from_card = dir == DmaDir::FromPeripheral;
        self.sdio.dctrl.write(|w| unsafe {
            w.dten()
                .set_bit()
                .dtdir()
                .bit(dtdir_from_card)
                .dtmode()
                .clear_bit()
                .dmaen()
                .set_bit()
                .dblocksize()
                .bits(9)
        });
    }

    /// Configures and enables `DMA2_Channel4` for a 32-bit SDIO FIFO transfer.
    fn start_dma(&mut self, mem_addr: u32, word_count: u16, dir: DmaDir) {
        self.disable_dma_channel();
        self.dma2.ifcr.write(|w| w.cgif4().clear());

        let fifo_addr = self.sdio.fifo.as_ptr() as u32;
        let ch = &self.dma2.ch4;
        // SAFETY: `fifo_addr` is `SDIO->FIFO` and `mem_addr` is verified 32-bit aligned with at
        // least `word_count` 32-bit words; DMA is always disabled before the caller buffer returns.
        ch.par.write(|w| unsafe { w.pa().bits(fifo_addr) });
        ch.mar.write(|w| unsafe { w.ma().bits(mem_addr) });
        ch.ndtr.write(|w| w.ndt().bits(word_count));
        ch.cr.write(|w| {
            let w = w
                .mem2mem()
                .disabled()
                .pl()
                .very_high()
                .msize()
                .bits32()
                .psize()
                .bits32()
                .minc()
                .enabled()
                .pinc()
                .disabled()
                .circ()
                .disabled();
            match dir {
                DmaDir::FromPeripheral => w.dir().from_peripheral().en().enabled(),
                DmaDir::FromMemory => w.dir().from_memory().en().enabled(),
            }
        });
    }

    /// Waits with bounded timeout for both SDIO `DATAEND` and `DMA2_Channel4` `TCIF4`.
    fn wait_data_and_dma(&self, blocks: usize) -> Result<(), SdioError> {
        let max_iters = u32::try_from(blocks)
            .unwrap_or(1)
            .saturating_mul(DATA_WAIT_ITERS_PER_BLOCK);
        let mut data_done = false;
        let mut dma_done = false;

        for _ in 0..max_iters {
            let sta = self.sdio.sta.read();
            if sta.dcrcfail().bit_is_set()
                || sta.dtimeout().bit_is_set()
                || sta.rxoverr().bit_is_set()
                || sta.txunderr().bit_is_set()
                || sta.stbiterr().bit_is_set()
            {
                return Err(SdioError::DataTransferError {
                    sdio_sta: sta.bits(),
                });
            }
            if sta.dataend().bit_is_set() {
                data_done = true;
            }

            let dma_isr = self.dma2.isr.read();
            if dma_isr.teif4().bit_is_set() {
                return Err(SdioError::DmaError);
            }
            if dma_isr.tcif4().bit_is_set() {
                dma_done = true;
            }

            if data_done && dma_done {
                return Ok(());
            }
        }

        if dma_done {
            Err(SdioError::DataTransferError {
                sdio_sta: self.sdio.sta.read().bits(),
            })
        } else {
            Err(SdioError::DmaError)
        }
    }

    /// Polls `CMD13` (`SEND_STATUS`) until the card returns to `TRAN` (`state == 4`) and
    /// `READY_FOR_DATA` (`bit 8 == 1`).
    fn wait_card_ready_for_data(&mut self, rca: u16) -> Result<(), SdioError> {
        let mut last_status = 0u32;
        for _ in 0..CARD_READY_MAX_ATTEMPTS {
            if !self.is_card_present() {
                self.card = None;
                return Err(SdioError::CardNotPresent);
            }
            let r1 = self.send_command(13, u32::from(rca) << 16, ResponseType::ShortCrc)?;
            last_status = r1;
            check_r1(r1)?;

            let current_state = (r1 >> 9) & 0x0F;
            let ready_for_data = (r1 & (1 << 8)) != 0;
            if current_state == 4 && ready_for_data {
                return Ok(());
            }
            board::delay_us(200);
        }

        Err(SdioError::CardBusyOrError {
            status: last_status,
        })
    }

    fn disable_dma_channel(&mut self) {
        self.dma2.ch4.cr.modify(|_, w| w.en().disabled());
    }

    fn clear_data_flags(&mut self) {
        // W1C bits in SDIO_ICR (RM0008 §21.8.14).
        self.sdio.icr.write(|w| {
            w.dcrcfailc()
                .set_bit()
                .dtimeoutc()
                .set_bit()
                .txunderrc()
                .set_bit()
                .rxoverrc()
                .set_bit()
                .dataendc()
                .set_bit()
                .stbiterrc()
                .set_bit()
                .dbckendc()
                .set_bit()
        });
    }

    fn abort_data_dma(&mut self) {
        self.disable_dma_channel();
        self.sdio.dctrl.reset();
        self.clear_data_flags();
        self.dma2.ifcr.write(|w| w.cgif4().clear());
    }

    /// Ensures a seated card is initialized and returns its cached [`CardInfo`].
    fn ensure_initialized(&mut self) -> Result<CardInfo, StorageError<SdioError>> {
        if !self.is_card_present() {
            self.card = None;
            return Err(StorageError::CardRemoved);
        }
        if let Some(info) = self.card {
            return Ok(info);
        }
        self.init_card().map_err(map_sdio_error)?;
        self.card
            .ok_or(StorageError::Device(SdioError::NotInitialized))
    }
}

impl BlockDevice for SdioDmaBlockDevice {
    type Error = SdioError;

    fn read_blocks(
        &mut self,
        start_lba: u32,
        dst: &mut [Sector],
    ) -> Result<(), StorageError<Self::Error>> {
        let info = self.ensure_initialized()?;
        validate_lba_range(start_lba, dst.len(), info.num_blocks)?;

        let mut lba = start_lba;
        for chunk in dst.chunks_mut(MAX_MULTI_BLOCKS) {
            let aligned = (chunk.as_ptr() as usize).is_multiple_of(4);
            if chunk.len() > 1 && aligned {
                self.read_multi_blocks_dma_aligned(info, lba, chunk)
                    .map_err(map_sdio_error)?;
                lba += u32::try_from(chunk.len()).unwrap_or(0);
            } else {
                for sector in chunk {
                    self.read_single_block_dma(info, lba, sector)
                        .map_err(map_sdio_error)?;
                    lba += 1;
                }
            }
        }
        Ok(())
    }

    fn write_blocks(
        &mut self,
        start_lba: u32,
        src: &[Sector],
    ) -> Result<(), StorageError<Self::Error>> {
        let info = self.ensure_initialized()?;
        validate_lba_range(start_lba, src.len(), info.num_blocks)?;

        let mut lba = start_lba;
        for chunk in src.chunks(MAX_MULTI_BLOCKS) {
            let aligned = (chunk.as_ptr() as usize).is_multiple_of(4);
            if chunk.len() > 1 && aligned {
                self.write_multi_blocks_dma_aligned(info, lba, chunk)
                    .map_err(map_sdio_error)?;
                lba += u32::try_from(chunk.len()).unwrap_or(0);
            } else {
                for sector in chunk {
                    self.write_single_block_dma(info, lba, sector)
                        .map_err(map_sdio_error)?;
                    lba += 1;
                }
            }
        }
        Ok(())
    }

    fn num_blocks(&mut self) -> Result<u32, StorageError<Self::Error>> {
        let info = self.ensure_initialized()?;
        Ok(info.num_blocks)
    }

    fn is_card_present(&self) -> bool {
        SdioDmaBlockDevice::is_card_present(self)
    }
}

fn validate_lba_range(
    start_lba: u32,
    sector_count: usize,
    total_blocks: u32,
) -> Result<(), StorageError<SdioError>> {
    let count = u32::try_from(sector_count).map_err(|_| StorageError::OutOfBounds {
        lba: start_lba,
        count: u32::MAX,
        total_blocks,
    })?;
    let end_lba = start_lba
        .checked_add(count)
        .ok_or(StorageError::OutOfBounds {
            lba: start_lba,
            count,
            total_blocks,
        })?;
    if end_lba > total_blocks {
        return Err(StorageError::OutOfBounds {
            lba: start_lba,
            count,
            total_blocks,
        });
    }
    Ok(())
}

/// Checks R1 error status bits (`bits 19..=31`).
const fn check_r1(r1: u32) -> Result<(), SdioError> {
    if (r1 & 0xFFF8_0000) != 0 {
        Err(SdioError::CardBusyOrError { status: r1 })
    } else {
        Ok(())
    }
}

/// Maps driver-level [`SdioError`] into [`StorageError`], elevating card removal cleanly.
const fn map_sdio_error(err: SdioError) -> StorageError<SdioError> {
    match err {
        SdioError::CardNotPresent => StorageError::CardRemoved,
        other => StorageError::Device(other),
    }
}

/// Converts a 512-byte LBA into the card's native address (block LBA for SDHC, byte offset for SDSC).
fn card_address(addressing: CardAddressing, lba: u32) -> Result<u32, SdioError> {
    match addressing {
        CardAddressing::BlockSdhc => Ok(lba),
        CardAddressing::ByteSdsc => lba
            .checked_mul(SD_BLOCK_SIZE_U32)
            .ok_or(SdioError::InvalidTransferBounds),
    }
}

/// Decodes total 512-byte block count from SD CSD v1.0 or CSD v2.0 (`RESP1..RESP4`).
fn parse_csd_num_blocks(csd: [u32; 4]) -> Option<u32> {
    let csd_structure = (csd[0] >> 30) & 0x03;
    match csd_structure {
        // CSD Version 2.0 (SDHC / SDXC): C_SIZE is bits [69:48] across RESP2[5:0] and RESP3[31:16].
        1 => {
            let c_size = ((csd[1] & 0x3F) << 16) | (csd[2] >> 16);
            c_size.checked_add(1)?.checked_mul(1024)
        }
        // CSD Version 1.0 (SDSC): C_SIZE in RESP2[9:0] + RESP3[31:30], C_SIZE_MULT in RESP3[17:15].
        0 => {
            let read_bl_len = (csd[1] >> 16) & 0x0F;
            let c_size = ((csd[1] & 0x03FF) << 2) | (csd[2] >> 30);
            let c_size_mult = (csd[2] >> 15) & 0x07;
            let shift = c_size_mult + 2 + read_bl_len;
            if !(9..=28).contains(&shift) {
                return None;
            }
            c_size.checked_add(1)?.checked_shl(shift - 9)
        }
        _ => None,
    }
}
