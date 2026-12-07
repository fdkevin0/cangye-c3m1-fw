//! Optional interactive `minifb` desktop window (`--features window`).

use std::time::{Duration, Instant};

use c3m1_core::{CameraEvent, CameraState};
use c3m1_ui::{PIXEL_COUNT, SCREEN_HEIGHT, SCREEN_WIDTH};
use minifb::{Key, KeyRepeat, Window, WindowOptions};

use crate::camera::VirtualCamera;
use crate::scene::rgb565_to_rgb888;
use crate::SimError;

const WIN_W: usize = (SCREEN_WIDTH as usize) * 2;
const WIN_H: usize = (SCREEN_HEIGHT as usize) * 2;
const TITLE: &str =
    "Cangye C3M1 Simulator — Space:Shoot I:ISO Z:4X P:Peak T:Theme A:Lever ←/→:Dial C:SD B:Bat S:Sleep";

/// Launches an interactive `640 x 480` (`2x`) C3M1 simulator window.
///
/// # Errors
/// Returns [`SimError::Window`] or [`SimError::Storage`] if the window or virtual SD fails.
pub fn run_interactive_window() -> Result<(), SimError> {
    let mut cam = VirtualCamera::new();
    let _ = cam.boot()?;
    let mut win = Window::new(TITLE, WIN_W, WIN_H, WindowOptions::default())
        .map_err(|e| SimError::Window(e.to_string()))?;
    win.set_target_fps(30);

    let (mut fb_565, mut fb_xrgb) = (vec![0u16; PIXEL_COUNT], vec![0u32; WIN_W * WIN_H]);
    let mut zoom_until: Option<Instant> = None;

    while win.is_open() && !win.is_key_down(Key::Escape) {
        let hit = |k| win.is_key_pressed(k, KeyRepeat::No);
        if let Some(Ok(r)) = hit(Key::Space).then(|| cam.capture_dng()) {
            eprintln!(
                "captured {} ({} B)",
                r.filename,
                r.header.len() + r.raw_payload.len()
            );
        }
        let sleep_ev = match cam.fsm.state() {
            CameraState::Sleep => CameraEvent::WakeTriggered,
            _ => CameraEvent::IdleTimeout,
        };
        for (k, ev) in [
            (Key::I, CameraEvent::IsoPressed),
            (Key::A, CameraEvent::AdvanceLeverPulled),
            (Key::S, sleep_ev),
        ] {
            if hit(k) {
                let _ = cam.fsm.handle_event(ev);
            }
        }
        for (k, d) in [(Key::Left, -1), (Key::Right, 1)] {
            if win.is_key_pressed(k, KeyRepeat::Yes) {
                let _ = cam.step_dial(d);
            }
        }
        if hit(Key::Z) {
            let _ = cam.toggle_zoom();
            zoom_until = Some(Instant::now() + Duration::from_millis(300));
        }
        cam.focus_peaking ^= hit(Key::P);
        if hit(Key::T) {
            cam.theme = cam.theme.toggle();
        }
        if hit(Key::C) {
            let _ = cam.toggle_card();
        }
        if hit(Key::B) {
            cam.cycle_battery();
        }
        if zoom_until.is_some_and(|t| Instant::now() >= t) {
            cam.zoom_overlay_active = false;
            zoom_until = None;
        }

        cam.render_rgb565(&mut fb_565);
        blit_565_to_xrgb_2x(&fb_565, &mut fb_xrgb);
        win.update_with_buffer(&fb_xrgb, WIN_W, WIN_H)
            .map_err(|e| SimError::Window(e.to_string()))?;
    }
    Ok(())
}

fn blit_565_to_xrgb_2x(src: &[u16], dst: &mut [u32]) {
    let (src_w, src_h) = (usize::from(SCREEN_WIDTH), usize::from(SCREEN_HEIGHT));
    for sy in 0..src_h {
        let (r0, r1) = ((sy * 2) * WIN_W, (sy * 2 + 1) * WIN_W);
        for sx in 0..src_w {
            let [r, g, b] = rgb565_to_rgb888(src[sy * src_w + sx]);
            let px = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
            dst[r0 + sx * 2..r0 + sx * 2 + 2].fill(px);
            dst[r1 + sx * 2..r1 + sx * 2 + 2].fill(px);
        }
    }
}
