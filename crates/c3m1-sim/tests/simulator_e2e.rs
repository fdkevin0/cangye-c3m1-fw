//! Linear host integration tests for `c3m1-sim` headless E2E capture and PNG/GIF export.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use c3m1_core::{CameraEvent, CameraState, DNG_HEADER_SIZE};
use c3m1_sim::{
    render_docs_assets, run_capture_e2e, VirtualCamera, DOC_PNG_HEIGHT, DOC_PNG_WIDTH,
    SENSOR_HEIGHT, SENSOR_WIDTH,
};

const DOC_PNG: (u32, u32, png::ColorType) = (DOC_PNG_WIDTH, DOC_PNG_HEIGHT, png::ColorType::Rgb);

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("c3m1-sim-test-{}-{label}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn png_info(path: &Path) -> (u32, u32, png::ColorType) {
    let r = png::Decoder::new(File::open(path).expect("open PNG"))
        .read_info()
        .expect("PNG");
    (r.info().width, r.info().height, r.info().color_type)
}

#[test]
fn headless_capture_e2e_writes_valid_fat16_dng() {
    let dir = temp_dir("capture-e2e");
    let out = dir.join("C3_00001.DNG");
    let expected = DNG_HEADER_SIZE + SENSOR_WIDTH * SENSOR_HEIGHT;

    let report = run_capture_e2e(&out).expect("run E2E capture");
    assert_eq!(report.filename.as_str(), "C3_00001.DNG");
    assert_eq!(report.total_bytes, expected);
    assert_eq!(report.output_path, out);

    let bytes = fs::read(&out).expect("read DNG");
    assert_eq!(bytes.len(), expected);
    assert_eq!(&bytes[0..4], b"II*\0");
    assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 8);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn render_docs_assets_produces_thirteen_crisp_assets() {
    let dir = temp_dir("render-docs");
    assert_eq!(render_docs_assets(&dir).expect("render docs").len(), 13);

    let names = [
        "classic-boot.png",
        "classic-live.png",
        "classic-zoom4x.png",
        "classic-lever.png",
        "classic-nocard.png",
        "rangefinder-boot.png",
        "rangefinder-live.png",
        "rangefinder-peaking.png",
        "rangefinder-zoom4x.png",
        "rangefinder-lever.png",
        "rangefinder-nocard.png",
    ];
    assert_eq!(names.map(|n| png_info(&dir.join(n))), [DOC_PNG; 11]);
    let comp = png_info(&dir.join("theme-comparison.png"));
    assert_eq!(comp, (1328, 540, png::ColorType::Rgb));

    let gif = File::open(dir.join("rangefinder-boot.gif")).expect("open GIF");
    let mut dec = gif::DecodeOptions::new().read_info(gif).expect("GIF");
    assert_eq!(u32::from(dec.width()), DOC_PNG_WIDTH);
    assert_eq!(u32::from(dec.height()), DOC_PNG_HEIGHT);
    let frames = std::iter::from_fn(|| dec.read_next_frame().expect("frame").map(|_| ())).count();
    assert!(frames >= 16);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn virtual_camera_recovers_from_card_removal_and_tracks_captures() {
    let mut cam = VirtualCamera::new();
    assert_eq!(cam.fsm.state(), CameraState::Boot);
    let _ = cam.boot().expect("boot");
    assert_eq!(cam.fsm.state(), CameraState::LiveView);
    assert_eq!(cam.frame_count, 0);

    let _ = cam.toggle_card().expect("remove SD");
    assert_eq!(cam.fsm.state(), CameraState::NoCard);
    let _ = cam.toggle_card().expect("reinsert SD");
    assert_eq!(cam.fsm.state(), CameraState::LiveView);

    let rec = cam.capture_dng().expect("capture DNG");
    assert_eq!(rec.filename.as_str(), "C3_00001.DNG");
    assert_eq!(cam.fsm.state(), CameraState::WaitAdvanceLever);
    assert_eq!(cam.frame_count, 1);
    let _ = cam.fsm.handle_event(CameraEvent::AdvanceLeverPulled);
    assert_eq!(cam.fsm.state(), CameraState::LiveView);
}
