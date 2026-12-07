//! Pluggable `no_std` block-device and filesystem storage abstractions for C3M1.
//!
//! Hardware drivers implement [`BlockDevice`] once; callers use [`Storage`]. Default `sdmmc`
//! uses pure-Rust `embedded-sdmmc` (FAT16/FAT32); optional `fatfs` exposes the 5-callback
//! `extern "C"` `disk_*` FFI seam for user-supplied Chan `FatFs` R0.15 (`exFAT`).

#![no_std]

#[cfg(any(test, feature = "test-util"))]
extern crate alloc;

use core::fmt;

use c3m1_core::CaptureFilename;

#[cfg(feature = "fatfs")]
pub mod fatfs_ffi;
#[cfg(any(test, feature = "test-util"))]
pub mod ram_block;
#[cfg(feature = "sdmmc")]
pub mod sdmmc;

#[cfg(any(test, feature = "test-util"))]
pub use ram_block::{RamBlockDevice, RamBlockError};
#[cfg(feature = "sdmmc")]
pub use sdmmc::{FixedTimeSource, SdmmcBlockBridge, SdmmcStorage};

/// Standard SD-card sector size in bytes.
pub const BLOCK_SIZE: usize = 512;

/// Single 512-byte storage sector.
pub type Sector = [u8; BLOCK_SIZE];

/// Errors returned by [`BlockDevice`] and [`Storage`] operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageError<E> {
    CardRemoved,
    NotMounted,
    OutOfBounds {
        lba: u32,
        count: u32,
        total_blocks: u32,
    },
    UnalignedWrite {
        len: usize,
    },
    InvalidFilename,
    InvalidHandle,
    AlreadyOpen,
    VolumeFull,
    FilesystemError,
    Unsupported,
    Device(E),
}

impl<E: fmt::Display> fmt::Display for StorageError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CardRemoved => f.write_str("sd card removed or not present"),
            Self::NotMounted => f.write_str("storage volume is not mounted"),
            Self::OutOfBounds {
                lba,
                count,
                total_blocks,
            } => write!(
                f,
                "block range {lba}..+{count} exceeds capacity ({total_blocks})"
            ),
            Self::UnalignedWrite { len } => write!(f, "write length {len} not a multiple of 512"),
            Self::InvalidFilename => f.write_str("invalid capture filename"),
            Self::InvalidHandle => f.write_str("stale or invalid file handle"),
            Self::AlreadyOpen => f.write_str("a capture file is already open"),
            Self::VolumeFull => f.write_str("storage volume is full"),
            Self::FilesystemError => f.write_str("filesystem format or metadata error"),
            Self::Unsupported => f.write_str("storage operation is unsupported"),
            Self::Device(err) => write!(f, "block device error: {err}"),
        }
    }
}

impl<E: core::error::Error + 'static> core::error::Error for StorageError<E> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Device(err) => Some(err),
            _ => None,
        }
    }
}

/// Low-level 512-byte sector storage interface implemented by SDIO DMA drivers and test doubles.
pub trait BlockDevice {
    type Error: core::error::Error;

    /// Reads `dst.len()` contiguous 512-byte sectors starting at `start_lba`.
    ///
    /// # Errors
    /// Returns `CardRemoved`, `OutOfBounds`, or `Device` on transport failure.
    fn read_blocks(
        &mut self,
        start_lba: u32,
        dst: &mut [Sector],
    ) -> Result<(), StorageError<Self::Error>>;

    /// Writes `src.len()` contiguous 512-byte sectors starting at `start_lba`.
    ///
    /// # Errors
    /// Returns `CardRemoved`, `OutOfBounds`, or `Device` on transport failure.
    fn write_blocks(
        &mut self,
        start_lba: u32,
        src: &[Sector],
    ) -> Result<(), StorageError<Self::Error>>;

    /// Returns total capacity in 512-byte sectors.
    ///
    /// # Errors
    /// Returns `CardRemoved` or `Device` if capacity cannot be queried.
    fn num_blocks(&mut self) -> Result<u32, StorageError<Self::Error>>;

    /// Returns `true` when the card-detect switch indicates a seated card.
    fn is_card_present(&self) -> bool;
}

/// Linear token identifying an open capture file (non-`Copy` so `close` consumes ownership).
#[derive(Debug, PartialEq, Eq)]
pub struct FileHandle {
    id: u32,
}

impl FileHandle {
    /// Creates a handle token for a [`Storage`] backend.
    #[must_use]
    pub const fn from_raw(id: u32) -> Self {
        Self { id }
    }

    /// Returns the internal handle identifier.
    #[must_use]
    pub const fn id(&self) -> u32 {
        self.id
    }
}

/// Filesystem abstraction for writing sector-aligned DNG captures and scanning indices.
pub trait Storage {
    type Error: core::error::Error;

    /// Mounts the primary volume and opens its root directory.
    ///
    /// # Errors
    /// Returns `CardRemoved`, `FilesystemError`, or `Device`.
    fn mount(&mut self) -> Result<(), StorageError<Self::Error>>;

    /// Creates and opens a new capture file in the root directory.
    ///
    /// # Errors
    /// Returns `NotMounted`, `AlreadyOpen`, `VolumeFull`, or an I/O/filesystem error.
    fn create_file(
        &mut self,
        filename: &CaptureFilename,
    ) -> Result<FileHandle, StorageError<Self::Error>>;

    /// Writes a 512-byte-aligned buffer to the open file, returning `data.len()`.
    ///
    /// # Errors
    /// Returns `UnalignedWrite`, `InvalidHandle`, or an I/O/filesystem error.
    fn write_aligned(
        &mut self,
        handle: &mut FileHandle,
        data: &[u8],
    ) -> Result<usize, StorageError<Self::Error>>;

    /// Flushes metadata and closes the open capture file, consuming `handle`.
    ///
    /// # Errors
    /// Returns `InvalidHandle` or an I/O/filesystem error.
    fn close(&mut self, handle: FileHandle) -> Result<(), StorageError<Self::Error>>;

    /// Scans the root directory and returns the highest valid `C3_NNNNN.DNG` index present.
    ///
    /// # Errors
    /// Returns `NotMounted` or an I/O/filesystem error.
    fn scan_max_index(&mut self) -> Result<Option<u32>, StorageError<Self::Error>>;
}
