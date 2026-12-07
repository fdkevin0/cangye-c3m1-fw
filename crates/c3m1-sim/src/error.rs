//! Error types for simulator I/O, storage, PNG/GIF export, and E2E verification.

use std::fmt;
use std::io;

use c3m1_core::FilenameError;
use c3m1_storage::{RamBlockError, StorageError};

/// Error returned by headless simulation, PNG/GIF rendering, or DNG verification.
#[derive(Debug)]
pub enum SimError {
    /// Host filesystem I/O failure.
    Io(io::Error),
    /// PNG encoding failure.
    Png(png::EncodingError),
    /// GIF encoding failure.
    Gif(gif::EncodingError),
    /// Virtual SD card or FAT16 storage error.
    Storage(StorageError<RamBlockError>),
    /// Capture filename allocation or formatting error.
    Filename(FilenameError),
    /// Invalid camera state transition or unmet precondition.
    InvalidState(&'static str),
    /// DNG read-back or TIFF/EP tag validation failure.
    DngVerification(String),
    /// Interactive window creation or update error.
    #[cfg(feature = "window")]
    Window(String),
}

impl fmt::Display for SimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "host I/O error: {err}"),
            Self::Png(err) => write!(f, "PNG encoding error: {err}"),
            Self::Gif(err) => write!(f, "GIF encoding error: {err}"),
            Self::Storage(err) => write!(f, "virtual SD storage error: {err}"),
            Self::Filename(err) => write!(f, "capture filename error: {err}"),
            Self::InvalidState(msg) => write!(f, "invalid camera state: {msg}"),
            Self::DngVerification(msg) => write!(f, "DNG verification failed: {msg}"),
            #[cfg(feature = "window")]
            Self::Window(msg) => write!(f, "interactive window error: {msg}"),
        }
    }
}

impl std::error::Error for SimError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Png(err) => Some(err),
            Self::Gif(err) => Some(err),
            Self::Storage(err) => Some(err),
            Self::Filename(err) => Some(err),
            Self::InvalidState(_) | Self::DngVerification(_) => None,
            #[cfg(feature = "window")]
            Self::Window(_) => None,
        }
    }
}

impl From<io::Error> for SimError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<png::EncodingError> for SimError {
    fn from(err: png::EncodingError) -> Self {
        Self::Png(err)
    }
}

impl From<gif::EncodingError> for SimError {
    fn from(err: gif::EncodingError) -> Self {
        Self::Gif(err)
    }
}

impl From<StorageError<RamBlockError>> for SimError {
    fn from(err: StorageError<RamBlockError>) -> Self {
        Self::Storage(err)
    }
}

impl From<FilenameError> for SimError {
    fn from(err: FilenameError) -> Self {
        Self::Filename(err)
    }
}
