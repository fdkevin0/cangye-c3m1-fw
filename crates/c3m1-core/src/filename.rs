//! Strict FAT 8.3 capture filename formatting (`C3_00001.DNG`..`C3_99999.DNG`).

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
    IndexOutOfRange { index: u32 },
    IndexExhausted,
}

impl fmt::Display for FilenameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IndexOutOfRange { index } => write!(
                f,
                "capture index {index} out of valid range {MIN_CAPTURE_INDEX}..={MAX_CAPTURE_INDEX}"
            ),
            Self::IndexExhausted => write!(f, "capture index exhausted at {MAX_CAPTURE_INDEX}"),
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
        Ok(Self {
            bytes: [
                b'C',
                b'3',
                b'_',
                ((index / 10_000) % 10) as u8 + b'0',
                ((index / 1_000) % 10) as u8 + b'0',
                ((index / 100) % 10) as u8 + b'0',
                ((index / 10) % 10) as u8 + b'0',
                (index % 10) as u8 + b'0',
                b'.',
                b'D',
                b'N',
                b'G',
            ],
        })
    }

    /// Parses a capture index from `C3_NNNNN.DNG` (ASCII case-insensitive), rejecting `00000`.
    #[must_use]
    pub fn parse_index(name: &str) -> Option<u32> {
        let bytes = name.as_bytes();
        if bytes.len() != CAPTURE_FILENAME_LEN
            || !bytes[..3].eq_ignore_ascii_case(b"C3_")
            || !bytes[8..].eq_ignore_ascii_case(b".DNG")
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
        (value >= MIN_CAPTURE_INDEX).then_some(value)
    }

    /// Returns the formatted filename as an ASCII `&str`.
    #[must_use]
    #[expect(
        clippy::missing_panics_doc,
        reason = "constructed solely from ASCII bytes"
    )]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes).expect("CaptureFilename is valid ASCII")
    }
}

impl fmt::Display for CaptureFilename {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Computes the next capture index given the highest index already present on storage.
///
/// # Errors
///
/// Returns [`FilenameError::IndexExhausted`] when `max_existing >= 99_999`.
pub const fn next_capture_index(max_existing: Option<u32>) -> Result<u32, FilenameError> {
    match max_existing {
        None => Ok(MIN_CAPTURE_INDEX),
        Some(n) if n < MAX_CAPTURE_INDEX => Ok(n + 1),
        Some(_) => Err(FilenameError::IndexExhausted),
    }
}
