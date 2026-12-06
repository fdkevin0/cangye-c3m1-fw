//! Error types shared across block-device drivers and filesystem backends.

use core::fmt;

/// Errors returned by [`crate::BlockDevice`] and [`crate::Storage`] operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageError<E> {
    /// SD card is not seated in the slot (`PB7` `SDOK` high) or was removed mid-transfer.
    CardRemoved,
    /// Storage backend has not been mounted yet.
    NotMounted,
    /// Requested LBA range exceeds the block device capacity.
    OutOfBounds {
        /// Starting logical block address.
        lba: u32,
        /// Number of blocks requested.
        count: u32,
        /// Total addressable blocks on the device.
        total_blocks: u32,
    },
    /// Write buffer length is not a multiple of [`crate::BLOCK_SIZE`] (`512` bytes).
    UnalignedWrite {
        /// Actual byte length passed to `write_aligned`.
        len: usize,
    },
    /// Provided filename failed filesystem validation.
    InvalidFilename,
    /// File handle does not match the currently open file.
    InvalidHandle,
    /// Another file is already open on this storage handle.
    AlreadyOpen,
    /// Target volume has no free clusters or directory entries remaining.
    VolumeFull,
    /// Filesystem metadata is invalid, corrupt, or unsupported.
    FilesystemError,
    /// Operation is unsupported by the active backend.
    Unsupported,
    /// Underlying block-device driver error.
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
                "block range {lba}..+{count} exceeds device capacity ({total_blocks} blocks)"
            ),
            Self::UnalignedWrite { len } => {
                write!(f, "write length {len} is not a multiple of 512 bytes")
            }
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
