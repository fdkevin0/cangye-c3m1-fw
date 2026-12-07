//! 8-bit 8080 FSMC Bank 1 driver for the C3M1 2.0" IPS TFT (`ZJY200K-IF09`,
//! ST7789V2/V3, `320 x 240` landscape `MADCTL = 0xA0`, zero framebuffer).

use core::ptr;

use c3m1_ui::Rgb565Canvas;
use stm32f1::stm32f103 as pac;

use crate::board::{self, pins, LCD_RAM_ADDR, LCD_REG_ADDR};

pub const SCREEN_WIDTH: u16 = c3m1_ui::SCREEN_WIDTH;
pub const SCREEN_HEIGHT: u16 = c3m1_ui::SCREEN_HEIGHT;

const CMD_SLPOUT: u8 = 0x11;
const CMD_DISPON: u8 = 0x29;

/// ST7789V2/V3 post-SLPOUT init table for `ZJY200K-IF09` (`320 x 240` landscape, FPC left).
const INIT_SEQ: &[(u8, &[u8])] = &[
    (0x36, &[0xA0]),                         // MADCTL: landscape flipped (FPC left)
    (0x3A, &[0x55]),                         // COLMOD: 16-bit RGB565 over 8-bit 8080
    (0xB2, &[0x0C, 0x0C, 0x00, 0x33, 0x33]), // PORCTRL
    (0xB7, &[0x35]),                         // GCTRL
    (0xBB, &[0x19]),                         // VCOMS
    (0xC0, &[0x2C]),                         // LCMCTRL
    (0xC2, &[0x01]),                         // VDVVRHEN
    (0xC3, &[0x12]),                         // VRHS
    (0xC4, &[0x20]),                         // VDVS
    (0xC6, &[0x0F]),                         // FRCTRL2: 60 Hz
    (0xD0, &[0xA4, 0xA1]),                   // PWCTRL1
    (0x21, &[]),                             // INVON: IPS normally-black panel
    (CMD_DISPON, &[]),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum LcdError {
    OutOfBounds,
}

/// Zero-framebuffer 8-bit 8080 FSMC Bank 1 ST7789V2/V3 display driver (`320 x 240`).
pub struct LcdFsmc {
    _fsmc: pac::FSMC,
}

#[expect(
    clippy::unused_self,
    reason = "enforces exclusive FSMC/LCD pin ownership"
)]
impl LcdFsmc {
    /// Initializes FSMC Bank 1 (8-bit 8080), resets the panel (`PF5`), loads the
    /// `320 x 240` landscape ST7789 registers, clears GRAM to black, and leaves backlight off.
    #[must_use]
    pub fn init(fsmc: pac::FSMC) -> Self {
        configure_fsmc_bank1(&fsmc);
        let mut lcd = Self { _fsmc: fsmc };
        lcd.backlight_off();
        hardware_reset();
        write_cmd(0x01); // SWRESET
        board::delay_ms(120);
        write_cmd(CMD_SLPOUT);
        board::delay_ms(120);
        for &(cmd, args) in INIT_SEQ {
            write_cmd(cmd);
            for &b in args {
                write_data(b);
            }
        }
        lcd.fill_screen(0x0000);
        lcd
    }

    pub fn backlight_on(&mut self) {
        // SAFETY: `LcdFsmc` exclusively owns PF4; BSRR write is atomic.
        board::set_pin_high(unsafe { &*pac::GPIOF::ptr() }, pins::LCDEN_PF);
    }

    pub fn backlight_off(&mut self) {
        // SAFETY: `LcdFsmc` exclusively owns PF4; BSRR write is atomic.
        board::set_pin_low(unsafe { &*pac::GPIOF::ptr() }, pins::LCDEN_PF);
    }

    pub fn enter_sleep(&mut self) {
        self.backlight_off();
        write_cmd(0x28); // DISPOFF
        write_cmd(0x10); // SLPIN
        board::delay_ms(5);
    }

    pub fn exit_sleep(&mut self) {
        write_cmd(CMD_SLPOUT);
        board::delay_ms(120);
        write_cmd(CMD_DISPON);
        self.backlight_on();
    }

    pub fn begin_window_stream(&mut self, x: u16, y: u16, w: u16, h: u16) -> Result<(), LcdError> {
        if w == 0 || h == 0 {
            return Err(LcdError::OutOfBounds);
        }
        let x1 = x.checked_add(w - 1).ok_or(LcdError::OutOfBounds)?;
        let y1 = y.checked_add(h - 1).ok_or(LcdError::OutOfBounds)?;
        set_window(x, y, x1, y1)
    }

    #[inline]
    pub fn write_rgb565_row(&mut self, row: &[u16]) {
        for &px in row {
            write_pixel(px);
        }
    }

    pub fn fill_screen(&mut self, rgb565: u16) {
        self.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, rgb565);
    }
}

impl Rgb565Canvas for LcdFsmc {
    fn fill_rect(&mut self, x: u16, y: u16, w: u16, h: u16, color: u16) {
        if w == 0 || h == 0 || x >= SCREEN_WIDTH || y >= SCREEN_HEIGHT {
            return;
        }
        let x1 = x.saturating_add(w).min(SCREEN_WIDTH) - 1;
        let y1 = y.saturating_add(h).min(SCREEN_HEIGHT) - 1;
        if set_window(x, y, x1, y1).is_err() {
            return;
        }
        let [hi, lo] = color.to_be_bytes();
        for _ in 0..(u32::from(x1 - x + 1) * u32::from(y1 - y + 1)) {
            write_data(hi);
            write_data(lo);
        }
    }

    #[inline]
    fn draw_pixel(&mut self, x: u16, y: u16, color: u16) {
        if x < SCREEN_WIDTH && y < SCREEN_HEIGHT && set_window(x, y, x, y).is_ok() {
            write_pixel(color);
        }
    }
}

fn hardware_reset() {
    // SAFETY: Only called by `LcdFsmc::init`, which exclusively owns PF5.
    let gpiof = unsafe { &*pac::GPIOF::ptr() };
    board::set_pin_high(gpiof, pins::LCDRST_PF);
    board::delay_ms(5);
    board::set_pin_low(gpiof, pins::LCDRST_PF);
    board::delay_ms(15);
    board::set_pin_high(gpiof, pins::LCDRST_PF);
    board::delay_ms(120);
}

fn set_window(x0: u16, y0: u16, x1: u16, y1: u16) -> Result<(), LcdError> {
    if x0 > x1 || y0 > y1 || x1 >= SCREEN_WIDTH || y1 >= SCREEN_HEIGHT {
        return Err(LcdError::OutOfBounds);
    }
    for (cmd, a, b) in [(0x2Au8, x0, x1), (0x2Bu8, y0, y1)] {
        write_cmd(cmd);
        for &byte in [a.to_be_bytes(), b.to_be_bytes()].as_flattened() {
            write_data(byte);
        }
    }
    write_cmd(0x2C); // RAMWR
    Ok(())
}

#[inline]
fn write_pixel(rgb565: u16) {
    let [hi, lo] = rgb565.to_be_bytes();
    write_data(hi);
    write_data(lo);
}

#[inline]
fn write_cmd(command: u8) {
    // SAFETY: `LCD_REG_ADDR` (`0x6000_0000`) is FSMC Bank 1 NE1, exclusively owned by `LcdFsmc`.
    unsafe { ptr::write_volatile(LCD_REG_ADDR as *mut u8, command) };
}

#[inline]
fn write_data(data: u8) {
    // SAFETY: `LCD_RAM_ADDR` (`0x6000_0400`, A10=1) is FSMC Bank 1 NE1, exclusively owned.
    unsafe { ptr::write_volatile(LCD_RAM_ADDR as *mut u8, data) };
}

/// Configures FSMC Bank 1 (`BCR1`, `BTR1`, `BWTR1`) for 8-bit 8080 LCD timing at 72 MHz HCLK.
fn configure_fsmc_bank1(fsmc: &pac::FSMC) {
    fsmc.bcr1.write(|w| {
        w.mbken()
            .disabled()
            .muxen()
            .disabled()
            .mtyp()
            .sram()
            .mwid()
            .bits8()
            .wren()
            .enabled()
            .extmod()
            .enabled()
    });
    // Read (BTR1): ADDSET=4 (~55 ns), DATAST=12 (~167 ns).
    // SAFETY: Values fit RM0008 FSMC BTR1 bitfields.
    fsmc.btr1.write(|w| unsafe {
        w.accmod()
            .a()
            .addset()
            .bits(4)
            .datast()
            .bits(12)
            .busturn()
            .bits(1)
    });
    // Write (BWTR1): ADDSET=2 + DATAST=4 (~83 ns >= ST7789V3 66 ns min t_WC).
    // SAFETY: Values fit RM0008 FSMC BWTR1 bitfields.
    fsmc.bwtr1
        .write(|w| unsafe { w.accmod().a().addset().bits(2).datast().bits(4) });
    fsmc.bcr1.modify(|_, w| w.mbken().enabled());
}
