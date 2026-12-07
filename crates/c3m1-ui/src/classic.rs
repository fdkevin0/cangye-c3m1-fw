//! Theme 1 (`Classic`): official C3M1 production layout in clean-room English.

use core::fmt::Write as _;

use c3m1_core::{split_volts_hundredths, CameraState, DialOrientation, ShutterDial, ZoomMode};

use crate::canvas::{stroke_rect, Rgb565Canvas, SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::palette::classic::{BANNER_RED, BLACK, GREEN, RED, WHITE};
use crate::text::{draw_text, MonoFontId, StackStr, TextStyle};
use crate::UiSnapshot;

pub(crate) const VIEWPORT_HEIGHT: u16 = 210;
const HUD_Y: u16 = VIEWPORT_HEIGHT;
const HUD_HEIGHT: u16 = SCREEN_HEIGHT - VIEWPORT_HEIGHT;
const HUD_TEXT_Y: u16 = 215;

const GREEN_10X20: TextStyle = TextStyle::new(MonoFontId::Font10x20, GREEN, None);
const GREEN_10X20_BG: TextStyle = TextStyle::new(MonoFontId::Font10x20, GREEN, Some(BLACK));
const GREEN_8X13: TextStyle = TextStyle::new(MonoFontId::Font8x13Bold, GREEN, None);
const RED_10X20: TextStyle = TextStyle::new(MonoFontId::Font10x20, RED, None);
const WHITE_10X20: TextStyle = TextStyle::new(MonoFontId::Font10x20, WHITE, None);
const WHITE_9X15_X2: TextStyle = TextStyle::scaled(MonoFontId::Font9x15Bold, WHITE, None, 2);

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

pub(crate) fn render_screen<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    if matches!(
        snap.state,
        CameraState::LiveView | CameraState::Capturing | CameraState::WaitAdvanceLever
    ) {
        canvas.fill_rect(0, 0, SCREEN_WIDTH, VIEWPORT_HEIGHT, BLACK);
    }
    render_hud_overlay(canvas, snap);
}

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
            draw_text(canvas, 10, 75, "Ready...", RED_10X20);
        }
        CameraState::WaitAdvanceLever => {
            render_hud_bar(canvas, snap);
            draw_text(canvas, 10, 75, "Ready...", RED_10X20);
            draw_text(canvas, 10, 100, "Push Film Advance Lever", RED_10X20);
        }
    }
}

fn render_boot<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, BLACK);
    draw_text(canvas, 5, 0, "C3M1_OpenFW", GREEN_10X20);

    let visible = usize::from(snap.boot_step).min(BOOT_POST_LINES.len());
    for (idx, line) in BOOT_POST_LINES.iter().take(visible).enumerate() {
        let Ok(offset) = u16::try_from(idx * 20) else {
            break;
        };
        draw_text(canvas, 5, 25 + offset, line, GREEN_8X13);
    }

    if snap.boot_step >= 9 {
        let mut buf = StackStr::<16>::new();
        let _ = write!(buf, "NUM:{}", snap.frame_count);
        draw_text(canvas, 205, 185, buf.as_str(), RED_10X20);
    }
}

fn render_hud_bar<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    canvas.fill_rect(0, HUD_Y, SCREEN_WIDTH, HUD_HEIGHT, BLACK);

    draw_text(canvas, 2, HUD_TEXT_Y, "ASA:", GREEN_10X20);
    let mut buf = StackStr::<8>::new();
    let _ = write!(buf, "{}", snap.asa.iso_value());
    draw_text(canvas, 52, HUD_TEXT_Y, buf.as_str(), GREEN_10X20_BG);

    draw_text(canvas, 105, HUD_TEXT_Y, "SS:", GREEN_10X20);
    let mut buf = StackStr::<8>::new();
    let _ = write!(buf, "{:<4}", snap.dial.denominator());
    draw_text(canvas, 140, HUD_TEXT_Y, buf.as_str(), GREEN_10X20_BG);

    let raw_bcd = match snap.dial_orientation {
        DialOrientation::Normal => snap.dial.position(),
        DialOrientation::ReversedSilkscreen => ShutterDial::MAX_POSITION - snap.dial.position(),
    };
    let mut buf = StackStr::<8>::new();
    let _ = write!(buf, "[{raw_bcd:02X}]");
    draw_text(canvas, 190, HUD_TEXT_Y, buf.as_str(), GREEN_10X20_BG);

    let (whole, frac) = split_volts_hundredths(snap.battery_mv);
    let mut buf = StackStr::<8>::new();
    let _ = write!(buf, "{whole}.{frac:02}V");
    draw_text(canvas, 252, HUD_TEXT_Y, buf.as_str(), GREEN_10X20_BG);
}

fn render_zoom_overlay<C: Rgb565Canvas>(canvas: &mut C, zoom: ZoomMode) {
    match zoom {
        ZoomMode::Digital4x => {
            stroke_rect(canvas, 80, 60, 161, 111, WHITE);
            draw_text(canvas, 85, 65, "4X", WHITE_10X20);
        }
        ZoomMode::Normal1x => {
            stroke_rect(canvas, 5, 5, 311, 201, WHITE);
            draw_text(canvas, 8, 8, "1X", WHITE_10X20);
        }
    }
}

fn render_no_card<C: Rgb565Canvas>(canvas: &mut C) {
    canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, BLACK);
    canvas.fill_rect(78, 35, 163, 31, BANNER_RED);

    draw_text(canvas, 104, 41, "FBI WARNING", WHITE_10X20);
    draw_text(canvas, 20, 80, "Flash Buffer Invalid,", WHITE_10X20);
    draw_text(canvas, 20, 105, "No storage card to", WHITE_10X20);
    draw_text(canvas, 20, 130, "save captured images.", WHITE_10X20);
    draw_text(canvas, 70, 160, "NO_SD_CARD", WHITE_9X15_X2);
}
