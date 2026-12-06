//! Theme 2 (`Industrial`): restrained retro-industrial minimalism.

use core::fmt::Write as _;

use c3m1_core::{format_volts_hundredths, BatteryLevel, CameraState, ZoomMode};
use embedded_graphics::mono_font::ascii::{FONT_6X12, FONT_8X13_BOLD};

use crate::canvas::{draw_corner_ticks, stroke_rect, Rgb565Canvas, SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::palette::industrial::{
    ALERT_RED, HAIRLINE, INK_WHITE, MATTE_BLACK, MUTED_LABEL, PANEL_SURFACE, SIGNAL_ORANGE,
    WARN_AMBER,
};
use crate::text::{draw_text, StackStr, TextScale};
use crate::UiSnapshot;

/// Height of the unobstructed live viewfinder viewport in `Industrial` mode (`214 px`).
pub(crate) const VIEWPORT_HEIGHT: u16 = 214;

/// Y-coordinate of the 1-px precision hairline separating viewport and instrument bar.
const HAIRLINE_Y: u16 = VIEWPORT_HEIGHT;

/// Top y-coordinate of the 25-px bottom instrument bar (`y = 215..=239`).
const BAR_Y: u16 = 215;

/// Height of the bottom instrument bar (`25 px`).
const BAR_HEIGHT: u16 = SCREEN_HEIGHT - BAR_Y;

/// Maximum boot progress step (`0..=9`).
const MAX_BOOT_STEP: u16 = 9;

/// Renders a full `320 x 240` frame in the `Industrial` theme.
pub(crate) fn render_screen<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    match snap.state {
        CameraState::Boot => render_boot(canvas, snap),
        CameraState::NoCard => render_no_card(canvas, snap),
        CameraState::Sleep => canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, MATTE_BLACK),
        CameraState::LiveView | CameraState::Capturing | CameraState::WaitAdvanceLever => {
            canvas.fill_rect(0, 0, SCREEN_WIDTH, VIEWPORT_HEIGHT, MATTE_BLACK);
            render_hud_overlay(canvas, snap);
        }
    }
}

/// Renders the instrument bar and floating overlays without clearing the live viewfinder.
pub(crate) fn render_hud_overlay<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    match snap.state {
        CameraState::Boot => render_boot(canvas, snap),
        CameraState::NoCard => render_no_card(canvas, snap),
        CameraState::Sleep => canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, MATTE_BLACK),
        CameraState::LiveView => {
            render_instrument_bar(canvas, snap);
            if snap.zoom_overlay_active {
                render_zoom_ticks(canvas, snap.zoom);
            }
        }
        CameraState::Capturing => {
            render_instrument_bar(canvas, snap);
        }
        CameraState::WaitAdvanceLever => {
            render_instrument_bar(canvas, snap);
            render_advance_lever_plate(canvas);
        }
    }
}

fn render_boot<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, MATTE_BLACK);

    // Centered "C3M1" wordmark (16x26 bold via 2x scaling) + baseline-flush 4x4 register square.
    draw_text(
        canvas,
        &FONT_8X13_BOLD,
        124,
        86,
        "C3M1",
        INK_WHITE,
        None,
        TextScale::X2,
    );
    canvas.fill_rect(192, 102, 4, 4, SIGNAL_ORANGE);

    // 128-px precision progress hairline at x=96..=223, y=126.
    canvas.fill_rect(96, 126, 128, 1, HAIRLINE);
    let step = u16::from(snap.boot_step).min(MAX_BOOT_STEP);
    let fill_w = (128 * step) / MAX_BOOT_STEP;
    if fill_w > 0 {
        canvas.fill_rect(96, 126, fill_w, 1, SIGNAL_ORANGE);
    }

    // Two aligned Swiss-grid metadata columns underneath (y=134, 6x12 muted).
    let (whole, frac) = format_volts_hundredths(snap.battery_mv);
    let mut volt_buf = StackStr::<8>::new();
    let _ = write!(volt_buf, "{whole}.{frac:02}V");
    draw_text(
        canvas,
        &FONT_6X12,
        96,
        134,
        volt_buf.as_str(),
        MUTED_LABEL,
        None,
        TextScale::X1,
    );

    let mut count_buf = StackStr::<8>::new();
    let _ = write!(count_buf, "{:04}", snap.frame_count % 10_000);
    draw_text(
        canvas,
        &FONT_6X12,
        200,
        134,
        count_buf.as_str(),
        MUTED_LABEL,
        None,
        TextScale::X1,
    );
}

fn render_instrument_bar<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    let hairline_color = if snap.state == CameraState::Capturing {
        SIGNAL_ORANGE
    } else {
        HAIRLINE
    };
    canvas.fill_rect(0, HAIRLINE_Y, SCREEN_WIDTH, 1, hairline_color);
    canvas.fill_rect(0, BAR_Y, SCREEN_WIDTH, BAR_HEIGHT, MATTE_BLACK);

    // 1. Shutter speed: "1/8000" .. "1/4" left-aligned at (12, 221).
    let mut shutter_buf = StackStr::<8>::new();
    let _ = write!(shutter_buf, "1/{}", snap.dial.denominator());
    draw_text(
        canvas,
        &FONT_8X13_BOLD,
        12,
        221,
        shutter_buf.as_str(),
        INK_WHITE,
        Some(MATTE_BLACK),
        TextScale::X1,
    );

    // 2. Divider 1 at x=70, y=221..=233.
    canvas.fill_rect(70, 221, 1, 13, HAIRLINE);

    // 3. ISO micro-label + numeric value.
    draw_text(
        canvas,
        &FONT_6X12,
        80,
        222,
        "ISO",
        MUTED_LABEL,
        None,
        TextScale::X1,
    );
    let mut iso_buf = StackStr::<8>::new();
    let _ = write!(iso_buf, "{}", snap.asa.iso_value());
    draw_text(
        canvas,
        &FONT_8X13_BOLD,
        102,
        221,
        iso_buf.as_str(),
        INK_WHITE,
        Some(MATTE_BLACK),
        TextScale::X1,
    );

    // 4. Divider 2 at x=136, y=221..=233.
    canvas.fill_rect(136, 221, 1, 13, HAIRLINE);

    // 5. Negative-space status slot (x=148..=179): RAW capture indicator, 4X pill, or blank.
    if snap.state == CameraState::Capturing {
        canvas.fill_rect(148, 224, 6, 6, SIGNAL_ORANGE);
        draw_text(
            canvas,
            &FONT_6X12,
            158,
            222,
            "RAW",
            INK_WHITE,
            None,
            TextScale::X1,
        );
    } else if snap.zoom == ZoomMode::Digital4x {
        canvas.fill_rect(148, 221, 24, 13, SIGNAL_ORANGE);
        draw_text(
            canvas,
            &FONT_6X12,
            154,
            221,
            "4X",
            MATTE_BLACK,
            None,
            TextScale::X1,
        );
    }

    // 6. Recessed mechanical 4-digit frame counter (x=196..=243, y=219..=236).
    stroke_rect(canvas, 196, 219, 48, 18, HAIRLINE);
    let mut frame_buf = StackStr::<8>::new();
    let _ = write!(frame_buf, "{:04}", snap.frame_count % 10_000);
    draw_text(
        canvas,
        &FONT_8X13_BOLD,
        204,
        221,
        frame_buf.as_str(),
        INK_WHITE,
        Some(MATTE_BLACK),
        TextScale::X1,
    );

    // 7 & 8. Conditional low-battery voltage + 4-segment battery gauge.
    render_battery_cluster(canvas, snap.battery_mv, snap.battery_level);
}

fn render_battery_cluster<C: Rgb565Canvas>(
    canvas: &mut C,
    battery_mv: u16,
    battery_level: BatteryLevel,
) {
    // Conditional low-voltage readout (x=250..=273): intentionally blank when Normal.
    match battery_level {
        BatteryLevel::Normal => {}
        BatteryLevel::Low | BatteryLevel::Critical => {
            let color = if battery_level == BatteryLevel::Low {
                WARN_AMBER
            } else {
                ALERT_RED
            };
            let tenths_total = (u32::from(battery_mv) + 50) / 100;
            let whole = tenths_total / 10;
            let tenth = tenths_total % 10;
            let mut volt_buf = StackStr::<8>::new();
            let _ = write!(volt_buf, "{whole}.{tenth}V");
            draw_text(
                canvas,
                &FONT_6X12,
                250,
                222,
                volt_buf.as_str(),
                color,
                None,
                TextScale::X1,
            );
        }
    }

    // 4-segment precision battery gauge (x=280..=307, y=222..=233).
    let shell_color = if battery_level == BatteryLevel::Critical {
        ALERT_RED
    } else {
        HAIRLINE
    };
    stroke_rect(canvas, 280, 222, 26, 12, shell_color);
    canvas.fill_rect(306, 225, 2, 6, shell_color);

    let (segments, seg_color) = battery_segments(battery_mv, battery_level);
    for idx in 0..segments {
        let seg_x = 282 + u16::from(idx) * 6;
        canvas.fill_rect(seg_x, 224, 4, 8, seg_color);
    }
}

const fn battery_segments(battery_mv: u16, battery_level: BatteryLevel) -> (u8, u16) {
    match battery_level {
        BatteryLevel::Critical => (0, ALERT_RED),
        BatteryLevel::Low => (1, WARN_AMBER),
        BatteryLevel::Normal => {
            let count = if battery_mv >= 3950 {
                4
            } else if battery_mv >= 3750 {
                3
            } else if battery_mv >= 3550 {
                2
            } else {
                1
            };
            (count, INK_WHITE)
        }
    }
}

fn render_zoom_ticks<C: Rgb565Canvas>(canvas: &mut C, zoom: ZoomMode) {
    match zoom {
        ZoomMode::Digital4x => draw_corner_ticks(canvas, 80, 56, 239, 157, 8, SIGNAL_ORANGE),
        ZoomMode::Normal1x => draw_corner_ticks(canvas, 8, 8, 311, 205, 8, INK_WHITE),
    }
}

fn render_advance_lever_plate<C: Rgb565Canvas>(canvas: &mut C) {
    // Minimal bottom-anchored floating plate: x=64..=255, y=180..=205 (192 x 26 px).
    canvas.fill_rect(64, 180, 192, 26, PANEL_SURFACE);
    stroke_rect(canvas, 64, 180, 192, 26, HAIRLINE);
    // 3-px signal-orange left accent bar inside the plate border (x=65..=67).
    canvas.fill_rect(65, 181, 3, 24, SIGNAL_ORANGE);

    draw_text(
        canvas,
        &FONT_8X13_BOLD,
        82,
        186,
        "Advance lever",
        INK_WHITE,
        None,
        TextScale::X1,
    );
    draw_right_chevron(canvas, 236, 188, SIGNAL_ORANGE);
}

/// Draws a crisp 7 x 9 px right-pointing chevron (`>`) with 2-px horizontal stroke weight.
fn draw_right_chevron<C: Rgb565Canvas>(canvas: &mut C, x: u16, y: u16, color: u16) {
    const OFFSETS: [u16; 9] = [0, 1, 2, 3, 4, 3, 2, 1, 0];
    for (row, &dx) in OFFSETS.iter().enumerate() {
        let Ok(dy) = u16::try_from(row) else {
            break;
        };
        canvas.fill_rect(x + dx, y + dy, 2, 1, color);
    }
}

fn render_no_card<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, MATTE_BLACK);

    // Keep bottom hairline and battery telemetry active during recoverable NoCard state.
    canvas.fill_rect(0, HAIRLINE_Y, SCREEN_WIDTH, 1, HAIRLINE);
    render_battery_cluster(canvas, snap.battery_mv, snap.battery_level);

    // Centered precision plate: x=56..=263, y=72..=155 (208 x 84 px).
    canvas.fill_rect(56, 72, 208, 84, PANEL_SURFACE);
    stroke_rect(canvas, 56, 72, 208, 84, HAIRLINE);
    // 2-px alert-red top accent strip (x=57..=262, y=73..=74).
    canvas.fill_rect(57, 73, 206, 2, ALERT_RED);

    draw_sd_card_icon(canvas, 72, 92, SIGNAL_ORANGE);

    draw_text(
        canvas,
        &FONT_8X13_BOLD,
        98,
        95,
        "No SD card",
        INK_WHITE,
        None,
        TextScale::X1,
    );
    draw_text(
        canvas,
        &FONT_6X12,
        72,
        126,
        "Insert FAT32 card to shoot",
        MUTED_LABEL,
        None,
        TextScale::X1,
    );
}

/// Draws a 14 x 18 px beveled geometric SD-card outline with three contact pins.
fn draw_sd_card_icon<C: Rgb565Canvas>(canvas: &mut C, x: u16, y: u16, color: u16) {
    // Top edge up to top-right bevel (4-px notch on the upper-right corner).
    canvas.fill_rect(x, y, 10, 1, color);
    // Diagonal bevel from (x+10, y+1) to (x+13, y+4).
    for step in 0..4u16 {
        canvas.draw_pixel(x + 10 + step, y + 1 + step, color);
    }
    // Left, right (below bevel), and bottom edges.
    canvas.fill_rect(x, y, 1, 18, color);
    canvas.fill_rect(x + 13, y + 4, 1, 14, color);
    canvas.fill_rect(x, y + 17, 14, 1, color);
    // Three recessed metal contact pins inside the top header.
    canvas.fill_rect(x + 3, y + 3, 1, 4, color);
    canvas.fill_rect(x + 6, y + 3, 1, 4, color);
    canvas.fill_rect(x + 9, y + 3, 1, 4, color);
}
