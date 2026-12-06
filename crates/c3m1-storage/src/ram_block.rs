//! In-memory [`BlockDevice`] test double supporting card-removal and fault injection.

use core::fmt;

use crate::block::{BlockDevice, Sector, BLOCK_SIZE};
use crate::error::StorageError;

/// Simulated hardware fault injected by [`RamBlockDevice`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RamBlockError {
    /// Simulated CRC or DMA bus error.
    InjectedIoFault,
}

impl fmt::Display for RamBlockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InjectedIoFault => f.write_str("injected ram block device I/O fault"),
        }
    }
}

impl core::error::Error for RamBlockError {}

/// Fixed-capacity `no_std` in-memory block device for host testing.
#[derive(Debug, Clone)]
pub struct RamBlockDevice<const BLOCKS: usize> {
    sectors: [Sector; BLOCKS],
    card_present: bool,
    fail_next_io: bool,
    read_ops: u32,
    write_ops: u32,
}

impl<const BLOCKS: usize> Default for RamBlockDevice<BLOCKS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const BLOCKS: usize> RamBlockDevice<BLOCKS> {
    /// Creates a zero-initialized in-memory block device with a card seated.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            sectors: [[0u8; BLOCK_SIZE]; BLOCKS],
            card_present: true,
            fail_next_io: false,
            read_ops: 0,
            write_ops: 0,
        }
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

    /// Returns an immutable reference to sector `lba`, if within capacity.
    #[must_use]
    pub fn sector(&self, lba: usize) -> Option<&Sector> {
        self.sectors.get(lba)
    }

    /// Returns a mutable reference to sector `lba`, if within capacity.
    #[must_use]
    pub fn sector_mut(&mut self, lba: usize) -> Option<&mut Sector> {
        self.sectors.get_mut(lba)
    }

    /// Returns the total number of successful sector reads performed.
    #[must_use]
    pub const fn read_ops(&self) -> u32 {
        self.read_ops
    }

    /// Returns the total number of successful sector writes performed.
    #[must_use]
    pub const fn write_ops(&self) -> u32 {
        self.write_ops
    }

    fn validate_range(start_lba: u32, len: usize) -> Result<usize, StorageError<RamBlockError>> {
        let total = u32::try_from(BLOCKS).unwrap_or(u32::MAX);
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
        if end > BLOCKS {
            return Err(StorageError::OutOfBounds {
                lba: start_lba,
                count,
                total_blocks: total,
            });
        }
        Ok(start)
    }
}

impl<const BLOCKS: usize> BlockDevice for RamBlockDevice<BLOCKS> {
    type Error = RamBlockError;

    fn read_blocks(
        &mut self,
        start_lba: u32,
        dst: &mut [Sector],
    ) -> Result<(), StorageError<Self::Error>> {
        if !self.card_present {
            return Err(StorageError::CardRemoved);
        }
        if self.fail_next_io {
            self.fail_next_io = false;
            return Err(StorageError::Device(RamBlockError::InjectedIoFault));
        }

        let start = Self::validate_range(start_lba, dst.len())?;
        dst.copy_from_slice(&self.sectors[start..start + dst.len()]);
        self.read_ops = self.read_ops.saturating_add(1);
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
        if self.fail_next_io {
            self.fail_next_io = false;
            return Err(StorageError::Device(RamBlockError::InjectedIoFault));
        }

        let start = Self::validate_range(start_lba, src.len())?;
        self.sectors[start..start + src.len()].copy_from_slice(src);
        self.write_ops = self.write_ops.saturating_add(1);
        Ok(())
    }

    fn num_blocks(&mut self) -> Result<u32, StorageError<Self::Error>> {
        if !self.card_present {
            return Err(StorageError::CardRemoved);
        }
        u32::try_from(BLOCKS).map_err(|_| StorageError::OutOfBounds {
            lba: 0,
            count: 0,
            total_blocks: u32::MAX,
        })
    }

    fn is_card_present(&self) -> bool {
        self.card_present
    }
}
