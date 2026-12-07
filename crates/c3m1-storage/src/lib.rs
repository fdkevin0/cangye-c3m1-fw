//! Pluggable `no_std` block-device and filesystem storage abstractions for C3M1.
//!
//! Hardware drivers implement [`BlockDevice`] once, and callers interact with the
//! filesystem exclusively through [`Storage`]. By default (`sdmmc`), storage uses
//! pure-Rust `embedded-sdmmc` (`FAT16`/`FAT32`). Enabling `fatfs` activates the
//! 5-callback `extern "C"` `disk_*` FFI seam for optional `FatFs` R0.15 (`exFAT`) builds.

#![no_std]
#![warn(missing_docs)]

pub mod block;
pub mod error;
#[cfg(feature = "fatfs")]
pub mod fatfs_ffi;
#[cfg(any(test, feature = "test-util"))]
pub mod ram_block;
#[cfg(feature = "sdmmc")]
pub mod sdmmc;
pub mod storage;

pub use block::{BlockDevice, Sector, BLOCK_SIZE};
pub use error::StorageError;
#[cfg(any(test, feature = "test-util"))]
pub use ram_block::{RamBlockDevice, RamBlockError};
#[cfg(feature = "sdmmc")]
pub use sdmmc::{FixedTimeSource, SdmmcBlockBridge, SdmmcStorage};
pub use storage::{FileHandle, Storage};
