//! Theme 1 (`Classic`): official C3M1 production layout in clean-room English.

use core::fmt::Write as _;

use c3m1_core::{format_volts_hundredths, CameraState, DialOrientation, ShutterDial, ZoomMode};
use embedded_graphics::mono_font::ascii::{FONT_10X20, FONT_8X13_BOLD, FONT_9X15_BOLD};

use crate::canvas::{stroke_rect, Rgb565Canvas, SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::palette::classic::{BANNER_RED, BLACK, GREEN, RED, WHITE};
use crate::text::{draw_text, StackStr, TextScale};
use crate::UiSnapshot;

/// Height of the live viewfinder viewport in `Classic` mode (`210 px`).
pub(crate) const VIEWPORT_HEIGHT: u16 = 210;

/// Top y-coordinate of the 30-px bottom HUD strip.
const HUD_Y: u16 = VIEWPORT_HEIGHT;

/// Height of the bottom HUD strip (`30 px`).
const HUD_HEIGHT: u16 = SCREEN_HEIGHT - VIEWPORT_HEIGHT;

/// Baseline y-coordinate for HUD text (`FONT_10X20` optically centered in `210..=239`).
const HUD_TEXT_Y: u16 = 215;

/// Nine sequential POST lines matching the official boot sequence at `x=5, y=25 + 20*i`.
const BOOT_POST_LINES: [&str; 9] = [
    "MX_SDIO_SD_Fix_Init",
    "SD_Card_Mounted_Successfully",
    "CMOS_Init_Successfully",
    "CMOS_Window_Set",
    "FATFS_System_Init",
    "GPIO_System_Init_OK",
    "TIM5_System_Init",
    "ADC1_System_Init",
    "Waiting",
];

/// Renders a full `320 x 240` frame in the `Classic` theme.
pub(crate) fn render_screen<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    match snap.state {
        CameraState::Boot => render_boot(canvas, snap),
        CameraState::NoCard => render_no_card(canvas),
        CameraState::Sleep => canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, BLACK),
        CameraState::LiveView | CameraState::Capturing | CameraState::WaitAdvanceLever => {
            canvas.fill_rect(0, 0, SCREEN_WIDTH, VIEWPORT_HEIGHT, BLACK);
            render_hud_overlay(canvas, snap);
        }
    }
}

/// Renders HUD and transparent viewport overlays without clearing the live viewfinder.
pub(crate) fn render_hud_overlay<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    match snap.state {
        CameraState::Boot => render_boot(canvas, snap),
        CameraState::NoCard => render_no_card(canvas),
        CameraState::Sleep => canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, BLACK),
        CameraState::LiveView => {
            render_hud_bar(canvas, snap);
            if snap.zoom_overlay_active {
                render_zoom_overlay(canvas, snap.zoom);
            }
        }
        CameraState::Capturing => {
            render_hud_bar(canvas, snap);
            draw_text(
                canvas,
                &FONT_10X20,
                10,
                75,
                "Ready...",
                RED,
                None,
                TextScale::X1,
            );
        }
        CameraState::WaitAdvanceLever => {
            render_hud_bar(canvas, snap);
            draw_text(
                canvas,
                &FONT_10X20,
                10,
                75,
                "Ready...",
                RED,
                None,
                TextScale::X1,
            );
            draw_text(
                canvas,
                &FONT_10X20,
                10,
                100,
                "Push Film Advance Lever",
                RED,
                None,
                TextScale::X1,
            );
        }
    }
}

fn render_boot<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, BLACK);
    draw_text(
        canvas,
        &FONT_10X20,
        5,
        0,
        "C3M1_OpenFW",
        GREEN,
        None,
        TextScale::X1,
    );

    let visible_lines = usize::from(snap.boot_step).min(BOOT_POST_LINES.len());
    for (idx, line) in BOOT_POST_LINES.iter().take(visible_lines).enumerate() {
        let Ok(offset) = u16::try_from(idx * 20) else {
            break;
        };
        draw_text(
            canvas,
            &FONT_8X13_BOLD,
            5,
            25 + offset,
            line,
            GREEN,
            None,
            TextScale::X1,
        );
    }

    if snap.boot_step >= 9 {
        let mut buf = StackStr::<16>::new();
        let _ = write!(buf, "NUM:{}", snap.frame_count);
        draw_text(
            canvas,
            &FONT_10X20,
            205,
            185,
            buf.as_str(),
            RED,
            None,
            TextScale::X1,
        );
    }
}

fn render_hud_bar<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    canvas.fill_rect(0, HUD_Y, SCREEN_WIDTH, HUD_HEIGHT, BLACK);

    // ASA label + numeric value
    draw_text(
        canvas,
        &FONT_10X20,
        2,
        HUD_TEXT_Y,
        "ASA:",
        GREEN,
        None,
        TextScale::X1,
    );
    let mut asa_buf = StackStr::<8>::new();
    let _ = write!(asa_buf, "{}", snap.asa.iso_value());
    draw_text(
        canvas,
        &FONT_10X20,
        52,
        HUD_TEXT_Y,
        asa_buf.as_str(),
        GREEN,
        Some(BLACK),
        TextScale::X1,
    );

    // Shutter speed label + denominator
    draw_text(
        canvas,
        &FONT_10X20,
        105,
        HUD_TEXT_Y,
        "SS:",
        GREEN,
        None,
        TextScale::X1,
    );
    let mut ss_buf = StackStr::<8>::new();
    let _ = write!(ss_buf, "{:<4}", snap.dial.denominator());
    draw_text(
        canvas,
        &FONT_10X20,
        140,
        HUD_TEXT_Y,
        ss_buf.as_str(),
        GREEN,
        Some(BLACK),
        TextScale::X1,
    );

    // Raw 4-bit BCD dial hex readout
    let raw_bcd = match snap.dial_orientation {
        DialOrientation::Normal => snap.dial.position(),
        DialOrientation::ReversedSilkscreen => ShutterDial::MAX_POSITION - snap.dial.position(),
    };
    let mut dial_buf = StackStr::<8>::new();
    let _ = write!(dial_buf, "[{raw_bcd:02X}]");
    draw_text(
        canvas,
        &FONT_10X20,
        190,
        HUD_TEXT_Y,
        dial_buf.as_str(),
        GREEN,
        Some(BLACK),
        TextScale::X1,
    );

    // Battery voltage readout
    let (whole, frac) = format_volts_hundredths(snap.battery_mv);
    let mut volt_buf = StackStr::<8>::new();
    let _ = write!(volt_buf, "{whole}.{frac:02}V");
    draw_text(
        canvas,
        &FONT_10X20,
        252,
        HUD_TEXT_Y,
        volt_buf.as_str(),
        GREEN,
        Some(BLACK),
        TextScale::X1,
    );
}

fn render_zoom_overlay<C: Rgb565Canvas>(canvas: &mut C, zoom: ZoomMode) {
    match zoom {
        ZoomMode::Digital4x => {
            stroke_rect(canvas, 80, 60, 161, 111, WHITE);
            draw_text(
                canvas,
                &FONT_10X20,
                85,
                65,
                "4X",
                WHITE,
                None,
                TextScale::X1,
            );
        }
        ZoomMode::Normal1x => {
            stroke_rect(canvas, 5, 5, 311, 201, WHITE);
            draw_text(canvas, &FONT_10X20, 8, 8, "1X", WHITE, None, TextScale::X1);
        }
    }
}

fn render_no_card<C: Rgb565Canvas>(canvas: &mut C) {
    canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, BLACK);
    // Exact 163 x 31 banner fill spanning x=78..=240, y=35..=65 in BANNER_RED (0xF000).
    canvas.fill_rect(78, 35, 163, 31, BANNER_RED);

    draw_text(
        canvas,
        &FONT_10X20,
        104,
        41,
        "FBI WARNING",
        WHITE,
        None,
        TextScale::X1,
    );
    draw_text(
        canvas,
        &FONT_10X20,
        20,
        80,
        "Flash Buffer Invalid,",
        WHITE,
        None,
        TextScale::X1,
    );
    draw_text(
        canvas,
        &FONT_10X20,
        20,
        105,
        "No storage card to",
        WHITE,
        None,
        TextScale::X1,
    );
    draw_text(
        canvas,
        &FONT_10X20,
        20,
        130,
        "save captured images.",
        WHITE,
        None,
        TextScale::X1,
    );
    // 2x scaled 9x15 bold -> 18x30 glyphs, 10 chars = 180 px centered at x=70..250.
    draw_text(
        canvas,
        &FONT_9X15_BOLD,
        70,
        160,
        "NO_SD_CARD",
        WHITE,
        None,
        TextScale::X2,
    );
}
