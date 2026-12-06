//! Desktop simulator, screenshot generator, and headless E2E capture runner for C3M1.
//!
//! Runs the exact `no_std` [`c3m1_core`], [`c3m1_storage`], and [`c3m1_ui`] crates on the
//! host against a procedural golden-hour architectural viewfinder and a formatted in-memory
//! FAT16 virtual SD card.

#![warn(missing_docs)]

pub mod camera;
pub mod error;
pub mod export;
pub mod fat16;
pub mod scene;
#[cfg(feature = "window")]
pub mod window;

pub use camera::{CaptureRecord, VirtualCamera, DEFAULT_PEAKING_THRESHOLD};
pub use error::SimError;
pub use export::{
    export_rgb565_png, render_docs_assets, run_capture_e2e, CaptureE2eReport, DOC_PNG_HEIGHT,
    DOC_PNG_WIDTH, DOC_SCALE,
};
pub use fat16::SimFat16Disk;
pub use scene::{
    rgb565_to_rgb888, rgb888_to_rgb565, synthesize_bayer_vga, synthesize_viewfinder_rgb565,
    SENSOR_HEIGHT, SENSOR_WIDTH,
};
#[cfg(feature = "window")]
pub use window::run_interactive_window;
