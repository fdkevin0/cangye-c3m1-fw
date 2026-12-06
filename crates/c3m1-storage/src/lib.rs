//! Pluggable `no_std` block-device and filesystem storage abstractions for C3M1.
//!
//! Hardware drivers implement [`BlockDevice`] once, and callers interact with the
//! filesystem exclusively through [`Storage`]. By default (`storage-pure-rust`), storage
//! uses pure-Rust `embedded-sdmmc` (`FAT16`/`FAT32`). Enabling `storage-fatfs` activates
//! the 5-callback `extern "C"` `disk_*` FFI seam for optional `FatFs` R0.15 (`exFAT`) builds.

#![no_std]
#![warn(missing_docs)]

pub mod block;
pub mod error;
#[cfg(feature = "storage-fatfs")]
pub mod fatfs_ffi;
#[cfg(feature = "storage-pure-rust")]
pub mod pure_rust;
#[cfg(any(test, feature = "test-util"))]
pub mod ram_block;
pub mod storage;

pub use block::{BlockDevice, Sector, BLOCK_SIZE};
pub use error::StorageError;
#[cfg(feature = "storage-pure-rust")]
pub use pure_rust::{FixedTimeSource, PureRustStorage, SdmmcBlockBridge};
#[cfg(any(test, feature = "test-util"))]
pub use ram_block::{RamBlockDevice, RamBlockError};
pub use storage::{FileHandle, Storage};
