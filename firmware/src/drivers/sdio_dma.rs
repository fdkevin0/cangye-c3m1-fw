//! STM32F103ZET6 4-bit SDIO + `DMA2_Channel4` block device driver for C3M1.
//!
//! Hardware invariants:
//! - ES0340 §2.13.1: `SDIO->CLKCR.HWFC_EN = 0` unconditionally in every clock configuration.
//! - Card ID clock `CLKDIV = 180 >= 178` (`72 MHz / 182 = 395.6 kHz <= 400 kHz`).
//! - Hardware card-detect (`PB7` `SDOK`) checked before init and every block transfer.
//! - Single (`CMD17`/`CMD24`) and multi (`CMD18`/`CMD25` + `CMD12` + `CMD13`) via `DMA2_Channel4`.

use core::fmt;
use core::sync::atomic::{compiler_fence, Ordering};

use c3m1_storage::{BlockDevice, Sector, StorageError, BLOCK_SIZE};
use stm32f1::stm32f103 as pac;

use crate::board::{self, HCLK_HZ};

const WORDS_PER_BLOCK: usize = BLOCK_SIZE / 4;
const MAX_MULTI_BLOCKS: usize = 64; // 64 * 128 = 8192 words <= u16::MAX
pub const SDIO_INIT_CLKDIV: u8 = 180; // >= 178 for <= 400 kHz at 72 MHz
pub const SDIO_DATA_CLKDIV: u8 = 4; // 72 MHz / 6 = 12 MHz

const _: () = {
    assert!(SDIO_INIT_CLKDIV >= 178 && HCLK_HZ / (SDIO_INIT_CLKDIV as u32 + 2) <= 400_000);
    assert!(MAX_MULTI_BLOCKS * WORDS_PER_BLOCK <= u16::MAX as usize);
};

const ICR_CMD_MASK: u32 = 0x00C5; // SDIO_ICR W1C command flags (RM0008 §21.8.14)
const ICR_DATA_MASK: u32 = 0x073A; // SDIO_ICR W1C data flags (RM0008 §21.8.14)

#[derive(Clone, Copy)]
enum Resp {
    None,
    ShortCrc,
    ShortNoCrc,
    LongNoCrc,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum DmaDir {
    FromPeripheral,
    FromMemory,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum SdioError {
    CardNotPresent,
    NotInitialized,
    CommandTimeout { cmd: u8 },
    CommandCrcFail { cmd: u8 },
    InitTimeout,
    UnsupportedCard,
    CardBusyOrError { status: u32 },
    DataTransferError { sdio_sta: u32 },
    DmaError,
    InvalidTransferBounds,
}

impl fmt::Display for SdioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

impl core::error::Error for SdioError {}

#[derive(Clone, Copy)]
struct CardInfo {
    rca: u16,
    sdhc: bool,
    num_blocks: u32,
}

pub struct SdioDmaBlockDevice {
    sdio: pac::SDIO,
    dma2: pac::DMA2,
    card: Option<CardInfo>,
    dma_buf: [u32; WORDS_PER_BLOCK],
}

impl SdioDmaBlockDevice {
    #[must_use]
    pub const fn new(sdio: pac::SDIO, dma2: pac::DMA2) -> Self {
        Self {
            sdio,
            dma2,
            card: None,
            dma_buf: [0; WORDS_PER_BLOCK],
        }
    }

    #[must_use]
    #[expect(clippy::unused_self, reason = "matches BlockDevice::is_card_present")]
    pub fn is_card_present(&self) -> bool {
        board::is_sd_card_present()
    }

    pub fn reset_state(&mut self) {
        self.card = None;
        self.dma2.ch4.cr.modify(|_, w| w.en().disabled());
        self.sdio.dctrl.reset();
        self.sdio.clkcr.modify(|_, w| w.clken().clear_bit());
        // SAFETY: `pwrctrl = 0b00` powers off SDIO per RM0008 §21.8.1.
        self.sdio.power.write(|w| unsafe { w.pwrctrl().bits(0b00) });
    }

    /// Initializes a seated SD/SDHC/SDXC card at `<= 400 kHz`, switches to 4-bit 12 MHz (`HWFC_EN=0`).
    pub fn init_card(&mut self) -> Result<u32, SdioError> {
        self.card = None;
        if !self.is_card_present() {
            return Err(SdioError::CardNotPresent);
        }
        // SAFETY: `pwrctrl = 0b11` is Power-On per RM0008 §21.8.1.
        self.sdio.power.write(|w| unsafe { w.pwrctrl().bits(0b11) });
        self.configure_clkcr(SDIO_INIT_CLKDIV, 0b00);
        board::delay_ms(2); // >= 74 SD clock cycles before CMD0

        self.send_cmd(0, 0, Resp::None)?;
        let v2 = match self.send_cmd(8, 0x01AA, Resp::ShortCrc) {
            Ok(resp) if (resp & 0x0FFF) == 0x01AA => true,
            Ok(_) => return Err(SdioError::UnsupportedCard),
            Err(SdioError::CommandTimeout { .. }) => false,
            Err(err) => return Err(err),
        };

        let acmd41 = if v2 { 0x4030_0000 } else { 0x0030_0000 };
        let mut ocr = 0u32;
        for _ in 0..1_000 {
            if !self.is_card_present() {
                return Err(SdioError::CardNotPresent);
            }
            self.send_cmd(55, 0, Resp::ShortCrc)?;
            ocr = self.send_cmd(41, acmd41, Resp::ShortNoCrc)?;
            if (ocr & 0x8000_0000) != 0 {
                break;
            }
            board::delay_ms(1);
        }
        if (ocr & 0x8000_0000) == 0 {
            return Err(SdioError::InitTimeout);
        }

        let _ = self.send_cmd(2, 0, Resp::LongNoCrc)?;
        let rca = (self.send_cmd(3, 0, Resp::ShortCrc)? >> 16) as u16;
        if rca == 0 {
            return Err(SdioError::UnsupportedCard);
        }
        let rca_arg = u32::from(rca) << 16;

        let _ = self.send_cmd(9, rca_arg, Resp::LongNoCrc)?;
        let csd = [
            self.sdio.respi1.read().bits(),
            self.sdio.resp2().read().bits(),
            self.sdio.resp3().read().bits(),
            self.sdio.resp4().read().bits(),
        ];
        let num_blocks = parse_csd_num_blocks(csd).ok_or(SdioError::UnsupportedCard)?;

        for (cmd, arg) in [(7, rca_arg), (16, 512), (55, rca_arg), (6, 2)] {
            check_r1(self.send_cmd(cmd, arg, Resp::ShortCrc)?)?;
        }
        self.configure_clkcr(SDIO_DATA_CLKDIV, 0b01); // 4-bit 12 MHz, HWFC_EN = 0
        self.card = Some(CardInfo {
            rca,
            sdhc: v2 && (ocr & 0x4000_0000) != 0,
            num_blocks,
        });
        Ok(num_blocks)
    }

    /// Configures `SDIO->CLKCR` with **`HWFC_EN = 0`** unconditionally (ES0340 §2.13.1).
    fn configure_clkcr(&mut self, clkdiv: u8, widbus: u8) {
        // SAFETY: `clkdiv` (8-bit) and `widbus` (2-bit) match RM0008 §21.8.2; `hwfc_en` = 0.
        self.sdio.clkcr.write(|w| unsafe {
            w.clkdiv()
                .bits(clkdiv)
                .widbus()
                .bits(widbus)
                .hwfc_en()
                .clear_bit()
                .clken()
                .set_bit()
        });
    }

    fn send_cmd(&mut self, cmd: u8, arg: u32, resp: Resp) -> Result<u32, SdioError> {
        // SAFETY: Valid W1C command-flag bits in SDIO_ICR (RM0008 §21.8.14).
        self.sdio.icr.write(|w| unsafe { w.bits(ICR_CMD_MASK) });
        // SAFETY: Arbitrary 32-bit SD command argument.
        self.sdio.arg.write(|w| unsafe { w.cmdarg().bits(arg) });
        let waitresp = match resp {
            Resp::None => 0b00,
            Resp::ShortCrc | Resp::ShortNoCrc => 0b01,
            Resp::LongNoCrc => 0b11,
        };
        // SAFETY: `cmdindex` (6-bit) and `waitresp` (2-bit) match RM0008 §21.8.4.
        self.sdio.cmd.write(|w| unsafe {
            w.cmdindex()
                .bits(cmd & 0x3F)
                .waitresp()
                .bits(waitresp)
                .cpsmen()
                .set_bit()
        });

        for _ in 0..200_000 {
            let sta = self.sdio.sta.read();
            if sta.ctimeout().bit_is_set() {
                self.sdio.icr.write(|w| w.ctimeoutc().set_bit());
                return Err(SdioError::CommandTimeout { cmd });
            }
            let done = match resp {
                Resp::None => sta.cmdsent().bit_is_set(),
                Resp::ShortCrc if sta.ccrcfail().bit_is_set() => {
                    self.sdio.icr.write(|w| w.ccrcfailc().set_bit());
                    return Err(SdioError::CommandCrcFail { cmd });
                }
                Resp::ShortCrc => sta.cmdrend().bit_is_set(),
                Resp::ShortNoCrc | Resp::LongNoCrc => {
                    sta.cmdrend().bit_is_set() || sta.ccrcfail().bit_is_set()
                }
            };
            if done {
                // SAFETY: Valid W1C command-flag bits in SDIO_ICR.
                self.sdio.icr.write(|w| unsafe { w.bits(ICR_CMD_MASK) });
                return Ok(if matches!(resp, Resp::None) {
                    0
                } else {
                    self.sdio.respi1.read().bits()
                });
            }
        }
        Err(SdioError::CommandTimeout { cmd })
    }

    /// Unified single (`CMD17`/`CMD24`) and multi (`CMD18`/`CMD25` + `CMD12` + `CMD13`) DMA transfer.
    fn dma_transfer(
        &mut self,
        info: CardInfo,
        start_lba: u32,
        blocks: usize,
        mem_addr: u32,
        dir: DmaDir,
    ) -> Result<(), SdioError> {
        let multi = blocks > 1;
        let bytes =
            u32::try_from(blocks * BLOCK_SIZE).map_err(|_| SdioError::InvalidTransferBounds)?;
        let words = u16::try_from(blocks * WORDS_PER_BLOCK)
            .map_err(|_| SdioError::InvalidTransferBounds)?;
        let addr = if info.sdhc {
            start_lba
        } else {
            start_lba
                .checked_mul(512)
                .ok_or(SdioError::InvalidTransferBounds)?
        };

        if dir == DmaDir::FromMemory {
            compiler_fence(Ordering::Release);
        }
        // SAFETY: Valid W1C data-flag bits in SDIO_ICR (RM0008 §21.8.14).
        self.sdio.icr.write(|w| unsafe { w.bits(ICR_DATA_MASK) });
        self.sdio.dctrl.reset();

        if dir == DmaDir::FromPeripheral {
            self.start_dma_and_dpsm(mem_addr, words, bytes, dir);
            if let Err(err) = self.send_cmd(if multi { 18 } else { 17 }, addr, Resp::ShortCrc) {
                self.abort_data_dma();
                return Err(err);
            }
        } else {
            check_r1(self.send_cmd(if multi { 25 } else { 24 }, addr, Resp::ShortCrc)?)?;
            self.start_dma_and_dpsm(mem_addr, words, bytes, dir);
        }

        let xfer_res = self.wait_data_and_dma(blocks);
        self.abort_data_dma();
        let stop_res = multi.then(|| self.send_cmd(12, 0, Resp::ShortCrc));
        if dir == DmaDir::FromPeripheral {
            compiler_fence(Ordering::Acquire);
        }
        xfer_res?;
        if let Some(res) = stop_res {
            check_r1(res?)?;
        }
        if dir == DmaDir::FromMemory {
            self.wait_card_ready(info.rca)?;
        }
        Ok(())
    }

    fn start_dma_and_dpsm(&mut self, mem_addr: u32, words: u16, bytes: u32, dir: DmaDir) {
        self.dma2.ch4.cr.modify(|_, w| w.en().disabled());
        self.dma2.ifcr.write(|w| w.cgif4().clear());
        let ch = &self.dma2.ch4;
        // SAFETY: `par` = `SDIO->FIFO`, `mar` = 32-bit aligned buffer with >= `words` words;
        // DMA is always disabled before the caller buffer returns.
        ch.par
            .write(|w| unsafe { w.pa().bits(self.sdio.fifo.as_ptr() as u32) });
        ch.mar.write(|w| unsafe { w.ma().bits(mem_addr) });
        ch.ndtr.write(|w| w.ndt().bits(words));
        ch.cr.write(|w| {
            w.pl()
                .very_high()
                .msize()
                .bits32()
                .psize()
                .bits32()
                .minc()
                .enabled()
                .dir()
                .bit(dir == DmaDir::FromMemory)
                .en()
                .enabled()
        });
        // SAFETY: 6M clks (~500 ms @ 12 MHz), `bytes`, and `dblocksize = 9` (512 B) match RM0008.
        self.sdio
            .dtimer
            .write(|w| unsafe { w.datatime().bits(6_000_000) });
        self.sdio
            .dlen
            .write(|w| unsafe { w.datalength().bits(bytes) });
        self.sdio.dctrl.write(|w| unsafe {
            w.dten()
                .set_bit()
                .dtdir()
                .bit(dir == DmaDir::FromPeripheral)
                .dmaen()
                .set_bit()
                .dblocksize()
                .bits(9)
        });
    }

    fn wait_data_and_dma(&self, blocks: usize) -> Result<(), SdioError> {
        let max_iters = u32::try_from(blocks).unwrap_or(1).saturating_mul(2_000_000);
        let (mut data_done, mut dma_done) = (false, false);
        for _ in 0..max_iters {
            let sta = self.sdio.sta.read();
            if (sta.bits() & 0x023A) != 0 {
                return Err(SdioError::DataTransferError {
                    sdio_sta: sta.bits(),
                });
            }
            data_done |= sta.dataend().bit_is_set();
            let isr = self.dma2.isr.read();
            if isr.teif4().bit_is_set() {
                return Err(SdioError::DmaError);
            }
            dma_done |= isr.tcif4().bit_is_set();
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

    fn wait_card_ready(&mut self, rca: u16) -> Result<(), SdioError> {
        let mut last = 0u32;
        for _ in 0..2_000 {
            if !self.is_card_present() {
                self.card = None;
                return Err(SdioError::CardNotPresent);
            }
            let r1 = self.send_cmd(13, u32::from(rca) << 16, Resp::ShortCrc)?;
            last = r1;
            check_r1(r1)?;
            if ((r1 >> 9) & 0x0F) == 4 && (r1 & (1 << 8)) != 0 {
                return Ok(());
            }
            board::delay_us(200);
        }
        Err(SdioError::CardBusyOrError { status: last })
    }

    fn abort_data_dma(&mut self) {
        self.dma2.ch4.cr.modify(|_, w| w.en().disabled());
        self.sdio.dctrl.reset();
        // SAFETY: Valid W1C data-flag bits in SDIO_ICR (RM0008 §21.8.14).
        self.sdio.icr.write(|w| unsafe { w.bits(ICR_DATA_MASK) });
        self.dma2.ifcr.write(|w| w.cgif4().clear());
    }

    fn prepare_transfer(
        &mut self,
        lba: u32,
        sectors: usize,
    ) -> Result<CardInfo, StorageError<SdioError>> {
        if !self.is_card_present() {
            self.card = None;
            return Err(StorageError::CardRemoved);
        }
        let info = if let Some(info) = self.card {
            info
        } else {
            self.init_card().map_err(map_err)?;
            self.card
                .ok_or(StorageError::Device(SdioError::NotInitialized))?
        };
        let count = u32::try_from(sectors).unwrap_or(u32::MAX);
        if sectors > count as usize || lba.checked_add(count).is_none_or(|e| e > info.num_blocks) {
            return Err(StorageError::OutOfBounds {
                lba,
                count,
                total_blocks: info.num_blocks,
            });
        }
        Ok(info)
    }
}

impl BlockDevice for SdioDmaBlockDevice {
    type Error = SdioError;

    fn read_blocks(
        &mut self,
        mut lba: u32,
        dst: &mut [Sector],
    ) -> Result<(), StorageError<SdioError>> {
        let info = self.prepare_transfer(lba, dst.len())?;
        for chunk in dst.chunks_mut(MAX_MULTI_BLOCKS) {
            if chunk.len() > 1 && (chunk.as_ptr() as usize).is_multiple_of(4) {
                self.dma_transfer(
                    info,
                    lba,
                    chunk.len(),
                    chunk.as_mut_ptr() as u32,
                    DmaDir::FromPeripheral,
                )
                .map_err(map_err)?;
                lba += u32::try_from(chunk.len()).unwrap_or(0);
            } else {
                for sec in chunk {
                    let addr = self.dma_buf.as_mut_ptr() as u32;
                    self.dma_transfer(info, lba, 1, addr, DmaDir::FromPeripheral)
                        .map_err(map_err)?;
                    for (w, out) in self.dma_buf.iter().zip(sec.chunks_exact_mut(4)) {
                        out.copy_from_slice(&w.to_le_bytes());
                    }
                    lba += 1;
                }
            }
        }
        Ok(())
    }

    fn write_blocks(
        &mut self,
        mut lba: u32,
        src: &[Sector],
    ) -> Result<(), StorageError<SdioError>> {
        let info = self.prepare_transfer(lba, src.len())?;
        for chunk in src.chunks(MAX_MULTI_BLOCKS) {
            if chunk.len() > 1 && (chunk.as_ptr() as usize).is_multiple_of(4) {
                self.dma_transfer(
                    info,
                    lba,
                    chunk.len(),
                    chunk.as_ptr() as u32,
                    DmaDir::FromMemory,
                )
                .map_err(map_err)?;
                lba += u32::try_from(chunk.len()).unwrap_or(0);
            } else {
                for sec in chunk {
                    for (w, inp) in self.dma_buf.iter_mut().zip(sec.chunks_exact(4)) {
                        *w = u32::from_le_bytes([inp[0], inp[1], inp[2], inp[3]]);
                    }
                    let addr = self.dma_buf.as_ptr() as u32;
                    self.dma_transfer(info, lba, 1, addr, DmaDir::FromMemory)
                        .map_err(map_err)?;
                    lba += 1;
                }
            }
        }
        Ok(())
    }

    fn num_blocks(&mut self) -> Result<u32, StorageError<SdioError>> {
        Ok(self.prepare_transfer(0, 0)?.num_blocks)
    }

    fn is_card_present(&self) -> bool {
        Self::is_card_present(self)
    }
}

const fn check_r1(r1: u32) -> Result<(), SdioError> {
    if (r1 & 0xFFF8_0000) != 0 {
        Err(SdioError::CardBusyOrError { status: r1 })
    } else {
        Ok(())
    }
}

const fn map_err(err: SdioError) -> StorageError<SdioError> {
    match err {
        SdioError::CardNotPresent => StorageError::CardRemoved,
        other => StorageError::Device(other),
    }
}

/// Decodes total 512-byte block count from SD CSD v1.0 or CSD v2.0 (`RESP1..RESP4`).
fn parse_csd_num_blocks(csd: [u32; 4]) -> Option<u32> {
    match (csd[0] >> 30) & 0x03 {
        1 => (((csd[1] & 0x3F) << 16) | (csd[2] >> 16))
            .checked_add(1)?
            .checked_mul(1024),
        0 => {
            let c_size = ((csd[1] & 0x03FF) << 2) | (csd[2] >> 30);
            let shift = ((csd[2] >> 15) & 0x07) + 2 + ((csd[1] >> 16) & 0x0F);
            (9..=28)
                .contains(&shift)
                .then(|| c_size.checked_add(1)?.checked_shl(shift - 9))?
        }
        _ => None,
    }
}
