//! Host integration tests verifying both C3M1 UI themes, 4-bit AA typography, canvas clipping, and focus peaking.

use c3m1_core::{Asa, BatteryLevel, CameraState, DialOrientation, ShutterDial, ZoomMode};
use c3m1_ui::aa_font::{
    blend_rgb565, blend_rgb565_u8, measure_text_width, SANS_11, SANS_15, SANS_22_BOLD,
};
use c3m1_ui::palette::classic::{BANNER_RED, BLACK, GREEN, RED, WHITE};
use c3m1_ui::palette::rangefinder::{
    CRIMSON, HAIRLINE, JET_BLACK, MUTED, PILL_BG, PILL_BORDER, PURE_WHITE, SILVER, WARN_AMBER,
};
use c3m1_ui::{
    apply_focus_peaking_row, apply_focus_peaking_row_color, render_hud_overlay, render_screen,
    viewport_rect, Framebuffer, Rgb565Canvas, SliceCanvas, UiSnapshot, UiTheme, ViewportRect,
    PIXEL_COUNT, SCREEN_HEIGHT, SCREEN_WIDTH,
};

fn render_to_vec(theme: UiTheme, snap: &UiSnapshot) -> Vec<u16> {
    let mut pixels = vec![0u16; PIXEL_COUNT];
    let mut canvas = SliceCanvas::new(&mut pixels);
    render_screen(&mut canvas, theme, snap);
    pixels
}

fn count_color_in_rect(pixels: &[u16], x: u16, y: u16, w: u16, h: u16, target: u16) -> usize {
    let stride = usize::from(SCREEN_WIDTH);
    let x0 = usize::from(x);
    let x1 = x0 + usize::from(w);
    let y0 = usize::from(y);
    let y1 = y0 + usize::from(h);
    pixels[y0 * stride..y1 * stride]
        .chunks_exact(stride)
        .flat_map(|row| &row[x0..x1])
        .filter(|&&px| px == target)
        .count()
}

fn count_non_black(pixels: &[u16]) -> usize {
    pixels.iter().filter(|&&px| px != BLACK).count()
}

fn count_non_black_in_rect(pixels: &[u16], x: u16, y: u16, w: u16, h: u16) -> usize {
    let stride = usize::from(SCREEN_WIDTH);
    let x0 = usize::from(x);
    let x1 = x0 + usize::from(w);
    let y0 = usize::from(y);
    let y1 = y0 + usize::from(h);
    pixels[y0 * stride..y1 * stride]
        .chunks_exact(stride)
        .flat_map(|row| &row[x0..x1])
        .filter(|&&px| px != BLACK)
        .count()
}

fn pixel_at(pixels: &[u16], x: u16, y: u16) -> u16 {
    pixels[usize::from(y) * usize::from(SCREEN_WIDTH) + usize::from(x)]
}

fn count_aa_ramp_in_rect(
    pixels: &[u16],
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    bg: u16,
    fg: u16,
) -> usize {
    let stride = usize::from(SCREEN_WIDTH);
    let x0 = usize::from(x);
    let x1 = x0 + usize::from(w);
    let y0 = usize::from(y);
    let y1 = y0 + usize::from(h);
    pixels[y0 * stride..y1 * stride]
        .chunks_exact(stride)
        .flat_map(|row| &row[x0..x1])
        .filter(|&&px| (1..=15u8).any(|a| blend_rgb565(bg, fg, a) == px))
        .count()
}

#[test]
fn viewport_rects_and_theme_toggles_match_spec() {
    assert_eq!(SCREEN_WIDTH, 320);
    assert_eq!(SCREEN_HEIGHT, 240);
    assert_eq!(
        viewport_rect(UiTheme::Classic),
        ViewportRect {
            x: 0,
            y: 0,
            w: 320,
            h: 210,
        }
    );
    assert_eq!(
        viewport_rect(UiTheme::Rangefinder),
        ViewportRect {
            x: 0,
            y: 0,
            w: 320,
            h: 212,
        }
    );

    assert_eq!(UiTheme::Classic.toggle(), UiTheme::Rangefinder);
    assert_eq!(UiTheme::Rangefinder.toggle(), UiTheme::Classic);
    assert_eq!(UiTheme::Classic.name(), "Classic");
    assert_eq!(UiTheme::Rangefinder.name(), "Rangefinder");
    assert_eq!(UiTheme::Classic.to_string(), "Classic");
    assert_eq!(UiTheme::Rangefinder.to_string(), "Rangefinder");
}

#[test]
fn both_themes_render_distinct_non_blank_frames_for_every_state() {
    let dial = ShutterDial::try_from_bcd(4, DialOrientation::Normal).unwrap();
    let base = UiSnapshot {
        asa: Asa::Iso400,
        dial,
        frame_count: 42,
        battery_mv: 3820,
        battery_level: BatteryLevel::Normal,
        boot_step: 11,
        ..UiSnapshot::default()
    };

    let boot_snap = UiSnapshot {
        state: CameraState::Boot,
        ..base
    };
    let classic_boot = render_to_vec(UiTheme::Classic, &boot_snap);
    let rangefinder_boot = render_to_vec(UiTheme::Rangefinder, &boot_snap);
    assert!(count_non_black(&classic_boot) > 0, "classic boot is blank");
    assert!(
        count_non_black(&rangefinder_boot) > 0,
        "rangefinder boot is blank"
    );
    assert_ne!(classic_boot, rangefinder_boot);

    let no_card_snap = UiSnapshot {
        state: CameraState::NoCard,
        ..base
    };
    let classic_no_card = render_to_vec(UiTheme::Classic, &no_card_snap);
    let rangefinder_no_card = render_to_vec(UiTheme::Rangefinder, &no_card_snap);
    assert!(
        count_non_black(&classic_no_card) > 0,
        "classic no-card is blank"
    );
    assert!(
        count_non_black(&rangefinder_no_card) > 0,
        "rangefinder no-card is blank"
    );
    assert_ne!(classic_no_card, rangefinder_no_card);

    let live_snap = UiSnapshot {
        state: CameraState::LiveView,
        ..base
    };
    let classic_live = render_to_vec(UiTheme::Classic, &live_snap);
    let rangefinder_live = render_to_vec(UiTheme::Rangefinder, &live_snap);
    assert!(count_non_black(&classic_live) > 0, "classic live is blank");
    assert!(
        count_non_black(&rangefinder_live) > 0,
        "rangefinder live is blank"
    );
    assert_ne!(classic_live, rangefinder_live);

    let cap_snap = UiSnapshot {
        state: CameraState::Capturing,
        ..base
    };
    let classic_cap = render_to_vec(UiTheme::Classic, &cap_snap);
    let rangefinder_cap = render_to_vec(UiTheme::Rangefinder, &cap_snap);
    assert!(
        count_non_black(&classic_cap) > 0,
        "classic capturing is blank"
    );
    assert!(
        count_non_black(&rangefinder_cap) > 0,
        "rangefinder capturing is blank"
    );
    assert_ne!(classic_cap, rangefinder_cap);

    let lever_snap = UiSnapshot {
        state: CameraState::WaitAdvanceLever,
        ..base
    };
    let classic_lever = render_to_vec(UiTheme::Classic, &lever_snap);
    let rangefinder_lever = render_to_vec(UiTheme::Rangefinder, &lever_snap);
    assert!(
        count_non_black(&classic_lever) > 0,
        "classic advance lever is blank"
    );
    assert!(
        count_non_black(&rangefinder_lever) > 0,
        "rangefinder advance lever is blank"
    );
    assert_ne!(classic_lever, rangefinder_lever);

    let sleep_snap = UiSnapshot {
        state: CameraState::Sleep,
        ..base
    };
    let classic_sleep = render_to_vec(UiTheme::Classic, &sleep_snap);
    let rangefinder_sleep = render_to_vec(UiTheme::Rangefinder, &sleep_snap);
    assert_eq!(count_non_black(&classic_sleep), 0);
    assert_eq!(count_non_black(&rangefinder_sleep), 0);
}

#[test]
fn hud_overlay_preserves_live_camera_viewport_pixels() {
    let sentinel = 0x1A5Eu16;
    let snap = UiSnapshot {
        state: CameraState::LiveView,
        zoom_overlay_active: false,
        ..UiSnapshot::default()
    };

    // Classic: 320 x 210 viewport preserved untouched while bottom 30 px HUD renders.
    let classic_vp = viewport_rect(UiTheme::Classic);
    let mut classic_buf = vec![0u16; PIXEL_COUNT];
    let mut classic_canvas = SliceCanvas::new(&mut classic_buf);
    classic_canvas.fill_rect(
        classic_vp.x,
        classic_vp.y,
        classic_vp.w,
        classic_vp.h,
        sentinel,
    );
    render_hud_overlay(&mut classic_canvas, UiTheme::Classic, &snap);
    assert_eq!(
        count_color_in_rect(
            &classic_buf,
            classic_vp.x,
            classic_vp.y,
            classic_vp.w,
            classic_vp.h,
            sentinel
        ),
        usize::from(classic_vp.w) * usize::from(classic_vp.h)
    );
    assert!(count_color_in_rect(&classic_buf, 0, 210, 320, 30, GREEN) > 0);

    // Rangefinder: 320 x 212 viewport preserved untouched while hairline + 27 px bar render.
    let ind_vp = viewport_rect(UiTheme::Rangefinder);
    let mut ind_buf = vec![0u16; PIXEL_COUNT];
    let mut ind_canvas = SliceCanvas::new(&mut ind_buf);
    ind_canvas.fill_rect(ind_vp.x, ind_vp.y, ind_vp.w, ind_vp.h, sentinel);
    render_hud_overlay(&mut ind_canvas, UiTheme::Rangefinder, &snap);
    assert_eq!(
        count_color_in_rect(&ind_buf, ind_vp.x, ind_vp.y, ind_vp.w, ind_vp.h, sentinel),
        usize::from(ind_vp.w) * usize::from(ind_vp.h)
    );
    assert_eq!(count_color_in_rect(&ind_buf, 0, 212, 320, 1, HAIRLINE), 320);
    assert!(count_color_in_rect(&ind_buf, 0, 213, 320, 27, PURE_WHITE) > 0);

    // Rangefinder capturing pulses y=212 hairline to CRIMSON without clearing row y=211.
    let cap_snap = UiSnapshot {
        state: CameraState::Capturing,
        ..snap
    };
    let mut cap_canvas = SliceCanvas::new(&mut ind_buf);
    render_hud_overlay(&mut cap_canvas, UiTheme::Rangefinder, &cap_snap);
    assert_eq!(count_color_in_rect(&ind_buf, 0, 211, 320, 1, sentinel), 320);
    assert_eq!(count_color_in_rect(&ind_buf, 0, 212, 320, 1, CRIMSON), 320);
}

#[test]
fn rangefinder_boot_animation_fades_badge_then_subtitle_and_holds_peak() {
    let step_0 = render_to_vec(
        UiTheme::Rangefinder,
        &UiSnapshot {
            state: CameraState::Boot,
            boot_step: 0,
            ..UiSnapshot::default()
        },
    );
    assert_eq!(
        count_non_black(&step_0),
        0,
        "boot_step 0 starts from pure jet black"
    );

    let step_2 = render_to_vec(
        UiTheme::Rangefinder,
        &UiSnapshot {
            state: CameraState::Boot,
            boot_step: 2,
            ..UiSnapshot::default()
        },
    );
    assert_ne!(
        pixel_at(&step_2, 160, 80),
        JET_BLACK,
        "boot_step 2 should begin revealing the crimson badge"
    );
    assert_eq!(
        count_non_black_in_rect(&step_2, 100, 144, 120, 14),
        0,
        "subtitle must stay hidden before boot_step 4"
    );

    let step_11 = render_to_vec(
        UiTheme::Rangefinder,
        &UiSnapshot {
            state: CameraState::Boot,
            boot_step: 11,
            ..UiSnapshot::default()
        },
    );
    assert_eq!(
        pixel_at(&step_11, 160, 80),
        CRIMSON,
        "boot_step 11 should display full-intensity CRIMSON badge"
    );
    assert!(
        count_color_in_rect(&step_11, 142, 92, 36, 22, PURE_WHITE) > 40,
        "boot_step 11 should render crisp white C3 emblem inside the circle"
    );
    assert!(
        count_aa_ramp_in_rect(&step_11, 115, 145, 90, 12, JET_BLACK, SILVER) > 40,
        "boot_step 11 should render tracked silver C 3 MARK I subtitle"
    );
    assert_eq!(
        count_non_black_in_rect(&step_11, 0, 175, 320, 65),
        0,
        "boot screen must remain free of progress bars and bottom telemetry clutter"
    );

    let step_15 = render_to_vec(
        UiTheme::Rangefinder,
        &UiSnapshot {
            state: CameraState::Boot,
            boot_step: 15,
            ..UiSnapshot::default()
        },
    );
    let settle_px = pixel_at(&step_15, 160, 80);
    assert_ne!(settle_px, JET_BLACK);
    assert_ne!(
        settle_px, CRIMSON,
        "boot_step 15 should gently dim below peak CRIMSON"
    );
}

#[test]
fn rangefinder_zoom_slot_is_blank_in_1x_and_crimson_in_4x() {
    let snap_1x = UiSnapshot {
        state: CameraState::LiveView,
        zoom: ZoomMode::Normal1x,
        ..UiSnapshot::default()
    };
    let pixels_1x = render_to_vec(UiTheme::Rangefinder, &snap_1x);
    assert_eq!(
        count_non_black_in_rect(&pixels_1x, 184, 219, 26, 15),
        0,
        "1X mode must leave the 4X pill slot as clean jet-black negative space"
    );
    assert!(
        count_aa_ramp_in_rect(&pixels_1x, 144, 222, 26, 11, JET_BLACK, MUTED) > 30,
        "LiveView should render muted DNG label at x=144"
    );

    let snap_4x = UiSnapshot {
        state: CameraState::LiveView,
        zoom: ZoomMode::Digital4x,
        ..snap_1x
    };
    let pixels_4x = render_to_vec(UiTheme::Rangefinder, &snap_4x);
    let red_px = count_color_in_rect(&pixels_4x, 184, 219, 26, 15, CRIMSON);
    let white_px = count_aa_ramp_in_rect(&pixels_4x, 184, 219, 26, 15, CRIMSON, PURE_WHITE);
    assert!(
        red_px > 200,
        "4X pill should be filled with CRIMSON, got {red_px}"
    );
    assert!(
        white_px > 20,
        "4X pill should render crisp PURE_WHITE '4X' glyphs, got {white_px}"
    );

    // Capturing mode switches center slot to smooth AA crimson dot + PURE_WHITE "RAW".
    let snap_cap = UiSnapshot {
        state: CameraState::Capturing,
        zoom: ZoomMode::Normal1x,
        ..snap_1x
    };
    let pixels_cap = render_to_vec(UiTheme::Rangefinder, &snap_cap);
    assert!(
        count_color_in_rect(&pixels_cap, 144, 223, 7, 7, CRIMSON) > 12,
        "Capturing mode should draw an AA crimson dot"
    );
    assert!(
        count_aa_ramp_in_rect(&pixels_cap, 155, 222, 26, 11, JET_BLACK, PURE_WHITE) > 30,
        "Capturing mode should draw PURE_WHITE 'RAW' label"
    );
}

#[test]
fn rangefinder_battery_shows_continuous_soc_fill_and_warning_colors() {
    // 3820 mV -> 67% SoC (11 px of 16 px interior filled in PURE_WHITE, SILVER shell & "67%").
    let normal = render_to_vec(
        UiTheme::Rangefinder,
        &UiSnapshot {
            state: CameraState::LiveView,
            battery_mv: 3820,
            battery_level: BatteryLevel::Normal,
            ..UiSnapshot::default()
        },
    );
    assert!(
        count_color_in_rect(&normal, 260, 224, 16, 6, PURE_WHITE) >= 50,
        "Normal 67% battery should draw proportional white interior charge bar"
    );
    assert_eq!(
        count_color_in_rect(&normal, 273, 224, 3, 6, JET_BLACK),
        18,
        "Normal 67% battery should leave right interior cavity unfilled"
    );
    assert!(
        count_aa_ramp_in_rect(&normal, 284, 222, 26, 11, JET_BLACK, SILVER) > 25,
        "Normal battery should render percentage in SILVER"
    );
    assert_eq!(
        count_color_in_rect(&normal, 258, 220, 56, 14, WARN_AMBER),
        0
    );
    assert_eq!(count_color_in_rect(&normal, 258, 220, 56, 14, CRIMSON), 0);

    // 3520 mV -> 10% SoC (<= 15% turns CRIMSON even before Low threshold).
    let low_soc = render_to_vec(
        UiTheme::Rangefinder,
        &UiSnapshot {
            state: CameraState::LiveView,
            battery_mv: 3520,
            battery_level: BatteryLevel::Normal,
            ..UiSnapshot::default()
        },
    );
    assert!(
        count_aa_ramp_in_rect(&low_soc, 284, 222, 26, 11, JET_BLACK, CRIMSON) > 25,
        "Battery at <= 15% SoC must highlight in CRIMSON"
    );

    // 3340 mV -> BatteryLevel::Low renders WARN_AMBER.
    let low = render_to_vec(
        UiTheme::Rangefinder,
        &UiSnapshot {
            state: CameraState::LiveView,
            battery_mv: 3340,
            battery_level: BatteryLevel::Low,
            ..UiSnapshot::default()
        },
    );
    assert!(
        count_color_in_rect(&low, 258, 222, 22, 10, WARN_AMBER) > 20,
        "Low battery shell/fill must draw in WARN_AMBER"
    );
    assert!(
        count_aa_ramp_in_rect(&low, 284, 222, 26, 11, JET_BLACK, WARN_AMBER) > 20,
        "Low battery percentage must draw in WARN_AMBER"
    );
    assert_eq!(count_color_in_rect(&low, 258, 220, 56, 14, CRIMSON), 0);

    // 3200 mV -> BatteryLevel::Critical renders CRIMSON shell + empty interior.
    let critical = render_to_vec(
        UiTheme::Rangefinder,
        &UiSnapshot {
            state: CameraState::LiveView,
            battery_mv: 3200,
            battery_level: BatteryLevel::Critical,
            ..UiSnapshot::default()
        },
    );
    assert!(
        count_color_in_rect(&critical, 258, 222, 22, 10, CRIMSON) > 20,
        "Critical battery shell must turn CRIMSON"
    );
    assert_eq!(
        count_color_in_rect(&critical, 260, 224, 16, 6, JET_BLACK),
        96,
        "Critical battery interior must be empty"
    );
    assert!(
        count_aa_ramp_in_rect(&critical, 284, 222, 26, 11, JET_BLACK, CRIMSON) > 20,
        "Critical battery percentage must turn CRIMSON"
    );
}

#[test]
fn classic_no_card_draws_banner_red_and_warning_text() {
    let pixels = render_to_vec(
        UiTheme::Classic,
        &UiSnapshot {
            state: CameraState::NoCard,
            ..UiSnapshot::default()
        },
    );

    let red_fill = count_color_in_rect(&pixels, 78, 35, 163, 31, BANNER_RED);
    let banner_text = count_color_in_rect(&pixels, 78, 35, 163, 31, WHITE);
    assert!(red_fill > 3000, "expected BANNER_RED fill, got {red_fill}");
    assert!(
        banner_text > 100,
        "expected white FBI WARNING text inside banner, got {banner_text}"
    );
    assert_eq!(red_fill + banner_text, 163 * 31);
    assert!(
        count_color_in_rect(&pixels, 70, 160, 180, 30, WHITE) > 400,
        "expected 2x scaled NO_SD_CARD headline in white"
    );
}

#[test]
fn classic_boot_zoom_and_lever_overlays_render_at_expected_regions() {
    let boot_step_0 = render_to_vec(
        UiTheme::Classic,
        &UiSnapshot {
            state: CameraState::Boot,
            boot_step: 0,
            frame_count: 17,
            ..UiSnapshot::default()
        },
    );
    assert!(count_color_in_rect(&boot_step_0, 5, 0, 120, 20, GREEN) > 0);
    assert_eq!(count_color_in_rect(&boot_step_0, 205, 185, 95, 20, RED), 0);

    let boot_step_9 = render_to_vec(
        UiTheme::Classic,
        &UiSnapshot {
            state: CameraState::Boot,
            boot_step: 9,
            frame_count: 17,
            ..UiSnapshot::default()
        },
    );
    assert!(count_color_in_rect(&boot_step_9, 5, 185, 80, 16, GREEN) > 0);
    assert!(count_color_in_rect(&boot_step_9, 205, 185, 95, 20, RED) > 0);

    let zoom_4x = render_to_vec(
        UiTheme::Classic,
        &UiSnapshot {
            state: CameraState::LiveView,
            zoom: ZoomMode::Digital4x,
            zoom_overlay_active: true,
            ..UiSnapshot::default()
        },
    );
    assert_eq!(count_color_in_rect(&zoom_4x, 80, 60, 161, 1, WHITE), 161);
    assert!(count_color_in_rect(&zoom_4x, 85, 65, 24, 20, WHITE) > 0);

    let zoom_1x = render_to_vec(
        UiTheme::Classic,
        &UiSnapshot {
            state: CameraState::LiveView,
            zoom: ZoomMode::Normal1x,
            zoom_overlay_active: true,
            ..UiSnapshot::default()
        },
    );
    assert_eq!(count_color_in_rect(&zoom_1x, 5, 5, 311, 1, WHITE), 311);

    let capturing = render_to_vec(
        UiTheme::Classic,
        &UiSnapshot {
            state: CameraState::Capturing,
            ..UiSnapshot::default()
        },
    );
    assert!(count_color_in_rect(&capturing, 10, 75, 90, 20, RED) > 0);
    assert_eq!(count_color_in_rect(&capturing, 10, 100, 230, 20, RED), 0);

    let wait_lever = render_to_vec(
        UiTheme::Classic,
        &UiSnapshot {
            state: CameraState::WaitAdvanceLever,
            ..UiSnapshot::default()
        },
    );
    assert!(count_color_in_rect(&wait_lever, 10, 75, 90, 20, RED) > 0);
    assert!(count_color_in_rect(&wait_lever, 10, 100, 230, 20, RED) > 0);

    // Reversed dial silkscreen updates the [XX] BCD readout region.
    let dial = ShutterDial::try_from_bcd(4, DialOrientation::Normal).unwrap();
    let normal_dial = render_to_vec(
        UiTheme::Classic,
        &UiSnapshot {
            dial,
            dial_orientation: DialOrientation::Normal,
            ..UiSnapshot::default()
        },
    );
    let reversed_dial = render_to_vec(
        UiTheme::Classic,
        &UiSnapshot {
            dial,
            dial_orientation: DialOrientation::ReversedSilkscreen,
            ..UiSnapshot::default()
        },
    );
    assert_ne!(normal_dial, reversed_dial);
}

#[test]
fn rangefinder_overlays_and_no_card_match_palette_tokens() {
    let zoom_4x = render_to_vec(
        UiTheme::Rangefinder,
        &UiSnapshot {
            state: CameraState::LiveView,
            zoom: ZoomMode::Digital4x,
            zoom_overlay_active: true,
            ..UiSnapshot::default()
        },
    );
    assert_eq!(count_color_in_rect(&zoom_4x, 80, 53, 12, 1, CRIMSON), 12);
    assert_eq!(count_color_in_rect(&zoom_4x, 228, 158, 12, 1, CRIMSON), 12);
    assert!(count_aa_ramp_in_rect(&zoom_4x, 84, 57, 22, 13, PILL_BG, PURE_WHITE) > 20);

    let zoom_1x = render_to_vec(
        UiTheme::Rangefinder,
        &UiSnapshot {
            state: CameraState::LiveView,
            zoom: ZoomMode::Normal1x,
            zoom_overlay_active: true,
            ..UiSnapshot::default()
        },
    );
    assert_eq!(count_color_in_rect(&zoom_1x, 10, 10, 12, 1, PURE_WHITE), 12);
    assert!(count_aa_ramp_in_rect(&zoom_1x, 14, 14, 22, 13, PILL_BG, PURE_WHITE) > 20);

    // WaitAdvanceLever renders a rounded matte pill over live view while keeping corners transparent.
    let sentinel = 0x1A5Eu16;
    let mut lever_buf = vec![sentinel; PIXEL_COUNT];
    let mut lever_canvas = SliceCanvas::new(&mut lever_buf);
    render_hud_overlay(
        &mut lever_canvas,
        UiTheme::Rangefinder,
        &UiSnapshot {
            state: CameraState::WaitAdvanceLever,
            ..UiSnapshot::default()
        },
    );
    assert_eq!(
        pixel_at(&lever_buf, 74, 176),
        sentinel,
        "outer corner outside rounded lever pill must preserve live viewport pixels"
    );
    assert!(count_color_in_rect(&lever_buf, 74, 176, 172, 26, PILL_BG) > 2200);
    assert!(count_color_in_rect(&lever_buf, 74, 176, 172, 26, PILL_BORDER) > 250);
    assert!(count_color_in_rect(&lever_buf, 86, 185, 12, 9, CRIMSON) > 12);
    assert!(count_color_in_rect(&lever_buf, 100, 182, 135, 15, PURE_WHITE) > 60);

    // NoCard uses pure jet-black canvas, white SD outline + crimson dot, and keeps bottom battery.
    let no_card = render_to_vec(
        UiTheme::Rangefinder,
        &UiSnapshot {
            state: CameraState::NoCard,
            ..UiSnapshot::default()
        },
    );
    assert_eq!(
        pixel_at(&no_card, 60, 80),
        JET_BLACK,
        "NoCard canvas must stay pure jet black without a heavy card box"
    );
    assert!(count_color_in_rect(&no_card, 148, 66, 26, 32, PURE_WHITE) > 60);
    assert!(count_color_in_rect(&no_card, 167, 90, 9, 9, CRIMSON) > 12);
    assert!(count_color_in_rect(&no_card, 110, 114, 100, 15, PURE_WHITE) > 40);
    assert!(count_aa_ramp_in_rect(&no_card, 80, 136, 160, 14, JET_BLACK, SILVER) > 80);
    assert_eq!(count_color_in_rect(&no_card, 0, 212, 320, 1, HAIRLINE), 320);
    assert!(count_color_in_rect(&no_card, 258, 222, 54, 12, SILVER) > 10);
}

#[test]
fn apply_focus_peaking_row_highlights_sharp_edges_and_keeps_flat_regions() {
    // 1. Completely flat mid-gray region remains untouched.
    let flat = [0x8410u16; 8];
    let mut flat_out = [0u16; 8];
    apply_focus_peaking_row(&flat, &flat, &flat, &mut flat_out, 64);
    assert_eq!(flat_out, flat);

    // 2. Vertical black-to-white step between col 3 and col 4 highlights only edge pixels in CRIMSON.
    let step = [
        0x0000, 0x0000, 0x0000, 0x0000, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF,
    ];
    let mut step_out = [0u16; 8];
    apply_focus_peaking_row(&step, &step, &step, &mut step_out, 64);
    assert_eq!(
        step_out,
        [0x0000, 0x0000, 0x0000, CRIMSON, CRIMSON, 0xFFFF, 0xFFFF, 0xFFFF,]
    );

    // 3. Horizontal edge across rows highlights interior pixels while preserving borders.
    let dark = [0x0000u16; 6];
    let bright = [0xFFFFu16; 6];
    let mut horiz_out = [0u16; 6];
    apply_focus_peaking_row(&dark, &bright, &bright, &mut horiz_out, 128);
    assert_eq!(
        horiz_out,
        [0xFFFF, CRIMSON, CRIMSON, CRIMSON, CRIMSON, 0xFFFF]
    );

    // 4. Custom color variant highlights with caller-selected RGB565 color.
    let mut custom_out = [0u16; 6];
    apply_focus_peaking_row_color(&dark, &bright, &bright, &mut custom_out, 128, WARN_AMBER);
    assert_eq!(
        custom_out,
        [0xFFFF, WARN_AMBER, WARN_AMBER, WARN_AMBER, WARN_AMBER, 0xFFFF]
    );

    // 5. Short and empty slices never panic.
    let mut empty_out: [u16; 0] = [];
    apply_focus_peaking_row(&[], &[], &[], &mut empty_out, 64);

    let single = [0x1234u16];
    let mut single_out = [0u16; 1];
    apply_focus_peaking_row(&single, &single, &single, &mut single_out, 1);
    assert_eq!(single_out, [0x1234]);

    let pair = [0x0000u16, 0xFFFF];
    let mut pair_out = [0u16; 2];
    apply_focus_peaking_row(&pair, &pair, &pair, &mut pair_out, 1);
    assert_eq!(pair_out, [0x0000, 0xFFFF]);
}

#[test]
fn aa_font_blending_and_proportional_metrics_are_exact() {
    assert_eq!(blend_rgb565(JET_BLACK, CRIMSON, 0), JET_BLACK);
    assert_eq!(blend_rgb565(JET_BLACK, CRIMSON, 15), CRIMSON);
    assert_eq!(blend_rgb565(JET_BLACK, PURE_WHITE, 8), 0x8C51);

    assert_eq!(blend_rgb565_u8(JET_BLACK, CRIMSON, 0), JET_BLACK);
    assert_eq!(blend_rgb565_u8(JET_BLACK, CRIMSON, 255), CRIMSON);
    let mid = blend_rgb565_u8(JET_BLACK, CRIMSON, 128);
    assert_ne!(mid, JET_BLACK);
    assert_ne!(mid, CRIMSON);

    assert!(measure_text_width(&SANS_15, "1/8000") > measure_text_width(&SANS_15, "1/500"));
    assert!(measure_text_width(&SANS_11, "100%") > measure_text_width(&SANS_11, "78%"));
    assert!(measure_text_width(&SANS_22_BOLD, "C3") > 20);
}

#[test]
fn slice_canvas_and_framebuffer_clip_out_of_bounds_safely() {
    let mut short = vec![0u16; PIXEL_COUNT - 1];
    assert!(SliceCanvas::try_new(&mut short).is_none());

    let mut exact = vec![0u16; PIXEL_COUNT];
    let mut slice_canvas = SliceCanvas::try_new(&mut exact).unwrap();
    slice_canvas.draw_pixel(SCREEN_WIDTH, 0, WHITE);
    slice_canvas.draw_pixel(0, SCREEN_HEIGHT, WHITE);
    slice_canvas.fill_rect(318, 238, 10, 10, CRIMSON);
    assert_eq!(slice_canvas.pixel(319, 239), Some(CRIMSON));
    assert_eq!(slice_canvas.pixel(320, 239), None);

    let mut fb = Box::new(Framebuffer::new());
    fb.blit_rgb565(319, 239, 4, 4, &[WHITE; 16]);
    assert_eq!(fb.pixel(319, 239), Some(WHITE));
    assert_eq!(fb.pixel(318, 239), Some(BLACK));
}
