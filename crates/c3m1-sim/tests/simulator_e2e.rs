//! Linear host integration tests for `c3m1-sim` headless E2E capture and PNG/GIF export.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use c3m1_core::{CameraState, DNG_HEADER_SIZE};
use c3m1_sim::{
    render_docs_assets, run_capture_e2e, VirtualCamera, DOC_PNG_HEIGHT, DOC_PNG_WIDTH,
    SENSOR_HEIGHT, SENSOR_WIDTH,
};

fn isolated_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("c3m1-sim-test-{}-{label}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create isolated test temp directory");
    dir
}

fn png_dimensions(path: &Path) -> (u32, u32, png::ColorType) {
    let file = File::open(path).expect("open generated PNG");
    let decoder = png::Decoder::new(file);
    let reader = decoder.read_info().expect("decode PNG header");
    let info = reader.info();
    (info.width, info.height, info.color_type)
}

#[test]
fn headless_capture_e2e_writes_valid_fat16_dng() {
    let dir = isolated_temp_dir("capture-e2e");
    let out_path = dir.join("C3_00001.DNG");

    let report = run_capture_e2e(&out_path).expect("run headless E2E capture");
    let expected_size = DNG_HEADER_SIZE + SENSOR_WIDTH * SENSOR_HEIGHT;

    assert_eq!(report.filename.as_str(), "C3_00001.DNG");
    assert_eq!(report.total_bytes, expected_size);
    assert_eq!(report.output_path, out_path);

    let disk_bytes = fs::read(&out_path).expect("read exported DNG from disk");
    assert_eq!(disk_bytes.len(), expected_size);
    assert_eq!(&disk_bytes[0..4], &[b'I', b'I', 42, 0]);
    assert_eq!(
        u32::from_le_bytes([disk_bytes[4], disk_bytes[5], disk_bytes[6], disk_bytes[7]]),
        8
    );

    let _ = fs::remove_dir_all(&dir);
}

fn gif_summary(path: &Path) -> (u16, u16, usize) {
    let file = File::open(path).expect("open generated GIF");
    let mut decoder = gif::DecodeOptions::new()
        .read_info(file)
        .expect("decode GIF header");
    let width = decoder.width();
    let height = decoder.height();
    let mut frames = 0usize;
    while decoder
        .read_next_frame()
        .expect("decode GIF frame")
        .is_some()
    {
        frames += 1;
    }
    (width, height, frames)
}

#[test]
fn render_docs_assets_produces_thirteen_crisp_assets() {
    let dir = isolated_temp_dir("render-docs");

    let written = render_docs_assets(&dir).expect("render documentation PNG/GIF assets");
    assert_eq!(written.len(), 13);

    assert_eq!(
        png_dimensions(&dir.join("classic-boot.png")),
        (DOC_PNG_WIDTH, DOC_PNG_HEIGHT, png::ColorType::Rgb)
    );
    assert_eq!(
        png_dimensions(&dir.join("classic-live.png")),
        (DOC_PNG_WIDTH, DOC_PNG_HEIGHT, png::ColorType::Rgb)
    );
    assert_eq!(
        png_dimensions(&dir.join("classic-zoom4x.png")),
        (DOC_PNG_WIDTH, DOC_PNG_HEIGHT, png::ColorType::Rgb)
    );
    assert_eq!(
        png_dimensions(&dir.join("classic-lever.png")),
        (DOC_PNG_WIDTH, DOC_PNG_HEIGHT, png::ColorType::Rgb)
    );
    assert_eq!(
        png_dimensions(&dir.join("classic-nocard.png")),
        (DOC_PNG_WIDTH, DOC_PNG_HEIGHT, png::ColorType::Rgb)
    );
    assert_eq!(
        png_dimensions(&dir.join("rangefinder-boot.png")),
        (DOC_PNG_WIDTH, DOC_PNG_HEIGHT, png::ColorType::Rgb)
    );
    let (gif_w, gif_h, gif_frames) = gif_summary(&dir.join("rangefinder-boot.gif"));
    assert_eq!(u32::from(gif_w), DOC_PNG_WIDTH);
    assert_eq!(u32::from(gif_h), DOC_PNG_HEIGHT);
    assert!(gif_frames >= 16);
    assert_eq!(
        png_dimensions(&dir.join("rangefinder-live.png")),
        (DOC_PNG_WIDTH, DOC_PNG_HEIGHT, png::ColorType::Rgb)
    );
    assert_eq!(
        png_dimensions(&dir.join("rangefinder-zoom4x.png")),
        (DOC_PNG_WIDTH, DOC_PNG_HEIGHT, png::ColorType::Rgb)
    );
    assert_eq!(
        png_dimensions(&dir.join("rangefinder-peaking.png")),
        (DOC_PNG_WIDTH, DOC_PNG_HEIGHT, png::ColorType::Rgb)
    );
    assert_eq!(
        png_dimensions(&dir.join("rangefinder-lever.png")),
        (DOC_PNG_WIDTH, DOC_PNG_HEIGHT, png::ColorType::Rgb)
    );
    assert_eq!(
        png_dimensions(&dir.join("rangefinder-nocard.png")),
        (DOC_PNG_WIDTH, DOC_PNG_HEIGHT, png::ColorType::Rgb)
    );
    assert_eq!(
        png_dimensions(&dir.join("theme-comparison.png")),
        (1328, 540, png::ColorType::Rgb)
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn virtual_camera_recovers_from_card_removal_and_tracks_captures() {
    let mut cam = VirtualCamera::new();
    assert_eq!(cam.state(), CameraState::Boot);

    let _ = cam.boot().expect("boot with formatted FAT16 card");
    assert_eq!(cam.state(), CameraState::LiveView);
    assert_eq!(cam.frame_count(), 0);

    let _ = cam.toggle_card().expect("remove SD card");
    assert_eq!(cam.state(), CameraState::NoCard);

    let _ = cam.toggle_card().expect("reinsert SD card");
    assert_eq!(cam.state(), CameraState::LiveView);

    let rec = cam.capture_dng().expect("capture first DNG after recovery");
    assert_eq!(rec.filename.as_str(), "C3_00001.DNG");
    assert_eq!(cam.state(), CameraState::WaitAdvanceLever);
    assert_eq!(cam.frame_count(), 1);

    let _ = cam.pull_advance_lever();
    assert_eq!(cam.state(), CameraState::LiveView);
}
