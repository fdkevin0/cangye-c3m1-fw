//! Unified in-memory [`BlockDevice`] with optional FAT16 formatting and host file read-back.

use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::{BlockDevice, Sector, StorageError, BLOCK_SIZE};

/// Simulated hardware fault injected by [`RamBlockDevice`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RamBlockError {
    InjectedIoFault,
}

impl fmt::Display for RamBlockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("injected ram block device I/O fault")
    }
}

impl core::error::Error for RamBlockError {}

/// Heap-backed in-memory [`BlockDevice`] supporting FAT16 formatting, card removal, and fault injection.
#[derive(Debug, Clone)]
pub struct RamBlockDevice {
    sectors: Vec<Sector>,
    card_present: bool,
    fail_next_io: bool,
    read_ops: u32,
    write_ops: u32,
}

impl RamBlockDevice {
    /// Creates a zero-initialized in-memory block device of `blocks` sectors with card seated.
    #[must_use]
    pub fn new(blocks: usize) -> Self {
        Self {
            sectors: vec![[0u8; BLOCK_SIZE]; blocks],
            card_present: true,
            fail_next_io: false,
            read_ops: 0,
            write_ops: 0,
        }
    }

    /// Creates a freshly MBR+FAT16-formatted virtual SD card (`4_160..=65_535` sectors).
    ///
    /// # Panics
    /// Panics if `total_sectors` is outside the 1-sector-per-cluster FAT16 range `4_160..=65_535`.
    #[must_use]
    pub fn formatted_fat16(total_sectors: u32) -> Self {
        let mut dev =
            Self::new(usize::try_from(total_sectors).expect("sector count fits in usize"));
        dev.format_fat16();
        dev
    }

    /// Formats the backing sectors in place with a single primary MBR + FAT16 partition.
    ///
    /// # Panics
    /// Panics if `self.sectors.len()` is outside `4_160..=65_535`.
    pub fn format_fat16(&mut self) {
        const PART_START: u32 = 1;
        const RESERVED: u16 = 1;
        const FAT_COUNT: u8 = 2;
        const ROOT_ENTRIES: u16 = 512;

        let total = u32::try_from(self.sectors.len()).expect("sector count fits in u32");
        assert!(
            (4_160..=65_535).contains(&total),
            "FAT16 1-sector/cluster requires 4160..=65535 sectors, got {total}"
        );
        let part_sectors = total - PART_START;
        let part_sectors_u16 = u16::try_from(part_sectors).expect("partition sectors fit in u16");
        let fat_sectors =
            u16::try_from(part_sectors.div_ceil(256)).expect("FAT sectors fit in u16");

        self.sectors.fill([0u8; BLOCK_SIZE]);

        // MBR (LBA 0): primary FAT16 LBA partition at LBA 1.
        let mbr = &mut self.sectors[0];
        mbr[446 + 4] = 0x0E;
        mbr[446 + 8..446 + 12].copy_from_slice(&PART_START.to_le_bytes());
        mbr[446 + 12..446 + 16].copy_from_slice(&part_sectors.to_le_bytes());
        mbr[510..512].copy_from_slice(&[0x55, 0xAA]);

        // FAT16 BPB (LBA 1).
        let bpb = &mut self.sectors[PART_START as usize];
        bpb[0..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
        bpb[3..11].copy_from_slice(b"C3M1DISK");
        bpb[11..13].copy_from_slice(&512u16.to_le_bytes());
        bpb[13] = 1;
        bpb[14..16].copy_from_slice(&RESERVED.to_le_bytes());
        bpb[16] = FAT_COUNT;
        bpb[17..19].copy_from_slice(&ROOT_ENTRIES.to_le_bytes());
        bpb[19..21].copy_from_slice(&part_sectors_u16.to_le_bytes());
        bpb[21] = 0xF8;
        bpb[22..24].copy_from_slice(&fat_sectors.to_le_bytes());
        bpb[24..26].copy_from_slice(&63u16.to_le_bytes());
        bpb[26..28].copy_from_slice(&255u16.to_le_bytes());
        bpb[28..32].copy_from_slice(&PART_START.to_le_bytes());
        bpb[38] = 0x29;
        bpb[43..54].copy_from_slice(b"C3M1_CARD  ");
        bpb[54..62].copy_from_slice(b"FAT16   ");
        bpb[510..512].copy_from_slice(&[0x55, 0xAA]);

        // FAT1 and FAT2 reserved cluster markers (clusters 0 & 1).
        let fat1 = PART_START as usize + usize::from(RESERVED);
        let fat2 = fat1 + usize::from(fat_sectors);
        self.sectors[fat1][0..4].copy_from_slice(&[0xF8, 0xFF, 0xFF, 0xFF]);
        self.sectors[fat2][0..4].copy_from_slice(&[0xF8, 0xFF, 0xFF, 0xFF]);
    }

    /// Reads an entire file from the FAT16 root directory without disturbing active handles.
    ///
    /// # Errors
    /// Returns `CardRemoved` if absent, or `FilesystemError` / `InvalidFilename` on read failure.
    #[cfg(feature = "sdmmc")]
    pub fn read_root_file(&self, name: &str) -> Result<Vec<u8>, StorageError<RamBlockError>> {
        use embedded_sdmmc::{Mode, VolumeIdx, VolumeManager};

        use crate::sdmmc::{map_sdmmc_error, FixedTimeSource, SdmmcBlockBridge};

        if !self.card_present {
            return Err(StorageError::CardRemoved);
        }
        let mgr: VolumeManager<_, _, 4, 2, 1> =
            VolumeManager::new_with_limits(SdmmcBlockBridge::new(self.clone()), FixedTimeSource, 1);
        let vol = mgr.open_raw_volume(VolumeIdx(0)).map_err(map_sdmmc_error)?;
        let dir = mgr.open_root_dir(vol).map_err(map_sdmmc_error)?;
        let file = mgr
            .open_file_in_dir(dir, name, Mode::ReadOnly)
            .map_err(map_sdmmc_error)?;
        let len = mgr.file_length(file).map_err(map_sdmmc_error)?;
        let mut out = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
        let mut chunk = [0u8; 4096];
        loop {
            let n = mgr.read(file, &mut chunk).map_err(map_sdmmc_error)?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..n]);
        }
        let _ = mgr.close_file(file);
        let _ = mgr.close_dir(dir);
        let _ = mgr.close_volume(vol);
        Ok(out)
    }

    /// Simulates inserting the SD card into the slot.
    pub fn insert_card(&mut self) {
        self.card_present = true;
    }

    /// Simulates physically removing the SD card from the slot.
    pub fn remove_card(&mut self) {
        self.card_present = false;
    }

    /// Arms a one-shot hardware I/O fault on the next read or write transfer.
    pub fn fail_next_io(&mut self) {
        self.fail_next_io = true;
    }

    /// Returns total successful `read_blocks` calls performed.
    #[must_use]
    pub const fn read_ops(&self) -> u32 {
        self.read_ops
    }

    /// Returns total successful `write_blocks` calls performed.
    #[must_use]
    pub const fn write_ops(&self) -> u32 {
        self.write_ops
    }

    fn prepare_io(
        &mut self,
        start_lba: u32,
        len: usize,
    ) -> Result<usize, StorageError<RamBlockError>> {
        if !self.card_present {
            return Err(StorageError::CardRemoved);
        }
        if self.fail_next_io {
            self.fail_next_io = false;
            return Err(StorageError::Device(RamBlockError::InjectedIoFault));
        }
        let total = u32::try_from(self.sectors.len()).unwrap_or(u32::MAX);
        let count = u32::try_from(len).unwrap_or(u32::MAX);
        let oob = || StorageError::OutOfBounds {
            lba: start_lba,
            count,
            total_blocks: total,
        };
        let start = usize::try_from(start_lba).map_err(|_| oob())?;
        let end = start.checked_add(len).ok_or_else(oob)?;
        if end > self.sectors.len() {
            return Err(oob());
        }
        Ok(start)
    }
}

impl BlockDevice for RamBlockDevice {
    type Error = RamBlockError;

    fn read_blocks(
        &mut self,
        start_lba: u32,
        dst: &mut [Sector],
    ) -> Result<(), StorageError<Self::Error>> {
        let start = self.prepare_io(start_lba, dst.len())?;
        dst.copy_from_slice(&self.sectors[start..start + dst.len()]);
        self.read_ops = self.read_ops.saturating_add(1);
        Ok(())
    }

    fn write_blocks(
        &mut self,
        start_lba: u32,
        src: &[Sector],
    ) -> Result<(), StorageError<Self::Error>> {
        let start = self.prepare_io(start_lba, src.len())?;
        self.sectors[start..start + src.len()].copy_from_slice(src);
        self.write_ops = self.write_ops.saturating_add(1);
        Ok(())
    }

    fn num_blocks(&mut self) -> Result<u32, StorageError<Self::Error>> {
        if !self.card_present {
            return Err(StorageError::CardRemoved);
        }
        u32::try_from(self.sectors.len()).map_err(|_| StorageError::OutOfBounds {
            lba: 0,
            count: 0,
            total_blocks: u32::MAX,
        })
    }

    fn is_card_present(&self) -> bool {
        self.card_present
    }
}
