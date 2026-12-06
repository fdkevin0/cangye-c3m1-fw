//! Host unit and FAT16 integration tests for `c3m1-storage`.

use c3m1_core::{build_dng_header, CaptureFilename, DngConfig};
use c3m1_storage::{
    BlockDevice, PureRustStorage, RamBlockDevice, RamBlockError, SdmmcBlockBridge, Sector, Storage,
    StorageError, BLOCK_SIZE,
};
use embedded_sdmmc::{Block, BlockCount, BlockDevice as SdmmcBlockDevice, BlockIdx};

/// Heap-backed in-memory block device sized for a real FAT16 image (`>= 4085` clusters).
struct Fat16Disk {
    sectors: Vec<Sector>,
    card_present: bool,
}

impl Fat16Disk {
    fn new_formatted() -> Self {
        const TOTAL_SECTORS: u32 = 4200;
        const PART_START: u32 = 1;
        const PART_SECTORS: u32 = TOTAL_SECTORS - PART_START;
        const RESERVED_SECTORS: u16 = 1;
        const FAT_COUNT: u8 = 2;
        const ROOT_ENTRIES: u16 = 512;
        const FAT_SECTORS: u16 = 17;

        let mut sectors = vec![[0u8; BLOCK_SIZE]; usize::try_from(TOTAL_SECTORS).unwrap()];

        // MBR (LBA 0): single primary FAT16 LBA partition starting at LBA 1.
        let mbr = &mut sectors[0];
        mbr[446 + 4] = 0x0E; // FAT16 LBA partition type
        mbr[446 + 8..446 + 12].copy_from_slice(&PART_START.to_le_bytes());
        mbr[446 + 12..446 + 16].copy_from_slice(&PART_SECTORS.to_le_bytes());
        mbr[510] = 0x55;
        mbr[511] = 0xAA;

        // FAT16 Boot Parameter Block (LBA 1).
        let bpb = &mut sectors[PART_START as usize];
        bpb[0..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
        bpb[3..11].copy_from_slice(b"C3M1TEST");
        bpb[11..13].copy_from_slice(&512u16.to_le_bytes());
        bpb[13] = 1; // 1 sector per cluster (>= 4132 data clusters -> valid FAT16)
        bpb[14..16].copy_from_slice(&RESERVED_SECTORS.to_le_bytes());
        bpb[16] = FAT_COUNT;
        bpb[17..19].copy_from_slice(&ROOT_ENTRIES.to_le_bytes());
        bpb[19..21].copy_from_slice(&u16::try_from(PART_SECTORS).unwrap().to_le_bytes());
        bpb[21] = 0xF8; // fixed disk media descriptor
        bpb[22..24].copy_from_slice(&FAT_SECTORS.to_le_bytes());
        bpb[24..26].copy_from_slice(&63u16.to_le_bytes());
        bpb[26..28].copy_from_slice(&255u16.to_le_bytes());
        bpb[28..32].copy_from_slice(&PART_START.to_le_bytes());
        bpb[38] = 0x29;
        bpb[43..54].copy_from_slice(b"C3M1_CARD  ");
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
}

impl BlockDevice for Fat16Disk {
    type Error = RamBlockError;

    fn read_blocks(
        &mut self,
        start_lba: u32,
        dst: &mut [Sector],
    ) -> Result<(), StorageError<Self::Error>> {
        let total = u32::try_from(self.sectors.len()).unwrap();
        let start = usize::try_from(start_lba).unwrap();
        let end = start + dst.len();
        let available = self
            .card_present
            .then_some(())
            .ok_or(StorageError::CardRemoved);
        available?;
        let slice = self
            .sectors
            .get(start..end)
            .ok_or(StorageError::OutOfBounds {
                lba: start_lba,
                count: u32::try_from(dst.len()).unwrap(),
                total_blocks: total,
            })?;
        dst.copy_from_slice(slice);
        Ok(())
    }

    fn write_blocks(
        &mut self,
        start_lba: u32,
        src: &[Sector],
    ) -> Result<(), StorageError<Self::Error>> {
        let total = u32::try_from(self.sectors.len()).unwrap();
        let start = usize::try_from(start_lba).unwrap();
        let end = start + src.len();
        let available = self
            .card_present
            .then_some(())
            .ok_or(StorageError::CardRemoved);
        available?;
        let slice = self
            .sectors
            .get_mut(start..end)
            .ok_or(StorageError::OutOfBounds {
                lba: start_lba,
                count: u32::try_from(src.len()).unwrap(),
                total_blocks: total,
            })?;
        slice.copy_from_slice(src);
        Ok(())
    }

    fn num_blocks(&mut self) -> Result<u32, StorageError<Self::Error>> {
        self.card_present
            .then(|| u32::try_from(self.sectors.len()).unwrap())
            .ok_or(StorageError::CardRemoved)
    }

    fn is_card_present(&self) -> bool {
        self.card_present
    }
}

#[test]
fn ram_block_device_enforces_bounds_card_presence_and_fault_injection() {
    let mut dev = RamBlockDevice::<8>::new();
    assert!(dev.is_card_present());
    assert_eq!(dev.num_blocks(), Ok(8));

    let write_sectors = [[0xA5u8; BLOCK_SIZE], [0x5Au8; BLOCK_SIZE]];
    assert_eq!(dev.write_blocks(2, &write_sectors), Ok(()));
    assert_eq!(dev.write_ops(), 1);

    let mut read_back = [[0u8; BLOCK_SIZE]; 2];
    assert_eq!(dev.read_blocks(2, &mut read_back), Ok(()));
    assert_eq!(dev.read_ops(), 1);
    assert_eq!(read_back, write_sectors);

    // Out-of-bounds reads and writes fail without mutating storage.
    assert_eq!(
        dev.read_blocks(7, &mut read_back),
        Err(StorageError::OutOfBounds {
            lba: 7,
            count: 2,
            total_blocks: 8,
        })
    );
    assert_eq!(
        dev.write_blocks(u32::MAX, &write_sectors),
        Err(StorageError::OutOfBounds {
            lba: u32::MAX,
            count: 2,
            total_blocks: 8,
        })
    );

    // Injected hardware fault triggers once, then subsequent I/O succeeds.
    dev.fail_next_io();
    assert_eq!(
        dev.read_blocks(0, &mut read_back[..1]),
        Err(StorageError::Device(RamBlockError::InjectedIoFault))
    );
    assert_eq!(dev.read_blocks(0, &mut read_back[..1]), Ok(()));

    // Card removal blocks reads, writes, and capacity queries cleanly.
    dev.remove_card();
    assert!(!dev.is_card_present());
    assert_eq!(dev.num_blocks(), Err(StorageError::CardRemoved));
    assert_eq!(
        dev.read_blocks(0, &mut read_back[..1]),
        Err(StorageError::CardRemoved)
    );
    assert_eq!(
        dev.write_blocks(0, &write_sectors[..1]),
        Err(StorageError::CardRemoved)
    );

    dev.insert_card();
    assert_eq!(dev.num_blocks(), Ok(8));
}

#[test]
fn sdmmc_block_bridge_transfers_sectors_and_propagates_card_removal() {
    let bridge = SdmmcBlockBridge::new(RamBlockDevice::<4>::new());
    assert_eq!(bridge.num_blocks(), Ok(BlockCount(4)));

    let mut src_block = Block::new();
    src_block.contents[0] = 0xDE;
    src_block.contents[511] = 0xAD;
    assert_eq!(bridge.write(&[src_block], BlockIdx(1)), Ok(()));

    let mut dst_block = [Block::new()];
    assert_eq!(bridge.read(&mut dst_block, BlockIdx(1)), Ok(()));
    assert_eq!(dst_block[0].contents[0], 0xDE);
    assert_eq!(dst_block[0].contents[511], 0xAD);

    bridge.with_device_mut(RamBlockDevice::remove_card);
    assert_eq!(bridge.num_blocks(), Err(StorageError::CardRemoved));
    assert_eq!(
        bridge.read(&mut dst_block, BlockIdx(1)),
        Err(StorageError::CardRemoved)
    );
    assert_eq!(
        bridge.write(&[dst_block[0].clone()], BlockIdx(1)),
        Err(StorageError::CardRemoved)
    );
}

#[test]
fn pure_rust_storage_handles_unmounted_and_unformatted_errors() {
    let mut storage = PureRustStorage::new(RamBlockDevice::<8>::new());
    let name = CaptureFilename::format(1).unwrap();

    assert_eq!(storage.create_file(&name), Err(StorageError::NotMounted));
    assert_eq!(storage.scan_max_index(), Err(StorageError::NotMounted));
    assert_eq!(storage.mount(), Err(StorageError::FilesystemError));

    storage.with_device_mut(RamBlockDevice::remove_card);
    assert_eq!(storage.mount(), Err(StorageError::CardRemoved));
}

#[test]
fn pure_rust_storage_mounts_fat16_writes_aligned_dng_and_scans_max_index() {
    let mut storage = PureRustStorage::new(Fat16Disk::new_formatted());

    assert_eq!(storage.mount(), Ok(()));
    assert!(storage.is_mounted());
    assert_eq!(storage.scan_max_index(), Ok(None));

    // Write shot #1 with a real 512-byte DNG 1.4 header + aligned payload sector.
    let first_name = CaptureFilename::format(1).unwrap();
    let mut handle = storage.create_file(&first_name).unwrap();

    // Unaligned writes must be rejected before hitting storage.
    assert_eq!(
        storage.write_aligned(&mut handle, &[0u8; 100]),
        Err(StorageError::UnalignedWrite { len: 100 })
    );

    // Concurrent second open must be rejected cleanly.
    let second_name = CaptureFilename::format(10_000).unwrap();
    assert_eq!(
        storage.create_file(&second_name),
        Err(StorageError::AlreadyOpen)
    );

    let header = build_dng_header(&DngConfig::vga_8bit());
    let payload_sector = [0x42u8; BLOCK_SIZE];
    assert_eq!(storage.write_aligned(&mut handle, &header), Ok(512));
    assert_eq!(storage.write_aligned(&mut handle, &payload_sector), Ok(512));
    assert_eq!(storage.close(handle), Ok(()));
    assert_eq!(storage.scan_max_index(), Ok(Some(1)));

    // Write shot #10000 (verifying strict 8.3 compatibility past stock firmware's 9999 cliff).
    let mut handle2 = storage.create_file(&second_name).unwrap();
    assert_eq!(storage.write_aligned(&mut handle2, &header), Ok(512));
    assert_eq!(storage.close(handle2), Ok(()));
    assert_eq!(storage.scan_max_index(), Ok(Some(10_000)));

    // Removing the card mid-session propagates CardRemoved immediately.
    storage.with_device_mut(|disk| disk.card_present = false);
    assert_eq!(storage.scan_max_index(), Err(StorageError::CardRemoved));
    assert_eq!(storage.mount(), Err(StorageError::CardRemoved));
}
