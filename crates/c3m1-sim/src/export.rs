//! Headless PNG/GIF screenshot exporter, side-by-side theme plate, and E2E DNG verifier.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use c3m1_core::{Asa, CameraAction, CameraEvent, CameraState, CaptureFilename, DNG_HEADER_SIZE};
use c3m1_ui::text::{draw_text, MonoFontId, TextStyle};
use c3m1_ui::{Rgb565Canvas, UiTheme, PIXEL_COUNT, SCREEN_HEIGHT, SCREEN_WIDTH};

use crate::camera::VirtualCamera;
use crate::scene::{rgb565_to_rgb888, rgb888_to_rgb565, SENSOR_HEIGHT, SENSOR_WIDTH};
use crate::SimError;

pub const DOC_SCALE: u32 = 2;
pub const DOC_PNG_WIDTH: u32 = (SCREEN_WIDTH as u32) * DOC_SCALE;
pub const DOC_PNG_HEIGHT: u32 = (SCREEN_HEIGHT as u32) * DOC_SCALE;

/// Summary returned by [`run_capture_e2e`] after verifying a read-back FAT16 DNG capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureE2eReport {
    pub filename: CaptureFilename,
    pub total_bytes: usize,
    pub output_path: PathBuf,
}

/// Renders all 13 `2x` documentation assets (11 theme PNGs, `rangefinder-boot.gif`,
/// and `theme-comparison.png`).
///
/// # Errors
/// Returns [`SimError`] if directory creation, simulation, or image encoding fails.
pub fn render_docs_assets(out_dir: &Path) -> Result<Vec<PathBuf>, SimError> {
    fs::create_dir_all(out_dir)?;
    let mut written = Vec::with_capacity(13);
    let classic = render_theme_suite(out_dir, UiTheme::Classic, &mut written)?;
    let rf = render_theme_suite(out_dir, UiTheme::Rangefinder, &mut written)?;
    let comparison = out_dir.join("theme-comparison.png");
    write_theme_comparison_png(&comparison, &classic, &rf)?;
    written.push(comparison);
    Ok(written)
}

fn render_theme_suite(
    out_dir: &Path,
    theme: UiTheme,
    written: &mut Vec<PathBuf>,
) -> Result<Vec<u16>, SimError> {
    let (prefix, boot_step) = match theme {
        UiTheme::Classic => ("classic", 9),
        UiTheme::Rangefinder => ("rangefinder", 11),
    };
    let save = |cam: &VirtualCamera, name: &str| -> Result<PathBuf, SimError> {
        let mut fb = vec![0u16; PIXEL_COUNT];
        cam.render_rgb565(&mut fb);
        export_rgb565_png(&fb, &out_dir.join(format!("{prefix}-{name}.png")))
    };

    let mut cam = VirtualCamera::new();
    (cam.theme, cam.frame_count, cam.boot_step) = (theme, 42, boot_step);
    written.push(save(&cam, "boot")?);
    if theme == UiTheme::Rangefinder {
        let gif = out_dir.join("rangefinder-boot.gif");
        write_rangefinder_boot_gif(&mut cam, &gif)?;
        written.push(gif);
    }

    let _ = cam.boot()?;
    cam.frame_count = 42;
    let mut live = vec![0u16; PIXEL_COUNT];
    cam.render_rgb565(&mut live);
    written.push(export_rgb565_png(
        &live,
        &out_dir.join(format!("{prefix}-live.png")),
    )?);
    if theme == UiTheme::Rangefinder {
        cam.focus_peaking = true;
        written.push(save(&cam, "peaking")?);
        cam.focus_peaking = false;
    }

    let _ = cam.fsm.handle_event(CameraEvent::IsoPressed);
    let _ = cam.set_dial_position(3)?;
    let _ = cam.toggle_zoom();
    written.push(save(&cam, "zoom4x")?);

    let _ = cam.toggle_zoom();
    cam.zoom_overlay_active = false;
    let _ = cam.set_dial_position(4)?;
    let _ = cam.capture_dng()?;
    cam.frame_count = 43;
    written.push(save(&cam, "lever")?);

    let _ = cam.toggle_card()?;
    written.push(save(&cam, "nocard")?);
    Ok(live)
}

/// Runs the headless E2E capture workflow and writes the verified FAT16 DNG to `out_path`.
///
/// # Errors
/// Returns [`SimError`] if any FSM transition, FAT16 round-trip, DNG check, or write fails.
pub fn run_capture_e2e(out_path: &Path) -> Result<CaptureE2eReport, SimError> {
    let check = |ok: bool, msg: &'static str| ok.then_some(()).ok_or(SimError::InvalidState(msg));
    let mut cam = VirtualCamera::new();
    check(cam.fsm.state() == CameraState::Boot, "expected Boot")?;
    let booted = matches!(cam.boot()?, CameraAction::StartLiveView { .. });
    check(
        booted && cam.fsm.state() == CameraState::LiveView,
        "boot failed",
    )?;

    let _ = cam.fsm.handle_event(CameraEvent::IsoPressed);
    let _ = cam.fsm.handle_event(CameraEvent::IsoPressed);
    let _ = cam.set_dial_position(5)?;
    check(
        cam.fsm.asa() == Asa::Iso400 && cam.fsm.dial().position() == 5,
        "exposure setup",
    )?;

    let rec = cam.capture_dng()?;
    if rec.filename.as_str() != "C3_00001.DNG" {
        return Err(SimError::DngVerification(format!("got {}", rec.filename)));
    }
    check(
        cam.fsm.state() == CameraState::WaitAdvanceLever,
        "expected WaitAdvanceLever",
    )?;
    let resumed = matches!(
        cam.fsm.handle_event(CameraEvent::AdvanceLeverPulled),
        CameraAction::StartLiveView { .. }
    );
    check(
        resumed && cam.fsm.state() == CameraState::LiveView,
        "lever failed",
    )?;

    let bytes = cam.read_root_file(rec.filename.as_str())?;
    verify_dng_bytes(&bytes, &rec.header, &rec.raw_payload)?;
    if let Some(dir) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    fs::write(out_path, &bytes)?;
    Ok(CaptureE2eReport {
        filename: rec.filename,
        total_bytes: bytes.len(),
        output_path: out_path.to_path_buf(),
    })
}

/// Encodes a `320 x 240` RGB565 frame as a `2x` nearest-neighbor (`640 x 480`) RGB8 PNG.
///
/// # Panics
/// Panics if `pixels_320x240.len() < PIXEL_COUNT`.
///
/// # Errors
/// Returns [`SimError::Io`] or [`SimError::Png`] on file or encoder failure.
pub fn export_rgb565_png(pixels_320x240: &[u16], path: &Path) -> Result<PathBuf, SimError> {
    assert!(
        pixels_320x240.len() >= PIXEL_COUNT,
        "fb too small: {}",
        pixels_320x240.len()
    );
    write_rgb8_png(
        path,
        DOC_PNG_WIDTH,
        DOC_PNG_HEIGHT,
        &upscale_rgb565_2x(pixels_320x240),
    )?;
    Ok(path.to_path_buf())
}

fn upscale_rgb565_2x(pixels: &[u16]) -> Vec<u8> {
    let (sw, sh) = (usize::from(SCREEN_WIDTH), usize::from(SCREEN_HEIGHT));
    let mut rgb8 = vec![0u8; sw * 2 * sh * 2 * 3];
    for sy in 0..sh {
        let (r0, r1) = ((sy * 2) * sw * 6, (sy * 2 + 1) * sw * 6);
        for sx in 0..sw {
            let [r, g, b] = rgb565_to_rgb888(pixels[sy * sw + sx]);
            let pair = [r, g, b, r, g, b];
            rgb8[r0 + sx * 6..r0 + sx * 6 + 6].copy_from_slice(&pair);
            rgb8[r1 + sx * 6..r1 + sx * 6 + 6].copy_from_slice(&pair);
        }
    }
    rgb8
}

fn write_theme_comparison_png(path: &Path, classic: &[u16], rf: &[u16]) -> Result<(), SimError> {
    const PAD: u16 = 16;
    const PW: usize = DOC_PNG_WIDTH as usize;
    const PH: usize = DOC_PNG_HEIGHT as usize;
    const RX: u16 = PAD + SCREEN_WIDTH * 2 + PAD;
    const PY: usize = (PAD + 28) as usize;
    const TW: usize = (RX as usize) + PW + (PAD as usize);
    const TH: usize = PY + PH + (PAD as usize);

    let mut plate = Rgb8Plate {
        w: TW,
        h: TH,
        pixels: [0x0D, 0x0E, 0x10].repeat(TW * TH),
    };
    for (x, src) in [(usize::from(PAD), classic), (usize::from(RX), rf)] {
        plate.fill_rgb(x - 1, PY - 1, PW + 2, PH + 2, [0x2B, 0x2F, 0x36]);
        let img = upscale_rgb565_2x(src);
        for row in 0..PH {
            let dst = ((PY + row) * TW + x) * 3;
            plate.pixels[dst..dst + PW * 3].copy_from_slice(&img[row * PW * 3..(row + 1) * PW * 3]);
        }
    }

    let title = TextStyle::new(
        MonoFontId::Font8x13Bold,
        rgb888_to_rgb565(0xF0, 0xEE, 0xEA),
        None,
    );
    let sub = TextStyle::new(
        MonoFontId::Font6x12,
        rgb888_to_rgb565(0x88, 0x8C, 0x94),
        None,
    );
    plate.fill_rgb(
        usize::from(RX),
        usize::from(PAD + 7),
        6,
        6,
        [0xE2, 0x06, 0x13],
    );
    for (x, y, text, style) in [
        (PAD, PAD + 4, "CLASSIC", title),
        (PAD + 68, PAD + 5, "Official 320x240 production HUD", sub),
        (RX + 12, PAD + 4, "RANGEFINDER", title),
        (
            RX + 112,
            PAD + 5,
            "Minimal 4-bit AA rangefinder instrument bar",
            sub,
        ),
    ] {
        draw_text(&mut plate, x, y, text, style);
    }
    let w = u32::try_from(TW).expect("plate width fits in u32");
    let h = u32::try_from(TH).expect("plate height fits in u32");
    write_rgb8_png(path, w, h, &plate.pixels)
}

fn write_rangefinder_boot_gif(cam: &mut VirtualCamera, path: &Path) -> Result<(), SimError> {
    let w = u16::try_from(DOC_PNG_WIDTH).expect("GIF width fits in u16");
    let h = u16::try_from(DOC_PNG_HEIGHT).expect("GIF height fits in u16");
    let mut enc = gif::Encoder::new(BufWriter::new(File::create(path)?), w, h, &[])?;
    enc.set_repeat(gif::Repeat::Infinite)?;

    let mut fb = vec![0u16; PIXEL_COUNT];
    let seq = [(0u8, 18u16)]
        .into_iter()
        .chain((1..=12).map(|s| (s, 6)))
        .chain([(13, 90), (14, 8), (15, 8), (0, 32)]);
    for (step, delay_cs) in seq {
        cam.boot_step = step;
        cam.render_rgb565(&mut fb);
        enc.write_frame(&build_exact_gif_frame(
            w,
            h,
            &upscale_rgb565_2x(&fb),
            delay_cs,
        ))?;
    }
    Ok(())
}

/// Builds a lossless indexed GIF frame when `rgb8` has <= 256 unique colors, else `NeuQuant`.
fn build_exact_gif_frame(w: u16, h: u16, rgb8: &[u8], delay_cs: u16) -> gif::Frame<'static> {
    let mut palette: Vec<[u8; 3]> = Vec::with_capacity(64);
    let mut indices = Vec::with_capacity(usize::from(w) * usize::from(h));
    let mut fits = true;
    #[expect(clippy::cast_possible_truncation, reason = "palette.len() <= 256")]
    for px in rgb8.chunks_exact(3) {
        let rgb = [px[0], px[1], px[2]];
        if let Some(pos) = palette.iter().position(|&c| c == rgb) {
            indices.push(pos as u8);
        } else if palette.len() < 256 {
            indices.push(palette.len() as u8);
            palette.push(rgb);
        } else {
            fits = false;
            break;
        }
    }
    let mut frame = if fits {
        let mut f = gif::Frame::from_indexed_pixels(w, h, indices, None);
        f.palette = Some(palette.into_iter().flatten().collect());
        f
    } else {
        gif::Frame::from_rgb_speed(w, h, rgb8, 10)
    };
    frame.delay = delay_cs;
    frame.dispose = gif::DisposalMethod::Keep;
    frame
}

fn write_rgb8_png(path: &Path, width: u32, height: u32, rgb8: &[u8]) -> Result<(), SimError> {
    let mut enc = png::Encoder::new(BufWriter::new(File::create(path)?), width, height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(rgb8)?;
    Ok(())
}

fn verify_dng_bytes(
    bytes: &[u8],
    expected_header: &[u8; DNG_HEADER_SIZE],
    expected_payload: &[u8],
) -> Result<(), SimError> {
    let expected_total = DNG_HEADER_SIZE + SENSOR_WIDTH * SENSOR_HEIGHT;
    if bytes.len() != expected_total {
        return Err(SimError::DngVerification(format!(
            "size {} != {expected_total}",
            bytes.len()
        )));
    }
    let (header, payload) = bytes.split_at(DNG_HEADER_SIZE);
    if &header[0..4] != b"II*\0" || header != expected_header {
        return Err(SimError::DngVerification("DNG header mismatch".into()));
    }
    if payload != expected_payload {
        return Err(SimError::DngVerification("RAW payload mismatch".into()));
    }
    Ok(())
}

struct Rgb8Plate {
    w: usize,
    h: usize,
    pixels: Vec<u8>,
}

impl Rgb8Plate {
    fn fill_rgb(&mut self, x: usize, y: usize, w: usize, h: usize, rgb: [u8; 3]) {
        for py in y..y.saturating_add(h).min(self.h) {
            let row = py * self.w;
            for px in x..x.saturating_add(w).min(self.w) {
                self.pixels[(row + px) * 3..(row + px) * 3 + 3].copy_from_slice(&rgb);
            }
        }
    }
}

impl Rgb565Canvas for Rgb8Plate {
    fn fill_rect(&mut self, x: u16, y: u16, w: u16, h: u16, color: u16) {
        let rgb = rgb565_to_rgb888(color);
        self.fill_rgb(x.into(), y.into(), w.into(), h.into(), rgb);
    }
    fn draw_pixel(&mut self, x: u16, y: u16, color: u16) {
        self.fill_rgb(x.into(), y.into(), 1, 1, rgb565_to_rgb888(color));
    }
}
