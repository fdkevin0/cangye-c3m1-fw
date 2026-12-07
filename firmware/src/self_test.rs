//! Interactive hardware self-test diagnostic screen triggered by holding `KEY4X` at boot.

use core::fmt::{self, Write as _};

use c3m1_core::{
    classify_battery, split_volts_hundredths, BatteryLevel, DialOrientation, ShutterDial,
};
use c3m1_ui::palette::{classic, rangefinder as rf};
use c3m1_ui::text::{draw_text, MonoFontId, StackStr, TextStyle};
use c3m1_ui::Rgb565Canvas;

use crate::board::{self, BatteryAdc, UserInputs, Watchdog};
use crate::drivers::{
    lcd_fsmc::{LcdFsmc, SCREEN_WIDTH},
    ov7725::SccbBus,
    sdio_dma::SdioDmaBlockDevice,
};

macro_rules! put {
    ($lcd:expr, $y:expr, $fg:expr, $($arg:tt)*) => {
        row($lcd, $y, $fg, format_args!($($arg)*))
    };
}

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
    let bg = Some(rf::JET_BLACK);
    lcd.fill_screen(rf::JET_BLACK);
    draw_text(
        lcd,
        12,
        10,
        "C3M1 HARDWARE SELF-TEST",
        TextStyle::new(MonoFontId::Font8x13Bold, rf::PURE_WHITE, bg),
    );
    lcd.fill_rect(0, 28, SCREEN_WIDTH, 1, rf::CRIMSON);
    lcd.fill_rect(0, 212, SCREEN_WIDTH, 1, rf::HAIRLINE);
    draw_text(
        lcd,
        12,
        220,
        "Press KEYSHOT (PF2) to continue normal boot",
        TextStyle::new(MonoFontId::Font6x12, rf::MUTED, bg),
    );

    match sccb.probe_sensor_id() {
        Ok(id) if id.is_ov7725() => put!(
            lcd,
            40,
            classic::GREEN,
            "OV7725 : OK PID={:02X} VER={:02X} MID={:04X}",
            id.pid,
            id.ver,
            id.mid()
        ),
        Ok(id) => put!(
            lcd,
            40,
            rf::WARN_AMBER,
            "OV7725 : BAD ID {:02X}/{:02X} MID={:04X}",
            id.pid,
            id.ver,
            id.mid()
        ),
        Err(_) => put!(lcd, 40, rf::CRIMSON, "OV7725 : SCCB NACK (check ribbon)"),
    }

    wait_shutter_release(inputs, watchdog);

    let mut last_sd = !inputs.is_sd_card_present();
    loop {
        watchdog.feed();
        let sd_present = inputs.is_sd_card_present();
        if sd_present != last_sd {
            last_sd = sd_present;
            let blocks = if sd_present {
                sdio.init_card().ok()
            } else {
                sdio.reset_state();
                None
            };
            match (sd_present, blocks) {
                (false, _) => put!(
                    lcd,
                    66,
                    rf::WARN_AMBER,
                    "SD PB7 : OUT (no card seated)         "
                ),
                (true, Some(n)) => put!(
                    lcd,
                    66,
                    classic::GREEN,
                    "SD PB7 : IN  {n} blks ({} MiB)  ",
                    n / 2048
                ),
                (true, None) => put!(
                    lcd,
                    66,
                    rf::CRIMSON,
                    "SD PB7 : IN  INIT FAILED              "
                ),
            }
        }

        render_live_rows(lcd, inputs, adc, dial_orientation);

        if inputs.is_shutter_pressed() {
            board::delay_ms(30);
            wait_shutter_release(inputs, watchdog);
            break;
        }
        board::delay_ms(50);
    }
}

fn render_live_rows(
    lcd: &mut LcdFsmc,
    inputs: &UserInputs,
    adc: &mut BatteryAdc,
    dial_orientation: DialOrientation,
) {
    let mv = adc.read_compensated_mv().unwrap_or(0);
    let (w, f) = split_volts_hundredths(mv);
    let (tag, col) = match classify_battery(mv) {
        BatteryLevel::Normal => ("OK  ", classic::GREEN),
        BatteryLevel::Low => ("LOW ", rf::WARN_AMBER),
        BatteryLevel::Critical => ("CRIT", rf::CRIMSON),
    };
    put!(
        lcd,
        92,
        col,
        "VBAT   : {mv:4} mV ({w}.{f:02}V) [{tag}]      "
    );

    let bcd = inputs.read_shutter_dial_bcd();
    let den = ShutterDial::from_gpio_nibble(bcd, dial_orientation).denominator();
    put!(
        lcd,
        118,
        rf::PURE_WHITE,
        "DIAL   : BCD={bcd:2} (0x{bcd:X}) -> 1/{den:<4}       "
    );

    let (st, col) = if inputs.is_film_lever_active() {
        ("ACTIVE (LOW) ", rf::CRIMSON)
    } else {
        ("IDLE   (HIGH)", rf::PURE_WHITE)
    };
    put!(lcd, 144, col, "LEVER  : PF10 {st}             ");

    let (k1, k2, k3, kr) = (
        u8::from(inputs.is_iso_pressed()),
        u8::from(inputs.is_shutter_pressed()),
        u8::from(inputs.is_zoom4x_pressed()),
        u8::from(inputs.is_counter_reset_pressed()),
    );
    put!(
        lcd,
        170,
        rf::PURE_WHITE,
        "KEYS   : PF1:{k1} PF2:{k2} PF3:{k3} PA3:{kr}    "
    );
}

fn wait_shutter_release(inputs: &UserInputs, watchdog: &mut Watchdog) {
    while inputs.is_shutter_pressed() {
        watchdog.feed();
        board::delay_ms(20);
    }
}

fn row(lcd: &mut LcdFsmc, y: u16, fg: u16, args: fmt::Arguments<'_>) {
    let mut line = StackStr::<48>::new();
    let _ = line.write_fmt(args);
    let style = TextStyle::new(MonoFontId::Font6x12, fg, Some(rf::JET_BLACK));
    draw_text(lcd, 12, y, line.as_str(), style);
}
