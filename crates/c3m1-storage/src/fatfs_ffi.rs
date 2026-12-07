//! Feature-gated `FatFs` R0.15 `extern "C"` 5-callback `disk_*` FFI seam (`exFAT` builds).

use core::ffi::c_void;
use core::slice;

use crate::Sector;

/// `FatFs` `DSTATUS` bits.
pub const STA_NOINIT: u8 = 0x01;
pub const STA_NODISK: u8 = 0x02;
pub const STA_PROTECT: u8 = 0x04;

/// `FatFs` `disk_ioctl` commands.
pub const CTRL_SYNC: u8 = 0;
pub const GET_SECTOR_COUNT: u8 = 1;
pub const GET_SECTOR_SIZE: u8 = 2;
pub const GET_BLOCK_SIZE: u8 = 3;

const SECTOR_SIZE_U16: u16 = 512;

/// `FatFs` `DRESULT` status codes returned by `disk_read`, `disk_write`, and `disk_ioctl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum DiskResult {
    Ok = 0,
    Error = 1,
    WriteProtected = 2,
    NotReady = 3,
    InvalidParam = 4,
}

/// Low-level drive operations backing the 5 `FatFs` `disk_*` callbacks.
pub trait FatFsDiskOps {
    fn status(&mut self) -> u8;
    fn initialize(&mut self) -> u8;
    fn read_sectors(&mut self, start_lba: u32, dst: &mut [Sector]) -> DiskResult;
    fn write_sectors(&mut self, start_lba: u32, src: &[Sector]) -> DiskResult;
    fn sync(&mut self) -> DiskResult;
    fn sector_count(&mut self) -> Option<u32>;
    fn erase_block_sectors(&mut self) -> u32 {
        1
    }
}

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

/// Registers physical drive `0` backing `FatFs` C callbacks.
///
/// # Safety
/// `ops` must remain valid and unmoved until [`unregister_disk`], with no concurrent `disk_*` calls.
pub unsafe fn register_disk<T: FatFsDiskOps>(ops: *mut T) {
    unsafe fn status<T: FatFsDiskOps>(ctx: *mut c_void) -> u8 {
        // SAFETY: `ctx` originates from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).status() }
    }
    unsafe fn initialize<T: FatFsDiskOps>(ctx: *mut c_void) -> u8 {
        // SAFETY: `ctx` originates from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).initialize() }
    }
    unsafe fn read<T: FatFsDiskOps>(ctx: *mut c_void, lba: u32, dst: &mut [Sector]) -> DiskResult {
        // SAFETY: `ctx` originates from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).read_sectors(lba, dst) }
    }
    unsafe fn write<T: FatFsDiskOps>(ctx: *mut c_void, lba: u32, src: &[Sector]) -> DiskResult {
        // SAFETY: `ctx` originates from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).write_sectors(lba, src) }
    }
    unsafe fn sync<T: FatFsDiskOps>(ctx: *mut c_void) -> DiskResult {
        // SAFETY: `ctx` originates from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).sync() }
    }
    unsafe fn sector_count<T: FatFsDiskOps>(ctx: *mut c_void) -> Option<u32> {
        // SAFETY: `ctx` originates from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).sector_count() }
    }
    unsafe fn erase_block<T: FatFsDiskOps>(ctx: *mut c_void) -> u32 {
        // SAFETY: `ctx` originates from a valid `*mut T` in `register_disk`.
        unsafe { (&mut *ctx.cast::<T>()).erase_block_sectors() }
    }

    let vtable = DiskVtable {
        ctx: ops.cast::<c_void>(),
        status: status::<T>,
        initialize: initialize::<T>,
        read_sectors: read::<T>,
        write_sectors: write::<T>,
        sync: sync::<T>,
        sector_count: sector_count::<T>,
        erase_block_sectors: erase_block::<T>,
    };
    // SAFETY: Caller upholds exclusive single-core / non-reentrant registration contract.
    unsafe { REGISTERED_DISK = Some(vtable) };
}

/// Clears the registered `FatFs` physical drive callback table.
///
/// # Safety
/// Must not run concurrently with any active `FatFs` `disk_*` invocation.
pub unsafe fn unregister_disk() {
    // SAFETY: Caller guarantees no concurrent `disk_*` execution.
    unsafe { REGISTERED_DISK = None };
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
/// `buff` must point to at least `count * 512` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn disk_read(pdrv: u8, buff: *mut u8, sector: u32, count: u32) -> i32 {
    if buff.is_null() || count == 0 {
        return DiskResult::InvalidParam as i32;
    }
    let Some(disk) = active_disk(pdrv) else {
        return DiskResult::NotReady as i32;
    };
    let Ok(n) = usize::try_from(count) else {
        return DiskResult::InvalidParam as i32;
    };
    // SAFETY: Caller passes `count * 512` writable bytes; `Sector` has alignment 1.
    let dst = unsafe { slice::from_raw_parts_mut(buff.cast::<Sector>(), n) };
    // SAFETY: `disk` was registered with a valid context pointer.
    unsafe { (disk.read_sectors)(disk.ctx, sector, dst) as i32 }
}

/// `FatFs` R0.15 callback: writes `count` 512-byte sectors from `buff`.
///
/// # Safety
/// `buff` must point to at least `count * 512` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn disk_write(pdrv: u8, buff: *const u8, sector: u32, count: u32) -> i32 {
    if buff.is_null() || count == 0 {
        return DiskResult::InvalidParam as i32;
    }
    let Some(disk) = active_disk(pdrv) else {
        return DiskResult::NotReady as i32;
    };
    let Ok(n) = usize::try_from(count) else {
        return DiskResult::InvalidParam as i32;
    };
    // SAFETY: Caller passes `count * 512` readable bytes; `Sector` has alignment 1.
    let src = unsafe { slice::from_raw_parts(buff.cast::<Sector>(), n) };
    // SAFETY: `disk` was registered with a valid context pointer.
    unsafe { (disk.write_sectors)(disk.ctx, sector, src) as i32 }
}

/// `FatFs` R0.15 callback: device control (`CTRL_SYNC`, `GET_SECTOR_COUNT`, `GET_SECTOR_SIZE`, `GET_BLOCK_SIZE`).
///
/// # Safety
/// When `cmd` writes an output integer, `buff` must point to writable memory of that type.
#[no_mangle]
pub unsafe extern "C" fn disk_ioctl(pdrv: u8, cmd: u8, buff: *mut c_void) -> i32 {
    let Some(disk) = active_disk(pdrv) else {
        return DiskResult::NotReady as i32;
    };
    let result = match cmd {
        // SAFETY: `disk` was registered with a valid context pointer.
        CTRL_SYNC => unsafe { (disk.sync)(disk.ctx) },
        GET_SECTOR_COUNT if !buff.is_null() => {
            // SAFETY: `disk` context is valid; `buff` is non-null writable `u32`.
            match unsafe { (disk.sector_count)(disk.ctx) } {
                Some(count) => {
                    unsafe { buff.cast::<u32>().write_unaligned(count) };
                    DiskResult::Ok
                }
                None => DiskResult::Error,
            }
        }
        GET_SECTOR_SIZE if !buff.is_null() => {
            // SAFETY: `buff` is non-null writable `u16` per FatFs `GET_SECTOR_SIZE`.
            unsafe { buff.cast::<u16>().write_unaligned(SECTOR_SIZE_U16) };
            DiskResult::Ok
        }
        GET_BLOCK_SIZE if !buff.is_null() => {
            // SAFETY: `disk` context is valid; `buff` is non-null writable `u32`.
            let erase_sectors = unsafe { (disk.erase_block_sectors)(disk.ctx) };
            unsafe { buff.cast::<u32>().write_unaligned(erase_sectors) };
            DiskResult::Ok
        }
        _ => DiskResult::InvalidParam,
    };
    result as i32
}

/// `FatFs` R0.15 timestamp callback returning `2026-01-01 00:00:00` in DOS format.
#[no_mangle]
pub extern "C" fn get_fattime() -> u32 {
    (46 << 25) | (1 << 21) | (1 << 16)
}
