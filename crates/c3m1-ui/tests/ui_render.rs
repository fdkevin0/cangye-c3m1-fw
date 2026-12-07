//! Host integration tests verifying both C3M1 UI themes, 4-bit AA typography, canvas clipping, and focus peaking.

use core::fmt::Write as _;

use c3m1_core::{
    Asa, BatteryLevel as B, CameraState as S,
    DialOrientation::{Normal, ReversedSilkscreen},
    ShutterDial,
    ZoomMode::Digital4x,
};
use c3m1_ui::aa_font::{
    blend_rgb565, blend_rgb565_u8, measure_text_width, SANS_11, SANS_15, SANS_22_BOLD,
};
use c3m1_ui::palette::classic::{BANNER_RED, BLACK, GREEN, RED, WHITE};
use c3m1_ui::palette::rangefinder::{
    CRIMSON as CR, HAIRLINE, JET_BLACK as JB, MUTED, PILL_BG, PILL_BORDER, PURE_WHITE as PW,
    SILVER, WARN_AMBER as AMBER,
};
use c3m1_ui::text::{draw_text, MonoFontId, StackStr, TextStyle};
use c3m1_ui::{
    apply_focus_peaking_row, render_hud_overlay, render_screen, viewport_rect, Rgb565Canvas,
    SliceCanvas, UiSnapshot, UiTheme,
    UiTheme::{Classic as C, Rangefinder as R},
    ViewportRect, PIXEL_COUNT, SCREEN_HEIGHT, SCREEN_WIDTH,
};

fn render(theme: UiTheme, init: impl FnOnce(&mut UiSnapshot)) -> Vec<u16> {
    let mut snap = UiSnapshot::default();
    init(&mut snap);
    let mut px = vec![0u16; PIXEL_COUNT];
    render_screen(&mut SliceCanvas::new(&mut px), theme, &snap);
    px
}

fn count_in(px: &[u16], (x, y, w, h): (u16, u16, u16, u16), pred: impl Fn(u16) -> bool) -> usize {
    let stride = usize::from(SCREEN_WIDTH);
    let (x0, x1) = (usize::from(x), usize::from(x) + usize::from(w));
    let (y0, y1) = (usize::from(y), usize::from(y) + usize::from(h));
    px[y0 * stride..y1 * stride]
        .chunks_exact(stride)
        .flat_map(|row| &row[x0..x1])
        .filter(|&&p| pred(p))
        .count()
}

fn cnt(px: &[u16], r: (u16, u16, u16, u16), c: u16) -> usize {
    count_in(px, r, |p| p == c)
}
fn non_black(px: &[u16]) -> usize {
    px.iter().filter(|&&p| p != BLACK).count()
}
fn aa(px: &[u16], r: (u16, u16, u16, u16), bg: u16, fg: u16) -> usize {
    count_in(px, r, |p| (1..=15u8).any(|a| blend_rgb565(bg, fg, a) == p))
}
fn px_at(px: &[u16], x: u16, y: u16) -> u16 {
    px[usize::from(y) * usize::from(SCREEN_WIDTH) + usize::from(x)]
}

#[test]
fn viewport_rects_and_theme_toggles_match_spec() {
    assert_eq!((SCREEN_WIDTH, SCREEN_HEIGHT), (320, 240));
    assert_eq!(viewport_rect(C), ViewportRect::new(0, 0, 320, 210));
    assert_eq!(viewport_rect(R), ViewportRect::new(0, 0, 320, 212));
    assert_eq!((C.toggle(), R.toggle()), (R, C));
    assert_eq!((C.name(), R.name()), ("Classic", "Rangefinder"));
    assert_eq!(C.to_string(), "Classic");
    assert_eq!(R.to_string(), "Rangefinder");
}

#[test]
fn both_themes_render_distinct_non_blank_frames_for_every_state() {
    let base = UiSnapshot {
        asa: Asa::Iso400,
        dial: ShutterDial::try_from_bcd(4, Normal).unwrap(),
        frame_count: 42,
        ..UiSnapshot::default()
    };
    let check = |state| {
        let c = render(C, |s| (*s, s.state) = (base, state));
        let r = render(R, |s| (*s, s.state) = (base, state));
        assert!(non_black(&c) > 0 && non_black(&r) > 0 && c != r);
    };
    check(S::Boot);
    check(S::NoCard);
    check(S::LiveView);
    check(S::Capturing);
    check(S::WaitAdvanceLever);
    assert_eq!(non_black(&render(C, |s| s.state = S::Sleep)), 0);
    assert_eq!(non_black(&render(R, |s| s.state = S::Sleep)), 0);
}

#[test]
fn hud_overlay_preserves_live_camera_viewport_pixels() {
    let sentinel = 0x1A5Eu16;
    let snap = UiSnapshot::default();
    let check_vp = |theme| {
        let vp = viewport_rect(theme);
        let mut buf = vec![0u16; PIXEL_COUNT];
        let mut canvas = SliceCanvas::new(&mut buf);
        canvas.fill_rect(0, 0, vp.w, vp.h, sentinel);
        render_hud_overlay(&mut canvas, theme, &snap);
        let n = usize::from(vp.w) * usize::from(vp.h);
        assert_eq!(cnt(&buf, (0, 0, vp.w, vp.h), sentinel), n);
        buf
    };

    let c_buf = check_vp(C);
    assert!(cnt(&c_buf, (0, 210, 320, 30), GREEN) > 0);

    let mut r_buf = check_vp(R);
    assert_eq!(cnt(&r_buf, (0, 212, 320, 1), HAIRLINE), 320);
    assert!(cnt(&r_buf, (0, 213, 320, 27), PW) > 0);

    let cap = UiSnapshot {
        state: S::Capturing,
        ..snap
    };
    render_hud_overlay(&mut SliceCanvas::new(&mut r_buf), R, &cap);
    assert_eq!(cnt(&r_buf, (0, 211, 320, 1), sentinel), 320);
    assert_eq!(cnt(&r_buf, (0, 212, 320, 1), CR), 320);
}

#[test]
fn rangefinder_boot_animation_fades_badge_then_subtitle_and_holds_peak() {
    let boot = |step| render(R, |s| (s.state, s.boot_step) = (S::Boot, step));
    assert_eq!(non_black(&boot(0)), 0);

    let s2 = boot(2);
    assert_ne!(px_at(&s2, 160, 80), JB);
    assert_eq!(count_in(&s2, (100, 144, 120, 14), |p| p != BLACK), 0);

    let s11 = boot(11);
    assert_eq!(px_at(&s11, 160, 80), CR);
    assert!(cnt(&s11, (142, 92, 36, 22), PW) > 40 && aa(&s11, (115, 145, 90, 12), JB, SILVER) > 40);
    assert_eq!(count_in(&s11, (0, 175, 320, 65), |p| p != BLACK), 0);

    let settle = px_at(&boot(15), 160, 80);
    assert!(settle != JB && settle != CR);
}

#[test]
fn rangefinder_zoom_slot_is_blank_in_1x_and_crimson_in_4x() {
    let px1 = render(R, |_| {});
    assert_eq!(count_in(&px1, (184, 219, 26, 15), |p| p != BLACK), 0);
    assert!(aa(&px1, (144, 222, 26, 11), JB, MUTED) > 30);

    let px4 = render(R, |s| s.zoom = Digital4x);
    let slot = (184, 219, 26, 15);
    assert!(cnt(&px4, slot, CR) > 200 && aa(&px4, slot, CR, PW) > 20);

    let cap = render(R, |s| s.state = S::Capturing);
    assert!(cnt(&cap, (144, 223, 7, 7), CR) > 12 && aa(&cap, (155, 222, 26, 11), JB, PW) > 30);
}

#[test]
fn rangefinder_battery_shows_continuous_soc_fill_and_warning_colors() {
    let batt = |mv, lvl| render(R, |s| (s.battery_mv, s.battery_level) = (mv, lvl));
    let (r_bat, r_ico, r_pct) = ((258, 220, 56, 14), (258, 222, 22, 10), (284, 222, 26, 11));

    let norm = batt(3820, B::Normal);
    assert!(cnt(&norm, (260, 224, 16, 6), PW) >= 50 && cnt(&norm, (273, 224, 3, 6), JB) == 18);
    assert!(aa(&norm, r_pct, JB, SILVER) > 25);
    assert_eq!((cnt(&norm, r_bat, AMBER), cnt(&norm, r_bat, CR)), (0, 0));

    assert!(aa(&batt(3520, B::Normal), r_pct, JB, CR) > 25);

    let low = batt(3340, B::Low);
    assert!(cnt(&low, r_ico, AMBER) > 20 && aa(&low, r_pct, JB, AMBER) > 20);
    assert_eq!(cnt(&low, r_bat, CR), 0);

    let crit = batt(3200, B::Critical);
    assert!(cnt(&crit, r_ico, CR) > 20 && aa(&crit, r_pct, JB, CR) > 20);
    assert_eq!(cnt(&crit, (260, 224, 16, 6), JB), 96);
}

#[test]
fn classic_no_card_draws_banner_red_and_warning_text() {
    let px = render(C, |s| s.state = S::NoCard);
    let r = (78, 35, 163, 31);
    let (red, txt) = (cnt(&px, r, BANNER_RED), cnt(&px, r, WHITE));
    assert!(red > 3000 && txt > 100 && red + txt == 163 * 31);
    assert!(cnt(&px, (70, 160, 180, 30), WHITE) > 400);
}

#[test]
fn classic_boot_zoom_and_lever_overlays_render_at_expected_regions() {
    let boot = |step| {
        render(C, |s| {
            (s.state, s.boot_step, s.frame_count) = (S::Boot, step, 17);
        })
    };
    let (b0, b9) = (boot(0), boot(9));
    assert!(cnt(&b0, (5, 0, 120, 20), GREEN) > 0 && cnt(&b0, (205, 185, 95, 20), RED) == 0);
    assert!(cnt(&b9, (5, 185, 80, 16), GREEN) > 0 && cnt(&b9, (205, 185, 95, 20), RED) > 0);

    let z4 = render(C, |s| (s.zoom, s.zoom_overlay_active) = (Digital4x, true));
    assert!(cnt(&z4, (80, 60, 161, 1), WHITE) == 161 && cnt(&z4, (85, 65, 24, 20), WHITE) > 0);
    let z1 = render(C, |s| s.zoom_overlay_active = true);
    assert_eq!(cnt(&z1, (5, 5, 311, 1), WHITE), 311);

    let cap = render(C, |s| s.state = S::Capturing);
    assert!(cnt(&cap, (10, 75, 90, 20), RED) > 0 && cnt(&cap, (10, 100, 230, 20), RED) == 0);
    let lever = render(C, |s| s.state = S::WaitAdvanceLever);
    assert!(cnt(&lever, (10, 75, 90, 20), RED) > 0 && cnt(&lever, (10, 100, 230, 20), RED) > 0);

    let dial = ShutterDial::try_from_bcd(4, Normal).unwrap();
    let norm = render(C, |s| s.dial = dial);
    let rev = render(C, |s| {
        (s.dial, s.dial_orientation) = (dial, ReversedSilkscreen);
    });
    assert_ne!(norm, rev);
}

#[test]
fn rangefinder_overlays_and_no_card_match_palette_tokens() {
    let z4 = render(R, |s| (s.zoom, s.zoom_overlay_active) = (Digital4x, true));
    assert_eq!(
        (
            cnt(&z4, (80, 53, 12, 1), CR),
            cnt(&z4, (228, 158, 12, 1), CR)
        ),
        (12, 12)
    );
    assert!(aa(&z4, (84, 57, 22, 13), PILL_BG, PW) > 20);

    let z1 = render(R, |s| s.zoom_overlay_active = true);
    assert_eq!(cnt(&z1, (10, 10, 12, 1), PW), 12);
    assert!(aa(&z1, (14, 14, 22, 13), PILL_BG, PW) > 20);

    let sentinel = 0x1A5Eu16;
    let mut lever = vec![sentinel; PIXEL_COUNT];
    let snap = UiSnapshot {
        state: S::WaitAdvanceLever,
        ..UiSnapshot::default()
    };
    render_hud_overlay(&mut SliceCanvas::new(&mut lever), R, &snap);
    let pill = (74, 176, 172, 26);
    assert_eq!(px_at(&lever, 74, 176), sentinel);
    assert!(cnt(&lever, pill, PILL_BG) > 2200 && cnt(&lever, pill, PILL_BORDER) > 250);
    assert!(cnt(&lever, (86, 185, 12, 9), CR) > 12 && cnt(&lever, (100, 182, 135, 15), PW) > 60);

    let nc = render(R, |s| s.state = S::NoCard);
    assert_eq!(
        (px_at(&nc, 60, 80), cnt(&nc, (0, 212, 320, 1), HAIRLINE)),
        (JB, 320)
    );
    assert!(cnt(&nc, (148, 66, 26, 32), PW) > 60 && cnt(&nc, (167, 90, 9, 9), CR) > 12);
    assert!(cnt(&nc, (110, 114, 100, 15), PW) > 40 && aa(&nc, (80, 136, 160, 14), JB, SILVER) > 80);
    assert!(cnt(&nc, (258, 222, 54, 12), SILVER) > 10);
}

#[test]
fn apply_focus_peaking_row_highlights_sharp_edges_and_keeps_flat_regions() {
    let (flat, mut out8) = ([0x8410u16; 8], [0u16; 8]);
    apply_focus_peaking_row(&flat, &flat, &flat, &mut out8, 64);
    assert_eq!(out8, flat);

    let step = [0, 0, 0, 0, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF];
    apply_focus_peaking_row(&step, &step, &step, &mut out8, 64);
    assert_eq!(out8, [0, 0, 0, CR, CR, 0xFFFF, 0xFFFF, 0xFFFF]);

    let (dark, bright, mut out6) = ([0u16; 6], [0xFFFFu16; 6], [0u16; 6]);
    apply_focus_peaking_row(&dark, &bright, &bright, &mut out6, 128);
    assert_eq!(out6, [0xFFFF, CR, CR, CR, CR, 0xFFFF]);

    let (mut empty, mut one, mut two) = ([0u16; 0], [0u16; 1], [0u16; 2]);
    apply_focus_peaking_row(&[], &[], &[], &mut empty, 64);
    apply_focus_peaking_row(&[0x1234], &[0x1234], &[0x1234], &mut one, 1);
    apply_focus_peaking_row(&[0, 0xFFFF], &[0, 0xFFFF], &[0, 0xFFFF], &mut two, 1);
    assert_eq!((one, two), ([0x1234], [0, 0xFFFF]));
}

#[test]
fn aa_font_blending_and_proportional_metrics_are_exact() {
    assert_eq!([0, 15].map(|a| blend_rgb565(JB, CR, a)), [JB, CR]);
    assert_eq!(blend_rgb565(JB, PW, 8), 0x8C51);
    assert_eq!([0, 255].map(|a| blend_rgb565_u8(JB, CR, a)), [JB, CR]);
    let mid = blend_rgb565_u8(JB, CR, 128);
    assert!(mid != JB && mid != CR);

    assert!(measure_text_width(&SANS_15, "1/8000") > measure_text_width(&SANS_15, "1/500"));
    assert!(measure_text_width(&SANS_11, "100%") > measure_text_width(&SANS_11, "78%"));
    assert!(measure_text_width(&SANS_22_BOLD, "C3") > 20);
    assert!(SANS_11.glyph('A').is_some());
    assert!(SANS_22_BOLD.glyph('a').is_none() && SANS_15.glyph('é').is_none());
}

#[test]
fn slice_canvas_clips_and_public_text_api_renders() {
    let mut px = vec![0u16; PIXEL_COUNT];
    let mut canvas = SliceCanvas::new(&mut px);
    canvas.draw_pixel(SCREEN_WIDTH, 0, WHITE);
    canvas.draw_pixel(0, SCREEN_HEIGHT, WHITE);
    canvas.fill_rect(318, 238, 10, 10, CR);
    assert_eq!(
        (canvas.pixel(319, 239), canvas.pixel(320, 239)),
        (Some(CR), None)
    );

    canvas.blit_rgb565(319, 239, 4, 4, &[WHITE; 16]);
    assert_eq!(
        (canvas.pixel(319, 239), canvas.pixel(318, 239)),
        (Some(WHITE), Some(CR))
    );

    let mut label = StackStr::<16>::new();
    let _ = write!(label, "OK:{}", 42);
    assert_eq!(label.as_str(), "OK:42");
    let style = TextStyle::new(MonoFontId::Font6x12, GREEN, Some(BLACK));
    draw_text(&mut canvas, 12, 10, label.as_str(), style);
    assert!(cnt(canvas.pixels(), (12, 10, 30, 12), GREEN) > 20);
}
