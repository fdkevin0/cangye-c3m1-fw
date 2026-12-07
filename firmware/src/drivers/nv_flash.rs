//! Wear-leveled append-only non-volatile settings journal in STM32F103 `FLASH_NV`.
//!
//! Hardware and wear-leveling invariants:
//! - Resides strictly inside the reserved top 64 KiB `FLASH_NV` region
//!   (`0x0807_0000..0x0808_0000`, matching `memory.x`), never touching code Flash.
//! - Uses Page 0 (`0x0807_0000`, 2048 bytes = `256 x 8-byte` slots) as an append-only
//!   journal, yielding `256 * 10,000 = 2,560,000+` setting updates within the STM32F103
//!   10k-cycle endurance rating.
//! - Never written on shutter clicks; only appends when user settings actually change.
//! - Every 8-byte record is protected by a 16-bit `MAGIC` tag and `CRC-16/CCITT-FALSE`
//!   over bytes `[0..6]`, with torn-write recovery on boot.
//! - All STM32F103 Flash unlock, page-erase, and halfword-program sequences execute
//!   inside a critical section (`cortex_m::interrupt::free`), check `PGERR`/`WRPRTERR`,
//!   verify readback, and re-lock `FLASH->CR.LOCK` unconditionally via an RAII guard.

use core::fmt;
use core::ptr;

use c3m1_core::{Asa, DialOrientation, DngBitDepth};
use c3m1_ui::UiTheme;
use stm32f1::stm32f103 as pac;

use crate::board::{FLASH_NV_BASE, FLASH_NV_LEN, FLASH_PAGE_SIZE};

/// Exclusive upper bound of the reserved `FLASH_NV` region (`0x0808_0000`).
const FLASH_NV_LEN_U32: u32 = 64 * 1024;
const FLASH_PAGE_SIZE_U32: u32 = 2048;
const FLASH_NV_END: u32 = FLASH_NV_BASE + FLASH_NV_LEN_U32;

/// Base address of the 2 KiB settings journal page (`0x0807_0000`).
const JOURNAL_PAGE_ADDR: u32 = FLASH_NV_BASE;

/// Byte length of one append-only journal slot (4 halfwords = 8 bytes).
const SLOT_SIZE: usize = 8;
const SLOT_SIZE_U32: u32 = 8;

/// Number of 8-byte journal slots in one 2 KiB STM32F103ZET6 Flash page (`256`).
const SLOTS_PER_PAGE: usize = FLASH_PAGE_SIZE / SLOT_SIZE;

/// 16-bit record header magic identifying a valid C3M1 settings slot.
const RECORD_MAGIC: u16 = 0xC351;

/// Erased Flash halfword value on STM32F103.
const ERASED_HALFWORD: u16 = 0xFFFF;

/// STM32F103 Flash unlock keys (PM0075 §3.2).
const FLASH_KEY1: u32 = 0x4567_0123;
const FLASH_KEY2: u32 = 0xCDEF_89AB;

/// Bounded polling limit waiting for `FLASH->SR.BSY` to clear.
const FLASH_WAIT_ITERS: u32 = 500_000;

// Compile-time geometry invariants for the wear-leveled settings journal.
const _: () = {
    assert!(FLASH_NV_LEN == FLASH_NV_LEN_U32 as usize);
    assert!(FLASH_PAGE_SIZE == FLASH_PAGE_SIZE_U32 as usize);
    assert!(SLOT_SIZE == SLOT_SIZE_U32 as usize);
    assert!(JOURNAL_PAGE_ADDR == 0x0807_0000);
    assert!(FLASH_NV_END == 0x0808_0000);
    assert!(SLOTS_PER_PAGE == 256);
    assert!(SLOT_SIZE.is_multiple_of(2));
};

/// User-configurable camera settings persisted across power cycles in `FLASH_NV`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PersistedSettings {
    /// Active `320 x 240` UI theme (`Classic` or `Rangefinder`).
    pub theme: UiTheme,
    /// Selected ISO/ASA sensitivity step.
    pub asa: Asa,
    /// Top-plate BCD shutter-dial silkscreen orientation.
    pub dial_orientation: DialOrientation,
    /// DNG sample encoding bit depth (`Bits8` or `Bits16`).
    pub dng_bit_depth: DngBitDepth,
    /// Live-view luminance gradient focus-peaking overlay toggle.
    pub focus_peaking: bool,
}

impl PersistedSettings {
    /// Packs settings into a single flag byte (bits 6..=7 reserved as `0`).
    #[must_use]
    const fn encode_flags(self) -> u8 {
        let theme_bit = match self.theme {
            UiTheme::Classic => 0u8,
            UiTheme::Rangefinder => 1u8,
        };
        let asa_bits = match self.asa {
            Asa::Iso100 => 0u8,
            Asa::Iso200 => 1u8,
            Asa::Iso400 => 2u8,
            Asa::Iso800 => 3u8,
        };
        let dial_bit = match self.dial_orientation {
            DialOrientation::Normal => 0u8,
            DialOrientation::ReversedSilkscreen => 1u8,
        };
        let depth_bit = match self.dng_bit_depth {
            DngBitDepth::Bits8 => 0u8,
            DngBitDepth::Bits16 => 1u8,
        };
        let peaking_bit = if self.focus_peaking { 1u8 } else { 0u8 };

        theme_bit | (asa_bits << 1) | (dial_bit << 3) | (depth_bit << 4) | (peaking_bit << 5)
    }

    /// Decodes a packed flag byte, rejecting nonzero reserved bits.
    #[must_use]
    const fn decode_flags(flags: u8) -> Option<Self> {
        if (flags & 0xC0) != 0 {
            return None;
        }
        let theme = if (flags & 0x01) == 0 {
            UiTheme::Classic
        } else {
            UiTheme::Rangefinder
        };
        let asa = match (flags >> 1) & 0x03 {
            0 => Asa::Iso100,
            1 => Asa::Iso200,
            2 => Asa::Iso400,
            _ => Asa::Iso800,
        };
        let dial_orientation = if (flags & 0x08) == 0 {
            DialOrientation::Normal
        } else {
            DialOrientation::ReversedSilkscreen
        };
        let dng_bit_depth = if (flags & 0x10) == 0 {
            DngBitDepth::Bits8
        } else {
            DngBitDepth::Bits16
        };
        let focus_peaking = (flags & 0x20) != 0;

        Some(Self {
            theme,
            asa,
            dial_orientation,
            dng_bit_depth,
            focus_peaking,
        })
    }
}

/// Errors produced by `FLASH_NV` erase or halfword programming operations.
#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum NvFlashError {
    /// Target address lies outside reserved `FLASH_NV` (`0x0807_0000..0x0808_0000`) or is unaligned.
    AddressOutOfBounds,
    /// `FLASH->SR.BSY` remained set past timeout.
    BusyTimeout,
    /// STM32F103 reported a programming error (`PGERR`) on a non-erased halfword.
    ProgramError,
    /// STM32F103 reported a write-protection error (`WRPRTERR`).
    WriteProtected,
    /// Readback after halfword programming did not match the written data.
    VerifyMismatch,
}

impl fmt::Display for NvFlashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AddressOutOfBounds => f.write_str("NV Flash address out of bounds or unaligned"),
            Self::BusyTimeout => f.write_str("STM32 Flash operation timed out"),
            Self::ProgramError => f.write_str("STM32 Flash PGERR programming error"),
            Self::WriteProtected => f.write_str("STM32 Flash WRPRTERR write protection error"),
            Self::VerifyMismatch => f.write_str("NV Flash readback verification failed"),
        }
    }
}

impl core::error::Error for NvFlashError {}

/// Wear-leveled settings store backed by the reserved `FLASH_NV` journal page.
pub struct NvSettingsStore {
    flash: pac::FLASH,
    cached: PersistedSettings,
    next_slot: usize,
    seq: u16,
}

impl NvSettingsStore {
    /// Takes ownership of `pac::FLASH` after clock initialization, scans all 256 journal
    /// slots in `0x0807_0000..0x0807_0800`, and recovers the latest valid settings record.
    #[must_use]
    pub fn init(flash: pac::FLASH) -> Self {
        let mut latest: Option<(PersistedSettings, u16)> = None;
        let mut first_free_after_used: usize = 0;

        for slot in 0..SLOTS_PER_PAGE {
            let words = read_slot_halfwords(slot);
            if words == [ERASED_HALFWORD; 4] {
                continue;
            }
            // Advance past any non-erased slot (including torn writes) so we never program
            // over dirty Flash bits without an intervening page erase.
            first_free_after_used = slot + 1;
            if let Some(decoded) = decode_slot(words) {
                latest = Some(decoded);
            }
        }

        let (cached, seq) = latest.unwrap_or((PersistedSettings::default(), 0));
        Self {
            flash,
            cached,
            next_slot: first_free_after_used,
            seq,
        }
    }

    /// Returns the currently persisted (or default) [`PersistedSettings`].
    #[must_use]
    pub const fn settings(&self) -> PersistedSettings {
        self.cached
    }

    /// Appends `settings` to the next erased 8-byte journal slot when changed.
    ///
    /// Performs no Flash write if `settings == self.settings()`. Erases the 2 KiB
    /// journal page only once all 256 slots are full.
    ///
    /// # Errors
    ///
    /// Returns [`NvFlashError`] if bounds checking, erase, halfword programming, or
    /// readback verification fails.
    pub fn save(&mut self, settings: PersistedSettings) -> Result<(), NvFlashError> {
        if settings == self.cached {
            return Ok(());
        }

        let next_seq = self.seq.wrapping_add(1);
        let words = encode_slot(settings, next_seq);

        if self.next_slot >= SLOTS_PER_PAGE {
            self.erase_page(JOURNAL_PAGE_ADDR)?;
            self.next_slot = 0;
        }

        let slot_offset = u32::try_from(self.next_slot * SLOT_SIZE)
            .map_err(|_| NvFlashError::AddressOutOfBounds)?;
        let slot_addr = JOURNAL_PAGE_ADDR
            .checked_add(slot_offset)
            .ok_or(NvFlashError::AddressOutOfBounds)?;

        self.program_slot(slot_addr, words)?;

        self.cached = settings;
        self.seq = next_seq;
        self.next_slot += 1;
        Ok(())
    }

    /// Erases one 2 KiB Flash page inside `FLASH_NV` with interrupts masked.
    fn erase_page(&mut self, page_addr: u32) -> Result<(), NvFlashError> {
        validate_page_addr(page_addr)?;
        cortex_m::interrupt::free(|_| {
            let guard = FlashUnlockGuard::unlock(&self.flash);
            guard.wait_ready()?;
            guard.clear_status_flags();

            // PM0075 §3.4: set PER, write page address to AR, set STRT, wait for BSY=0.
            guard.flash.cr.modify(|_, w| w.per().set_bit());
            // SAFETY: `page_addr` was validated to be page-aligned inside `FLASH_NV`.
            guard.flash.ar.write(|w| unsafe { w.far().bits(page_addr) });
            guard.flash.cr.modify(|_, w| w.strt().set_bit());

            let wait_res = guard.wait_ready();
            let err_res = guard.check_errors();
            guard.clear_status_flags();
            guard.flash.cr.modify(|_, w| w.per().clear_bit());

            wait_res?;
            err_res
        })
    }

    /// Programs four 16-bit halfwords at `slot_addr` inside `FLASH_NV` and verifies readback.
    fn program_slot(&mut self, slot_addr: u32, words: [u16; 4]) -> Result<(), NvFlashError> {
        validate_program_range(slot_addr, SLOT_SIZE_U32)?;

        cortex_m::interrupt::free(|_| {
            let guard = FlashUnlockGuard::unlock(&self.flash);
            guard.wait_ready()?;
            guard.clear_status_flags();
            guard.flash.cr.modify(|_, w| w.pg().set_bit());

            let mut op_res = Ok(());
            for (idx, &halfword) in words.iter().enumerate() {
                let offset = u32::try_from(idx * 2).unwrap_or(0);
                let addr = slot_addr + offset;
                // SAFETY: `addr` is 16-bit aligned inside validated `FLASH_NV` range and
                // `FLASH->CR.PG` is enabled while interrupts are masked.
                unsafe { ptr::write_volatile(addr as *mut u16, halfword) };

                if let Err(err) = guard.wait_ready().and_then(|()| guard.check_errors()) {
                    op_res = Err(err);
                    break;
                }
                guard.clear_status_flags();
            }

            guard.flash.cr.modify(|_, w| w.pg().clear_bit());
            op_res
        })?;

        // Verify all four programmed halfwords via volatile readback.
        for (idx, &expected) in words.iter().enumerate() {
            let addr = slot_addr + u32::try_from(idx * 2).unwrap_or(0);
            // SAFETY: `addr` lies in valid mapped `FLASH_NV` memory and is 16-bit aligned.
            let actual = unsafe { ptr::read_volatile(addr as *const u16) };
            if actual != expected {
                return Err(NvFlashError::VerifyMismatch);
            }
        }
        Ok(())
    }
}

/// RAII guard that unlocks `FLASH->CR` and unconditionally re-locks it on drop.
struct FlashUnlockGuard<'a> {
    flash: &'a pac::FLASH,
}

impl<'a> FlashUnlockGuard<'a> {
    fn unlock(flash: &'a pac::FLASH) -> Self {
        if flash.cr.read().lock().bit_is_set() {
            // SAFETY: Documented STM32F103 Flash unlock key sequence (PM0075 §3.2).
            flash.keyr.write(|w| unsafe { w.key().bits(FLASH_KEY1) });
            flash.keyr.write(|w| unsafe { w.key().bits(FLASH_KEY2) });
        }
        Self { flash }
    }

    fn wait_ready(&self) -> Result<(), NvFlashError> {
        for _ in 0..FLASH_WAIT_ITERS {
            if self.flash.sr.read().bsy().bit_is_clear() {
                return Ok(());
            }
        }
        Err(NvFlashError::BusyTimeout)
    }

    fn check_errors(&self) -> Result<(), NvFlashError> {
        let sr = self.flash.sr.read();
        if sr.wrprterr().bit_is_set() {
            return Err(NvFlashError::WriteProtected);
        }
        if sr.pgerr().bit_is_set() {
            return Err(NvFlashError::ProgramError);
        }
        Ok(())
    }

    fn clear_status_flags(&self) {
        // EOP, PGERR, and WRPRTERR are cleared by writing 1 (W1C).
        self.flash
            .sr
            .write(|w| w.eop().set_bit().pgerr().set_bit().wrprterr().set_bit());
    }
}

impl Drop for FlashUnlockGuard<'_> {
    fn drop(&mut self) {
        self.flash.cr.modify(|_, w| w.lock().set_bit());
    }
}

/// Verifies that `page_addr` is 2 KiB-aligned and lies strictly within `FLASH_NV`.
const fn validate_page_addr(page_addr: u32) -> Result<(), NvFlashError> {
    if page_addr < FLASH_NV_BASE || page_addr >= FLASH_NV_END {
        return Err(NvFlashError::AddressOutOfBounds);
    }
    if !(page_addr - FLASH_NV_BASE).is_multiple_of(FLASH_PAGE_SIZE_U32) {
        return Err(NvFlashError::AddressOutOfBounds);
    }
    Ok(())
}

/// Verifies that `[addr, addr + len)` is halfword-aligned and lies strictly within `FLASH_NV`.
const fn validate_program_range(addr: u32, len: u32) -> Result<(), NvFlashError> {
    if !addr.is_multiple_of(2) || !len.is_multiple_of(2) || addr < FLASH_NV_BASE {
        return Err(NvFlashError::AddressOutOfBounds);
    }
    match addr.checked_add(len) {
        Some(end) if end <= FLASH_NV_END => Ok(()),
        _ => Err(NvFlashError::AddressOutOfBounds),
    }
}

fn read_slot_halfwords(slot: usize) -> [u16; 4] {
    let base = JOURNAL_PAGE_ADDR + u32::try_from(slot * SLOT_SIZE).unwrap_or(0);
    let mut words = [ERASED_HALFWORD; 4];
    for (idx, word) in words.iter_mut().enumerate() {
        let addr = base + u32::try_from(idx * 2).unwrap_or(0);
        // SAFETY: `slot < SLOTS_PER_PAGE`, so `addr` is 16-bit aligned inside `FLASH_NV`.
        *word = unsafe { ptr::read_volatile(addr as *const u16) };
    }
    words
}

/// Encodes settings + sequence counter into four 16-bit halfwords with `MAGIC` and `CRC16`.
fn encode_slot(settings: PersistedSettings, seq: u16) -> [u16; 4] {
    let magic_bytes = RECORD_MAGIC.to_le_bytes();
    let flags_word = u16::from_le_bytes([settings.encode_flags(), 0x00]);
    let flags_bytes = flags_word.to_le_bytes();
    let seq_bytes = seq.to_le_bytes();

    let payload = [
        magic_bytes[0],
        magic_bytes[1],
        flags_bytes[0],
        flags_bytes[1],
        seq_bytes[0],
        seq_bytes[1],
    ];
    let crc = crc16_ccitt(&payload);

    [RECORD_MAGIC, flags_word, seq, crc]
}

/// Validates `MAGIC`, reserved byte, and `CRC16`, returning `(settings, seq)` on match.
fn decode_slot(words: [u16; 4]) -> Option<(PersistedSettings, u16)> {
    if words[0] != RECORD_MAGIC {
        return None;
    }
    let [flags, reserved] = words[1].to_le_bytes();
    if reserved != 0x00 {
        return None;
    }
    let magic_bytes = words[0].to_le_bytes();
    let seq_bytes = words[2].to_le_bytes();
    let payload = [
        magic_bytes[0],
        magic_bytes[1],
        flags,
        reserved,
        seq_bytes[0],
        seq_bytes[1],
    ];
    if crc16_ccitt(&payload) != words[3] {
        return None;
    }

    let settings = PersistedSettings::decode_flags(flags)?;
    Some((settings, words[2]))
}

/// Computes `CRC-16/CCITT-FALSE` (`poly = 0x1021`, `init = 0xFFFF`) over `bytes`.
const fn crc16_ccitt(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    let mut idx = 0;
    while idx < bytes.len() {
        crc ^= (bytes[idx] as u16) << 8;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
            bit += 1;
        }
        idx += 1;
    }
    crc
}
