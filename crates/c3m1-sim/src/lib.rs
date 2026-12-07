//! Desktop simulator, screenshot generator, and headless E2E capture runner for C3M1.

use std::{fmt, io};

use c3m1_core::FilenameError;
use c3m1_storage::{RamBlockError, StorageError};

pub mod camera;
pub mod export;
pub mod scene;
#[cfg(feature = "window")]
pub mod window;

pub use camera::{CaptureRecord, VirtualCamera, DEFAULT_PEAKING_THRESHOLD};
pub use export::{
    export_rgb565_png, render_docs_assets, run_capture_e2e, CaptureE2eReport, DOC_PNG_HEIGHT,
    DOC_PNG_WIDTH, DOC_SCALE,
};
pub use scene::{
    rgb565_to_rgb888, rgb888_to_rgb565, synthesize_bayer_vga, synthesize_viewfinder_rgb565,
    SENSOR_HEIGHT, SENSOR_WIDTH,
};
#[cfg(feature = "window")]
pub use window::run_interactive_window;

/// Error returned by headless simulation, PNG/GIF rendering, or DNG verification.
#[derive(Debug)]
pub enum SimError {
    Io(io::Error),
    Png(png::EncodingError),
    Gif(gif::EncodingError),
    Storage(StorageError<RamBlockError>),
    Filename(FilenameError),
    InvalidState(&'static str),
    DngVerification(String),
    #[cfg(feature = "window")]
    Window(String),
}

impl fmt::Display for SimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "host I/O error: {e}"),
            Self::Png(e) => write!(f, "PNG encoding error: {e}"),
            Self::Gif(e) => write!(f, "GIF encoding error: {e}"),
            Self::Storage(e) => write!(f, "virtual SD storage error: {e}"),
            Self::Filename(e) => write!(f, "capture filename error: {e}"),
            Self::InvalidState(m) => write!(f, "invalid camera state: {m}"),
            Self::DngVerification(m) => write!(f, "DNG verification failed: {m}"),
            #[cfg(feature = "window")]
            Self::Window(m) => write!(f, "interactive window error: {m}"),
        }
    }
}

impl std::error::Error for SimError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Png(e) => Some(e),
            Self::Gif(e) => Some(e),
            Self::Storage(e) => Some(e),
            Self::Filename(e) => Some(e),
            _ => None,
        }
    }
}

macro_rules! impl_from_error {
    ($($ty:ty => $var:ident),+ $(,)?) => {
        $(impl From<$ty> for SimError {
            fn from(err: $ty) -> Self { Self::$var(err) }
        })+
    };
}

impl_from_error!(
    io::Error => Io,
    png::EncodingError => Png,
    gif::EncodingError => Gif,
    StorageError<RamBlockError> => Storage,
    FilenameError => Filename,
);
