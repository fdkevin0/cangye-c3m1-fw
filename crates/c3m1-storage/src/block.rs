//! Sector-oriented block-device trait implemented by SDIO DMA drivers and test doubles.

use crate::error::StorageError;

/// Standard SD-card sector size in bytes.
pub const BLOCK_SIZE: usize = 512;

/// Single 512-byte storage sector.
pub type Sector = [u8; BLOCK_SIZE];

/// Low-level 512-byte block storage interface.
///
/// Embedded drivers (such as STM32F103 SDIO + DMA2 Channel 4) and host-side in-memory
/// test doubles implement this trait without knowing which filesystem backend sits above it.
pub trait BlockDevice {
    /// Driver-specific hardware or transport error.
    type Error: core::error::Error;

    /// Reads `dst.len()` contiguous 512-byte sectors starting at `start_lba`.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::CardRemoved`] if the card is absent,
    /// [`StorageError::OutOfBounds`] if the range exceeds [`Self::num_blocks`], or
    /// [`StorageError::Device`] on hardware/CRC/DMA failure.
    fn read_blocks(
        &mut self,
        start_lba: u32,
        dst: &mut [Sector],
    ) -> Result<(), StorageError<Self::Error>>;

    /// Writes `src.len()` contiguous 512-byte sectors starting at `start_lba`.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::CardRemoved`] if the card is absent,
    /// [`StorageError::OutOfBounds`] if the range exceeds [`Self::num_blocks`], or
    /// [`StorageError::Device`] on hardware/CRC/DMA failure.
    fn write_blocks(
        &mut self,
        start_lba: u32,
        src: &[Sector],
    ) -> Result<(), StorageError<Self::Error>>;

    /// Returns the total capacity of the block device in 512-byte sectors.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::CardRemoved`] if the card is absent, or
    /// [`StorageError::Device`] if card capacity cannot be queried.
    fn num_blocks(&mut self) -> Result<u32, StorageError<Self::Error>>;

    /// Returns `true` when the card-detect switch indicates a seated card.
    fn is_card_present(&self) -> bool;
}
