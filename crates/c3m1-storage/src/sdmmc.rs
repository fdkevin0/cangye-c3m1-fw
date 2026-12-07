//! Pure-Rust FAT16/FAT32 storage backend built on `embedded-sdmmc`.

use core::cell::RefCell;
use core::ops::ControlFlow;

use c3m1_core::CaptureFilename;
use embedded_sdmmc::{
    Block, BlockCount, BlockDevice as SdmmcBlockDevice, BlockIdx, Error as SdmmcError, Mode,
    RawDirectory, RawFile, RawVolume, TimeSource, Timestamp, VolumeIdx, VolumeManager,
};

use crate::{BlockDevice, FileHandle, Sector, Storage, StorageError, BLOCK_SIZE};

// Safe stack batch size (4 * 512 = 2 KiB) for multi-block CMD18/CMD25 transfers without `unsafe`.
const MULTI_BLOCK_BATCH: usize = 4;

/// Deterministic timestamp source (`2026-01-01 00:00:00`) for boards without an LSE RTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FixedTimeSource;

impl TimeSource for FixedTimeSource {
    fn get_timestamp(&self) -> Timestamp {
        Timestamp {
            year_since_1970: 56, // 1970 + 56 = 2026
            zero_indexed_month: 0,
            zero_indexed_day: 0,
            hours: 0,
            minutes: 0,
            seconds: 0,
        }
    }
}

/// Bridges a [`BlockDevice`] (`&mut self`) to `embedded_sdmmc::BlockDevice` (`&self`).
#[derive(Debug)]
pub struct SdmmcBlockBridge<D> {
    inner: RefCell<D>,
}

impl<D> SdmmcBlockBridge<D> {
    /// Wraps a [`BlockDevice`] for use with `embedded-sdmmc`.
    #[must_use]
    pub const fn new(device: D) -> Self {
        Self {
            inner: RefCell::new(device),
        }
    }

    /// Consumes the bridge and returns the wrapped block device.
    #[must_use]
    pub fn into_inner(self) -> D {
        self.inner.into_inner()
    }

    /// Runs a closure with shared access to the wrapped block device.
    pub fn with_device<R>(&self, f: impl FnOnce(&D) -> R) -> R {
        f(&self.inner.borrow())
    }

    /// Runs a closure with mutable access to the wrapped block device.
    pub fn with_device_mut<R>(&self, f: impl FnOnce(&mut D) -> R) -> R {
        f(&mut self.inner.borrow_mut())
    }
}

fn checked_lba<E>(start: u32, offset: usize) -> Result<u32, StorageError<E>> {
    let delta = u32::try_from(offset).unwrap_or(u32::MAX);
    u32::try_from(offset)
        .ok()
        .and_then(|d| start.checked_add(d))
        .ok_or(StorageError::OutOfBounds {
            lba: start,
            count: delta,
            total_blocks: 0,
        })
}

// Keep the 2 KiB staging buffer off the single-block stack frame.
#[inline(never)]
fn read_multi<D: BlockDevice>(
    dev: &mut D,
    blocks: &mut [Block],
    start: u32,
) -> Result<(), StorageError<D::Error>> {
    let mut batch = [[0u8; BLOCK_SIZE]; MULTI_BLOCK_BATCH];
    for (chunk_idx, chunk) in blocks.chunks_mut(MULTI_BLOCK_BATCH).enumerate() {
        let lba = checked_lba(start, chunk_idx * MULTI_BLOCK_BATCH)?;
        let dst = &mut batch[..chunk.len()];
        dev.read_blocks(lba, dst)?;
        for (block, sector) in chunk.iter_mut().zip(dst.iter()) {
            block.contents = *sector;
        }
    }
    Ok(())
}

#[inline(never)]
fn write_multi<D: BlockDevice>(
    dev: &mut D,
    blocks: &[Block],
    start: u32,
) -> Result<(), StorageError<D::Error>> {
    let mut batch = [[0u8; BLOCK_SIZE]; MULTI_BLOCK_BATCH];
    for (chunk_idx, chunk) in blocks.chunks(MULTI_BLOCK_BATCH).enumerate() {
        let lba = checked_lba(start, chunk_idx * MULTI_BLOCK_BATCH)?;
        let src: &mut [Sector] = &mut batch[..chunk.len()];
        for (sector, block) in src.iter_mut().zip(chunk.iter()) {
            *sector = block.contents;
        }
        dev.write_blocks(lba, src)?;
    }
    Ok(())
}

impl<D> SdmmcBlockDevice for SdmmcBlockBridge<D>
where
    D: BlockDevice,
    D::Error: 'static,
{
    type Error = StorageError<D::Error>;

    fn read(&self, blocks: &mut [Block], start: BlockIdx) -> Result<(), Self::Error> {
        let mut dev = self.inner.borrow_mut();
        if !dev.is_card_present() {
            return Err(StorageError::CardRemoved);
        }
        match blocks {
            [] => Ok(()),
            [b] => dev.read_blocks(start.0, core::slice::from_mut(&mut b.contents)),
            many => read_multi(&mut *dev, many, start.0),
        }
    }

    fn write(&self, blocks: &[Block], start: BlockIdx) -> Result<(), Self::Error> {
        let mut dev = self.inner.borrow_mut();
        if !dev.is_card_present() {
            return Err(StorageError::CardRemoved);
        }
        match blocks {
            [] => Ok(()),
            [b] => dev.write_blocks(start.0, core::slice::from_ref(&b.contents)),
            many => write_multi(&mut *dev, many, start.0),
        }
    }

    fn num_blocks(&self) -> Result<BlockCount, Self::Error> {
        let mut dev = self.inner.borrow_mut();
        if !dev.is_card_present() {
            return Err(StorageError::CardRemoved);
        }
        Ok(BlockCount(dev.num_blocks()?))
    }
}

/// Pure-Rust [`Storage`] implementation backed by `embedded-sdmmc` (FAT16/FAT32).
pub struct SdmmcStorage<D>
where
    D: BlockDevice,
    D::Error: 'static,
{
    manager: VolumeManager<SdmmcBlockBridge<D>, FixedTimeSource, 4, 2, 1>,
    mounted: Option<(RawVolume, RawDirectory)>,
    open_file: Option<(u32, RawFile)>,
    next_handle_id: u32,
}

impl<D> SdmmcStorage<D>
where
    D: BlockDevice,
    D::Error: 'static,
{
    /// Creates an unmounted pure-Rust storage manager wrapping `device`.
    #[must_use]
    pub fn new(device: D) -> Self {
        Self {
            manager: VolumeManager::new_with_limits(
                SdmmcBlockBridge::new(device),
                FixedTimeSource,
                1,
            ),
            mounted: None,
            open_file: None,
            next_handle_id: 1,
        }
    }

    /// Returns `true` if a volume is currently mounted.
    #[must_use]
    pub const fn is_mounted(&self) -> bool {
        self.mounted.is_some()
    }

    /// Closes any open handles and unmounts the active volume.
    pub fn unmount(&mut self) {
        if let Some((_, file)) = self.open_file.take() {
            let _ = self.manager.close_file(file);
        }
        if let Some((vol, dir)) = self.mounted.take() {
            let _ = self.manager.close_dir(dir);
            let _ = self.manager.close_volume(vol);
        }
    }

    /// Unmounts and returns the underlying block device.
    #[must_use]
    pub fn into_inner(mut self) -> D {
        self.unmount();
        self.manager.free().0.into_inner()
    }

    /// Provides mutable access to the underlying block device.
    pub fn with_device_mut<R>(&self, f: impl FnOnce(&mut D) -> R) -> R {
        self.manager.device(|bridge| bridge.with_device_mut(f))
    }

    fn ensure_card_present(&self) -> Result<(), StorageError<D::Error>> {
        self.manager
            .device(|b| b.with_device(BlockDevice::is_card_present))
            .then_some(())
            .ok_or(StorageError::CardRemoved)
    }
}

impl<D> Storage for SdmmcStorage<D>
where
    D: BlockDevice,
    D::Error: 'static,
{
    type Error = D::Error;

    fn mount(&mut self) -> Result<(), StorageError<Self::Error>> {
        self.unmount();
        self.ensure_card_present()?;
        let volume = self
            .manager
            .open_raw_volume(VolumeIdx(0))
            .map_err(map_sdmmc_error)?;
        let root_dir = self.manager.open_root_dir(volume).map_err(|err| {
            let _ = self.manager.close_volume(volume);
            map_sdmmc_error(err)
        })?;
        self.mounted = Some((volume, root_dir));
        Ok(())
    }

    fn create_file(
        &mut self,
        filename: &CaptureFilename,
    ) -> Result<FileHandle, StorageError<Self::Error>> {
        self.ensure_card_present()?;
        let Some((_, root_dir)) = self.mounted else {
            return Err(StorageError::NotMounted);
        };
        if self.open_file.is_some() {
            return Err(StorageError::AlreadyOpen);
        }
        let raw_file = self
            .manager
            .open_file_in_dir(root_dir, filename.as_str(), Mode::ReadWriteCreateOrTruncate)
            .map_err(map_sdmmc_error)?;
        let id = self.next_handle_id;
        self.next_handle_id = self.next_handle_id.wrapping_add(1).max(1);
        self.open_file = Some((id, raw_file));
        Ok(FileHandle::from_raw(id))
    }

    fn write_aligned(
        &mut self,
        handle: &mut FileHandle,
        data: &[u8],
    ) -> Result<usize, StorageError<Self::Error>> {
        if !data.len().is_multiple_of(BLOCK_SIZE) {
            return Err(StorageError::UnalignedWrite { len: data.len() });
        }
        self.ensure_card_present()?;
        let Some((_, raw_file)) = self.open_file.filter(|&(id, _)| id == handle.id()) else {
            return Err(StorageError::InvalidHandle);
        };
        self.manager
            .write(raw_file, data)
            .map_err(map_sdmmc_error)?;
        Ok(data.len())
    }

    fn close(&mut self, handle: FileHandle) -> Result<(), StorageError<Self::Error>> {
        let Some((_, raw_file)) = self.open_file.take_if(|(id, _)| *id == handle.id()) else {
            return Err(StorageError::InvalidHandle);
        };
        let (f, c) = (
            self.manager.flush_file(raw_file),
            self.manager.close_file(raw_file),
        );
        f.map_err(map_sdmmc_error)?;
        c.map_err(map_sdmmc_error)
    }

    fn scan_max_index(&mut self) -> Result<Option<u32>, StorageError<Self::Error>> {
        self.ensure_card_present()?;
        let Some((_, root_dir)) = self.mounted else {
            return Err(StorageError::NotMounted);
        };
        let mut max_index: Option<u32> = None;
        self.manager
            .iterate_dir(root_dir, |entry| {
                let (base, ext) = (entry.name.base_name(), entry.name.extension());
                if base.len() == 8 && ext.len() == 3 {
                    let mut buf = [0u8; 12];
                    buf[..8].copy_from_slice(base);
                    buf[8] = b'.';
                    buf[9..12].copy_from_slice(ext);
                    if let Some(idx) = core::str::from_utf8(&buf)
                        .ok()
                        .and_then(CaptureFilename::parse_index)
                    {
                        max_index = Some(max_index.map_or(idx, |prev| prev.max(idx)));
                    }
                }
                ControlFlow::Continue(())
            })
            .map_err(map_sdmmc_error)?;
        Ok(max_index)
    }
}

pub(crate) fn map_sdmmc_error<E>(err: SdmmcError<StorageError<E>>) -> StorageError<E>
where
    E: core::error::Error + 'static,
{
    match err {
        SdmmcError::DeviceError(inner) => inner,
        SdmmcError::FilenameError(_) => StorageError::InvalidFilename,
        SdmmcError::DiskFull | SdmmcError::NotEnoughSpace => StorageError::VolumeFull,
        SdmmcError::TooManyOpenFiles | SdmmcError::FileAlreadyOpen => StorageError::AlreadyOpen,
        SdmmcError::BadHandle => StorageError::InvalidHandle,
        SdmmcError::Unsupported => StorageError::Unsupported,
        _ => StorageError::FilesystemError,
    }
}
