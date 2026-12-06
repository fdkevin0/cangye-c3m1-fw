//! Interactive hardware self-test diagnostic screen triggered by holding `KEY4X` at boot.
//!
//! Displays live readings for every verified C3M1 subsystem during board bringup:
//! OV7725 SCCB identity (`PID`/`VER`/`MID`), SD card detect (`PB7`) + block count,
//! battery ADC voltage, 16-position BCD shutter dial (`PF6..PF9`), film-advance lever
//! (`PF10`), and top/mainboard buttons (`PF1..PF3`, `PA3`). Press `KEYSHOT` (`PF2`) to continue.

use core::convert::Infallible;
use core::fmt::Write as _;

use c3m1_core::{
    adc_raw_to_millivolts, classify_battery, format_volts_hundredths, BatteryLevel,
    DialOrientation, ShutterDial,
};
use c3m1_ui::palette::{classic, industrial};
use c3m1_ui::Rgb565Canvas;
use embedded_graphics::draw_target::DrawTarget;
use embedded_graphics::geometry::{OriginDimensions, Point, Size};
use embedded_graphics::image::ImageDrawable;
use embedded_graphics::mono_font::ascii::{FONT_6X12, FONT_8X13_BOLD};
use embedded_graphics::mono_font::MonoFont;
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::primitives::Rectangle;
use embedded_graphics::Pixel;

use crate::board::{self, BatteryAdc, UserInputs, Watchdog};
use crate::drivers::lcd_fsmc::{LcdFsmc, SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::drivers::ov7725::{CameraError, SccbBus, SensorId};
use crate::drivers::sdio_dma::SdioDmaBlockDevice;

/// Runs the interactive bringup self-test screen until `KEYSHOT` (`PF2`) is pressed.
pub fn run(
    lcd: &mut LcdFsmc,
    sccb: &mut SccbBus,
    sdio: &mut SdioDmaBlockDevice,
    inputs: &UserInputs,
    adc: &mut BatteryAdc,
    watchdog: &mut Watchdog,
    dial_orientation: DialOrientation,
) {
    lcd.fill_screen(industrial::MATTE_BLACK);

    // Header bar and framing hairlines.
    draw_str(
        lcd,
        &FONT_8X13_BOLD,
        12,
        10,
        "C3M1 HARDWARE SELF-TEST",
        industrial::INK_WHITE,
        industrial::MATTE_BLACK,
    );
    lcd.fill_rect(0, 28, SCREEN_WIDTH, 1, industrial::SIGNAL_ORANGE);
    lcd.fill_rect(0, 212, SCREEN_WIDTH, 1, industrial::HAIRLINE);
    draw_str(
        lcd,
        &FONT_6X12,
        12,
        220,
        "Press KEYSHOT (PF2) to continue normal boot",
        industrial::MUTED_LABEL,
        industrial::MATTE_BLACK,
    );

    // Probe OV7725 once on entry (SCCB identity is static unless ribbon is reseated).
    let sensor_probe = sccb.probe_sensor_id();
    render_sensor_row(lcd, sensor_probe);

    // Wait for KEYSHOT to be released first if it happened to be held at power-on.
    while inputs.is_shutter_pressed() {
        watchdog.feed();
        board::delay_ms(20);
    }

    let mut last_sd_present = !inputs.is_sd_card_present();

    loop {
        watchdog.feed();

        // 1. Live SD card detect (`PB7`) + block count on insertion.
        let sd_present = inputs.is_sd_card_present();
        if sd_present != last_sd_present {
            last_sd_present = sd_present;
            let sd_blocks = if sd_present {
                sdio.init_card().ok()
            } else {
                sdio.reset_state();
                None
            };
            render_sd_row(lcd, sd_present, sd_blocks);
        }

        // 2. Live battery voltage (`PA1` ADC1_IN1).
        let mv = adc.read_raw_averaged().map_or(0, adc_raw_to_millivolts);
        render_battery_row(lcd, mv);

        // 3. Live 16-position BCD shutter dial (`PF6..PF9`).
        let raw_bcd = inputs.read_shutter_dial_bcd();
        let dial = ShutterDial::from_gpio_nibble(raw_bcd, dial_orientation);
        render_dial_row(lcd, raw_bcd, dial);

        // 4. Live film-advance lever (`PF10`).
        render_lever_row(lcd, inputs.is_film_lever_active());

        // 5. Live tactile buttons (`PF1`, `PF2`, `PF3`, `PA3`).
        render_buttons_row(lcd, inputs);

        if inputs.is_shutter_pressed() {
            // Debounce and wait for release before proceeding to boot screen.
            board::delay_ms(30);
            while inputs.is_shutter_pressed() {
                watchdog.feed();
                board::delay_ms(20);
            }
            break;
        }

        board::delay_ms(50);
    }
}

fn render_sensor_row(lcd: &mut LcdFsmc, probe: Result<SensorId, CameraError>) {
    let mut line = StackStr::<48>::new();
    let color = match probe {
        Ok(id) if id.is_ov7725() => {
            let _ = write!(
                line,
                "OV7725 : OK PID={:02X} VER={:02X} MID={:04X}",
                id.pid,
                id.ver,
                id.mid()
            );
            classic::GREEN
        }
        Ok(id) => {
            let _ = write!(
                line,
                "OV7725 : BAD ID {:02X}/{:02X} MID={:04X}",
                id.pid,
                id.ver,
                id.mid()
            );
            industrial::WARN_AMBER
        }
        Err(_) => {
            let _ = write!(line, "OV7725 : SCCB NACK (check ribbon)");
            industrial::ALERT_RED
        }
    };
    draw_row(lcd, 40, line.as_str(), color);
}

fn render_sd_row(lcd: &mut LcdFsmc, present: bool, blocks: Option<u32>) {
    let mut line = StackStr::<48>::new();
    let color = if !present {
        let _ = write!(line, "SD PB7 : OUT (no card seated)         ");
        industrial::WARN_AMBER
    } else if let Some(count) = blocks {
        let mib = count / 2048;
        let _ = write!(line, "SD PB7 : IN  {count} blks ({mib} MiB)  ");
        classic::GREEN
    } else {
        let _ = write!(line, "SD PB7 : IN  INIT FAILED              ");
        industrial::ALERT_RED
    };
    draw_row(lcd, 66, line.as_str(), color);
}

fn render_battery_row(lcd: &mut LcdFsmc, mv: u16) {
    let (whole, frac) = format_volts_hundredths(mv);
    let level = classify_battery(mv);
    let (tag, color) = match level {
        BatteryLevel::Normal => ("OK  ", classic::GREEN),
        BatteryLevel::Low => ("LOW ", industrial::WARN_AMBER),
        BatteryLevel::Critical => ("CRIT", industrial::ALERT_RED),
    };
    let mut line = StackStr::<48>::new();
    let _ = write!(
        line,
        "VBAT   : {mv:4} mV ({whole}.{frac:02}V) [{tag}]      "
    );
    draw_row(lcd, 92, line.as_str(), color);
}

fn render_dial_row(lcd: &mut LcdFsmc, raw_bcd: u8, dial: ShutterDial) {
    let mut line = StackStr::<48>::new();
    let _ = write!(
        line,
        "DIAL   : BCD={raw_bcd:2} (0x{raw_bcd:X}) -> 1/{:<4}       ",
        dial.denominator()
    );
    draw_row(lcd, 118, line.as_str(), industrial::INK_WHITE);
}

fn render_lever_row(lcd: &mut LcdFsmc, active: bool) {
    let (state, color) = if active {
        ("ACTIVE (LOW) ", industrial::SIGNAL_ORANGE)
    } else {
        ("IDLE   (HIGH)", industrial::INK_WHITE)
    };
    let mut line = StackStr::<48>::new();
    let _ = write!(line, "LEVER  : PF10 {state}             ");
    draw_row(lcd, 144, line.as_str(), color);
}

fn render_buttons_row(lcd: &mut LcdFsmc, inputs: &UserInputs) {
    let iso = u8::from(inputs.is_iso_pressed());
    let shot = u8::from(inputs.is_shutter_pressed());
    let zoom = u8::from(inputs.is_zoom4x_pressed());
    let rst = u8::from(inputs.is_counter_reset_pressed());

    let mut line = StackStr::<48>::new();
    let _ = write!(
        line,
        "KEYS   : PF1:{iso} PF2:{shot} PF3:{zoom} PA3:{rst}    "
    );
    draw_row(lcd, 170, line.as_str(), industrial::INK_WHITE);
}

fn draw_row(lcd: &mut LcdFsmc, y: u16, text: &str, fg: u16) {
    draw_str(lcd, &FONT_6X12, 12, y, text, fg, industrial::MATTE_BLACK);
}

fn draw_str(lcd: &mut LcdFsmc, font: &MonoFont<'_>, x: u16, y: u16, text: &str, fg: u16, bg: u16) {
    let glyph_w = font.character_size.width;
    let glyph_h = font.character_size.height;
    let glyphs_per_row = font.image.size().width / glyph_w;
    if glyph_w == 0 || glyph_h == 0 || glyphs_per_row == 0 {
        return;
    }

    let advance = u16::try_from(glyph_w + font.character_spacing).unwrap_or(8);
    let mut cursor_x = x;
    for ch in text.chars() {
        let Ok(idx) = u32::try_from(font.glyph_mapping.index(ch)) else {
            continue;
        };
        let col = idx % glyphs_per_row;
        let row = idx / glyphs_per_row;
        let Ok(src_x) = i32::try_from(col * glyph_w) else {
            continue;
        };
        let Ok(src_y) = i32::try_from(row * glyph_h) else {
            continue;
        };

        let area = Rectangle::new(Point::new(src_x, src_y), font.character_size);
        let mut target = LcdGlyphTarget {
            lcd,
            origin_x: cursor_x,
            origin_y: y,
            fg,
            bg,
        };
        let _ = font.image.draw_sub_image(&mut target, &area);
        cursor_x = cursor_x.saturating_add(advance);
    }
}

struct LcdGlyphTarget<'a> {
    lcd: &'a mut LcdFsmc,
    origin_x: u16,
    origin_y: u16,
    fg: u16,
    bg: u16,
}

impl OriginDimensions for LcdGlyphTarget<'_> {
    fn size(&self) -> Size {
        Size::new(u32::from(SCREEN_WIDTH), u32::from(SCREEN_HEIGHT))
    }
}

impl DrawTarget for LcdGlyphTarget<'_> {
    type Color = BinaryColor;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(pt, bit) in pixels {
            if let (Ok(gx), Ok(gy)) = (u16::try_from(pt.x), u16::try_from(pt.y)) {
                let color = match bit {
                    BinaryColor::On => self.fg,
                    BinaryColor::Off => self.bg,
                };
                self.lcd.draw_pixel(
                    self.origin_x.saturating_add(gx),
                    self.origin_y.saturating_add(gy),
                    color,
                );
            }
        }
        Ok(())
    }
}

struct StackStr<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackStr<N> {
    const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> core::fmt::Write for StackStr<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        let copy = bytes.len().min(N.saturating_sub(self.len));
        self.buf[self.len..self.len + copy].copy_from_slice(&bytes[..copy]);
        self.len += copy;
        Ok(())
    }
}
