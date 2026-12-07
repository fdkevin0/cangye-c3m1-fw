//! Theme 2 (`Rangefinder`): restrained minimalist rangefinder aesthetic with 4-bit AA typography.

use core::fmt::Write as _;

use c3m1_core::battery::voltage_mv_to_soc_percent;
use c3m1_core::{BatteryLevel, CameraState, ZoomMode};

use crate::aa_font::{
    blend_rgb565, blend_rgb565_u8, draw_text, fill_circle, fill_rounded_rect, measure_text_width,
    stroke_rounded_rect, SANS_11, SANS_15, SANS_22_BOLD,
};
use crate::canvas::{draw_corner_ticks, Rgb565Canvas, ViewportRect, SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::palette::rangefinder::{
    CRIMSON, HAIRLINE, JET_BLACK, MUTED, PILL_BG, PILL_BORDER, PURE_WHITE, SILVER, WARN_AMBER,
};
use crate::text::StackStr;
use crate::UiSnapshot;

/// Height of the unobstructed live viewfinder viewport in `Rangefinder` mode (`212 px`).
pub(crate) const VIEWPORT_HEIGHT: u16 = 212;

/// Y-coordinate of the 1-px precision hairline separating viewport and instrument bar.
const HAIRLINE_Y: u16 = VIEWPORT_HEIGHT;

/// Top y-coordinate of the 27-px airy jet-black bottom bar (`y = 213..=239`).
const BAR_Y: u16 = 213;

/// Height of the bottom instrument bar (`27 px`).
const BAR_HEIGHT: u16 = SCREEN_HEIGHT - BAR_Y;

/// Shared typographic baseline for the bottom instrument bar (`SANS_15` cap `y = 220..=231`).
const HUD_BASELINE_Y: i32 = 231;

/// Maximum boot animation step (`0..=15`).
const MAX_BOOT_STEP: u8 = 15;

/// Smooth ease curve (`0..=255`) for the crimson emblem across `boot_step = 0..=15`.
///
/// Steps `0..=6` ease from `0% -> 100%`, `6..=13` hold crisp peak reveal, and
/// `14..=15` settle gently for the transition into Live View.
const BOOT_BADGE_ALPHA: [u8; 16] = [
    0, 28, 78, 136, 192, 232, 255, 255, 255, 255, 255, 255, 255, 255, 176, 88,
];

/// Smooth delayed ease curve (`0..=255`) for the wide-tracked `C 3   M A R K   I` subtitle.
///
/// Remains dark while the crimson emblem emerges (`0..=3`), eases smoothly `0% -> 100%`
/// across `4..=10`, holds peak reveal `10..=13`, and settles with the badge at `14..=15`.
const BOOT_SUBTITLE_ALPHA: [u8; 16] = [
    0, 0, 0, 0, 24, 64, 116, 168, 212, 242, 255, 255, 255, 255, 176, 88,
];

/// Centered horizontal coordinate for the `320 px` display.
const SCREEN_CENTER_X: i32 = 160;

/// Center y-coordinate of the Ø 64 px crimson boot emblem.
const BOOT_BADGE_CY: i32 = 102;

/// Radius of the crimson boot emblem (`Ø 64 px`).
const BOOT_BADGE_RADIUS: u16 = 32;

/// Baseline y-coordinate of the wide-tracked boot subtitle.
const BOOT_SUBTITLE_BASELINE_Y: i32 = 154;

/// Floating non-blocking `WaitAdvanceLever` pill bounds (`172 x 26 px`, centered at `y = 176`).
const LEVER_PILL: ViewportRect = ViewportRect {
    x: 74,
    y: 176,
    w: 172,
    h: 26,
};

/// Battery icon body bounds inside the bottom bar (`20 x 10 px` + `2 x 4 px` right nub).
const BATTERY_BODY: ViewportRect = ViewportRect {
    x: 258,
    y: 222,
    w: 20,
    h: 10,
};

/// Renders a full `320 x 240` frame in the `Rangefinder` theme.
pub(crate) fn render_screen<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    match snap.state {
        CameraState::Boot => render_boot(canvas, snap),
        CameraState::NoCard => render_no_card(canvas, snap),
        CameraState::Sleep => canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, JET_BLACK),
        CameraState::LiveView | CameraState::Capturing | CameraState::WaitAdvanceLever => {
            canvas.fill_rect(0, 0, SCREEN_WIDTH, VIEWPORT_HEIGHT, JET_BLACK);
            render_hud_overlay(canvas, snap);
        }
    }
}

/// Renders the instrument bar and floating overlays without clearing the live viewfinder.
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
        CameraState::Capturing => {
            render_instrument_bar(canvas, snap);
        }
        CameraState::WaitAdvanceLever => {
            render_instrument_bar(canvas, snap);
            render_advance_lever_pill(canvas);
        }
    }
}

fn render_boot<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, JET_BLACK);

    let step = usize::from(snap.boot_step.min(MAX_BOOT_STEP));
    let badge_alpha = BOOT_BADGE_ALPHA[step];
    let sub_alpha = BOOT_SUBTITLE_ALPHA[step];

    if badge_alpha > 0 {
        let circle_color = blend_rgb565_u8(JET_BLACK, CRIMSON, badge_alpha);
        let mark_color = blend_rgb565_u8(JET_BLACK, PURE_WHITE, badge_alpha);
        fill_circle(
            canvas,
            SCREEN_CENTER_X,
            BOOT_BADGE_CY,
            BOOT_BADGE_RADIUS,
            circle_color,
            JET_BLACK,
        );

        let mark = "C3";
        let mark_w = i32::from(measure_text_width(&SANS_22_BOLD, mark));
        // SANS_22_BOLD caps are 15 px tall above baseline; +8 places cap center flush at cy=102.
        draw_text(
            canvas,
            &SANS_22_BOLD,
            SCREEN_CENTER_X - mark_w / 2,
            BOOT_BADGE_CY + 8,
            mark,
            mark_color,
            circle_color,
        );
    }

    if sub_alpha > 0 {
        let sub_color = blend_rgb565_u8(JET_BLACK, SILVER, sub_alpha);
        let subtitle = "C 3   M A R K   I";
        let sub_w = i32::from(measure_text_width(&SANS_11, subtitle));
        draw_text(
            canvas,
            &SANS_11,
            SCREEN_CENTER_X - sub_w / 2,
            BOOT_SUBTITLE_BASELINE_Y,
            subtitle,
            sub_color,
            JET_BLACK,
        );
    }
}

fn render_instrument_bar<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    let hairline_color = if snap.state == CameraState::Capturing {
        CRIMSON
    } else {
        HAIRLINE
    };
    canvas.fill_rect(0, HAIRLINE_Y, SCREEN_WIDTH, 1, hairline_color);
    canvas.fill_rect(0, BAR_Y, SCREEN_WIDTH, BAR_HEIGHT, JET_BLACK);

    // 1. Shutter speed (left, x=14): crisp SANS_15 pure white.
    let mut shutter_buf = StackStr::<8>::new();
    let _ = write!(shutter_buf, "1/{}", snap.dial.denominator());
    draw_text(
        canvas,
        &SANS_15,
        14,
        HUD_BASELINE_Y,
        shutter_buf.as_str(),
        PURE_WHITE,
        JET_BLACK,
    );

    // 2. ISO sensitivity (mid-left, x=76): quiet muted label + pure white value on shared baseline.
    draw_text(
        canvas,
        &SANS_11,
        76,
        HUD_BASELINE_Y,
        "ISO",
        MUTED,
        JET_BLACK,
    );
    let mut iso_buf = StackStr::<8>::new();
    let _ = write!(iso_buf, "{}", snap.asa.iso_value());
    draw_text(
        canvas,
        &SANS_15,
        100,
        HUD_BASELINE_Y,
        iso_buf.as_str(),
        PURE_WHITE,
        JET_BLACK,
    );

    // 3. Format / live capture indicator (center, x=144).
    if snap.state == CameraState::Capturing {
        fill_circle(canvas, 147, 226, 3, CRIMSON, JET_BLACK);
        draw_text(
            canvas,
            &SANS_11,
            155,
            HUD_BASELINE_Y,
            "RAW",
            PURE_WHITE,
            JET_BLACK,
        );
    } else {
        draw_text(
            canvas,
            &SANS_11,
            144,
            HUD_BASELINE_Y,
            "DNG",
            MUTED,
            JET_BLACK,
        );
    }

    // 4. Negative-space 4X zoom pill (center-right, x=184): blank in 1X, sleek crimson pill in 4X.
    if snap.zoom == ZoomMode::Digital4x {
        let pill = ViewportRect {
            x: 184,
            y: 219,
            w: 26,
            h: 15,
        };
        fill_rounded_rect(canvas, pill, 4, CRIMSON, Some(JET_BLACK));
        let label_w = i32::from(measure_text_width(&SANS_11, "4X"));
        draw_text(
            canvas,
            &SANS_11,
            i32::from(pill.x) + (i32::from(pill.w) - label_w) / 2,
            230,
            "4X",
            PURE_WHITE,
            CRIMSON,
        );
    }

    // 5. Frame counter (right-mid, x=222): quiet silver without any border box.
    let mut frame_buf = StackStr::<8>::new();
    let _ = write!(frame_buf, "{:04}", snap.frame_count % 10_000);
    draw_text(
        canvas,
        &SANS_11,
        222,
        HUD_BASELINE_Y,
        frame_buf.as_str(),
        SILVER,
        JET_BLACK,
    );

    // 6. Sleek hollow rangefinder battery icon + Li-ion SoC percent (far right).
    render_battery_cluster(canvas, snap.battery_mv, snap.battery_level);
}

fn render_battery_cluster<C: Rgb565Canvas>(
    canvas: &mut C,
    battery_mv: u16,
    battery_level: BatteryLevel,
) {
    let soc = voltage_mv_to_soc_percent(battery_mv);
    let (shell_color, fill_color, text_color) = match battery_level {
        BatteryLevel::Critical => (CRIMSON, CRIMSON, CRIMSON),
        BatteryLevel::Low => (WARN_AMBER, WARN_AMBER, WARN_AMBER),
        BatteryLevel::Normal if soc <= 15 => (CRIMSON, CRIMSON, CRIMSON),
        BatteryLevel::Normal => (SILVER, PURE_WHITE, SILVER),
    };

    // 20 x 10 px rounded hollow shell + 2 x 4 px positive terminal nub.
    stroke_rounded_rect(
        canvas,
        BATTERY_BODY,
        2,
        shell_color,
        Some(JET_BLACK),
        Some(JET_BLACK),
    );
    canvas.fill_rect(
        BATTERY_BODY.x + BATTERY_BODY.w,
        BATTERY_BODY.y + 3,
        2,
        4,
        shell_color,
    );

    // Smooth continuous interior charge bar proportional to 0..=100% SoC (max 16 x 6 px).
    if battery_level != BatteryLevel::Critical && soc > 0 {
        let max_fill_w: u16 = 16;
        let scaled = ((u16::from(soc) * max_fill_w) + 50) / 100;
        let fill_w = scaled.clamp(1, max_fill_w);
        let fill_rect = ViewportRect {
            x: BATTERY_BODY.x + 2,
            y: BATTERY_BODY.y + 2,
            w: fill_w,
            h: 6,
        };
        if fill_w >= 3 {
            fill_rounded_rect(canvas, fill_rect, 1, fill_color, Some(JET_BLACK));
        } else {
            canvas.fill_rect(
                fill_rect.x,
                fill_rect.y,
                fill_rect.w,
                fill_rect.h,
                fill_color,
            );
        }
    }

    let mut pct_buf = StackStr::<8>::new();
    let _ = write!(pct_buf, "{soc}%");
    draw_text(
        canvas,
        &SANS_11,
        284,
        HUD_BASELINE_Y,
        pct_buf.as_str(),
        text_color,
        JET_BLACK,
    );
}

fn render_zoom_cue<C: Rgb565Canvas>(canvas: &mut C, zoom: ZoomMode) {
    match zoom {
        ZoomMode::Digital4x => {
            draw_corner_ticks(canvas, 80, 53, 239, 158, 12, CRIMSON);
            draw_zoom_tag(canvas, 84, 57, "4X", PURE_WHITE);
        }
        ZoomMode::Normal1x => {
            draw_corner_ticks(canvas, 10, 10, 309, 201, 12, PURE_WHITE);
            draw_zoom_tag(canvas, 14, 14, "1X", PURE_WHITE);
        }
    }
}

/// Draws a restrained micro-label tucked inside the top-left optical rangefinder bracket.
fn draw_zoom_tag<C: Rgb565Canvas>(canvas: &mut C, x: u16, y: u16, label: &str, fg: u16) {
    let chip = ViewportRect { x, y, w: 22, h: 13 };
    fill_rounded_rect(canvas, chip, 3, PILL_BG, None);
    let text_w = i32::from(measure_text_width(&SANS_11, label));
    draw_text(
        canvas,
        &SANS_11,
        i32::from(x) + (i32::from(chip.w) - text_w) / 2,
        i32::from(y) + 10,
        label,
        fg,
        PILL_BG,
    );
}

fn render_advance_lever_pill<C: Rgb565Canvas>(canvas: &mut C) {
    // Whisper-quiet rounded capsule over the lower viewfinder without darkening outside pixels.
    fill_rounded_rect(canvas, LEVER_PILL, 12, PILL_BG, None);
    stroke_rounded_rect(canvas, LEVER_PILL, 12, PILL_BORDER, Some(PILL_BG), None);

    // Smooth 6-px AA crimson dot + crisp AA sentence-case prompt centered horizontally.
    let prompt = "Advance film lever";
    let text_w = i32::from(measure_text_width(&SANS_15, prompt));
    let dot_diameter = 6;
    let gap = 9;
    let total_w = dot_diameter + gap + text_w;
    let content_x = i32::from(LEVER_PILL.x) + (i32::from(LEVER_PILL.w) - total_w) / 2;

    fill_circle(canvas, content_x + 3, 189, 3, CRIMSON, PILL_BG);
    draw_text(
        canvas,
        &SANS_15,
        content_x + dot_diameter + gap,
        194,
        prompt,
        PURE_WHITE,
        PILL_BG,
    );
}

fn render_no_card<C: Rgb565Canvas>(canvas: &mut C, snap: &UiSnapshot) {
    canvas.fill_rect(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, JET_BLACK);

    // Keep the subtle hairline and battery status active while recovering from missing SD card.
    canvas.fill_rect(0, HAIRLINE_Y, SCREEN_WIDTH, 1, HAIRLINE);
    render_battery_cluster(canvas, snap.battery_mv, snap.battery_level);

    // Centered minimalist white SD-card outline icon with subtle crimson indicator dot.
    draw_sd_card_icon(canvas, 148, 66);

    let title = "No SD Card";
    let title_w = i32::from(measure_text_width(&SANS_15, title));
    draw_text(
        canvas,
        &SANS_15,
        SCREEN_CENTER_X - title_w / 2,
        126,
        title,
        PURE_WHITE,
        JET_BLACK,
    );

    let guidance = "Insert FAT32 card to continue";
    let guidance_w = i32::from(measure_text_width(&SANS_11, guidance));
    draw_text(
        canvas,
        &SANS_11,
        SCREEN_CENTER_X - guidance_w / 2,
        146,
        guidance,
        SILVER,
        JET_BLACK,
    );
}

/// Draws a minimalist `24 x 30 px` anti-aliased white SD-card outline with a subtle crimson dot.
fn draw_sd_card_icon<C: Rgb565Canvas>(canvas: &mut C, x: u16, y: u16) {
    let w: u16 = 24;
    let h: u16 = 30;
    let bevel: u16 = 6;

    // Top edge up to top-right chamfer, left edge, bottom edge, and right edge below chamfer.
    canvas.fill_rect(x + 2, y, w - bevel - 2, 1, PURE_WHITE);
    canvas.fill_rect(x, y + 2, 1, h - 4, PURE_WHITE);
    canvas.fill_rect(x + 2, y + h - 1, w - 4, 1, PURE_WHITE);
    canvas.fill_rect(x + w - 1, y + bevel, 1, h - bevel - 2, PURE_WHITE);

    // Subtle anti-aliased 2-px rounded corners on top-left, bottom-left, and bottom-right.
    let corner_aa = blend_rgb565(JET_BLACK, PURE_WHITE, 11);
    let corner_soft = blend_rgb565(JET_BLACK, PURE_WHITE, 5);
    // Top-left corner
    canvas.draw_pixel(x + 1, y, corner_soft);
    canvas.draw_pixel(x, y + 1, corner_soft);
    canvas.draw_pixel(x + 1, y + 1, corner_aa);
    // Bottom-left corner
    canvas.draw_pixel(x, y + h - 2, corner_soft);
    canvas.draw_pixel(x + 1, y + h - 1, corner_soft);
    canvas.draw_pixel(x + 1, y + h - 2, corner_aa);
    // Bottom-right corner
    canvas.draw_pixel(x + w - 1, y + h - 2, corner_soft);
    canvas.draw_pixel(x + w - 2, y + h - 1, corner_soft);
    canvas.draw_pixel(x + w - 2, y + h - 2, corner_aa);

    // Anti-aliased 45-degree top-right chamfer from (x + w - bevel - 1, y) to (x + w - 1, y + bevel).
    let bevel_halo = blend_rgb565(JET_BLACK, PURE_WHITE, 6);
    for step in 0..=bevel {
        let px = x + w - 1 - bevel + step;
        let py = y + step;
        canvas.draw_pixel(px, py, PURE_WHITE);
        if step < bevel {
            canvas.draw_pixel(px, py + 1, bevel_halo);
            canvas.draw_pixel(px + 1, py, bevel_halo);
        }
    }

    // Three slender recessed metal contact pins inside the top header.
    canvas.fill_rect(x + 5, y + 5, 1, 6, SILVER);
    canvas.fill_rect(x + 9, y + 5, 1, 6, SILVER);
    canvas.fill_rect(x + 13, y + 5, 1, 6, SILVER);

    // Tiny crimson indicator dot nestled cleanly at the lower-right corner with a black knockout halo.
    let dot_x = i32::from(x + w - 1);
    let dot_y = i32::from(y + h - 2);
    fill_circle(canvas, dot_x, dot_y, 5, JET_BLACK, JET_BLACK);
    fill_circle(canvas, dot_x, dot_y, 3, CRIMSON, JET_BLACK);
}
