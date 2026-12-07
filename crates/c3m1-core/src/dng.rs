//! Zero-heap, 512-byte sector-aligned DNG 1.4 header builder.
//!
//! Produces a little-endian TIFF/EP + DNG 1.4 header whose pixel data starts at byte
//! offset `512` (`StripOffsets = 512`), ensuring every subsequent SD-card sector write
//! stays aligned without partial-sector read-modify-write penalties.

/// Fixed byte length of a C3M1 DNG header, matching one 512-byte SD-card sector.
pub const DNG_HEADER_SIZE: usize = 512;

const DNG_HEADER_SIZE_U32: u32 = 512;

/// Default sensor width in pixels (OV7725 VGA).
pub const DEFAULT_WIDTH: u16 = 640;

/// Default sensor height in pixels (OV7725 VGA).
pub const DEFAULT_HEIGHT: u16 = 480;

/// Standard CIE D65 illuminant code per EXIF / DNG 1.4 (`CalibrationIlluminant1`).
pub const ILLUMINANT_D65: u16 = 21;

/// Default D65 XYZ-to-camera color matrix (scaled by 1024) calibrated for OV7725 raw output.
pub const DEFAULT_COLOR_MATRIX_1: [SignedRational; 9] = [
    SignedRational::new(1094, 1024),
    SignedRational::new(-306, 1024),
    SignedRational::new(146, 1024),
    SignedRational::new(-442, 1024),
    SignedRational::new(1388, 1024),
    SignedRational::new(564, 1024),
    SignedRational::new(-104, 1024),
    SignedRational::new(250, 1024),
    SignedRational::new(1624, 1024),
];

/// Default neutral white-balance multipliers (`[R, G, B]`).
pub const DEFAULT_AS_SHOT_NEUTRAL: [Rational; 3] = [
    Rational::new(1000, 1000),
    Rational::new(1000, 1000),
    Rational::new(1000, 1000),
];

/// Default single-plane DNG 1.4 `NoiseProfile` `[S, O]` (`variance = S * x + O`).
pub const DEFAULT_NOISE_PROFILE: [f64; 2] = [8.846_504e-4, 4.482_596e-6];

const MAKE_ASCII: &[u8] = b"Cangye\0";
const MODEL_ASCII: &[u8] = b"C3 Mark I\0";
const UNIQUE_CAMERA_MODEL_ASCII: &[u8] = b"Cangye C3 Mark I\0";

// TIFF data type codes.
const TYPE_BYTE: u16 = 1;
const TYPE_ASCII: u16 = 2;
const TYPE_SHORT: u16 = 3;
const TYPE_LONG: u16 = 4;
const TYPE_RATIONAL: u16 = 5;
const TYPE_SRATIONAL: u16 = 10;
const TYPE_DOUBLE: u16 = 12;

// TIFF / EP / DNG 1.4 tag IDs in strictly ascending numerical order.
const TAG_NEW_SUBFILE_TYPE: u16 = 0x00FE;
const TAG_IMAGE_WIDTH: u16 = 0x0100;
const TAG_IMAGE_LENGTH: u16 = 0x0101;
const TAG_BITS_PER_SAMPLE: u16 = 0x0102;
const TAG_COMPRESSION: u16 = 0x0103;
const TAG_PHOTOMETRIC_INTERPRETATION: u16 = 0x0106;
const TAG_MAKE: u16 = 0x010F;
const TAG_MODEL: u16 = 0x0110;
const TAG_STRIP_OFFSETS: u16 = 0x0111;
const TAG_ORIENTATION: u16 = 0x0112;
const TAG_SAMPLES_PER_PIXEL: u16 = 0x0115;
const TAG_ROWS_PER_STRIP: u16 = 0x0116;
const TAG_STRIP_BYTE_COUNTS: u16 = 0x0117;
const TAG_X_RESOLUTION: u16 = 0x011A;
const TAG_Y_RESOLUTION: u16 = 0x011B;
const TAG_PLANAR_CONFIGURATION: u16 = 0x011C;
const TAG_RESOLUTION_UNIT: u16 = 0x0128;
const TAG_CFA_REPEAT_PATTERN_DIM: u16 = 0x828D;
const TAG_CFA_PATTERN: u16 = 0x828E;
const TAG_DNG_VERSION: u16 = 0xC612;
const TAG_DNG_BACKWARD_VERSION: u16 = 0xC613;
const TAG_UNIQUE_CAMERA_MODEL: u16 = 0xC614;
const TAG_BLACK_LEVEL: u16 = 0xC61A;
const TAG_WHITE_LEVEL: u16 = 0xC61D;
const TAG_COLOR_MATRIX_1: u16 = 0xC621;
const TAG_AS_SHOT_NEUTRAL: u16 = 0xC628;
const TAG_CALIBRATION_ILLUMINANT_1: u16 = 0xC65A;
const TAG_NOISE_PROFILE: u16 = 0xC761;

const IFD_ENTRY_COUNT: u16 = 28;
const IFD_START_OFFSET: usize = 8;

// Out-of-line data pool offsets (all word-aligned; doubles 8-byte aligned at 352).
// IFD0 occupies bytes 8..350 (2 + 28*12 + 4 = 342 bytes), padded to 352.
const OFF_NOISE_PROFILE: usize = 352; // 16 bytes (2 * f64)
const OFF_COLOR_MATRIX_1: usize = 368; // 72 bytes (9 * SignedRational)
const OFF_AS_SHOT_NEUTRAL: usize = 440; // 24 bytes (3 * Rational)
const OFF_RESOLUTION: usize = 464; // 8 bytes (72 / 1 Rational, shared by X & Y)
const OFF_MAKE: usize = 472; // 7 bytes ("Cangye\0") + 1 pad byte -> 480
const OFF_MODEL: usize = 480; // 10 bytes ("C3 Mark I\0") -> 490
const OFF_UNIQUE_CAMERA_MODEL: usize = 490; // 17 bytes ("Cangye C3 Mark I\0") -> 507

// Compile-time layout verification guaranteeing the header never exceeds 512 bytes.
const _: () = {
    assert!(IFD_START_OFFSET + 2 + (IFD_ENTRY_COUNT as usize) * 12 + 4 <= OFF_NOISE_PROFILE);
    assert!(OFF_NOISE_PROFILE.is_multiple_of(8));
    assert!(OFF_NOISE_PROFILE + 16 == OFF_COLOR_MATRIX_1);
    assert!(OFF_COLOR_MATRIX_1 + 72 == OFF_AS_SHOT_NEUTRAL);
    assert!(OFF_AS_SHOT_NEUTRAL + 24 == OFF_RESOLUTION);
    assert!(OFF_RESOLUTION + 8 == OFF_MAKE);
    assert!(OFF_MAKE + MAKE_ASCII.len() <= OFF_MODEL);
    assert!(OFF_MODEL.is_multiple_of(2));
    assert!(OFF_MODEL + MODEL_ASCII.len() == OFF_UNIQUE_CAMERA_MODEL);
    assert!(OFF_UNIQUE_CAMERA_MODEL.is_multiple_of(2));
    assert!(OFF_UNIQUE_CAMERA_MODEL + UNIQUE_CAMERA_MODEL_ASCII.len() <= DNG_HEADER_SIZE);
};

/// Unsigned TIFF `RATIONAL` pair (`num / den`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rational {
    /// Numerator.
    pub num: u32,
    /// Denominator.
    pub den: u32,
}

impl Rational {
    /// Creates a new unsigned rational value.
    #[must_use]
    pub const fn new(num: u32, den: u32) -> Self {
        Self { num, den }
    }
}

/// Signed TIFF `SRATIONAL` pair (`num / den`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SignedRational {
    /// Numerator.
    pub num: i32,
    /// Denominator.
    pub den: i32,
}

impl SignedRational {
    /// Creates a new signed rational value.
    #[must_use]
    pub const fn new(num: i32, den: i32) -> Self {
        Self { num, den }
    }
}

/// Pixel sample bit depth encoded in the DNG stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DngBitDepth {
    /// Native 8-bit raw Bayer bytes (`WhiteLevel = 255`, 307,200 bytes for VGA).
    #[default]
    Bits8,
    /// Left-shifted 16-bit raw Bayer samples (`raw << 8`, `WhiteLevel = 65280`, 614,400 bytes for VGA).
    Bits16,
}

impl DngBitDepth {
    /// Returns the TIFF `BitsPerSample` value (`8` or `16`).
    #[must_use]
    pub const fn bits(self) -> u16 {
        match self {
            Self::Bits8 => 8,
            Self::Bits16 => 16,
        }
    }

    /// Returns the number of bytes per raw sample (`1` or `2`).
    #[must_use]
    pub const fn bytes_per_sample(self) -> u32 {
        match self {
            Self::Bits8 => 1,
            Self::Bits16 => 2,
        }
    }

    /// Returns the exact maximum valid sensor code (`WhiteLevel`) for this encoding.
    ///
    /// For shifted 16-bit samples (`raw_u8 << 8`), the maximum representable code is
    /// `0xFF00` (`65280`), avoiding highlight clipping inaccuracy from `65535`.
    #[must_use]
    pub const fn white_level(self) -> u32 {
        match self {
            Self::Bits8 => 255,
            Self::Bits16 => 65_280,
        }
    }
}

/// TIFF `Orientation` tag (`0x0112`) values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u16)]
pub enum Orientation {
    /// Row 0 is top, column 0 is left (normal upright image).
    #[default]
    TopLeft = 1,
    /// Row 0 is top, column 0 is right (horizontally mirrored).
    TopRight = 2,
    /// Row 0 is bottom, column 0 is right (rotated 180 degrees).
    BottomRight = 3,
    /// Row 0 is bottom, column 0 is left (vertically mirrored).
    BottomLeft = 4,
    /// Row 0 is left, column 0 is top.
    LeftTop = 5,
    /// Row 0 is right, column 0 is top (rotated 90 degrees clockwise).
    RightTop = 6,
    /// Row 0 is right, column 0 is bottom.
    RightBottom = 7,
    /// Row 0 is left, column 0 is bottom (rotated 270 degrees clockwise).
    LeftBottom = 8,
}

/// 2x2 Bayer Color Filter Array (`CFAPattern`, tag `0x828E`) ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CfaPattern {
    /// Red-Green / Green-Blue (`[0, 1, 1, 2]`).
    Rggb,
    /// Green-Red / Blue-Green (`[1, 0, 2, 1]`).
    Grbg,
    /// Green-Blue / Red-Green (`[1, 2, 0, 1]`).
    Gbrg,
    /// Blue-Green / Green-Red (`[2, 1, 1, 0]`, native OV7725 readout).
    #[default]
    Bggr,
}

impl CfaPattern {
    /// Returns the 4-byte TIFF/EP `CFAPattern` encoding (`0 = R, 1 = G, 2 = B`).
    #[must_use]
    pub const fn to_bytes(self) -> [u8; 4] {
        match self {
            Self::Rggb => [0, 1, 1, 2],
            Self::Grbg => [1, 0, 2, 1],
            Self::Gbrg => [1, 2, 0, 1],
            Self::Bggr => [2, 1, 1, 0],
        }
    }
}

/// Configuration parameters for building a 512-byte DNG 1.4 header.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DngConfig {
    /// Image width in pixels.
    pub width: u16,
    /// Image height in pixels.
    pub height: u16,
    /// Sample encoding bit depth (`Bits8` or shifted `Bits16`).
    pub bit_depth: DngBitDepth,
    /// TIFF orientation tag matching sensor capture geometry.
    pub orientation: Orientation,
    /// 2x2 Bayer CFA pattern matching sensor readout.
    pub cfa_pattern: CfaPattern,
    /// Scalar sensor black level subtracted prior to demosaicing.
    pub black_level: u32,
    /// Calibration illuminant code (`21` = CIE D65).
    pub calibration_illuminant_1: u16,
    /// 3x3 XYZ-to-camera color matrix under `calibration_illuminant_1`.
    pub color_matrix_1: [SignedRational; 9],
    /// Camera-space neutral white balance (`[R, G, B]`).
    pub as_shot_neutral: [Rational; 3],
    /// Single-plane DNG 1.4 noise model `[S, O]`.
    pub noise_profile: [f64; 2],
}

impl Default for DngConfig {
    fn default() -> Self {
        Self::vga_8bit()
    }
}

impl DngConfig {
    /// Returns the standard 640x480 8-bit VGA DNG configuration.
    #[must_use]
    pub const fn vga_8bit() -> Self {
        Self {
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            bit_depth: DngBitDepth::Bits8,
            orientation: Orientation::TopLeft,
            cfa_pattern: CfaPattern::Bggr,
            black_level: 0,
            calibration_illuminant_1: ILLUMINANT_D65,
            color_matrix_1: DEFAULT_COLOR_MATRIX_1,
            as_shot_neutral: DEFAULT_AS_SHOT_NEUTRAL,
            noise_profile: DEFAULT_NOISE_PROFILE,
        }
    }

    /// Returns a 640x480 shifted 16-bit VGA DNG configuration (`WhiteLevel = 65280`).
    #[must_use]
    pub const fn vga_16bit() -> Self {
        Self {
            bit_depth: DngBitDepth::Bits16,
            ..Self::vga_8bit()
        }
    }

    /// Returns the exact raw pixel payload byte length (`width * height * bytes_per_sample`).
    #[must_use]
    pub const fn strip_byte_count(&self) -> u32 {
        (self.width as u32)
            .saturating_mul(self.height as u32)
            .saturating_mul(self.bit_depth.bytes_per_sample())
    }

    /// Returns the total DNG file size in bytes (`512 + strip_byte_count`).
    #[must_use]
    pub const fn total_file_size(&self) -> u32 {
        DNG_HEADER_SIZE_U32.saturating_add(self.strip_byte_count())
    }
}

/// Builds a complete, 512-byte sector-aligned DNG 1.4 header.
///
/// The returned array contains a valid little-endian TIFF/EP header, a 28-entry IFD0
/// in strictly ascending tag order, all out-of-line metadata values aligned on word
/// boundaries, and zero padding up to byte 512 where raw pixel data begins
/// (`StripOffsets = 512`).
#[must_use]
pub fn build_dng_header(config: &DngConfig) -> [u8; DNG_HEADER_SIZE] {
    let mut buf = [0u8; DNG_HEADER_SIZE];

    // TIFF header: little-endian ("II"), magic 42, IFD0 offset 8.
    buf[0] = b'I';
    buf[1] = b'I';
    write_u16(&mut buf, 2, 42);
    write_u32(&mut buf, 4, 8);

    write_ifd0(&mut buf, config);
    write_out_of_line_values(&mut buf, config);

    buf
}

fn write_ifd0(buf: &mut [u8; DNG_HEADER_SIZE], config: &DngConfig) {
    write_u16(buf, IFD_START_OFFSET, IFD_ENTRY_COUNT);

    let mut idx = 0usize;
    write_baseline_tiff_tags(buf, &mut idx, config);
    write_dng_cfa_tags(buf, &mut idx, config);

    debug_assert_eq!(idx, usize::from(IFD_ENTRY_COUNT));

    // Next IFD offset = 0 (single IFD).
    write_u32(buf, IFD_START_OFFSET + 2 + idx * 12, 0);
}

fn write_baseline_tiff_tags(buf: &mut [u8; DNG_HEADER_SIZE], idx: &mut usize, config: &DngConfig) {
    let width = u32::from(config.width);
    let height = u32::from(config.height);
    let strip_bytes = config.strip_byte_count();

    write_ifd_u32(buf, idx, TAG_NEW_SUBFILE_TYPE, TYPE_LONG, 1, 0);
    write_ifd_u32(buf, idx, TAG_IMAGE_WIDTH, TYPE_LONG, 1, width);
    write_ifd_u32(buf, idx, TAG_IMAGE_LENGTH, TYPE_LONG, 1, height);
    write_ifd_u16(buf, idx, TAG_BITS_PER_SAMPLE, config.bit_depth.bits());
    write_ifd_u16(buf, idx, TAG_COMPRESSION, 1);
    write_ifd_u16(buf, idx, TAG_PHOTOMETRIC_INTERPRETATION, 32_803);
    write_ifd_offset(buf, idx, TAG_MAKE, TYPE_ASCII, MAKE_ASCII.len(), OFF_MAKE);
    write_ifd_offset(
        buf,
        idx,
        TAG_MODEL,
        TYPE_ASCII,
        MODEL_ASCII.len(),
        OFF_MODEL,
    );
    write_ifd_u32(
        buf,
        idx,
        TAG_STRIP_OFFSETS,
        TYPE_LONG,
        1,
        DNG_HEADER_SIZE_U32,
    );
    write_ifd_u16(buf, idx, TAG_ORIENTATION, config.orientation as u16);
    write_ifd_u16(buf, idx, TAG_SAMPLES_PER_PIXEL, 1);
    write_ifd_u32(buf, idx, TAG_ROWS_PER_STRIP, TYPE_LONG, 1, height);
    write_ifd_u32(buf, idx, TAG_STRIP_BYTE_COUNTS, TYPE_LONG, 1, strip_bytes);
    write_ifd_offset(buf, idx, TAG_X_RESOLUTION, TYPE_RATIONAL, 1, OFF_RESOLUTION);
    write_ifd_offset(buf, idx, TAG_Y_RESOLUTION, TYPE_RATIONAL, 1, OFF_RESOLUTION);
    write_ifd_u16(buf, idx, TAG_PLANAR_CONFIGURATION, 1);
    write_ifd_u16(buf, idx, TAG_RESOLUTION_UNIT, 2);
}

fn write_dng_cfa_tags(buf: &mut [u8; DNG_HEADER_SIZE], idx: &mut usize, config: &DngConfig) {
    write_ifd_bytes(
        buf,
        idx,
        TAG_CFA_REPEAT_PATTERN_DIM,
        TYPE_SHORT,
        2,
        [2, 0, 2, 0],
    );
    write_ifd_bytes(
        buf,
        idx,
        TAG_CFA_PATTERN,
        TYPE_BYTE,
        4,
        config.cfa_pattern.to_bytes(),
    );
    write_ifd_bytes(buf, idx, TAG_DNG_VERSION, TYPE_BYTE, 4, [1, 4, 0, 0]);
    // DNG 1.3.0.0 is the minimum reader version for NoiseProfile (0xC761).
    write_ifd_bytes(
        buf,
        idx,
        TAG_DNG_BACKWARD_VERSION,
        TYPE_BYTE,
        4,
        [1, 3, 0, 0],
    );
    write_ifd_offset(
        buf,
        idx,
        TAG_UNIQUE_CAMERA_MODEL,
        TYPE_ASCII,
        UNIQUE_CAMERA_MODEL_ASCII.len(),
        OFF_UNIQUE_CAMERA_MODEL,
    );
    write_ifd_u32(buf, idx, TAG_BLACK_LEVEL, TYPE_LONG, 1, config.black_level);
    write_ifd_u32(
        buf,
        idx,
        TAG_WHITE_LEVEL,
        TYPE_LONG,
        1,
        config.bit_depth.white_level(),
    );
    write_ifd_offset(
        buf,
        idx,
        TAG_COLOR_MATRIX_1,
        TYPE_SRATIONAL,
        config.color_matrix_1.len(),
        OFF_COLOR_MATRIX_1,
    );
    write_ifd_offset(
        buf,
        idx,
        TAG_AS_SHOT_NEUTRAL,
        TYPE_RATIONAL,
        config.as_shot_neutral.len(),
        OFF_AS_SHOT_NEUTRAL,
    );
    write_ifd_u16(
        buf,
        idx,
        TAG_CALIBRATION_ILLUMINANT_1,
        config.calibration_illuminant_1,
    );
    write_ifd_offset(
        buf,
        idx,
        TAG_NOISE_PROFILE,
        TYPE_DOUBLE,
        config.noise_profile.len(),
        OFF_NOISE_PROFILE,
    );
}

fn write_out_of_line_values(buf: &mut [u8; DNG_HEADER_SIZE], config: &DngConfig) {
    write_f64(buf, OFF_NOISE_PROFILE, config.noise_profile[0]);
    write_f64(buf, OFF_NOISE_PROFILE + 8, config.noise_profile[1]);

    for (i, entry) in config.color_matrix_1.iter().enumerate() {
        let base = OFF_COLOR_MATRIX_1 + i * 8;
        write_i32(buf, base, entry.num);
        write_i32(buf, base + 4, entry.den);
    }

    for (i, entry) in config.as_shot_neutral.iter().enumerate() {
        let base = OFF_AS_SHOT_NEUTRAL + i * 8;
        write_u32(buf, base, entry.num);
        write_u32(buf, base + 4, entry.den);
    }

    write_u32(buf, OFF_RESOLUTION, 72);
    write_u32(buf, OFF_RESOLUTION + 4, 1);

    buf[OFF_MAKE..OFF_MAKE + MAKE_ASCII.len()].copy_from_slice(MAKE_ASCII);
    buf[OFF_MODEL..OFF_MODEL + MODEL_ASCII.len()].copy_from_slice(MODEL_ASCII);
    buf[OFF_UNIQUE_CAMERA_MODEL..OFF_UNIQUE_CAMERA_MODEL + UNIQUE_CAMERA_MODEL_ASCII.len()]
        .copy_from_slice(UNIQUE_CAMERA_MODEL_ASCII);
}

fn write_ifd_u16(buf: &mut [u8; DNG_HEADER_SIZE], idx: &mut usize, tag: u16, value: u16) {
    let le = value.to_le_bytes();
    write_ifd_bytes(buf, idx, tag, TYPE_SHORT, 1, [le[0], le[1], 0, 0]);
}

fn write_ifd_u32(
    buf: &mut [u8; DNG_HEADER_SIZE],
    idx: &mut usize,
    tag: u16,
    ty: u16,
    count: u32,
    value: u32,
) {
    write_ifd_bytes(buf, idx, tag, ty, count, value.to_le_bytes());
}

fn write_ifd_offset(
    buf: &mut [u8; DNG_HEADER_SIZE],
    idx: &mut usize,
    tag: u16,
    ty: u16,
    count: usize,
    offset: usize,
) {
    let count_u32 = u32::try_from(count).expect("IFD count fits in u32");
    let offset_u32 = u32::try_from(offset).expect("IFD offset fits in u32");
    write_ifd_bytes(buf, idx, tag, ty, count_u32, offset_u32.to_le_bytes());
}

fn write_ifd_bytes(
    buf: &mut [u8; DNG_HEADER_SIZE],
    idx: &mut usize,
    tag: u16,
    ty: u16,
    count: u32,
    inline_or_offset: [u8; 4],
) {
    let base = IFD_START_OFFSET + 2 + (*idx) * 12;
    write_u16(buf, base, tag);
    write_u16(buf, base + 2, ty);
    write_u32(buf, base + 4, count);
    buf[base + 8..base + 12].copy_from_slice(&inline_or_offset);
    *idx += 1;
}

fn write_u16(buf: &mut [u8; DNG_HEADER_SIZE], offset: usize, value: u16) {
    buf[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn write_u32(buf: &mut [u8; DNG_HEADER_SIZE], offset: usize, value: u32) {
    buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_i32(buf: &mut [u8; DNG_HEADER_SIZE], offset: usize, value: i32) {
    buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_f64(buf: &mut [u8; DNG_HEADER_SIZE], offset: usize, value: f64) {
    buf[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}
