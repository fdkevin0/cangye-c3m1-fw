//! Wear-leveled append-only settings journal in STM32F103 `FLASH_NV`
//! (`0x0807_0000..0x0808_0000`, Page 0 = 256 x 8-byte slots, `MAGIC = 0xC351` + CRC-16/CCITT-FALSE).

use core::ptr;

use c3m1_core::{Asa, DialOrientation, DngBitDepth};
use c3m1_ui::UiTheme;
use stm32f1::stm32f103 as pac;

use crate::board::{FLASH_NV_BASE, FLASH_NV_LEN, FLASH_PAGE_SIZE};

const FLASH_NV_END: u32 = FLASH_NV_BASE + 64 * 1024;
const SLOTS_PER_PAGE: usize = FLASH_PAGE_SIZE / 8;
const RECORD_MAGIC: u16 = 0xC351;

const _: () = {
    assert!(FLASH_NV_LEN == 64 * 1024 && FLASH_PAGE_SIZE == 2048);
    assert!(FLASH_NV_BASE == 0x0807_0000 && FLASH_NV_END == 0x0808_0000 && SLOTS_PER_PAGE == 256);
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PersistedSettings {
    pub theme: UiTheme,
    pub asa: Asa,
    pub dial_orientation: DialOrientation,
    pub dng_bit_depth: DngBitDepth,
    pub focus_peaking: bool,
}

impl PersistedSettings {
    fn encode_flags(self) -> u8 {
        u8::from(self.theme == UiTheme::Rangefinder)
            | ((self.asa as u8) << 1)
            | (u8::from(self.dial_orientation == DialOrientation::ReversedSilkscreen) << 3)
            | (u8::from(self.dng_bit_depth == DngBitDepth::Bits16) << 4)
            | (u8::from(self.focus_peaking) << 5)
    }

    const fn decode_flags(f: u8) -> Option<Self> {
        if (f & 0xC0) != 0 {
            return None;
        }
        let themes = [UiTheme::Classic, UiTheme::Rangefinder];
        let asas = [Asa::Iso100, Asa::Iso200, Asa::Iso400, Asa::Iso800];
        let dials = [DialOrientation::Normal, DialOrientation::ReversedSilkscreen];
        let depths = [DngBitDepth::Bits8, DngBitDepth::Bits16];
        Some(Self {
            theme: themes[(f & 1) as usize],
            asa: asas[((f >> 1) & 3) as usize],
            dial_orientation: dials[((f >> 3) & 1) as usize],
            dng_bit_depth: depths[((f >> 4) & 1) as usize],
            focus_peaking: (f & 32) != 0,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum NvFlashError {
    AddressOutOfBounds,
    BusyTimeout,
    ProgramError,
    WriteProtected,
    VerifyMismatch,
}

pub struct NvSettingsStore {
    flash: pac::FLASH,
    cached: PersistedSettings,
    next_slot: usize,
    seq: u16,
}

impl NvSettingsStore {
    /// Scans all 256 slots in `0x0807_0000..0x0807_0800` and recovers the latest valid record.
    #[must_use]
    pub fn init(flash: pac::FLASH) -> Self {
        let (mut latest, mut next_slot) = (None, 0);
        for slot in 0..SLOTS_PER_PAGE {
            let base = FLASH_NV_BASE + u32::try_from(slot * 8).unwrap_or(0);
            let w: [u16; 4] =
                core::array::from_fn(|i| read_hw(base + u32::try_from(i * 2).unwrap_or(0)));
            if w == [0xFFFF; 4] {
                continue;
            }
            next_slot = slot + 1; // Skip any dirty/torn slot until next page erase.
            let [flags, rsv] = w[1].to_le_bytes();
            if w[0] == RECORD_MAGIC && rsv == 0 && slot_crc([w[0], w[1], w[2]]) == w[3] {
                if let Some(s) = PersistedSettings::decode_flags(flags) {
                    latest = Some((s, w[2]));
                }
            }
        }
        let (cached, seq) = latest.unwrap_or((PersistedSettings::default(), 0));
        Self {
            flash,
            cached,
            next_slot,
            seq,
        }
    }

    #[must_use]
    pub const fn settings(&self) -> PersistedSettings {
        self.cached
    }

    /// Appends `settings` to the next erased slot when changed, erasing only when full.
    pub fn save(&mut self, settings: PersistedSettings) -> Result<(), NvFlashError> {
        if settings == self.cached {
            return Ok(());
        }
        let next_seq = self.seq.wrapping_add(1);
        let fw = u16::from_le_bytes([settings.encode_flags(), 0]);
        let words = [
            RECORD_MAGIC,
            fw,
            next_seq,
            slot_crc([RECORD_MAGIC, fw, next_seq]),
        ];

        if self.next_slot >= SLOTS_PER_PAGE {
            self.erase_page(FLASH_NV_BASE)?;
            self.next_slot = 0;
        }
        let off =
            u32::try_from(self.next_slot * 8).map_err(|_| NvFlashError::AddressOutOfBounds)?;
        let addr = FLASH_NV_BASE
            .checked_add(off)
            .ok_or(NvFlashError::AddressOutOfBounds)?;
        self.program_slot(addr, words)?;
        self.cached = settings;
        self.seq = next_seq;
        self.next_slot += 1;
        Ok(())
    }

    fn with_unlocked<F: FnOnce(&FlashUnlockGuard<'_>) -> Result<(), NvFlashError>>(
        &mut self,
        op: F,
    ) -> Result<(), NvFlashError> {
        cortex_m::interrupt::free(|_| {
            let g = FlashUnlockGuard::unlock(&self.flash);
            g.wait_ready()?;
            g.clear_status();
            op(&g)
        })
    }

    fn erase_page(&mut self, page_addr: u32) -> Result<(), NvFlashError> {
        if !(FLASH_NV_BASE..FLASH_NV_END).contains(&page_addr)
            || !(page_addr - FLASH_NV_BASE).is_multiple_of(2048)
        {
            return Err(NvFlashError::AddressOutOfBounds);
        }
        self.with_unlocked(|g| {
            g.0.cr.modify(|_, w| w.per().set_bit());
            // SAFETY: `page_addr` validated page-aligned strictly inside `FLASH_NV`.
            g.0.ar.write(|w| unsafe { w.far().bits(page_addr) });
            g.0.cr.modify(|_, w| w.strt().set_bit());
            let res = g.wait_and_check();
            g.clear_status();
            g.0.cr.modify(|_, w| w.per().clear_bit());
            res
        })
    }

    fn program_slot(&mut self, slot_addr: u32, words: [u16; 4]) -> Result<(), NvFlashError> {
        if !slot_addr.is_multiple_of(2)
            || slot_addr < FLASH_NV_BASE
            || slot_addr.checked_add(8).is_none_or(|e| e > FLASH_NV_END)
        {
            return Err(NvFlashError::AddressOutOfBounds);
        }
        self.with_unlocked(|g| {
            g.0.cr.modify(|_, w| w.pg().set_bit());
            let mut res = Ok(());
            for (i, &hw) in words.iter().enumerate() {
                let addr = slot_addr + u32::try_from(i * 2).unwrap_or(0);
                // SAFETY: `addr` is 16-bit aligned inside `FLASH_NV` with `CR.PG = 1` under CS.
                unsafe { ptr::write_volatile(addr as *mut u16, hw) };
                if let Err(err) = g.wait_and_check() {
                    res = Err(err);
                    break;
                }
                g.clear_status();
            }
            g.0.cr.modify(|_, w| w.pg().clear_bit());
            res
        })?;
        for (i, &expected) in words.iter().enumerate() {
            if read_hw(slot_addr + u32::try_from(i * 2).unwrap_or(0)) != expected {
                return Err(NvFlashError::VerifyMismatch);
            }
        }
        Ok(())
    }
}

/// RAII guard that unlocks `FLASH->CR` and unconditionally re-locks it on drop.
struct FlashUnlockGuard<'a>(&'a pac::FLASH);

impl<'a> FlashUnlockGuard<'a> {
    fn unlock(flash: &'a pac::FLASH) -> Self {
        if flash.cr.read().lock().bit_is_set() {
            // SAFETY: Documented STM32F103 Flash unlock key sequence (PM0075 §3.2).
            flash.keyr.write(|w| unsafe { w.key().bits(0x4567_0123) });
            flash.keyr.write(|w| unsafe { w.key().bits(0xCDEF_89AB) });
        }
        Self(flash)
    }

    fn wait_ready(&self) -> Result<(), NvFlashError> {
        crate::board::wait_until(500_000, || self.0.sr.read().bsy().bit_is_clear())
            .ok_or(NvFlashError::BusyTimeout)
    }

    fn wait_and_check(&self) -> Result<(), NvFlashError> {
        self.wait_ready()?;
        let sr = self.0.sr.read();
        if sr.wrprterr().bit_is_set() {
            Err(NvFlashError::WriteProtected)
        } else if sr.pgerr().bit_is_set() {
            Err(NvFlashError::ProgramError)
        } else {
            Ok(())
        }
    }

    fn clear_status(&self) {
        self.0
            .sr
            .write(|w| w.eop().set_bit().pgerr().set_bit().wrprterr().set_bit());
    }
}

impl Drop for FlashUnlockGuard<'_> {
    fn drop(&mut self) {
        self.0.cr.modify(|_, w| w.lock().set_bit());
    }
}

#[inline]
fn read_hw(addr: u32) -> u16 {
    // SAFETY: Caller guarantees `addr` is 16-bit aligned inside mapped `FLASH_NV`.
    unsafe { ptr::read_volatile(addr as *const u16) }
}

/// Computes `CRC-16/CCITT-FALSE` (`poly = 0x1021`, `init = 0xFFFF`) over the 6-byte LE header.
fn slot_crc(words: [u16; 3]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for w in words {
        for b in w.to_le_bytes() {
            crc ^= u16::from(b) << 8;
            for _ in 0..8 {
                crc = if (crc & 0x8000) != 0 {
                    (crc << 1) ^ 0x1021
                } else {
                    crc << 1
                };
            }
        }
    }
    crc
}
