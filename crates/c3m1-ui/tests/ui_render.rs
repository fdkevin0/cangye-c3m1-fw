//! Host integration tests verifying both C3M1 UI themes, canvas clipping, and focus peaking.

use c3m1_core::{Asa, BatteryLevel, CameraState, DialOrientation, ShutterDial, ZoomMode};
use c3m1_ui::palette::classic::{BANNER_RED, BLACK, GREEN, RED, WHITE};
use c3m1_ui::palette::industrial::{
    ALERT_RED, HAIRLINE, INK_WHITE, MATTE_BLACK, PANEL_SURFACE, SIGNAL_ORANGE, WARN_AMBER,
};
use c3m1_ui::{
    apply_focus_peaking_row, render_hud_overlay, render_screen, viewport_rect, Framebuffer,
    Rgb565Canvas, SliceCanvas, UiSnapshot, UiTheme, ViewportRect, PIXEL_COUNT, SCREEN_HEIGHT,
    SCREEN_WIDTH,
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
        viewport_rect(UiTheme::Industrial),
        ViewportRect {
            x: 0,
            y: 0,
            w: 320,
            h: 214,
        }
    );

    assert_eq!(UiTheme::Classic.toggle(), UiTheme::Industrial);
    assert_eq!(UiTheme::Industrial.toggle(), UiTheme::Classic);
    assert_eq!(UiTheme::Classic.name(), "Classic");
    assert_eq!(UiTheme::Industrial.name(), "Industrial");
    assert_eq!(UiTheme::Classic.to_string(), "Classic");
    assert_eq!(UiTheme::Industrial.to_string(), "Industrial");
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
        boot_step: 9,
        ..UiSnapshot::default()
    };

    let boot_snap = UiSnapshot {
        state: CameraState::Boot,
        ..base
    };
    let classic_boot = render_to_vec(UiTheme::Classic, &boot_snap);
    let industrial_boot = render_to_vec(UiTheme::Industrial, &boot_snap);
    assert!(count_non_black(&classic_boot) > 0, "classic boot is blank");
    assert!(
        count_non_black(&industrial_boot) > 0,
        "industrial boot is blank"
    );
    assert_ne!(classic_boot, industrial_boot);

    let no_card_snap = UiSnapshot {
        state: CameraState::NoCard,
        ..base
    };
    let classic_no_card = render_to_vec(UiTheme::Classic, &no_card_snap);
    let industrial_no_card = render_to_vec(UiTheme::Industrial, &no_card_snap);
    assert!(
        count_non_black(&classic_no_card) > 0,
        "classic no-card is blank"
    );
    assert!(
        count_non_black(&industrial_no_card) > 0,
        "industrial no-card is blank"
    );
    assert_ne!(classic_no_card, industrial_no_card);

    let live_snap = UiSnapshot {
        state: CameraState::LiveView,
        ..base
    };
    let classic_live = render_to_vec(UiTheme::Classic, &live_snap);
    let industrial_live = render_to_vec(UiTheme::Industrial, &live_snap);
    assert!(count_non_black(&classic_live) > 0, "classic live is blank");
    assert!(
        count_non_black(&industrial_live) > 0,
        "industrial live is blank"
    );
    assert_ne!(classic_live, industrial_live);

    let cap_snap = UiSnapshot {
        state: CameraState::Capturing,
        ..base
    };
    let classic_cap = render_to_vec(UiTheme::Classic, &cap_snap);
    let industrial_cap = render_to_vec(UiTheme::Industrial, &cap_snap);
    assert!(
        count_non_black(&classic_cap) > 0,
        "classic capturing is blank"
    );
    assert!(
        count_non_black(&industrial_cap) > 0,
        "industrial capturing is blank"
    );
    assert_ne!(classic_cap, industrial_cap);

    let lever_snap = UiSnapshot {
        state: CameraState::WaitAdvanceLever,
        ..base
    };
    let classic_lever = render_to_vec(UiTheme::Classic, &lever_snap);
    let industrial_lever = render_to_vec(UiTheme::Industrial, &lever_snap);
    assert!(
        count_non_black(&classic_lever) > 0,
        "classic advance lever is blank"
    );
    assert!(
        count_non_black(&industrial_lever) > 0,
        "industrial advance lever is blank"
    );
    assert_ne!(classic_lever, industrial_lever);

    let sleep_snap = UiSnapshot {
        state: CameraState::Sleep,
        ..base
    };
    let classic_sleep = render_to_vec(UiTheme::Classic, &sleep_snap);
    let industrial_sleep = render_to_vec(UiTheme::Industrial, &sleep_snap);
    assert_eq!(count_non_black(&classic_sleep), 0);
    assert_eq!(count_non_black(&industrial_sleep), 0);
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

    // Industrial: 320 x 214 viewport preserved untouched while hairline + 25 px bar render.
    let ind_vp = viewport_rect(UiTheme::Industrial);
    let mut ind_buf = vec![0u16; PIXEL_COUNT];
    let mut ind_canvas = SliceCanvas::new(&mut ind_buf);
    ind_canvas.fill_rect(ind_vp.x, ind_vp.y, ind_vp.w, ind_vp.h, sentinel);
    render_hud_overlay(&mut ind_canvas, UiTheme::Industrial, &snap);
    assert_eq!(
        count_color_in_rect(&ind_buf, ind_vp.x, ind_vp.y, ind_vp.w, ind_vp.h, sentinel),
        usize::from(ind_vp.w) * usize::from(ind_vp.h)
    );
    assert_eq!(count_color_in_rect(&ind_buf, 0, 214, 320, 1, HAIRLINE), 320);
    assert!(count_color_in_rect(&ind_buf, 0, 215, 320, 25, INK_WHITE) > 0);

    // Industrial capturing pulses y=214 hairline to SIGNAL_ORANGE without clearing row y=213.
    let cap_snap = UiSnapshot {
        state: CameraState::Capturing,
        ..snap
    };
    let mut cap_canvas = SliceCanvas::new(&mut ind_buf);
    render_hud_overlay(&mut cap_canvas, UiTheme::Industrial, &cap_snap);
    assert_eq!(count_color_in_rect(&ind_buf, 0, 213, 320, 1, sentinel), 320);
    assert_eq!(
        count_color_in_rect(&ind_buf, 0, 214, 320, 1, SIGNAL_ORANGE),
        320
    );
}

#[test]
fn industrial_zoom_slot_is_blank_in_1x_and_signal_orange_in_4x() {
    let snap_1x = UiSnapshot {
        state: CameraState::LiveView,
        zoom: ZoomMode::Normal1x,
        ..UiSnapshot::default()
    };
    let pixels_1x = render_to_vec(UiTheme::Industrial, &snap_1x);
    assert_eq!(
        count_non_black_in_rect(&pixels_1x, 148, 221, 24, 14),
        0,
        "1X mode must leave the 4X pill slot as clean matte-black negative space"
    );

    let snap_4x = UiSnapshot {
        state: CameraState::LiveView,
        zoom: ZoomMode::Digital4x,
        ..snap_1x
    };
    let pixels_4x = render_to_vec(UiTheme::Industrial, &snap_4x);
    let orange_px = count_color_in_rect(&pixels_4x, 148, 221, 24, 14, SIGNAL_ORANGE);
    let text_px = count_color_in_rect(&pixels_4x, 148, 221, 24, 14, MATTE_BLACK);
    assert!(
        orange_px > 200,
        "4X pill should be filled with SIGNAL_ORANGE, got {orange_px}"
    );
    assert!(
        text_px > 10,
        "4X pill should knock out '4X' glyph pixels in MATTE_BLACK, got {text_px}"
    );
    assert_eq!(orange_px + text_px, 24 * 14);

    // Capturing mode uses the same slot for a 6x6 SIGNAL_ORANGE dot + INK_WHITE "RAW".
    let snap_cap = UiSnapshot {
        state: CameraState::Capturing,
        zoom: ZoomMode::Normal1x,
        ..snap_1x
    };
    let pixels_cap = render_to_vec(UiTheme::Industrial, &snap_cap);
    assert_eq!(
        count_color_in_rect(&pixels_cap, 148, 224, 6, 6, SIGNAL_ORANGE),
        36
    );
    assert!(count_color_in_rect(&pixels_cap, 158, 222, 20, 12, INK_WHITE) > 0);
}

#[test]
fn industrial_hides_voltage_when_normal_and_highlights_low_and_critical() {
    let normal = render_to_vec(
        UiTheme::Industrial,
        &UiSnapshot {
            state: CameraState::LiveView,
            battery_mv: 3820,
            battery_level: BatteryLevel::Normal,
            ..UiSnapshot::default()
        },
    );
    assert_eq!(
        count_non_black_in_rect(&normal, 250, 222, 24, 12),
        0,
        "Normal battery must hide numeric voltage text"
    );
    // 3820 mV -> 3 lit segments (x=282, 288, 294) and 1 unlit segment (x=300).
    assert_eq!(count_color_in_rect(&normal, 282, 224, 4, 8, INK_WHITE), 32);
    assert_eq!(count_color_in_rect(&normal, 288, 224, 4, 8, INK_WHITE), 32);
    assert_eq!(count_color_in_rect(&normal, 294, 224, 4, 8, INK_WHITE), 32);
    assert_eq!(
        count_color_in_rect(&normal, 300, 224, 4, 8, MATTE_BLACK),
        32
    );

    let low = render_to_vec(
        UiTheme::Industrial,
        &UiSnapshot {
            state: CameraState::LiveView,
            battery_mv: 3340,
            battery_level: BatteryLevel::Low,
            ..UiSnapshot::default()
        },
    );
    assert!(
        count_color_in_rect(&low, 250, 222, 24, 12, WARN_AMBER) > 0,
        "Low battery must draw voltage text in WARN_AMBER"
    );
    assert_eq!(count_color_in_rect(&low, 250, 222, 24, 12, ALERT_RED), 0);
    assert_eq!(count_color_in_rect(&low, 282, 224, 4, 8, WARN_AMBER), 32);
    assert_eq!(count_color_in_rect(&low, 288, 224, 4, 8, MATTE_BLACK), 32);

    let critical = render_to_vec(
        UiTheme::Industrial,
        &UiSnapshot {
            state: CameraState::LiveView,
            battery_mv: 3200,
            battery_level: BatteryLevel::Critical,
            ..UiSnapshot::default()
        },
    );
    assert!(
        count_color_in_rect(&critical, 250, 222, 24, 12, ALERT_RED) > 0,
        "Critical battery must draw voltage text in ALERT_RED"
    );
    assert_eq!(
        count_color_in_rect(&critical, 280, 222, 26, 1, ALERT_RED),
        26,
        "Critical battery shell border must turn ALERT_RED"
    );
    assert_eq!(
        count_color_in_rect(&critical, 282, 224, 4, 8, MATTE_BLACK),
        32,
        "Critical battery shows 0 lit segments"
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
fn industrial_overlays_and_no_card_plate_match_palette_tokens() {
    let zoom_4x = render_to_vec(
        UiTheme::Industrial,
        &UiSnapshot {
            state: CameraState::LiveView,
            zoom: ZoomMode::Digital4x,
            zoom_overlay_active: true,
            ..UiSnapshot::default()
        },
    );
    assert_eq!(
        count_color_in_rect(&zoom_4x, 80, 56, 8, 1, SIGNAL_ORANGE),
        8
    );
    assert_eq!(
        count_color_in_rect(&zoom_4x, 232, 157, 8, 1, SIGNAL_ORANGE),
        8
    );

    let zoom_1x = render_to_vec(
        UiTheme::Industrial,
        &UiSnapshot {
            state: CameraState::LiveView,
            zoom: ZoomMode::Normal1x,
            zoom_overlay_active: true,
            ..UiSnapshot::default()
        },
    );
    assert_eq!(count_color_in_rect(&zoom_1x, 8, 8, 8, 1, INK_WHITE), 8);

    let wait_lever = render_to_vec(
        UiTheme::Industrial,
        &UiSnapshot {
            state: CameraState::WaitAdvanceLever,
            ..UiSnapshot::default()
        },
    );
    assert!(count_color_in_rect(&wait_lever, 64, 180, 192, 26, PANEL_SURFACE) > 2000);
    assert_eq!(
        count_color_in_rect(&wait_lever, 65, 181, 3, 24, SIGNAL_ORANGE),
        72
    );
    assert!(count_color_in_rect(&wait_lever, 82, 187, 110, 14, INK_WHITE) > 0);
    assert!(count_color_in_rect(&wait_lever, 236, 189, 7, 9, SIGNAL_ORANGE) > 0);

    let no_card = render_to_vec(
        UiTheme::Industrial,
        &UiSnapshot {
            state: CameraState::NoCard,
            ..UiSnapshot::default()
        },
    );
    assert_eq!(
        count_color_in_rect(&no_card, 57, 73, 206, 2, ALERT_RED),
        412
    );
    assert!(count_color_in_rect(&no_card, 72, 92, 14, 18, SIGNAL_ORANGE) > 40);
    assert!(count_color_in_rect(&no_card, 98, 95, 90, 14, INK_WHITE) > 0);
}

#[test]
fn apply_focus_peaking_row_highlights_sharp_edges_and_keeps_flat_regions() {
    // 1. Completely flat mid-gray region remains untouched.
    let flat = [0x8410u16; 8];
    let mut flat_out = [0u16; 8];
    apply_focus_peaking_row(&flat, &flat, &flat, &mut flat_out, 64);
    assert_eq!(flat_out, flat);

    // 2. Vertical black-to-white step between col 3 and col 4 highlights only edge pixels.
    let step = [
        0x0000, 0x0000, 0x0000, 0x0000, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF,
    ];
    let mut step_out = [0u16; 8];
    apply_focus_peaking_row(&step, &step, &step, &mut step_out, 64);
    assert_eq!(
        step_out,
        [
            0x0000,
            0x0000,
            0x0000,
            SIGNAL_ORANGE,
            SIGNAL_ORANGE,
            0xFFFF,
            0xFFFF,
            0xFFFF,
        ]
    );

    // 3. Horizontal edge across rows highlights interior pixels while preserving borders.
    let dark = [0x0000u16; 6];
    let bright = [0xFFFFu16; 6];
    let mut horiz_out = [0u16; 6];
    apply_focus_peaking_row(&dark, &bright, &bright, &mut horiz_out, 128);
    assert_eq!(
        horiz_out,
        [
            0xFFFF,
            SIGNAL_ORANGE,
            SIGNAL_ORANGE,
            SIGNAL_ORANGE,
            SIGNAL_ORANGE,
            0xFFFF,
        ]
    );

    // 4. Short and empty slices never panic.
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
fn slice_canvas_and_framebuffer_clip_out_of_bounds_safely() {
    let mut short = vec![0u16; PIXEL_COUNT - 1];
    assert!(SliceCanvas::try_new(&mut short).is_none());

    let mut exact = vec![0u16; PIXEL_COUNT];
    let mut slice_canvas = SliceCanvas::try_new(&mut exact).unwrap();
    slice_canvas.draw_pixel(SCREEN_WIDTH, 0, WHITE);
    slice_canvas.draw_pixel(0, SCREEN_HEIGHT, WHITE);
    slice_canvas.fill_rect(318, 238, 10, 10, SIGNAL_ORANGE);
    assert_eq!(slice_canvas.pixel(319, 239), Some(SIGNAL_ORANGE));
    assert_eq!(slice_canvas.pixel(320, 239), None);

    let mut fb = Box::new(Framebuffer::new());
    fb.blit_rgb565(319, 239, 4, 4, &[WHITE; 16]);
    assert_eq!(fb.pixel(319, 239), Some(WHITE));
    assert_eq!(fb.pixel(318, 239), Some(BLACK));
}
