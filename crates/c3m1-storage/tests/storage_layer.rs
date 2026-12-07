//! Host unit and FAT16 integration tests for `c3m1-storage`.

use c3m1_core::{build_dng_header, CaptureFilename, DngConfig};
use c3m1_storage::{
    BlockDevice, RamBlockDevice, RamBlockError, SdmmcBlockBridge, SdmmcStorage, Storage,
    StorageError as E, BLOCK_SIZE,
};
use embedded_sdmmc::{Block, BlockCount, BlockDevice as SdmmcBlockDevice, BlockIdx};

#[test]
fn ram_block_device_enforces_bounds_card_presence_and_fault_injection() {
    let mut dev = RamBlockDevice::new(8);
    assert!(dev.is_card_present() && dev.num_blocks() == Ok(8));

    let wr = [[0xA5u8; BLOCK_SIZE], [0x5Au8; BLOCK_SIZE]];
    let mut rd = [[0u8; BLOCK_SIZE]; 2];
    assert_eq!((dev.write_blocks(2, &wr), dev.write_ops()), (Ok(()), 1));
    assert_eq!((dev.read_blocks(2, &mut rd), dev.read_ops()), (Ok(()), 1));
    assert_eq!(rd, wr);

    let oob = |lba| {
        Err(E::OutOfBounds {
            lba,
            count: 2,
            total_blocks: 8,
        })
    };
    assert_eq!(dev.read_blocks(7, &mut rd), oob(7));
    assert_eq!(dev.write_blocks(u32::MAX, &wr), oob(u32::MAX));

    dev.fail_next_io();
    assert_eq!(
        dev.read_blocks(0, &mut rd[..1]),
        Err(E::Device(RamBlockError::InjectedIoFault))
    );
    assert_eq!(dev.read_blocks(0, &mut rd[..1]), Ok(()));

    dev.remove_card();
    assert!(!dev.is_card_present());
    assert_eq!(dev.num_blocks(), Err(E::CardRemoved));
    assert_eq!(dev.read_blocks(0, &mut rd[..1]), Err(E::CardRemoved));
    assert_eq!(dev.write_blocks(0, &wr[..1]), Err(E::CardRemoved));

    dev.insert_card();
    assert_eq!(dev.num_blocks(), Ok(8));
}

#[test]
fn sdmmc_block_bridge_batches_multiblock_transfers_and_propagates_card_removal() {
    let bridge = SdmmcBlockBridge::new(RamBlockDevice::new(10));
    assert_eq!(bridge.num_blocks(), Ok(BlockCount(10)));

    // Single-block transfer (zero-copy fast path).
    let mut single = Block::new();
    (single.contents[0], single.contents[511]) = (0xDE, 0xAD);
    assert_eq!(bridge.write(&[single], BlockIdx(1)), Ok(()));
    let mut dst_single = [Block::new()];
    assert_eq!(bridge.read(&mut dst_single, BlockIdx(1)), Ok(()));
    assert_eq!(
        (dst_single[0].contents[0], dst_single[0].contents[511]),
        (0xDE, 0xAD)
    );

    // 3-block transfer batches into 1 multi-block call; 6-block transfer batches into 2 (4 + 2).
    let fill = |base: u8, i: usize| Block {
        contents: [base + u8::try_from(i).unwrap(); BLOCK_SIZE],
    };
    let three: [Block; 3] = core::array::from_fn(|i| fill(0x10, i));
    assert_eq!(bridge.write(&three, BlockIdx(2)), Ok(()));
    assert_eq!(bridge.with_device(RamBlockDevice::write_ops), 2);
    let mut out3: [Block; 3] = core::array::from_fn(|_| Block::new());
    assert_eq!(bridge.read(&mut out3, BlockIdx(2)), Ok(()));
    assert_eq!(bridge.with_device(RamBlockDevice::read_ops), 2);
    assert_eq!(out3.map(|b| b.contents[0]), [0x10, 0x11, 0x12]);

    let six: [Block; 6] = core::array::from_fn(|i| fill(0xA0, i));
    assert_eq!(bridge.write(&six, BlockIdx(4)), Ok(()));
    assert_eq!(bridge.with_device(RamBlockDevice::write_ops), 4);
    let mut out6: [Block; 6] = core::array::from_fn(|_| Block::new());
    assert_eq!(bridge.read(&mut out6, BlockIdx(4)), Ok(()));
    assert_eq!(bridge.with_device(RamBlockDevice::read_ops), 4);
    assert_eq!(
        out6.map(|b| b.contents[511]),
        [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5]
    );

    bridge.with_device_mut(RamBlockDevice::remove_card);
    assert_eq!(bridge.num_blocks(), Err(E::CardRemoved));
    assert_eq!(
        bridge.read(&mut dst_single, BlockIdx(1)),
        Err(E::CardRemoved)
    );
    assert_eq!(
        bridge.write(&[dst_single[0].clone()], BlockIdx(1)),
        Err(E::CardRemoved)
    );
}

#[test]
fn sdmmc_storage_handles_unmounted_and_unformatted_errors() {
    let mut storage = SdmmcStorage::new(RamBlockDevice::new(8));
    let name = CaptureFilename::format(1).unwrap();

    assert_eq!(storage.create_file(&name), Err(E::NotMounted));
    assert_eq!(storage.scan_max_index(), Err(E::NotMounted));
    assert_eq!(storage.mount(), Err(E::FilesystemError));

    storage.with_device_mut(RamBlockDevice::remove_card);
    assert_eq!(storage.mount(), Err(E::CardRemoved));
}

#[test]
fn sdmmc_storage_mounts_fat16_writes_aligned_dng_reads_back_and_scans_max_index() {
    let mut storage = SdmmcStorage::new(RamBlockDevice::formatted_fat16(4_200));
    assert_eq!(storage.mount(), Ok(()));
    assert!(storage.is_mounted());
    assert_eq!(storage.scan_max_index(), Ok(None));

    let first = CaptureFilename::format(1).unwrap();
    let second = CaptureFilename::format(10_000).unwrap();
    let mut handle = storage.create_file(&first).unwrap();

    assert_eq!(
        storage.write_aligned(&mut handle, &[0u8; 100]),
        Err(E::UnalignedWrite { len: 100 })
    );
    assert_eq!(storage.create_file(&second), Err(E::AlreadyOpen));

    let (header, payload) = (
        build_dng_header(&DngConfig::vga_8bit()),
        [0x42u8; BLOCK_SIZE],
    );
    assert_eq!(storage.write_aligned(&mut handle, &header), Ok(512));
    assert_eq!(storage.write_aligned(&mut handle, &payload), Ok(512));
    assert_eq!(
        (storage.close(handle), storage.scan_max_index()),
        (Ok(()), Ok(Some(1)))
    );

    // Verify read_root_file returns exact header + payload bytes.
    let raw = storage
        .with_device_mut(|d| d.read_root_file(first.as_str()))
        .unwrap();
    assert_eq!(
        (raw.len(), &raw[..512], &raw[512..]),
        (1024, header.as_slice(), payload.as_slice())
    );

    // Shot #10000 exercises strict 8.3 compatibility past stock firmware's 9999 cliff.
    let mut h2 = storage.create_file(&second).unwrap();
    assert_eq!(storage.write_aligned(&mut h2, &header), Ok(512));
    assert_eq!(
        (storage.close(h2), storage.scan_max_index()),
        (Ok(()), Ok(Some(10_000)))
    );

    storage.with_device_mut(RamBlockDevice::remove_card);
    assert_eq!(
        (storage.scan_max_index(), storage.mount()),
        (Err(E::CardRemoved), Err(E::CardRemoved))
    );
}
