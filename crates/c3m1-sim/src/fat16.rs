//! Heap-backed in-memory FAT16 virtual SD card implementing [`BlockDevice`].

use c3m1_storage::{
    BlockDevice, FixedTimeSource, RamBlockError, SdmmcBlockBridge, Sector, StorageError, BLOCK_SIZE,
};
use embedded_sdmmc::{Mode, VolumeIdx, VolumeManager};

use crate::error::SimError;

/// Number of 512-byte sectors on the simulated FAT16 card (~4.2 MiB, fits >12 VGA DNGs).
const TOTAL_SECTORS: u32 = 8_400;
const PART_START: u32 = 1;
const PART_SECTORS: u32 = TOTAL_SECTORS - PART_START;
const PART_SECTORS_U16: u16 = 8_399;
const RESERVED_SECTORS: u16 = 1;
const FAT_COUNT: u8 = 2;
const ROOT_ENTRIES: u16 = 512;
const FAT_SECTORS: u16 = 33;

/// In-memory FAT16 SD card image supporting card presence toggling and host read-back.
#[derive(Debug, Clone)]
pub struct SimFat16Disk {
    sectors: Vec<Sector>,
    card_present: bool,
}

impl Default for SimFat16Disk {
    fn default() -> Self {
        Self::new_formatted()
    }
}

impl SimFat16Disk {
    /// Creates a freshly formatted MBR + FAT16 virtual SD card with a card seated.
    #[must_use]
    pub fn new_formatted() -> Self {
        let mut sectors = vec![[0u8; BLOCK_SIZE]; TOTAL_SECTORS as usize];

        // MBR (LBA 0): single primary FAT16 LBA partition starting at LBA 1.
        let mbr = &mut sectors[0];
        mbr[446 + 4] = 0x0E;
        mbr[446 + 8..446 + 12].copy_from_slice(&PART_START.to_le_bytes());
        mbr[446 + 12..446 + 16].copy_from_slice(&PART_SECTORS.to_le_bytes());
        mbr[510] = 0x55;
        mbr[511] = 0xAA;

        // FAT16 Boot Parameter Block (LBA 1).
        let bpb = &mut sectors[PART_START as usize];
        bpb[0..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
        bpb[3..11].copy_from_slice(b"C3M1SIM ");
        bpb[11..13].copy_from_slice(&512u16.to_le_bytes());
        bpb[13] = 1; // 1 sector per cluster (>8,300 clusters -> valid FAT16)
        bpb[14..16].copy_from_slice(&RESERVED_SECTORS.to_le_bytes());
        bpb[16] = FAT_COUNT;
        bpb[17..19].copy_from_slice(&ROOT_ENTRIES.to_le_bytes());
        bpb[19..21].copy_from_slice(&PART_SECTORS_U16.to_le_bytes());
        bpb[21] = 0xF8;
        bpb[22..24].copy_from_slice(&FAT_SECTORS.to_le_bytes());
        bpb[24..26].copy_from_slice(&63u16.to_le_bytes());
        bpb[26..28].copy_from_slice(&255u16.to_le_bytes());
        bpb[28..32].copy_from_slice(&PART_START.to_le_bytes());
        bpb[38] = 0x29;
        bpb[43..54].copy_from_slice(b"C3M1_SIM   ");
        bpb[54..62].copy_from_slice(b"FAT16   ");
        bpb[510] = 0x55;
        bpb[511] = 0xAA;

        // FAT1 and FAT2 reserved cluster markers (clusters 0 & 1).
        let fat1_lba = (PART_START as usize) + usize::from(RESERVED_SECTORS);
        let fat2_lba = fat1_lba + usize::from(FAT_SECTORS);
        sectors[fat1_lba][0..4].copy_from_slice(&[0xF8, 0xFF, 0xFF, 0xFF]);
        sectors[fat2_lba][0..4].copy_from_slice(&[0xF8, 0xFF, 0xFF, 0xFF]);

        Self {
            sectors,
            card_present: true,
        }
    }

    /// Simulates inserting the SD card into the slot.
    pub fn insert_card(&mut self) {
        self.card_present = true;
    }

    /// Simulates removing the SD card from the slot.
    pub fn remove_card(&mut self) {
        self.card_present = false;
    }

    /// Reads an entire file from the FAT16 root directory for host verification.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Storage`] or [`SimError::DngVerification`] if the card is absent,
    /// the volume cannot be mounted, or `filename` cannot be opened and read.
    pub fn read_root_file(&self, filename: &str) -> Result<Vec<u8>, SimError> {
        if !self.card_present {
            return Err(SimError::Storage(StorageError::CardRemoved));
        }

        // Clone the in-memory image so inspection never disturbs active storage handles.
        let manager: VolumeManager<_, _, 4, 2, 1> =
            VolumeManager::new_with_limits(SdmmcBlockBridge::new(self.clone()), FixedTimeSource, 1);
        let volume = manager
            .open_raw_volume(VolumeIdx(0))
            .map_err(|_| SimError::Storage(StorageError::FilesystemError))?;
        let root_dir = manager
            .open_root_dir(volume)
            .map_err(|_| SimError::Storage(StorageError::FilesystemError))?;
        let file = manager
            .open_file_in_dir(root_dir, filename, Mode::ReadOnly)
            .map_err(|_| {
                SimError::DngVerification(format!("failed to open {filename} from FAT16 root"))
            })?;

        let file_len = manager.file_length(file).map_err(|_| {
            SimError::DngVerification(format!("failed to query length of {filename}"))
        })?;
        let mut out = Vec::with_capacity(file_len as usize);
        let mut chunk = [0u8; 4096];

        loop {
            let read = manager.read(file, &mut chunk).map_err(|_| {
                SimError::DngVerification(format!("failed while reading {filename} from FAT16"))
            })?;
            if read == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..read]);
        }

        let _ = manager.close_file(file);
        let _ = manager.close_dir(root_dir);
        let _ = manager.close_volume(volume);
        Ok(out)
    }

    fn validate_range(
        &self,
        start_lba: u32,
        len: usize,
    ) -> Result<usize, StorageError<RamBlockError>> {
        let total = u32::try_from(self.sectors.len()).unwrap_or(u32::MAX);
        let count = u32::try_from(len).map_err(|_| StorageError::OutOfBounds {
            lba: start_lba,
            count: u32::MAX,
            total_blocks: total,
        })?;
        let start = usize::try_from(start_lba).map_err(|_| StorageError::OutOfBounds {
            lba: start_lba,
            count,
            total_blocks: total,
        })?;
        let end = start.checked_add(len).ok_or(StorageError::OutOfBounds {
            lba: start_lba,
            count,
            total_blocks: total,
        })?;
        if end > self.sectors.len() {
            return Err(StorageError::OutOfBounds {
                lba: start_lba,
                count,
                total_blocks: total,
            });
        }
        Ok(start)
    }
}

impl BlockDevice for SimFat16Disk {
    type Error = RamBlockError;

    fn read_blocks(
        &mut self,
        start_lba: u32,
        dst: &mut [Sector],
    ) -> Result<(), StorageError<Self::Error>> {
        if !self.card_present {
            return Err(StorageError::CardRemoved);
        }
        let start = self.validate_range(start_lba, dst.len())?;
        dst.copy_from_slice(&self.sectors[start..start + dst.len()]);
        Ok(())
    }

    fn write_blocks(
        &mut self,
        start_lba: u32,
        src: &[Sector],
    ) -> Result<(), StorageError<Self::Error>> {
        if !self.card_present {
            return Err(StorageError::CardRemoved);
        }
        let start = self.validate_range(start_lba, src.len())?;
        self.sectors[start..start + src.len()].copy_from_slice(src);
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
