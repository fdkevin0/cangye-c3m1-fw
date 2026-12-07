//! Feature-gated `FatFs` R0.15 `extern "C"` 5-callback `disk_*` FFI seam.
//!
//! This module defines the minimal C ABI boundary (`disk_status`, `disk_initialize`,
//! `disk_read`, `disk_write`, `disk_ioctl`, and `get_fattime`) required to link user-supplied
//! Chan `FatFs` R0.15 (`ff.c` + `ffunicode.c`) for `exFAT` (>32 GiB SDXC) builds while keeping
//! the block-device implementation in Rust.

use core::ffi::c_void;
use core::slice;

use crate::block::Sector;

/// `FatFs` `DSTATUS` bit: drive not initialized.
pub const STA_NOINIT: u8 = 0x01;

/// `FatFs` `DSTATUS` bit: no medium in the drive.
pub const STA_NODISK: u8 = 0x02;

/// `FatFs` `DSTATUS` bit: write protected.
pub const STA_PROTECT: u8 = 0x04;

/// `FatFs` `disk_ioctl` command: complete pending write process.
pub const CTRL_SYNC: u8 = 0;

/// `FatFs` `disk_ioctl` command: get media size in sectors (`u32`).
pub const GET_SECTOR_COUNT: u8 = 1;

/// `FatFs` `disk_ioctl` command: get sector size in bytes (`u16`).
pub const GET_SECTOR_SIZE: u8 = 2;

/// `FatFs` `disk_ioctl` command: get erase block size in sectors (`u32`).
pub const GET_BLOCK_SIZE: u8 = 3;

const SECTOR_SIZE_U16: u16 = 512;

/// `FatFs` `DRESULT` status codes returned by `disk_read`, `disk_write`, and `disk_ioctl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum DiskResult {
    /// Successful operation (`RES_OK`).
    Ok = 0,
    /// Unrecoverable read/write error (`RES_ERROR`).
    Error = 1,
    /// Write protected (`RES_WRPRT`).
    WriteProtected = 2,
    /// Drive not ready (`RES_NOTRDY`).
    NotReady = 3,
    /// Invalid parameter (`RES_PARERR`).
    InvalidParam = 4,
}

/// Low-level operations provided by the board/firmware to back the 5 `FatFs` `disk_*` callbacks.
pub trait FatFsDiskOps {
    /// Returns the current `FatFs` `DSTATUS` bitmask (`0`, `STA_NOINIT`, `STA_NODISK`, etc.).
    fn status(&mut self) -> u8;

    /// Initializes the card and returns the resulting `DSTATUS` bitmask.
    fn initialize(&mut self) -> u8;

    /// Reads `dst.len()` contiguous 512-byte sectors starting at `start_lba`.
    fn read_sectors(&mut self, start_lba: u32, dst: &mut [Sector]) -> DiskResult;

    /// Writes `src.len()` contiguous 512-byte sectors starting at `start_lba`.
    fn write_sectors(&mut self, start_lba: u32, src: &[Sector]) -> DiskResult;

    /// Flushes any pending writes (`CTRL_SYNC`).
    fn sync(&mut self) -> DiskResult;

    /// Returns total card capacity in 512-byte sectors (`GET_SECTOR_COUNT`).
    fn sector_count(&mut self) -> Option<u32>;

    /// Returns erase block size in sectors (`GET_BLOCK_SIZE`), defaulting to 1.
    fn erase_block_sectors(&mut self) -> u32 {
        1
    }
}

/// Type-erased C-callable vtable registered by the firmware prior to calling `FatFs`.
#[derive(Clone, Copy)]
struct DiskVtable {
    ctx: *mut c_void,
    status: unsafe fn(*mut c_void) -> u8,
    initialize: unsafe fn(*mut c_void) -> u8,
    read_sectors: unsafe fn(*mut c_void, u32, &mut [Sector]) -> DiskResult,
    write_sectors: unsafe fn(*mut c_void, u32, &[Sector]) -> DiskResult,
    sync: unsafe fn(*mut c_void) -> DiskResult,
    sector_count: unsafe fn(*mut c_void) -> Option<u32>,
    erase_block_sectors: unsafe fn(*mut c_void) -> u32,
}

static mut REGISTERED_DISK: Option<DiskVtable> = None;

/// Registers the single physical drive (`pdrv = 0`) backing `FatFs` C callbacks.
///
/// # Safety
///
/// - The caller must ensure `ops` remains valid and unmoved until [`unregister_disk`] is called.
/// - Must only be called in a single-threaded or interrupt-masked context with no concurrent
///   `FatFs` `disk_*` invocation in flight.
pub unsafe fn register_disk<T: FatFsDiskOps>(ops: *mut T) {
    unsafe fn trampoline_status<T: FatFsDiskOps>(ctx: *mut c_void) -> u8 {
        // SAFETY: `ctx` was created from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).status() }
    }
    unsafe fn trampoline_initialize<T: FatFsDiskOps>(ctx: *mut c_void) -> u8 {
        // SAFETY: `ctx` was created from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).initialize() }
    }
    unsafe fn trampoline_read<T: FatFsDiskOps>(
        ctx: *mut c_void,
        lba: u32,
        dst: &mut [Sector],
    ) -> DiskResult {
        // SAFETY: `ctx` was created from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).read_sectors(lba, dst) }
    }
    unsafe fn trampoline_write<T: FatFsDiskOps>(
        ctx: *mut c_void,
        lba: u32,
        src: &[Sector],
    ) -> DiskResult {
        // SAFETY: `ctx` was created from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).write_sectors(lba, src) }
    }
    unsafe fn trampoline_sync<T: FatFsDiskOps>(ctx: *mut c_void) -> DiskResult {
        // SAFETY: `ctx` was created from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).sync() }
    }
    unsafe fn trampoline_sector_count<T: FatFsDiskOps>(ctx: *mut c_void) -> Option<u32> {
        // SAFETY: `ctx` was created from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).sector_count() }
    }
    unsafe fn trampoline_erase_block<T: FatFsDiskOps>(ctx: *mut c_void) -> u32 {
        // SAFETY: `ctx` was created from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).erase_block_sectors() }
    }

    let vtable = DiskVtable {
        ctx: ops.cast::<c_void>(),
        status: trampoline_status::<T>,
        initialize: trampoline_initialize::<T>,
        read_sectors: trampoline_read::<T>,
        write_sectors: trampoline_write::<T>,
        sync: trampoline_sync::<T>,
        sector_count: trampoline_sector_count::<T>,
        erase_block_sectors: trampoline_erase_block::<T>,
    };

    // SAFETY: Caller upholds exclusive single-core / non-reentrant registration contract.
    unsafe {
        REGISTERED_DISK = Some(vtable);
    }
}

/// Clears the registered `FatFs` physical drive callback table.
///
/// # Safety
///
/// Must not be called concurrently with any active `FatFs` `disk_*` invocation.
pub unsafe fn unregister_disk() {
    // SAFETY: Caller guarantees no concurrent `disk_*` execution.
    unsafe {
        REGISTERED_DISK = None;
    }
}

fn active_disk(pdrv: u8) -> Option<DiskVtable> {
    if pdrv != 0 {
        return None;
    }
    // SAFETY: Single-core non-reentrant FatFs contract enforced by `register_disk`.
    unsafe { REGISTERED_DISK }
}

/// `FatFs` R0.15 callback: returns physical drive status (`DSTATUS`).
#[no_mangle]
pub extern "C" fn disk_status(pdrv: u8) -> u8 {
    let Some(disk) = active_disk(pdrv) else {
        return STA_NOINIT | STA_NODISK;
    };
    // SAFETY: `disk` was registered with a valid context pointer.
    unsafe { (disk.status)(disk.ctx) }
}

/// `FatFs` R0.15 callback: initializes physical drive (`DSTATUS`).
#[no_mangle]
pub extern "C" fn disk_initialize(pdrv: u8) -> u8 {
    let Some(disk) = active_disk(pdrv) else {
        return STA_NOINIT | STA_NODISK;
    };
    // SAFETY: `disk` was registered with a valid context pointer.
    unsafe { (disk.initialize)(disk.ctx) }
}

/// `FatFs` R0.15 callback: reads `count` 512-byte sectors into `buff`.
///
/// # Safety
///
/// `buff` must point to at least `count * 512` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn disk_read(pdrv: u8, buff: *mut u8, sector: u32, count: u32) -> i32 {
    if buff.is_null() || count == 0 {
        return DiskResult::InvalidParam as i32;
    }
    let Some(disk) = active_disk(pdrv) else {
        return DiskResult::NotReady as i32;
    };
    let Ok(sector_count) = usize::try_from(count) else {
        return DiskResult::InvalidParam as i32;
    };
    // SAFETY: FatFs passes a valid buffer of `count * 512` bytes; `Sector` has alignment 1.
    let dst = unsafe { slice::from_raw_parts_mut(buff.cast::<Sector>(), sector_count) };
    // SAFETY: `disk` was registered with a valid context pointer.
    unsafe { (disk.read_sectors)(disk.ctx, sector, dst) as i32 }
}

/// `FatFs` R0.15 callback: writes `count` 512-byte sectors from `buff`.
///
/// # Safety
///
/// `buff` must point to at least `count * 512` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn disk_write(pdrv: u8, buff: *const u8, sector: u32, count: u32) -> i32 {
    if buff.is_null() || count == 0 {
        return DiskResult::InvalidParam as i32;
    }
    let Some(disk) = active_disk(pdrv) else {
        return DiskResult::NotReady as i32;
    };
    let Ok(sector_count) = usize::try_from(count) else {
        return DiskResult::InvalidParam as i32;
    };
    // SAFETY: FatFs passes a valid buffer of `count * 512` bytes; `Sector` has alignment 1.
    let src = unsafe { slice::from_raw_parts(buff.cast::<Sector>(), sector_count) };
    // SAFETY: `disk` was registered with a valid context pointer.
    unsafe { (disk.write_sectors)(disk.ctx, sector, src) as i32 }
}

/// `FatFs` R0.15 callback: device control (`CTRL_SYNC`, `GET_SECTOR_COUNT`, `GET_SECTOR_SIZE`, `GET_BLOCK_SIZE`).
///
/// # Safety
///
/// When `cmd` expects an output pointer (`GET_SECTOR_COUNT`, `GET_SECTOR_SIZE`, `GET_BLOCK_SIZE`),
/// `buff` must point to properly aligned writable memory of the corresponding integer type.
#[no_mangle]
pub unsafe extern "C" fn disk_ioctl(pdrv: u8, cmd: u8, buff: *mut c_void) -> i32 {
    let Some(disk) = active_disk(pdrv) else {
        return DiskResult::NotReady as i32;
    };

    let result = match cmd {
        CTRL_SYNC => {
            // SAFETY: `disk` was registered with a valid context pointer.
            unsafe { (disk.sync)(disk.ctx) }
        }
        GET_SECTOR_COUNT => {
            if buff.is_null() {
                DiskResult::InvalidParam
            } else {
                // SAFETY: `disk` context is valid; caller provides writable `u32` pointer.
                match unsafe { (disk.sector_count)(disk.ctx) } {
                    Some(count) => {
                        // SAFETY: `buff` is non-null and caller guarantees writable `u32`.
                        unsafe { buff.cast::<u32>().write_unaligned(count) };
                        DiskResult::Ok
                    }
                    None => DiskResult::Error,
                }
            }
        }
        GET_SECTOR_SIZE => {
            if buff.is_null() {
                DiskResult::InvalidParam
            } else {
                // SAFETY: Caller provides writable `u16` buffer per FatFs `GET_SECTOR_SIZE`.
                unsafe { buff.cast::<u16>().write_unaligned(SECTOR_SIZE_U16) };
                DiskResult::Ok
            }
        }
        GET_BLOCK_SIZE => {
            if buff.is_null() {
                DiskResult::InvalidParam
            } else {
                // SAFETY: `disk` context is valid; caller provides writable `u32` buffer.
                let erase_sectors = unsafe { (disk.erase_block_sectors)(disk.ctx) };
                // SAFETY: `buff` is non-null and caller guarantees writable `u32`.
                unsafe { buff.cast::<u32>().write_unaligned(erase_sectors) };
                DiskResult::Ok
            }
        }
        _ => DiskResult::InvalidParam,
    };

    result as i32
}

/// `FatFs` R0.15 timestamp callback returning a deterministic DOS timestamp (`2026-01-01 00:00:00`).
#[no_mangle]
pub extern "C" fn get_fattime() -> u32 {
    // Bits 31:25 = year since 1980 (46 -> 2026), 24:21 = month (1), 20:16 = day (1).
    (46 << 25) | (1 << 21) | (1 << 16)
}
