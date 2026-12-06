//! High-level capture-storage trait decoupled from any specific FAT/exFAT implementation.

use c3m1_core::CaptureFilename;

use crate::error::StorageError;

/// Opaque linear token identifying an open capture file on a [`Storage`] backend.
///
/// Intentionally neither `Copy` nor `Clone` so callers must pass ownership into
/// [`Storage::close`] and cannot accidentally write after closing.
#[derive(Debug, PartialEq, Eq)]
pub struct FileHandle {
    id: u32,
}

impl FileHandle {
    /// Creates a file handle token for a [`Storage`] backend implementation.
    #[must_use]
    pub const fn from_raw(id: u32) -> Self {
        Self { id }
    }

    /// Returns the internal handle identifier for backend validation.
    #[must_use]
    pub const fn id(&self) -> u32 {
        self.id
    }
}

/// Filesystem abstraction for writing sector-aligned DNG captures and scanning indices.
pub trait Storage {
    /// Underlying block-device error type.
    type Error: core::error::Error;

    /// Mounts the primary volume and opens its root directory.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::CardRemoved`] if no card is present,
    /// [`StorageError::FilesystemError`] if the volume is unreadable/corrupt, or
    /// [`StorageError::Device`] on block I/O failure.
    fn mount(&mut self) -> Result<(), StorageError<Self::Error>>;

    /// Creates and opens a new capture file in the root directory.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::NotMounted`] if [`Self::mount`] has not succeeded,
    /// [`StorageError::AlreadyOpen`] if a file is already open,
    /// [`StorageError::VolumeFull`] if no space remains, or a device/filesystem error.
    fn create_file(
        &mut self,
        filename: &CaptureFilename,
    ) -> Result<FileHandle, StorageError<Self::Error>>;

    /// Writes a 512-byte-aligned buffer to the open capture file.
    ///
    /// Returns the number of bytes written (always `data.len()` on success).
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::UnalignedWrite`] if `data.len()` is not a multiple of
    /// [`crate::BLOCK_SIZE`], [`StorageError::InvalidHandle`] if `handle` does not match
    /// the open file, or an underlying I/O or filesystem error.
    fn write_aligned(
        &mut self,
        handle: &mut FileHandle,
        data: &[u8],
    ) -> Result<usize, StorageError<Self::Error>>;

    /// Flushes metadata and closes the open capture file, consuming `handle`.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::InvalidHandle`] if `handle` is stale, or an I/O/filesystem
    /// error if flushing fails.
    fn close(&mut self, handle: FileHandle) -> Result<(), StorageError<Self::Error>>;

    /// Scans the root directory and returns the highest valid `C3_NNNNN.DNG` index present.
    ///
    /// Returns `Ok(None)` when no capture files exist yet.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::NotMounted`] if the volume is not mounted, or a
    /// device/filesystem error if directory traversal fails.
    fn scan_max_index(&mut self) -> Result<Option<u32>, StorageError<Self::Error>>;
}
