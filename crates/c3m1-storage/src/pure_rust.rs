//! Pure-Rust FAT16/FAT32 storage backend built on `embedded-sdmmc`.

use core::cell::RefCell;
use core::ops::ControlFlow;

use c3m1_core::CaptureFilename;
use embedded_sdmmc::{
    Block, BlockCount, BlockDevice as SdmmcBlockDevice, BlockIdx, Error as SdmmcError, Mode,
    RawDirectory, RawFile, RawVolume, TimeSource, Timestamp, VolumeIdx, VolumeManager,
};

use crate::block::{BlockDevice, BLOCK_SIZE};
use crate::error::StorageError;
use crate::storage::{FileHandle, Storage};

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
///
/// Enforces card-presence checks prior to every sector transfer so hot-removal surfaces
/// immediately as [`StorageError::CardRemoved`].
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

impl<D> SdmmcBlockDevice for SdmmcBlockBridge<D>
where
    D: BlockDevice,
    D::Error: 'static,
{
    type Error = StorageError<D::Error>;

    fn read(&self, blocks: &mut [Block], start_block_idx: BlockIdx) -> Result<(), Self::Error> {
        let mut dev = self.inner.borrow_mut();
        if !dev.is_card_present() {
            return Err(StorageError::CardRemoved);
        }

        for (offset, block) in blocks.iter_mut().enumerate() {
            let delta = u32::try_from(offset).map_err(|_| StorageError::OutOfBounds {
                lba: start_block_idx.0,
                count: u32::MAX,
                total_blocks: 0,
            })?;
            let lba = start_block_idx
                .0
                .checked_add(delta)
                .ok_or(StorageError::OutOfBounds {
                    lba: start_block_idx.0,
                    count: delta,
                    total_blocks: 0,
                })?;
            dev.read_blocks(lba, core::slice::from_mut(&mut block.contents))?;
        }
        Ok(())
    }

    fn write(&self, blocks: &[Block], start_block_idx: BlockIdx) -> Result<(), Self::Error> {
        let mut dev = self.inner.borrow_mut();
        if !dev.is_card_present() {
            return Err(StorageError::CardRemoved);
        }

        for (offset, block) in blocks.iter().enumerate() {
            let delta = u32::try_from(offset).map_err(|_| StorageError::OutOfBounds {
                lba: start_block_idx.0,
                count: u32::MAX,
                total_blocks: 0,
            })?;
            let lba = start_block_idx
                .0
                .checked_add(delta)
                .ok_or(StorageError::OutOfBounds {
                    lba: start_block_idx.0,
                    count: delta,
                    total_blocks: 0,
                })?;
            dev.write_blocks(lba, core::slice::from_ref(&block.contents))?;
        }
        Ok(())
    }

    fn num_blocks(&self) -> Result<BlockCount, Self::Error> {
        let mut dev = self.inner.borrow_mut();
        if !dev.is_card_present() {
            return Err(StorageError::CardRemoved);
        }
        let count = dev.num_blocks()?;
        Ok(BlockCount(count))
    }
}

struct MountedState {
    volume: RawVolume,
    root_dir: RawDirectory,
}

struct OpenCaptureFile {
    handle_id: u32,
    raw_file: RawFile,
}

/// Pure-Rust [`Storage`] implementation backed by `embedded-sdmmc` (FAT16/FAT32).
pub struct PureRustStorage<D>
where
    D: BlockDevice,
    D::Error: 'static,
{
    manager: VolumeManager<SdmmcBlockBridge<D>, FixedTimeSource, 4, 2, 1>,
    mounted: Option<MountedState>,
    open_file: Option<OpenCaptureFile>,
    next_handle_id: u32,
}

impl<D> PureRustStorage<D>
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

    /// Closes any open handles and unmounts the active volume (for example after card removal).
    pub fn unmount(&mut self) {
        if let Some(open) = self.open_file.take() {
            let _ = self.manager.close_file(open.raw_file);
        }
        if let Some(mounted) = self.mounted.take() {
            let _ = self.manager.close_dir(mounted.root_dir);
            let _ = self.manager.close_volume(mounted.volume);
        }
    }

    /// Unmounts and returns the underlying block device.
    #[must_use]
    pub fn into_inner(mut self) -> D {
        self.unmount();
        let (bridge, _time) = self.manager.free();
        bridge.into_inner()
    }

    /// Provides mutable access to the underlying block device (useful in tests and diagnostics).
    pub fn with_device_mut<R>(&self, f: impl FnOnce(&mut D) -> R) -> R {
        self.manager.device(|bridge| bridge.with_device_mut(f))
    }

    fn ensure_card_present(&self) -> Result<(), StorageError<D::Error>> {
        let present = self
            .manager
            .device(|bridge| bridge.with_device(BlockDevice::is_card_present));
        if present {
            Ok(())
        } else {
            Err(StorageError::CardRemoved)
        }
    }
}

impl<D> Storage for PureRustStorage<D>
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
        let root_dir = match self.manager.open_root_dir(volume) {
            Ok(dir) => dir,
            Err(err) => {
                let _ = self.manager.close_volume(volume);
                return Err(map_sdmmc_error(err));
            }
        };

        self.mounted = Some(MountedState { volume, root_dir });
        Ok(())
    }

    fn create_file(
        &mut self,
        filename: &CaptureFilename,
    ) -> Result<FileHandle, StorageError<Self::Error>> {
        self.ensure_card_present()?;
        let Some(mounted) = self.mounted.as_ref() else {
            return Err(StorageError::NotMounted);
        };
        if self.open_file.is_some() {
            return Err(StorageError::AlreadyOpen);
        }

        let raw_file = self
            .manager
            .open_file_in_dir(
                mounted.root_dir,
                filename.as_str(),
                Mode::ReadWriteCreateOrTruncate,
            )
            .map_err(map_sdmmc_error)?;

        let handle_id = self.next_handle_id;
        self.next_handle_id = self.next_handle_id.wrapping_add(1).max(1);
        self.open_file = Some(OpenCaptureFile {
            handle_id,
            raw_file,
        });
        Ok(FileHandle::from_raw(handle_id))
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

        let Some(open) = self.open_file.as_ref() else {
            return Err(StorageError::InvalidHandle);
        };
        if open.handle_id != handle.id() {
            return Err(StorageError::InvalidHandle);
        }

        self.manager
            .write(open.raw_file, data)
            .map_err(map_sdmmc_error)?;
        Ok(data.len())
    }

    fn close(&mut self, handle: FileHandle) -> Result<(), StorageError<Self::Error>> {
        let matches = self
            .open_file
            .as_ref()
            .is_some_and(|open| open.handle_id == handle.id());
        if !matches {
            return Err(StorageError::InvalidHandle);
        }

        let open = self
            .open_file
            .take()
            .expect("open_file verified present above");
        let flush_res = self.manager.flush_file(open.raw_file);
        let close_res = self.manager.close_file(open.raw_file);
        flush_res.map_err(map_sdmmc_error)?;
        close_res.map_err(map_sdmmc_error)?;
        Ok(())
    }

    fn scan_max_index(&mut self) -> Result<Option<u32>, StorageError<Self::Error>> {
        self.ensure_card_present()?;
        let Some(mounted) = self.mounted.as_ref() else {
            return Err(StorageError::NotMounted);
        };

        let mut max_index: Option<u32> = None;
        self.manager
            .iterate_dir(mounted.root_dir, |entry| {
                let base = entry.name.base_name();
                let ext = entry.name.extension();
                if base.len() == 8 && ext.len() == 3 {
                    let mut name_buf = [0u8; 12];
                    name_buf[..8].copy_from_slice(base);
                    name_buf[8] = b'.';
                    name_buf[9..12].copy_from_slice(ext);
                    if let Ok(name_str) = core::str::from_utf8(&name_buf) {
                        if let Some(idx) = CaptureFilename::parse_index(name_str) {
                            max_index = Some(max_index.map_or(idx, |prev| prev.max(idx)));
                        }
                    }
                }
                ControlFlow::Continue(())
            })
            .map_err(map_sdmmc_error)?;

        Ok(max_index)
    }
}

fn map_sdmmc_error<E>(err: SdmmcError<StorageError<E>>) -> StorageError<E>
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
