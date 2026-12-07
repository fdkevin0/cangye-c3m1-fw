//! Theme 2 (`Rangefinder`): restrained minimalist rangefinder aesthetic with 4-bit AA typography.

use core::fmt::Write as _;

use c3m1_core::battery::voltage_mv_to_soc_percent;
use c3m1_core::{BatteryLevel, CameraState, ZoomMode};

use crate::aa_font::{
    blend_rgb565, blend_rgb565_u8, draw_text, fill_circle, fill_rounded_rect, measure_text_width,
    stroke_rounded_rect, AaFont, SANS_11, SANS_15, SANS_22_BOLD,
};
use crate::canvas::{draw_corner_ticks, Rgb565Canvas, ViewportRect, SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::palette::rangefinder::{
    CRIMSON, HAIRLINE, JET_BLACK, MUTED, PILL_BG, PILL_BORDER, PURE_WHITE, SILVER, WARN_AMBER,
};
use crate::text::StackStr;
use crate::UiSnapshot;

pub(crate) const VIEWPORT_HEIGHT: u16 = 212;
const HAIRLINE_Y: u16 = VIEWPORT_HEIGHT;
const BAR_Y: u16 = 213;
const BAR_HEIGHT: u16 = SCREEN_HEIGHT - BAR_Y;
const HUD_BASELINE_Y: i32 = 231;
const SCREEN_CENTER_X: i32 = 160;
const BOOT_BADGE_CY: i32 = 102;
const BOOT_BADGE_RADIUS: u16 = 32;
const BOOT_SUBTITLE_BASELINE_Y: i32 = 154;

const BOOT_BADGE_ALPHA: [u8; 16] = [
    0, 28, 78, 136, 192, 232, 255, 255, 255, 255, 255, 255, 255, 255, 176, 88,
];
const BOOT_SUBTITLE_ALPHA: [u8; 16] = [
    0, 0, 0, 0, 24, 64, 116, 168, 212, 242, 255, 255, 255, 255, 176, 88,
];

const LEVER_PILL: ViewportRect = ViewportRect::new(74, 176, 172, 26);
const BATTERY_BODY: ViewportRect = ViewportRect::new(258, 222, 20, 10);

fn hud_text<C: Rgb565Canvas>(canvas: &mut C, font: &AaFont, x: i32, text: &str, fg: u16) {
    draw_text(canvas, font, x, HUD_BASELINE_Y, text, fg, JET_BLACK);
}

fn draw_centered<C: Rgb565Canvas>(
    canvas: &mut C,
    font: &AaFont,
    baseline_y: i32,
    text: &str,
    fg: u16,
    bg: u16,
) {
    let x = SCREEN_CENTER_X - i32::from(measure_text_width(font, text)) / 2;
    draw_text(canvas, font, x, baseline_y, text, fg, bg);
}

pub(crate) fn render_screen<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    if matches!(
        snap.state,
        CameraState::LiveView | CameraState::Capturing | CameraState::WaitAdvanceLever
    ) {
        canvas.fill_rect(0, 0, SCREEN_WIDTH, VIEWPORT_HEIGHT, JET_BLACK);
    }
    render_hud_overlay(canvas, snap);
}

pub(crate) fn render_hud_overlay<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    match snap.state {
        CameraState::Boot => render_boot(canvas, snap),
        CameraState::NoCard => render_no_card(canvas, snap),
        CameraState::Sleep => canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, JET_BLACK),
        CameraState::LiveView => {
            render_instrument_bar(canvas, snap);
            if snap.zoom_overlay_active {
                render_zoom_cue(canvas, snap.zoom);
            }
        }
        CameraState::Capturing => render_instrument_bar(canvas, snap),
        CameraState::WaitAdvanceLever => {
            render_instrument_bar(canvas, snap);
            render_advance_lever_pill(canvas);
        }
    }
}

fn render_boot<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, JET_BLACK);
    let step = usize::from(snap.boot_step.min(15));
    let (badge_alpha, sub_alpha) = (BOOT_BADGE_ALPHA[step], BOOT_SUBTITLE_ALPHA[step]);

    if badge_alpha > 0 {
        let circle = blend_rgb565_u8(JET_BLACK, CRIMSON, badge_alpha);
        let mark = blend_rgb565_u8(JET_BLACK, PURE_WHITE, badge_alpha);
        fill_circle(
            canvas,
            SCREEN_CENTER_X,
            BOOT_BADGE_CY,
            BOOT_BADGE_RADIUS,
            circle,
            JET_BLACK,
        );
        // SANS_22_BOLD caps are 15 px tall; +8 places cap center flush at cy=102.
        draw_centered(canvas, &SANS_22_BOLD, BOOT_BADGE_CY + 8, "C3", mark, circle);
    }

    if sub_alpha > 0 {
        let sub_color = blend_rgb565_u8(JET_BLACK, SILVER, sub_alpha);
        draw_centered(
            canvas,
            &SANS_11,
            BOOT_SUBTITLE_BASELINE_Y,
            "C 3   M A R K   I",
            sub_color,
            JET_BLACK,
        );
    }
}

fn render_instrument_bar<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    let hairline = if snap.state == CameraState::Capturing {
        CRIMSON
    } else {
        HAIRLINE
    };
    canvas.fill_rect(0, HAIRLINE_Y, SCREEN_WIDTH, 1, hairline);
    canvas.fill_rect(0, BAR_Y, SCREEN_WIDTH, BAR_HEIGHT, JET_BLACK);

    let mut buf = StackStr::<8>::new();
    let _ = write!(buf, "1/{}", snap.dial.denominator());
    hud_text(canvas, &SANS_15, 14, buf.as_str(), PURE_WHITE);

    hud_text(canvas, &SANS_11, 76, "ISO", MUTED);
    let mut buf = StackStr::<8>::new();
    let _ = write!(buf, "{}", snap.asa.iso_value());
    hud_text(canvas, &SANS_15, 100, buf.as_str(), PURE_WHITE);

    if snap.state == CameraState::Capturing {
        fill_circle(canvas, 147, 226, 3, CRIMSON, JET_BLACK);
        hud_text(canvas, &SANS_11, 155, "RAW", PURE_WHITE);
    } else {
        hud_text(canvas, &SANS_11, 144, "DNG", MUTED);
    }

    if snap.zoom == ZoomMode::Digital4x {
        let pill = ViewportRect::new(184, 219, 26, 15);
        fill_rounded_rect(canvas, pill, 4, CRIMSON, Some(JET_BLACK));
        let label_x = i32::from(pill.x)
            + (i32::from(pill.w) - i32::from(measure_text_width(&SANS_11, "4X"))) / 2;
        draw_text(canvas, &SANS_11, label_x, 230, "4X", PURE_WHITE, CRIMSON);
    }

    let mut buf = StackStr::<8>::new();
    let _ = write!(buf, "{:04}", snap.frame_count % 10_000);
    hud_text(canvas, &SANS_11, 222, buf.as_str(), SILVER);

    render_battery_cluster(canvas, snap.battery_mv, snap.battery_level);
}

fn render_battery_cluster<C: Rgb565Canvas>(
    canvas: &mut C,
    battery_mv: u16,
    battery_level: BatteryLevel,
) {
    let soc = voltage_mv_to_soc_percent(battery_mv);
    let (shell, fill, text) = match battery_level {
        BatteryLevel::Critical => (CRIMSON, CRIMSON, CRIMSON),
        BatteryLevel::Low => (WARN_AMBER, WARN_AMBER, WARN_AMBER),
        BatteryLevel::Normal if soc <= 15 => (CRIMSON, CRIMSON, CRIMSON),
        BatteryLevel::Normal => (SILVER, PURE_WHITE, SILVER),
    };

    stroke_rounded_rect(canvas, BATTERY_BODY, 2, shell, JET_BLACK, Some(JET_BLACK));
    canvas.fill_rect(
        BATTERY_BODY.x + BATTERY_BODY.w,
        BATTERY_BODY.y + 3,
        2,
        4,
        shell,
    );

    if battery_level != BatteryLevel::Critical && soc > 0 {
        let fill_w = ((u16::from(soc) * 16 + 50) / 100).clamp(1, 16);
        let fill_rect = ViewportRect::new(BATTERY_BODY.x + 2, BATTERY_BODY.y + 2, fill_w, 6);
        if fill_w >= 3 {
            fill_rounded_rect(canvas, fill_rect, 1, fill, Some(JET_BLACK));
        } else {
            canvas.fill_rect(fill_rect.x, fill_rect.y, fill_rect.w, fill_rect.h, fill);
        }
    }

    let mut buf = StackStr::<8>::new();
    let _ = write!(buf, "{soc}%");
    hud_text(canvas, &SANS_11, 284, buf.as_str(), text);
}

fn render_zoom_cue<C: Rgb565Canvas>(canvas: &mut C, zoom: ZoomMode) {
    match zoom {
        ZoomMode::Digital4x => {
            draw_corner_ticks(canvas, 80, 53, 239, 158, 12, CRIMSON);
            draw_zoom_tag(canvas, 84, 57, "4X");
        }
        ZoomMode::Normal1x => {
            draw_corner_ticks(canvas, 10, 10, 309, 201, 12, PURE_WHITE);
            draw_zoom_tag(canvas, 14, 14, "1X");
        }
    }
}

fn draw_zoom_tag<C: Rgb565Canvas>(canvas: &mut C, x: u16, y: u16, label: &str) {
    let chip = ViewportRect::new(x, y, 22, 13);
    fill_rounded_rect(canvas, chip, 3, PILL_BG, None);
    let tx =
        i32::from(x) + (i32::from(chip.w) - i32::from(measure_text_width(&SANS_11, label))) / 2;
    draw_text(
        canvas,
        &SANS_11,
        tx,
        i32::from(y) + 10,
        label,
        PURE_WHITE,
        PILL_BG,
    );
}

fn render_advance_lever_pill<C: Rgb565Canvas>(canvas: &mut C) {
    fill_rounded_rect(canvas, LEVER_PILL, 12, PILL_BG, None);
    stroke_rounded_rect(canvas, LEVER_PILL, 12, PILL_BORDER, PILL_BG, None);

    let prompt = "Advance film lever";
    let total_w = 15 + i32::from(measure_text_width(&SANS_15, prompt));
    let content_x = i32::from(LEVER_PILL.x) + (i32::from(LEVER_PILL.w) - total_w) / 2;
    fill_circle(canvas, content_x + 3, 189, 3, CRIMSON, PILL_BG);
    draw_text(
        canvas,
        &SANS_15,
        content_x + 15,
        194,
        prompt,
        PURE_WHITE,
        PILL_BG,
    );
}

fn render_no_card<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, JET_BLACK);
    canvas.fill_rect(0, HAIRLINE_Y, SCREEN_WIDTH, 1, HAIRLINE);
    render_battery_cluster(canvas, snap.battery_mv, snap.battery_level);

    draw_sd_card_icon(canvas, 148, 66);
    draw_centered(canvas, &SANS_15, 126, "No SD Card", PURE_WHITE, JET_BLACK);
    draw_centered(
        canvas,
        &SANS_11,
        146,
        "Insert FAT32 card to continue",
        SILVER,
        JET_BLACK,
    );
}

fn draw_sd_card_icon<C: Rgb565Canvas>(canvas: &mut C, x: u16, y: u16) {
    let (w, h, bevel): (u16, u16, u16) = (24, 30, 6);

    canvas.fill_rect(x + 2, y, w - bevel - 2, 1, PURE_WHITE);
    canvas.fill_rect(x, y + 2, 1, h - 4, PURE_WHITE);
    canvas.fill_rect(x + 2, y + h - 1, w - 4, 1, PURE_WHITE);
    canvas.fill_rect(x + w - 1, y + bevel, 1, h - bevel - 2, PURE_WHITE);

    let aa = blend_rgb565(JET_BLACK, PURE_WHITE, 11);
    let soft = blend_rgb565(JET_BLACK, PURE_WHITE, 5);
    for (s1, s2, inner) in [
        ((x + 1, y), (x, y + 1), (x + 1, y + 1)),
        ((x, y + h - 2), (x + 1, y + h - 1), (x + 1, y + h - 2)),
        (
            (x + w - 1, y + h - 2),
            (x + w - 2, y + h - 1),
            (x + w - 2, y + h - 2),
        ),
    ] {
        canvas.draw_pixel(s1.0, s1.1, soft);
        canvas.draw_pixel(s2.0, s2.1, soft);
        canvas.draw_pixel(inner.0, inner.1, aa);
    }

    let halo = blend_rgb565(JET_BLACK, PURE_WHITE, 6);
    for step in 0..=bevel {
        let (px, py) = (x + w - 1 - bevel + step, y + step);
        canvas.draw_pixel(px, py, PURE_WHITE);
        if step < bevel {
            canvas.draw_pixel(px, py + 1, halo);
            canvas.draw_pixel(px + 1, py, halo);
        }
    }

    for dx in [5u16, 9, 13] {
        canvas.fill_rect(x + dx, y + 5, 1, 6, SILVER);
    }

    let (dot_x, dot_y) = (i32::from(x + w - 1), i32::from(y + h - 2));
    fill_circle(canvas, dot_x, dot_y, 5, JET_BLACK, JET_BLACK);
    fill_circle(canvas, dot_x, dot_y, 3, CRIMSON, JET_BLACK);
}
