//! Headless PNG/GIF screenshot exporter, side-by-side theme plate, and E2E DNG verifier.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use c3m1_core::{Asa, CameraAction, CameraState, CaptureFilename, DngConfig, DNG_HEADER_SIZE};
use c3m1_ui::{UiTheme, PIXEL_COUNT, SCREEN_HEIGHT, SCREEN_WIDTH};
use embedded_graphics::mono_font::ascii::{FONT_6X12, FONT_8X13_BOLD};
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::Rgb888;
use embedded_graphics::prelude::*;
use embedded_graphics::text::Text;

use crate::camera::VirtualCamera;
use crate::error::SimError;
use crate::scene::{rgb565_to_rgb888, SENSOR_HEIGHT, SENSOR_WIDTH};

/// Nearest-neighbor integer scale factor used for documentation screenshots (`320x240 -> 640x480`).
pub const DOC_SCALE: u32 = 2;

/// Width of each exported documentation screenshot (`640 px`).
pub const DOC_PNG_WIDTH: u32 = (SCREEN_WIDTH as u32) * DOC_SCALE;

/// Height of each exported documentation screenshot (`480 px`).
pub const DOC_PNG_HEIGHT: u32 = (SCREEN_HEIGHT as u32) * DOC_SCALE;

/// Summary returned by [`run_capture_e2e`] after verifying a read-back FAT16 DNG capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureE2eReport {
    /// Strict FAT 8.3 filename written to and read back from the virtual SD card.
    pub filename: CaptureFilename,
    /// Total verified DNG file size in bytes (`512 + 640 * 480 = 307_712`).
    pub total_bytes: usize,
    /// Path where the verified DNG file was written on the host filesystem.
    pub output_path: PathBuf,
}

/// Renders all 13 crisp `2x` documentation assets (11 theme PNGs, `rangefinder-boot.gif`,
/// and `theme-comparison.png`).
///
/// # Errors
///
/// Returns [`SimError::Io`], [`SimError::Png`], [`SimError::Gif`], or [`SimError::Storage`]
/// if creating directories, simulating camera transitions, or encoding any image fails.
pub fn render_docs_assets(out_dir: &Path) -> Result<Vec<PathBuf>, SimError> {
    fs::create_dir_all(out_dir)?;

    let mut written = Vec::with_capacity(13);
    let mut classic_live_buf = vec![0u16; PIXEL_COUNT];
    let mut rangefinder_live_buf = vec![0u16; PIXEL_COUNT];

    // 1. Classic theme sequence
    {
        let mut cam = VirtualCamera::new();
        cam.set_theme(UiTheme::Classic);
        cam.set_frame_count(42);
        cam.set_boot_step(9);
        written.push(export_camera_png(&cam, &out_dir.join("classic-boot.png"))?);

        let _ = cam.boot()?;
        cam.set_frame_count(42);
        cam.render_rgb565(&mut classic_live_buf);
        written.push(export_rgb565_png(
            &classic_live_buf,
            &out_dir.join("classic-live.png"),
        )?);

        let _ = cam.press_iso(); // ISO 200
        let _ = cam.set_dial_position(3)?; // 1/1000
        let _ = cam.toggle_zoom(); // Digital4x + transient zoom overlay
        written.push(export_camera_png(
            &cam,
            &out_dir.join("classic-zoom4x.png"),
        )?);

        // Return to 1x, shoot one frame, show WaitAdvanceLever overlay
        let _ = cam.toggle_zoom();
        cam.set_zoom_overlay(false);
        let _ = cam.set_dial_position(4)?; // 1/500
        let _ = cam.capture_dng()?;
        cam.set_frame_count(43);
        written.push(export_camera_png(&cam, &out_dir.join("classic-lever.png"))?);

        // Remove card -> FBI WARNING / NO_SD_CARD
        let _ = cam.toggle_card()?;
        written.push(export_camera_png(
            &cam,
            &out_dir.join("classic-nocard.png"),
        )?);
    }

    // 2. Rangefinder theme sequence (still PNGs + animated boot GIF)
    {
        let mut cam = VirtualCamera::new();
        cam.set_theme(UiTheme::Rangefinder);
        cam.set_frame_count(42);
        cam.set_boot_step(11);
        written.push(export_camera_png(
            &cam,
            &out_dir.join("rangefinder-boot.png"),
        )?);

        let gif_path = out_dir.join("rangefinder-boot.gif");
        write_rangefinder_boot_gif(&mut cam, &gif_path)?;
        written.push(gif_path);

        let _ = cam.boot()?;
        cam.set_frame_count(42);
        cam.render_rgb565(&mut rangefinder_live_buf);
        written.push(export_rgb565_png(
            &rangefinder_live_buf,
            &out_dir.join("rangefinder-live.png"),
        )?);

        // Focus peaking active over crisp architectural edges
        cam.set_focus_peaking(true);
        written.push(export_camera_png(
            &cam,
            &out_dir.join("rangefinder-peaking.png"),
        )?);
        cam.set_focus_peaking(false);

        // 4X digital zoom + optical rangefinder corner L-brackets
        let _ = cam.press_iso(); // ISO 200
        let _ = cam.set_dial_position(3)?; // 1/1000
        let _ = cam.toggle_zoom();
        written.push(export_camera_png(
            &cam,
            &out_dir.join("rangefinder-zoom4x.png"),
        )?);

        // Capture -> matte floating Advance film lever capsule
        let _ = cam.toggle_zoom();
        cam.set_zoom_overlay(false);
        let _ = cam.set_dial_position(4)?;
        let _ = cam.capture_dng()?;
        cam.set_frame_count(43);
        written.push(export_camera_png(
            &cam,
            &out_dir.join("rangefinder-lever.png"),
        )?);

        // Card removed -> clean recoverable No SD Card screen
        let _ = cam.toggle_card()?;
        written.push(export_camera_png(
            &cam,
            &out_dir.join("rangefinder-nocard.png"),
        )?);
    }

    // 3. Side-by-side comparison plate for README
    let comparison_path = out_dir.join("theme-comparison.png");
    write_theme_comparison_png(&comparison_path, &classic_live_buf, &rangefinder_live_buf)?;
    written.push(comparison_path);

    Ok(written)
}

/// Runs the full headless E2E capture workflow and writes the verified FAT16 DNG to `out_path`.
///
/// Sequence verified:
/// `Boot -> LiveView -> ISO 400 -> Dial 5 -> Shutter -> Capturing -> FAT16 write
/// (512 B DNG header + 640x480 8-bit BGGR RAW) -> WaitAdvanceLever -> Advance -> LiveView`.
///
/// # Errors
///
/// Returns [`SimError`] if any FSM transition, FAT16 write/read-back, TIFF/DNG tag
/// verification, or host output write fails.
pub fn run_capture_e2e(out_path: &Path) -> Result<CaptureE2eReport, SimError> {
    let mut cam = VirtualCamera::new();
    if cam.state() != CameraState::Boot {
        return Err(SimError::InvalidState("camera must start in Boot"));
    }

    let boot_action = cam.boot()?;
    if !matches!(boot_action, CameraAction::StartLiveView { .. })
        || cam.state() != CameraState::LiveView
    {
        return Err(SimError::InvalidState("boot did not enter LiveView"));
    }

    // Step ISO from 100 -> 200 -> 400.
    let _ = cam.press_iso();
    let _ = cam.press_iso();
    if cam.asa() != Asa::Iso400 {
        return Err(SimError::InvalidState("expected ISO 400 after two presses"));
    }

    // Move shutter dial to position 5 (1/300 s).
    let _ = cam.set_dial_position(5)?;
    if cam.dial().position() != 5 {
        return Err(SimError::InvalidState("expected shutter dial position 5"));
    }

    // Capture DNG into formatted in-memory FAT16 storage.
    let record = cam.capture_dng()?;
    if record.filename.as_str() != "C3_00001.DNG" {
        return Err(SimError::DngVerification(format!(
            "expected first capture C3_00001.DNG, got {}",
            record.filename
        )));
    }
    if cam.state() != CameraState::WaitAdvanceLever {
        return Err(SimError::InvalidState(
            "camera did not enter WaitAdvanceLever after capture",
        ));
    }

    // Pull film-advance lever -> back to LiveView.
    let lever_action = cam.pull_advance_lever();
    if !matches!(lever_action, CameraAction::StartLiveView { .. })
        || cam.state() != CameraState::LiveView
    {
        return Err(SimError::InvalidState(
            "advance lever did not return camera to LiveView",
        ));
    }

    // Read C3_00001.DNG back directly from the FAT16 image and verify every byte and tag.
    let read_back = cam.read_root_file(record.filename.as_str())?;
    verify_dng_bytes(&read_back, &record.header, &record.raw_payload)?;

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(out_path, &read_back)?;

    Ok(CaptureE2eReport {
        filename: record.filename,
        total_bytes: read_back.len(),
        output_path: out_path.to_path_buf(),
    })
}

/// Encodes a `320 x 240` RGB565 frame as a crisp `2x` nearest-neighbor (`640 x 480`) RGB8 PNG.
///
/// # Panics
///
/// Panics if `pixels_320x240.len() < PIXEL_COUNT`.
///
/// # Errors
///
/// Returns [`SimError::Io`] or [`SimError::Png`] on file or encoder failure.
pub fn export_rgb565_png(pixels_320x240: &[u16], path: &Path) -> Result<PathBuf, SimError> {
    assert!(
        pixels_320x240.len() >= PIXEL_COUNT,
        "RGB565 buffer too small: {} < {PIXEL_COUNT}",
        pixels_320x240.len()
    );

    let rgb8 = upscale_rgb565_2x(pixels_320x240);
    write_rgb8_png(path, DOC_PNG_WIDTH, DOC_PNG_HEIGHT, &rgb8)?;
    Ok(path.to_path_buf())
}

fn export_camera_png(cam: &VirtualCamera, path: &Path) -> Result<PathBuf, SimError> {
    let mut fb = vec![0u16; PIXEL_COUNT];
    cam.render_rgb565(&mut fb);
    export_rgb565_png(&fb, path)
}

fn upscale_rgb565_2x(pixels_320x240: &[u16]) -> Vec<u8> {
    let src_w = usize::from(SCREEN_WIDTH);
    let src_h = usize::from(SCREEN_HEIGHT);
    let dst_w = src_w * 2;
    let dst_h = src_h * 2;
    let mut rgb8 = vec![0u8; dst_w * dst_h * 3];

    for sy in 0..src_h {
        let dst_row_0 = (sy * 2) * dst_w * 3;
        let dst_row_1 = (sy * 2 + 1) * dst_w * 3;
        for sx in 0..src_w {
            let [r, g, b] = rgb565_to_rgb888(pixels_320x240[sy * src_w + sx]);
            let col_off = sx * 2 * 3;
            for base in [dst_row_0 + col_off, dst_row_1 + col_off] {
                rgb8[base] = r;
                rgb8[base + 1] = g;
                rgb8[base + 2] = b;
                rgb8[base + 3] = r;
                rgb8[base + 4] = g;
                rgb8[base + 5] = b;
            }
        }
    }

    rgb8
}

/// Builds a side-by-side comparison PNG with a crisp 16 px dark matte frame and subtle labels.
fn write_theme_comparison_png(
    path: &Path,
    classic_320x240: &[u16],
    rangefinder_320x240: &[u16],
) -> Result<(), SimError> {
    const PAD: usize = 16;
    const GAP: usize = 16;
    const HEADER_H: usize = 28;
    const PANEL_W: usize = DOC_PNG_WIDTH as usize;
    const PANEL_H: usize = DOC_PNG_HEIGHT as usize;
    const TOTAL_W: usize = PAD + PANEL_W + GAP + PANEL_W + PAD;
    const TOTAL_H: usize = PAD + HEADER_H + PANEL_H + PAD;

    let mut canvas = Rgb8Canvas::new(TOTAL_W, TOTAL_H, [0x0D, 0x0E, 0x10]);

    let left_x = PAD;
    let right_x = PAD + PANEL_W + GAP;
    let panel_y = PAD + HEADER_H;

    // Subtle 1-px outer hairline framing around each 640x480 display panel.
    let border_color = [0x2B, 0x2F, 0x36];
    canvas.stroke_rect(
        left_x - 1,
        panel_y - 1,
        PANEL_W + 2,
        PANEL_H + 2,
        border_color,
    );
    canvas.stroke_rect(
        right_x - 1,
        panel_y - 1,
        PANEL_W + 2,
        PANEL_H + 2,
        border_color,
    );

    // Blit 2x upscaled Classic and Rangefinder displays.
    let classic_rgb = upscale_rgb565_2x(classic_320x240);
    let rangefinder_rgb = upscale_rgb565_2x(rangefinder_320x240);
    canvas.blit_rgb8(left_x, panel_y, PANEL_W, PANEL_H, &classic_rgb);
    canvas.blit_rgb8(right_x, panel_y, PANEL_W, PANEL_H, &rangefinder_rgb);

    // Minimal typography labels above each panel.
    let title_style = MonoTextStyle::new(&FONT_8X13_BOLD, Rgb888::new(0xF0, 0xEE, 0xEA));
    let sub_style = MonoTextStyle::new(&FONT_6X12, Rgb888::new(0x88, 0x8C, 0x94));

    let _ = Text::new(
        "CLASSIC",
        Point::new(to_i32(left_x), to_i32(PAD + 14)),
        title_style,
    )
    .draw(&mut canvas);
    let _ = Text::new(
        "Official 320x240 production HUD",
        Point::new(to_i32(left_x + 68), to_i32(PAD + 14)),
        sub_style,
    )
    .draw(&mut canvas);

    // Crimson accent swatch (`#E20613`) beside Rangefinder header.
    canvas.fill_rect(right_x, PAD + 7, 6, 6, [0xE2, 0x06, 0x13]);
    let _ = Text::new(
        "RANGEFINDER",
        Point::new(to_i32(right_x + 12), to_i32(PAD + 14)),
        title_style,
    )
    .draw(&mut canvas);
    let _ = Text::new(
        "Minimal 4-bit AA rangefinder instrument bar",
        Point::new(to_i32(right_x + 112), to_i32(PAD + 14)),
        sub_style,
    )
    .draw(&mut canvas);

    let w_u32 = u32::try_from(TOTAL_W).expect("comparison width fits in u32");
    let h_u32 = u32::try_from(TOTAL_H).expect("comparison height fits in u32");
    write_rgb8_png(path, w_u32, h_u32, &canvas.pixels)
}

/// Renders a smooth looping 2x (`640 x 480`) animated GIF of the 16-step `Rangefinder`
/// boot sequence (`boot_step = 0..=15`: crimson emblem fade-in -> subtitle -> hold -> fade).
fn write_rangefinder_boot_gif(cam: &mut VirtualCamera, path: &Path) -> Result<(), SimError> {
    let width = u16::try_from(DOC_PNG_WIDTH).expect("GIF width fits in u16");
    let height = u16::try_from(DOC_PNG_HEIGHT).expect("GIF height fits in u16");

    let file = File::create(path)?;
    let writer = BufWriter::new(file);
    let mut encoder = gif::Encoder::new(writer, width, height, &[])?;
    encoder.set_repeat(gif::Repeat::Infinite)?;

    let mut fb = vec![0u16; PIXEL_COUNT];
    // (boot_step, delay in 10 ms units): fade-in -> staggered subtitle -> hold -> gentle settle -> black pause.
    let sequence: [(u8, u16); 17] = [
        (0, 18),
        (1, 6),
        (2, 6),
        (3, 6),
        (4, 6),
        (5, 6),
        (6, 6),
        (7, 6),
        (8, 6),
        (9, 6),
        (10, 6),
        (11, 6),
        (12, 6),
        (13, 90),
        (14, 8),
        (15, 8),
        (0, 32),
    ];

    for (step, delay_cs) in sequence {
        cam.set_boot_step(step);
        cam.render_rgb565(&mut fb);
        let rgb8 = upscale_rgb565_2x(&fb);
        let frame = build_exact_gif_frame(width, height, &rgb8, delay_cs);
        encoder.write_frame(&frame)?;
    }

    Ok(())
}

/// Builds a lossless color-indexed GIF frame when `rgb8` has <= 256 unique colors
/// (exact for the anti-aliased `Rangefinder` boot emblem), falling back to `NeuQuant` otherwise.
fn build_exact_gif_frame(
    width: u16,
    height: u16,
    rgb8: &[u8],
    delay_cs: u16,
) -> gif::Frame<'static> {
    let pixel_count = usize::from(width) * usize::from(height);
    let mut palette_colors: Vec<[u8; 3]> = Vec::with_capacity(64);
    let mut indices: Vec<u8> = Vec::with_capacity(pixel_count);
    let mut fits_exact = true;

    for px in rgb8.chunks_exact(3) {
        let rgb = [px[0], px[1], px[2]];
        if let Some(pos) = palette_colors.iter().position(|&c| c == rgb) {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "palette_colors.len() <= 256 so pos fits in u8"
            )]
            indices.push(pos as u8);
        } else if palette_colors.len() < 256 {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "palette_colors.len() < 256 so index fits in u8"
            )]
            let idx = palette_colors.len() as u8;
            palette_colors.push(rgb);
            indices.push(idx);
        } else {
            fits_exact = false;
            break;
        }
    }

    let mut frame = if fits_exact {
        let mut flat_palette = Vec::with_capacity(palette_colors.len() * 3);
        for rgb in palette_colors {
            flat_palette.extend_from_slice(&rgb);
        }
        let mut indexed = gif::Frame::from_indexed_pixels(width, height, indices, None);
        indexed.palette = Some(flat_palette);
        indexed
    } else {
        gif::Frame::from_rgb_speed(width, height, rgb8, 10)
    };
    frame.delay = delay_cs;
    frame.dispose = gif::DisposalMethod::Keep;
    frame
}

fn write_rgb8_png(path: &Path, width: u32, height: u32, rgb8: &[u8]) -> Result<(), SimError> {
    let file = File::create(path)?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header()?;
    png_writer.write_image_data(rgb8)?;
    Ok(())
}

/// Validates exact header, payload length/bytes, and TIFF/EP + DNG 1.4 IFD0 tags on `bytes`.
fn verify_dng_bytes(
    bytes: &[u8],
    expected_header: &[u8; DNG_HEADER_SIZE],
    expected_payload: &[u8],
) -> Result<(), SimError> {
    let cfg = DngConfig::vga_8bit();
    let expected_total = usize::try_from(cfg.total_file_size())
        .expect("VGA 8-bit DNG total file size fits in usize");
    if bytes.len() != expected_total {
        return Err(SimError::DngVerification(format!(
            "unexpected DNG size: got {}, expected {expected_total}",
            bytes.len()
        )));
    }
    if expected_payload.len() != SENSOR_WIDTH * SENSOR_HEIGHT {
        return Err(SimError::DngVerification(format!(
            "unexpected RAW payload size: got {}, expected {}",
            expected_payload.len(),
            SENSOR_WIDTH * SENSOR_HEIGHT
        )));
    }

    let (header, payload) = bytes.split_at(DNG_HEADER_SIZE);
    if header != expected_header {
        return Err(SimError::DngVerification(
            "read-back 512-byte DNG header differs from build_dng_header output".to_owned(),
        ));
    }
    if payload != expected_payload {
        return Err(SimError::DngVerification(
            "read-back Bayer RAW payload differs from synthesized frame".to_owned(),
        ));
    }

    // Independent TIFF/EP + DNG 1.4 binary parse check on the read-back header.
    if &header[0..2] != b"II" {
        return Err(SimError::DngVerification(
            "missing little-endian TIFF 'II' signature".to_owned(),
        ));
    }
    let magic = read_u16_le(header, 2);
    if magic != 42 {
        return Err(SimError::DngVerification(format!(
            "invalid TIFF magic {magic}, expected 42"
        )));
    }
    let ifd_offset = read_u32_le(header, 4) as usize;
    if ifd_offset != 8 {
        return Err(SimError::DngVerification(format!(
            "unexpected IFD0 offset {ifd_offset}, expected 8"
        )));
    }
    let entry_count = usize::from(read_u16_le(header, ifd_offset));
    if entry_count != 28 {
        return Err(SimError::DngVerification(format!(
            "unexpected IFD0 entry count {entry_count}, expected 28"
        )));
    }

    verify_ifd0_tags(header, ifd_offset, entry_count)
}

fn verify_ifd0_tags(header: &[u8], ifd_offset: usize, entry_count: usize) -> Result<(), SimError> {
    let mut prev_tag = 0u16;
    let mut verified_tags = 0u32;
    for i in 0..entry_count {
        let base = ifd_offset + 2 + i * 12;
        let tag = read_u16_le(header, base);
        let value_or_offset = read_u32_le(header, base + 8);
        if i > 0 && tag <= prev_tag {
            return Err(SimError::DngVerification(format!(
                "IFD0 tags not strictly ascending at tag 0x{tag:04X}"
            )));
        }
        prev_tag = tag;

        match tag {
            0x0100 => {
                assert_tag_eq(tag, value_or_offset, 640)?;
                verified_tags += 1;
            }
            0x0101 => {
                assert_tag_eq(tag, value_or_offset, 480)?;
                verified_tags += 1;
            }
            0x0102 => {
                assert_tag_eq(tag, u32::from(read_u16_le(header, base + 8)), 8)?;
                verified_tags += 1;
            }
            0x0106 => {
                assert_tag_eq(tag, u32::from(read_u16_le(header, base + 8)), 32_803)?;
                verified_tags += 1;
            }
            0x0111 => {
                assert_tag_eq(tag, value_or_offset, 512)?;
                verified_tags += 1;
            }
            0x0117 => {
                assert_tag_eq(tag, value_or_offset, 307_200)?;
                verified_tags += 1;
            }
            0x828E => {
                if header[base + 8..base + 12] != [2, 1, 1, 0] {
                    return Err(SimError::DngVerification(
                        "CFAPattern is not BGGR [2, 1, 1, 0]".to_owned(),
                    ));
                }
                verified_tags += 1;
            }
            0xC612 => {
                if header[base + 8..base + 12] != [1, 4, 0, 0] {
                    return Err(SimError::DngVerification(
                        "DNGVersion is not 1.4.0.0".to_owned(),
                    ));
                }
                verified_tags += 1;
            }
            0xC614 => {
                let count = read_u32_le(header, base + 4) as usize;
                let off = value_or_offset as usize;
                if header.get(off..off + count) != Some(b"Cangye C3 Mark I\0".as_slice()) {
                    return Err(SimError::DngVerification(
                        "UniqueCameraModel mismatch".to_owned(),
                    ));
                }
                verified_tags += 1;
            }
            0xC61D => {
                assert_tag_eq(tag, value_or_offset, 255)?;
                verified_tags += 1;
            }
            _ => {}
        }
    }

    if verified_tags != 10 {
        return Err(SimError::DngVerification(format!(
            "expected 10 core TIFF/DNG tags, verified {verified_tags}"
        )));
    }
    Ok(())
}

fn assert_tag_eq(tag: u16, got: u32, expected: u32) -> Result<(), SimError> {
    if got == expected {
        Ok(())
    } else {
        Err(SimError::DngVerification(format!(
            "TIFF tag 0x{tag:04X}: got {got}, expected {expected}"
        )))
    }
}

fn read_u16_le(buf: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([buf[offset], buf[offset + 1]])
}

fn read_u32_le(buf: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
    ])
}

/// Minimal RGB888 software surface for composing `theme-comparison.png`.
struct Rgb8Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Rgb8Canvas {
    fn new(width: usize, height: usize, bg: [u8; 3]) -> Self {
        let mut pixels = vec![0u8; width * height * 3];
        for px in pixels.chunks_exact_mut(3) {
            px.copy_from_slice(&bg);
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    fn set_pixel(&mut self, x: usize, y: usize, color: [u8; 3]) {
        if x < self.width && y < self.height {
            let idx = (y * self.width + x) * 3;
            self.pixels[idx..idx + 3].copy_from_slice(&color);
        }
    }

    fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: [u8; 3]) {
        for py in y..y.saturating_add(h).min(self.height) {
            for px in x..x.saturating_add(w).min(self.width) {
                self.set_pixel(px, py, color);
            }
        }
    }

    fn stroke_rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: [u8; 3]) {
        if w == 0 || h == 0 {
            return;
        }
        self.fill_rect(x, y, w, 1, color);
        self.fill_rect(x, y + h - 1, w, 1, color);
        self.fill_rect(x, y, 1, h, color);
        self.fill_rect(x + w - 1, y, 1, h, color);
    }

    fn blit_rgb8(&mut self, x: usize, y: usize, w: usize, h: usize, src: &[u8]) {
        for row in 0..h {
            let dy = y + row;
            if dy >= self.height {
                break;
            }
            let src_start = row * w * 3;
            let dst_start = (dy * self.width + x) * 3;
            let copy_w = w.min(self.width.saturating_sub(x));
            self.pixels[dst_start..dst_start + copy_w * 3]
                .copy_from_slice(&src[src_start..src_start + copy_w * 3]);
        }
    }
}

impl OriginDimensions for Rgb8Canvas {
    fn size(&self) -> Size {
        Size::new(
            u32::try_from(self.width).expect("canvas width fits in u32"),
            u32::try_from(self.height).expect("canvas height fits in u32"),
        )
    }
}

impl DrawTarget for Rgb8Canvas {
    type Color = Rgb888;
    type Error = core::convert::Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(point, color) in pixels {
            if let (Ok(x), Ok(y)) = (usize::try_from(point.x), usize::try_from(point.y)) {
                self.set_pixel(x, y, [color.r(), color.g(), color.b()]);
            }
        }
        Ok(())
    }
}

fn to_i32(v: usize) -> i32 {
    i32::try_from(v).expect("comparison coordinate fits in i32")
}
