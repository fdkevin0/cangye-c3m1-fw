//! Strict FAT 8.3 capture filename formatting (`C3_00001.DNG`..`C3_99999.DNG`).
//!
//! Stock firmware formats `"CDI_%d.dng"`, which exceeds the 8-character FAT SFN base-name
//! limit at index `10000` (`"CDI_10000"` = 9 chars) and silently drops shots. Using a
//! 3-character prefix (`"C3_"`) plus 5 zero-padded digits guarantees strict 8.3 compliance
//! across the full `1..=99999` range.

use core::fmt;

/// First valid capture index (`C3_00001.DNG`).
pub const MIN_CAPTURE_INDEX: u32 = 1;

/// Maximum valid capture index fitting in strict FAT 8.3 (`C3_99999.DNG`).
pub const MAX_CAPTURE_INDEX: u32 = 99_999;

/// Exact byte length of a formatted `C3_NNNNN.DNG` filename.
pub const CAPTURE_FILENAME_LEN: usize = 12;

/// Errors returned when formatting or advancing capture filenames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilenameError {
    /// Capture index is `0` or exceeds [`MAX_CAPTURE_INDEX`] (`99_999`).
    IndexOutOfRange {
        /// The rejected index value.
        index: u32,
    },
    /// All `99_999` capture slots are already occupied.
    IndexExhausted,
}

impl fmt::Display for FilenameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IndexOutOfRange { index } => write!(
                f,
                "capture index {index} out of valid range {MIN_CAPTURE_INDEX}..={MAX_CAPTURE_INDEX}"
            ),
            Self::IndexExhausted => {
                write!(f, "capture index exhausted at {MAX_CAPTURE_INDEX}")
            }
        }
    }
}

impl core::error::Error for FilenameError {}

/// Validated, stack-allocated FAT 8.3 capture filename (`C3_00001.DNG`..`C3_99999.DNG`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CaptureFilename {
    bytes: [u8; CAPTURE_FILENAME_LEN],
}

impl CaptureFilename {
    /// Formats a capture index into a strict 8.3 uppercase filename (`C3_NNNNN.DNG`).
    ///
    /// # Errors
    ///
    /// Returns [`FilenameError::IndexOutOfRange`] if `index == 0` or `index > 99_999`.
    pub const fn format(index: u32) -> Result<Self, FilenameError> {
        if index < MIN_CAPTURE_INDEX || index > MAX_CAPTURE_INDEX {
            return Err(FilenameError::IndexOutOfRange { index });
        }

        let d4 = ((index / 10_000) % 10) as u8 + b'0';
        let d3 = ((index / 1_000) % 10) as u8 + b'0';
        let d2 = ((index / 100) % 10) as u8 + b'0';
        let d1 = ((index / 10) % 10) as u8 + b'0';
        let d0 = (index % 10) as u8 + b'0';

        Ok(Self {
            bytes: [b'C', b'3', b'_', d4, d3, d2, d1, d0, b'.', b'D', b'N', b'G'],
        })
    }

    /// Parses a capture index from a filename matching `C3_NNNNN.DNG` (ASCII case-insensitive).
    ///
    /// Returns `None` if the filename does not match the exact 12-byte pattern or encodes `00000`.
    #[must_use]
    pub fn parse_index(name: &str) -> Option<u32> {
        let bytes = name.as_bytes();
        if bytes.len() != CAPTURE_FILENAME_LEN {
            return None;
        }
        if !bytes[0].eq_ignore_ascii_case(&b'C')
            || bytes[1] != b'3'
            || bytes[2] != b'_'
            || bytes[8] != b'.'
            || !bytes[9].eq_ignore_ascii_case(&b'D')
            || !bytes[10].eq_ignore_ascii_case(&b'N')
            || !bytes[11].eq_ignore_ascii_case(&b'G')
        {
            return None;
        }

        let mut value: u32 = 0;
        for &digit in &bytes[3..8] {
            if !digit.is_ascii_digit() {
                return None;
            }
            value = value * 10 + u32::from(digit - b'0');
        }

        if value < MIN_CAPTURE_INDEX {
            return None;
        }
        Some(value)
    }

    /// Returns the formatted filename as an ASCII `&str`.
    #[must_use]
    #[expect(
        clippy::missing_panics_doc,
        reason = "CaptureFilename bytes are constructed exclusively from ASCII literals and digits"
    )]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes).expect("CaptureFilename is always valid ASCII")
    }

    /// Returns the underlying 12-byte ASCII buffer.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; CAPTURE_FILENAME_LEN] {
        &self.bytes
    }
}

impl fmt::Display for CaptureFilename {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl AsRef<str> for CaptureFilename {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<[u8]> for CaptureFilename {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

/// Computes the next capture index given the highest index already present on storage.
///
/// # Errors
///
/// Returns [`FilenameError::IndexExhausted`] when `max_existing` is at or above
/// [`MAX_CAPTURE_INDEX`].
pub const fn next_capture_index(max_existing: Option<u32>) -> Result<u32, FilenameError> {
    match max_existing {
        None => Ok(MIN_CAPTURE_INDEX),
        Some(n) if n < MAX_CAPTURE_INDEX => Ok(n + 1),
        Some(_) => Err(FilenameError::IndexExhausted),
    }
}

/// Scans an iterator of directory entry names and returns the highest valid capture index.
#[must_use]
pub fn max_capture_index_from_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<u32> {
    names
        .into_iter()
        .filter_map(CaptureFilename::parse_index)
        .max()
}
