//! Optional interactive `minifb` desktop window (`--features window`).

use std::time::{Duration, Instant};

use c3m1_ui::{PIXEL_COUNT, SCREEN_HEIGHT, SCREEN_WIDTH};
use minifb::{Key, KeyRepeat, Window, WindowOptions};

use crate::camera::VirtualCamera;
use crate::error::SimError;
use crate::scene::rgb565_to_rgb888;

const WIN_W: usize = (SCREEN_WIDTH as usize) * 2;
const WIN_H: usize = (SCREEN_HEIGHT as usize) * 2;
const ZOOM_OVERLAY_DURATION: Duration = Duration::from_millis(300);

/// Launches an interactive `640 x 480` (`2x`) C3M1 simulator window.
///
/// Key bindings:
/// - `Space`: shutter capture (writes DNG to virtual FAT16 card)
/// - `I`: cycle ISO (`100 -> 200 -> 400 -> 800`)
/// - `Z`: toggle `1X`/`4X` digital zoom (300 ms overlay)
/// - `P`: toggle focus peaking
/// - `T`: toggle UI theme (`Classic` / `Rangefinder`)
/// - `A`: pull mechanical film-advance lever
/// - `Left` / `Right`: step shutter-speed dial (`0..=15`)
/// - `C`: toggle SD card insertion / removal
/// - `B`: cycle battery voltage presets
/// - `S`: sleep / wake
/// - `Esc`: quit
///
/// # Errors
///
/// Returns [`SimError::Window`] or [`SimError::Storage`] if the window or virtual SD fails.
pub fn run_interactive_window() -> Result<(), SimError> {
    let mut cam = VirtualCamera::new();
    let _ = cam.boot()?;

    let mut window = Window::new(
        "Cangye C3M1 Simulator — Space:Shoot I:ISO Z:4X P:Peak T:Theme A:Lever ←/→:Dial C:SD B:Bat S:Sleep",
        WIN_W,
        WIN_H,
        WindowOptions::default(),
    )
    .map_err(|err| SimError::Window(err.to_string()))?;
    window.set_target_fps(30);

    let mut fb_565 = vec![0u16; PIXEL_COUNT];
    let mut fb_xrgb = vec![0u32; WIN_W * WIN_H];
    let mut zoom_overlay_until: Option<Instant> = None;

    while window.is_open() && !window.is_key_down(Key::Escape) {
        if window.is_key_pressed(Key::Space, KeyRepeat::No) {
            if let Ok(rec) = cam.capture_dng() {
                eprintln!(
                    "captured {} ({} bytes)",
                    rec.filename,
                    rec.header.len() + rec.raw_payload.len()
                );
            }
        }
        if window.is_key_pressed(Key::I, KeyRepeat::No) {
            let _ = cam.press_iso();
        }
        if window.is_key_pressed(Key::Z, KeyRepeat::No) {
            let _ = cam.toggle_zoom();
            zoom_overlay_until = Some(Instant::now() + ZOOM_OVERLAY_DURATION);
        }
        if window.is_key_pressed(Key::P, KeyRepeat::No) {
            cam.toggle_focus_peaking();
        }
        if window.is_key_pressed(Key::T, KeyRepeat::No) {
            cam.toggle_theme();
        }
        if window.is_key_pressed(Key::A, KeyRepeat::No) {
            let _ = cam.pull_advance_lever();
        }
        if window.is_key_pressed(Key::Left, KeyRepeat::Yes) {
            let _ = cam.step_dial(-1);
        }
        if window.is_key_pressed(Key::Right, KeyRepeat::Yes) {
            let _ = cam.step_dial(1);
        }
        if window.is_key_pressed(Key::C, KeyRepeat::No) {
            let _ = cam.toggle_card();
        }
        if window.is_key_pressed(Key::B, KeyRepeat::No) {
            cam.cycle_battery();
        }
        if window.is_key_pressed(Key::S, KeyRepeat::No) {
            let _ = cam.toggle_sleep();
        }

        if let Some(deadline) = zoom_overlay_until {
            if Instant::now() >= deadline {
                cam.set_zoom_overlay(false);
                zoom_overlay_until = None;
            }
        }

        cam.render_rgb565(&mut fb_565);
        blit_565_to_xrgb_2x(&fb_565, &mut fb_xrgb);
        window
            .update_with_buffer(&fb_xrgb, WIN_W, WIN_H)
            .map_err(|err| SimError::Window(err.to_string()))?;
    }

    Ok(())
}

fn blit_565_to_xrgb_2x(src: &[u16], dst: &mut [u32]) {
    let src_w = usize::from(SCREEN_WIDTH);
    let src_h = usize::from(SCREEN_HEIGHT);
    for sy in 0..src_h {
        let row0 = (sy * 2) * WIN_W;
        let row1 = (sy * 2 + 1) * WIN_W;
        for sx in 0..src_w {
            let [r, g, b] = rgb565_to_rgb888(src[sy * src_w + sx]);
            let px = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
            let dx = sx * 2;
            dst[row0 + dx] = px;
            dst[row0 + dx + 1] = px;
            dst[row1 + dx] = px;
            dst[row1 + dx + 1] = px;
        }
    }
}
