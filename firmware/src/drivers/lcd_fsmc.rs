//! 8-bit 8080 FSMC Bank 1 driver for the C3M1 2.0" IPS TFT (`ZJY200K-IF09`,
//! ST7789V2/V3 controller, 240x320).
//!
//! Hardware contract on C3M1 production PCB:
//! - Bus width: 8-bit (`FSMC_D0..D7` = `PD14, PD15, PD0, PD1, PE7..PE10`)
//! - Control: `NOE = PD4`, `NWE = PD5`, `RS/DC = FSMC_A10 = PG0`, `CS` hardwired GND
//! - Register address (`A10 = 0`): `0x6000_0000`
//! - GRAM/data address (`A10 = 1`): `0x6000_0400`
//! - Backlight: `PF4` (`LCDEN`, NPN `Q3` active-high; pulled up externally by `R9`)
//! - Hardware reset: `PF5` (`LCDRST`, active-low)

use core::fmt;
use core::ptr;

use stm32f1::stm32f103 as pac;

use crate::board::{self, pins, LCD_RAM_ADDR, LCD_REG_ADDR};

/// Native panel width in portrait orientation (pixels).
pub const PANEL_WIDTH: u16 = 240;
/// Native panel height in portrait orientation (pixels).
pub const PANEL_HEIGHT: u16 = 320;

/// Common RGB565 colors for UI overlays and status screens.
pub mod color {
    pub const BLACK: u16 = 0x0000;
    pub const RED: u16 = 0xF800;
    pub const AMBER: u16 = 0xFD20;
    pub const GREEN: u16 = 0x07E0;
    pub const DARK_GRAY: u16 = 0x2104;
}

/// Panel scan orientation controlled via ST7789 `MADCTL` (`0x36`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum LcdOrientation {
    /// 240x320 vertical portrait (`MADCTL = 0x00`).
    Portrait,
    /// 320x240 landscape rotated 90 degrees (`MADCTL = 0x60`).
    Landscape,
    /// 320x240 landscape rotated 270 degrees (`MADCTL = 0xA0`).
    LandscapeFlipped,
}

impl LcdOrientation {
    #[must_use]
    const fn madctl(self) -> u8 {
        match self {
            Self::Portrait => 0x00,
            Self::Landscape => 0x60,
            Self::LandscapeFlipped => 0xA0,
        }
    }

    #[must_use]
    const fn dimensions(self) -> (u16, u16) {
        match self {
            Self::Portrait => (PANEL_WIDTH, PANEL_HEIGHT),
            Self::Landscape | Self::LandscapeFlipped => (PANEL_HEIGHT, PANEL_WIDTH),
        }
    }
}

/// Errors returned by bounded LCD drawing operations.
#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum LcdError {
    /// Requested window lies outside the active display bounds or is inverted.
    OutOfBounds,
    /// Supplied RGB565 byte slice has an odd length or does not match the window area.
    BufferLengthMismatch,
}

impl fmt::Display for LcdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds => f.write_str("LCD window coordinates out of bounds"),
            Self::BufferLengthMismatch => f.write_str("pixel buffer length mismatches LCD window"),
        }
    }
}

impl core::error::Error for LcdError {}

/// ST7789V2/V3 commands used during initialization, sleep, and GRAM streaming.
mod cmd {
    pub const SWRESET: u8 = 0x01;
    pub const SLPIN: u8 = 0x10;
    pub const SLPOUT: u8 = 0x11;
    pub const INVON: u8 = 0x21;
    pub const DISPOFF: u8 = 0x28;
    pub const DISPON: u8 = 0x29;
    pub const CASET: u8 = 0x2A;
    pub const RASET: u8 = 0x2B;
    pub const RAMWR: u8 = 0x2C;
    pub const MADCTL: u8 = 0x36;
    pub const COLMOD: u8 = 0x3A;
    pub const PORCTRL: u8 = 0xB2;
    pub const GCTRL: u8 = 0xB7;
    pub const VCOMS: u8 = 0xBB;
    pub const LCMCTRL: u8 = 0xC0;
    pub const VDVVRHEN: u8 = 0xC2;
    pub const VRHS: u8 = 0xC3;
    pub const VDVS: u8 = 0xC4;
    pub const FRCTRL2: u8 = 0xC6;
    pub const PWCTRL1: u8 = 0xD0;
}

/// 8-bit 8080 FSMC Bank 1 ST7789V2/V3 display driver.
pub struct St7789Lcd {
    _fsmc: pac::FSMC,
    width: u16,
    height: u16,
}

impl St7789Lcd {
    /// Configures FSMC Bank 1 for 8-bit 8080 mode, hardware-resets the panel via
    /// `PF5`, initializes the ST7789V2/V3 registers, clears GRAM to black, and
    /// leaves the backlight off until [`Self::backlight_on`] is called.
    #[must_use]
    pub fn init(fsmc: pac::FSMC, orientation: LcdOrientation) -> Self {
        configure_fsmc_bank1(&fsmc);

        let (width, height) = orientation.dimensions();
        let mut lcd = Self {
            _fsmc: fsmc,
            width,
            height,
        };

        lcd.backlight_off();
        lcd.hardware_reset();
        lcd.init_controller(orientation);
        lcd.fill_screen(color::BLACK);
        lcd
    }

    /// Returns active display width in pixels for the current orientation.
    #[must_use]
    pub const fn width(&self) -> u16 {
        self.width
    }

    /// Returns active display height in pixels for the current orientation.
    #[must_use]
    pub const fn height(&self) -> u16 {
        self.height
    }

    /// Drives `PF4` (`LCDEN`) high to enable the LED backlight via NPN `Q3`.
    #[expect(
        clippy::unused_self,
        reason = "enforces exclusive LCD backlight ownership"
    )]
    pub fn backlight_on(&mut self) {
        // SAFETY: `St7789Lcd` exclusively owns PF4; BSRR write is atomic.
        let gpiof = unsafe { &*pac::GPIOF::ptr() };
        board::set_pin_high(gpiof, pins::LCDEN_PF);
    }

    /// Drives `PF4` (`LCDEN`) low to turn off the LED backlight (overriding `R9` pull-up).
    #[expect(
        clippy::unused_self,
        reason = "enforces exclusive LCD backlight ownership"
    )]
    pub fn backlight_off(&mut self) {
        // SAFETY: `St7789Lcd` exclusively owns PF4; BSRR write is atomic.
        let gpiof = unsafe { &*pac::GPIOF::ptr() };
        board::set_pin_low(gpiof, pins::LCDEN_PF);
    }

    /// Turns off backlight and places the ST7789 controller into low-power `SLPIN` mode.
    pub fn enter_sleep(&mut self) {
        self.backlight_off();
        self.write_cmd(cmd::DISPOFF);
        self.write_cmd(cmd::SLPIN);
        board::delay_ms(5);
    }

    /// Wakes the ST7789 controller from `SLPIN`, re-enables display output, and turns
    /// the backlight back on.
    pub fn exit_sleep(&mut self) {
        self.write_cmd(cmd::SLPOUT);
        board::delay_ms(120);
        self.write_cmd(cmd::DISPON);
        self.backlight_on();
    }

    /// Sets the active GRAM write window `[x0..=x1, y0..=y1]` and issues `RAMWR`.
    ///
    /// # Errors
    ///
    /// Returns [`LcdError::OutOfBounds`] if `x0 > x1`, `y0 > y1`, or the window
    /// exceeds the current display dimensions.
    pub fn set_window(&mut self, x0: u16, y0: u16, x1: u16, y1: u16) -> Result<(), LcdError> {
        if x0 > x1 || y0 > y1 || x1 >= self.width || y1 >= self.height {
            return Err(LcdError::OutOfBounds);
        }

        self.write_cmd(cmd::CASET);
        self.write_data((x0 >> 8) as u8);
        self.write_data((x0 & 0xFF) as u8);
        self.write_data((x1 >> 8) as u8);
        self.write_data((x1 & 0xFF) as u8);

        self.write_cmd(cmd::RASET);
        self.write_data((y0 >> 8) as u8);
        self.write_data((y0 & 0xFF) as u8);
        self.write_data((y1 >> 8) as u8);
        self.write_data((y1 & 0xFF) as u8);

        self.write_cmd(cmd::RAMWR);
        Ok(())
    }

    /// Fills a rectangular region with a solid RGB565 color.
    ///
    /// # Errors
    ///
    /// Returns [`LcdError::OutOfBounds`] if the rectangle extends past screen bounds.
    pub fn fill_rect(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        rgb565: u16,
    ) -> Result<(), LcdError> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        let x1 = x.checked_add(width - 1).ok_or(LcdError::OutOfBounds)?;
        let y1 = y.checked_add(height - 1).ok_or(LcdError::OutOfBounds)?;

        self.set_window(x, y, x1, y1)?;

        let hi = (rgb565 >> 8) as u8;
        let lo = (rgb565 & 0xFF) as u8;
        let count = u32::from(width) * u32::from(height);
        for _ in 0..count {
            self.write_data(hi);
            self.write_data(lo);
        }
        Ok(())
    }

    /// Fills the entire display with a solid RGB565 color.
    pub fn fill_screen(&mut self, rgb565: u16) {
        let _ = self.fill_rect(0, 0, self.width, self.height, rgb565);
    }

    /// Streams a slice of RGB565 `u16` pixels into a rectangular window.
    ///
    /// # Errors
    ///
    /// Returns [`LcdError::OutOfBounds`] if the window is out of range, or
    /// [`LcdError::BufferLengthMismatch`] if `pixels.len() != width * height`.
    pub fn stream_pixels(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        pixels: &[u16],
    ) -> Result<(), LcdError> {
        let expected = usize::from(width) * usize::from(height);
        if pixels.len() != expected {
            return Err(LcdError::BufferLengthMismatch);
        }
        if expected == 0 {
            return Ok(());
        }
        let x1 = x.checked_add(width - 1).ok_or(LcdError::OutOfBounds)?;
        let y1 = y.checked_add(height - 1).ok_or(LcdError::OutOfBounds)?;

        self.set_window(x, y, x1, y1)?;
        for &px in pixels {
            self.write_data((px >> 8) as u8);
            self.write_data((px & 0xFF) as u8);
        }
        Ok(())
    }

    /// Streams big-endian RGB565 bytes directly to FSMC GRAM (fast live-view path).
    ///
    /// # Errors
    ///
    /// Returns [`LcdError::OutOfBounds`] if the window is out of range, or
    /// [`LcdError::BufferLengthMismatch`] if `bytes.len() != width * height * 2`.
    pub fn stream_rgb565_bytes(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        bytes: &[u8],
    ) -> Result<(), LcdError> {
        let expected = usize::from(width) * usize::from(height) * 2;
        if bytes.len() != expected {
            return Err(LcdError::BufferLengthMismatch);
        }
        if expected == 0 {
            return Ok(());
        }
        let x1 = x.checked_add(width - 1).ok_or(LcdError::OutOfBounds)?;
        let y1 = y.checked_add(height - 1).ok_or(LcdError::OutOfBounds)?;

        self.set_window(x, y, x1, y1)?;
        self.write_data_burst(bytes);
        Ok(())
    }

    /// Streams raw bytes into the currently active GRAM window without re-issuing `CASET`/`RASET`.
    #[inline]
    pub fn write_data_burst(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_data(byte);
        }
    }

    /// Performs a spec-compliant ST7789 hardware reset pulse (`>= 10 ms` low, `>= 120 ms` recovery).
    #[expect(clippy::unused_self, reason = "enforces exclusive LCD reset ownership")]
    fn hardware_reset(&mut self) {
        // SAFETY: `St7789Lcd` exclusively owns PF5; BSRR writes are atomic.
        let gpiof = unsafe { &*pac::GPIOF::ptr() };
        board::set_pin_high(gpiof, pins::LCDRST_PF);
        board::delay_ms(5);
        board::set_pin_low(gpiof, pins::LCDRST_PF);
        board::delay_ms(15);
        board::set_pin_high(gpiof, pins::LCDRST_PF);
        board::delay_ms(120);
    }

    /// Sends the ST7789V2/V3 initialization register sequence for the `ZJY200K-IF09` IPS panel.
    fn init_controller(&mut self, orientation: LcdOrientation) {
        self.write_cmd(cmd::SWRESET);
        board::delay_ms(120);

        self.write_cmd(cmd::SLPOUT);
        board::delay_ms(120);

        self.write_cmd(cmd::MADCTL);
        self.write_data(orientation.madctl());

        // 16-bit RGB565 pixel format over 8-bit 8080 interface (2 bytes per pixel).
        self.write_cmd(cmd::COLMOD);
        self.write_data(0x55);

        self.write_cmd(cmd::PORCTRL);
        for b in [0x0C, 0x0C, 0x00, 0x33, 0x33] {
            self.write_data(b);
        }

        self.write_cmd(cmd::GCTRL);
        self.write_data(0x35);

        self.write_cmd(cmd::VCOMS);
        self.write_data(0x19);

        self.write_cmd(cmd::LCMCTRL);
        self.write_data(0x2C);

        self.write_cmd(cmd::VDVVRHEN);
        self.write_data(0x01);

        self.write_cmd(cmd::VRHS);
        self.write_data(0x12);

        self.write_cmd(cmd::VDVS);
        self.write_data(0x20);

        // 60 Hz frame rate.
        self.write_cmd(cmd::FRCTRL2);
        self.write_data(0x0F);

        self.write_cmd(cmd::PWCTRL1);
        self.write_data(0xA4);
        self.write_data(0xA1);

        // IPS normally-black panel requires display inversion ON for accurate colors.
        self.write_cmd(cmd::INVON);
        self.write_cmd(cmd::DISPON);
    }

    #[inline]
    #[expect(
        clippy::unused_self,
        reason = "enforces exclusive FSMC Bank 1 ownership"
    )]
    fn write_cmd(&mut self, command: u8) {
        // SAFETY: `LCD_REG_ADDR` (`0x6000_0000`) is mapped to FSMC Bank 1 NE1 (8-bit SRAM)
        // which this `St7789Lcd` instance exclusively owns.
        unsafe { ptr::write_volatile(LCD_REG_ADDR as *mut u8, command) };
    }

    #[inline]
    #[expect(
        clippy::unused_self,
        reason = "enforces exclusive FSMC Bank 1 ownership"
    )]
    fn write_data(&mut self, data: u8) {
        // SAFETY: `LCD_RAM_ADDR` (`0x6000_0400`, `A10 = 1`) is mapped to FSMC Bank 1 NE1
        // which this `St7789Lcd` instance exclusively owns.
        unsafe { ptr::write_volatile(LCD_RAM_ADDR as *mut u8, data) };
    }
}

/// Configures FSMC Bank 1 (`BCR1`, `BTR1`, `BWTR1`) for 8-bit 8080 LCD timing at 72 MHz HCLK.
fn configure_fsmc_bank1(fsmc: &pac::FSMC) {
    // Disable bank while reconfiguring timing registers.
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

    // Read timing (BTR1): conservative timings for ST7789 slow read cycles.
    // HCLK = 72 MHz (13.89 ns): ADDSET = 4 (~55 ns), DATAST = 12 (~167 ns).
    // SAFETY: Field values fit within 4-bit ADDSET and 8-bit DATAST ranges.
    fsmc.btr1.write(|w| unsafe {
        w.accmod()
            .a()
            .addset()
            .bits(4)
            .addhld()
            .bits(0)
            .datast()
            .bits(12)
            .busturn()
            .bits(1)
    });

    // Write timing (BWTR1): ST7789V3 min t_WC = 66 ns; ADDSET = 2 + DATAST = 4
    // yields ~83 ns write cycle (~12 MB/s) with strong signal margin over the 24-pin FPC.
    // SAFETY: Field values fit within 4-bit ADDSET and 8-bit DATAST ranges.
    fsmc.bwtr1.write(|w| unsafe {
        w.accmod()
            .a()
            .addset()
            .bits(2)
            .addhld()
            .bits(0)
            .datast()
            .bits(4)
            .busturn()
            .bits(0)
    });

    // Enable FSMC Bank 1 NE1.
    fsmc.bcr1.modify(|_, w| w.mbken().enabled());
}
