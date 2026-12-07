//! Zero-heap, 512-byte sector-aligned DNG 1.4 header builder (`StripOffsets = 512`).

/// Fixed byte length of a C3M1 DNG header, matching one 512-byte SD-card sector.
pub const DNG_HEADER_SIZE: usize = 512;
/// Default OV7725 VGA sensor width in pixels.
pub const DEFAULT_WIDTH: u16 = 640;
/// Default OV7725 VGA sensor height in pixels.
pub const DEFAULT_HEIGHT: u16 = 480;
/// Standard CIE D65 illuminant code (`CalibrationIlluminant1`).
pub const ILLUMINANT_D65: u16 = 21;

/// Default D65 XYZ-to-camera color matrix (scaled by 1024) for OV7725 raw output.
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
pub const DEFAULT_AS_SHOT_NEUTRAL: [Rational; 3] = [Rational::new(1000, 1000); 3];

/// Default single-plane DNG 1.4 `NoiseProfile` `[S, O]` (`variance = S * x + O`).
pub const DEFAULT_NOISE_PROFILE: [f64; 2] = [8.846_504e-4, 4.482_596e-6];

const MAKE_ASCII: &[u8] = b"Cangye\0";
const MODEL_ASCII: &[u8] = b"C3 Mark I\0";
const UNIQUE_CAMERA_MODEL_ASCII: &[u8] = b"Cangye C3 Mark I\0";

// TIFF data type codes.
const BYTE: u16 = 1;
const ASCII: u16 = 2;
const SHORT: u16 = 3;
const LONG: u16 = 4;
const RATIONAL: u16 = 5;
const SRATIONAL: u16 = 10;
const DOUBLE: u16 = 12;

// Out-of-line data pool offsets after IFD0 (8 + 2 + 28*12 + 4 = 350, padded to 352 for f64).
const OFF_NOISE_PROFILE: u16 = 352; // 16 B (2 * f64)
const OFF_COLOR_MATRIX_1: u16 = 368; // 72 B (9 * SRATIONAL)
const OFF_AS_SHOT_NEUTRAL: u16 = 440; // 24 B (3 * RATIONAL)
const OFF_RESOLUTION: u16 = 464; // 8 B (72/1 shared by X & Y)
const OFF_MAKE: u16 = 472; // 7 B + 1 pad -> 480
const OFF_MODEL: u16 = 480; // 10 B -> 490
const OFF_UNIQUE_MODEL: u16 = 490; // 17 B -> 507

const _: () = {
    assert!(8 + 2 + 28 * 12 + 4 <= OFF_NOISE_PROFILE as usize);
    assert!(OFF_NOISE_PROFILE.is_multiple_of(8));
    assert!(OFF_NOISE_PROFILE + 16 == OFF_COLOR_MATRIX_1);
    assert!(OFF_COLOR_MATRIX_1 + 72 == OFF_AS_SHOT_NEUTRAL);
    assert!(OFF_AS_SHOT_NEUTRAL + 24 == OFF_RESOLUTION);
    assert!(OFF_RESOLUTION + 8 == OFF_MAKE);
    assert!(OFF_MAKE as usize + MAKE_ASCII.len() <= OFF_MODEL as usize);
    assert!(OFF_MODEL.is_multiple_of(2));
    assert!(OFF_MODEL as usize + MODEL_ASCII.len() == OFF_UNIQUE_MODEL as usize);
    assert!(OFF_UNIQUE_MODEL.is_multiple_of(2));
    assert!(OFF_UNIQUE_MODEL as usize + UNIQUE_CAMERA_MODEL_ASCII.len() <= DNG_HEADER_SIZE);
};

/// Unsigned TIFF `RATIONAL` pair (`num / den`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rational {
    pub num: u32,
    pub den: u32,
}

impl Rational {
    /// Creates an unsigned rational value.
    #[must_use]
    pub const fn new(num: u32, den: u32) -> Self {
        Self { num, den }
    }
}

/// Signed TIFF `SRATIONAL` pair (`num / den`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SignedRational {
    pub num: i32,
    pub den: i32,
}

impl SignedRational {
    /// Creates a signed rational value.
    #[must_use]
    pub const fn new(num: i32, den: i32) -> Self {
        Self { num, den }
    }
}

/// Pixel sample bit depth encoded in the DNG stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DngBitDepth {
    /// Native 8-bit raw Bayer (`WhiteLevel = 255`).
    #[default]
    Bits8,
    /// Left-shifted 16-bit raw Bayer (`raw << 8`, `WhiteLevel = 65280`).
    Bits16,
}

impl DngBitDepth {
    /// Returns the TIFF `BitsPerSample` value (`8` or `16`).
    #[must_use]
    pub const fn bits(self) -> u16 {
        [8, 16][self as usize]
    }

    /// Returns bytes per raw sample (`1` or `2`).
    #[must_use]
    pub const fn bytes_per_sample(self) -> u32 {
        [1, 2][self as usize]
    }

    /// Returns the maximum valid sensor code (`WhiteLevel`: `255` or `0xFF00`).
    #[must_use]
    pub const fn white_level(self) -> u32 {
        [255, 65_280][self as usize]
    }
}

/// TIFF `Orientation` tag (`0x0112`) values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u16)]
pub enum Orientation {
    #[default]
    TopLeft = 1,
    TopRight = 2,
    BottomRight = 3,
    BottomLeft = 4,
    LeftTop = 5,
    RightTop = 6,
    RightBottom = 7,
    LeftBottom = 8,
}

/// 2x2 Bayer `CFAPattern` (`0x828E`) ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CfaPattern {
    Rggb,
    Grbg,
    Gbrg,
    /// Native OV7725 readout (`[2, 1, 1, 0]`).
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
    pub width: u16,
    pub height: u16,
    pub bit_depth: DngBitDepth,
    pub orientation: Orientation,
    pub cfa_pattern: CfaPattern,
    pub black_level: u32,
    pub calibration_illuminant_1: u16,
    pub color_matrix_1: [SignedRational; 9],
    pub as_shot_neutral: [Rational; 3],
    pub noise_profile: [f64; 2],
}

impl Default for DngConfig {
    fn default() -> Self {
        Self::vga_8bit()
    }
}

impl DngConfig {
    /// Standard 640x480 8-bit VGA DNG configuration.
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

    /// 640x480 shifted 16-bit VGA DNG configuration (`WhiteLevel = 65280`).
    #[must_use]
    pub const fn vga_16bit() -> Self {
        Self {
            bit_depth: DngBitDepth::Bits16,
            ..Self::vga_8bit()
        }
    }

    /// Raw pixel payload byte length (`width * height * bytes_per_sample`).
    #[must_use]
    pub const fn strip_byte_count(&self) -> u32 {
        (self.width as u32)
            .saturating_mul(self.height as u32)
            .saturating_mul(self.bit_depth.bytes_per_sample())
    }

    /// Total DNG file size in bytes (`512 + strip_byte_count`).
    #[must_use]
    pub const fn total_file_size(&self) -> u32 {
        512u32.saturating_add(self.strip_byte_count())
    }
}

/// Builds a complete 512-byte little-endian TIFF/EP + DNG 1.4 header (`StripOffsets = 512`).
#[must_use]
pub fn build_dng_header(config: &DngConfig) -> [u8; DNG_HEADER_SIZE] {
    let short = |v: u16| -> [u8; 4] {
        let [lo, hi] = v.to_le_bytes();
        [lo, hi, 0, 0]
    };
    let long = u32::to_le_bytes;
    let off = |o: u16| u32::from(o).to_le_bytes();

    // 28 IFD0 entries in strictly ascending TIFF/DNG tag order.
    let entries: [(u16, u16, u32, [u8; 4]); 28] = [
        (0x00FE, LONG, 1, long(0)),
        (0x0100, LONG, 1, long(u32::from(config.width))),
        (0x0101, LONG, 1, long(u32::from(config.height))),
        (0x0102, SHORT, 1, short(config.bit_depth.bits())),
        (0x0103, SHORT, 1, short(1)),
        (0x0106, SHORT, 1, short(32_803)),
        (0x010F, ASCII, 7, off(OFF_MAKE)),
        (0x0110, ASCII, 10, off(OFF_MODEL)),
        (0x0111, LONG, 1, long(512)),
        (0x0112, SHORT, 1, short(config.orientation as u16)),
        (0x0115, SHORT, 1, short(1)),
        (0x0116, LONG, 1, long(u32::from(config.height))),
        (0x0117, LONG, 1, long(config.strip_byte_count())),
        (0x011A, RATIONAL, 1, off(OFF_RESOLUTION)),
        (0x011B, RATIONAL, 1, off(OFF_RESOLUTION)),
        (0x011C, SHORT, 1, short(1)),
        (0x0128, SHORT, 1, short(2)),
        (0x828D, SHORT, 2, [2, 0, 2, 0]),
        (0x828E, BYTE, 4, config.cfa_pattern.to_bytes()),
        (0xC612, BYTE, 4, [1, 4, 0, 0]),
        // DNG 1.3.0.0 is the minimum reader version for NoiseProfile (0xC761).
        (0xC613, BYTE, 4, [1, 3, 0, 0]),
        (0xC614, ASCII, 17, off(OFF_UNIQUE_MODEL)),
        (0xC61A, LONG, 1, long(config.black_level)),
        (0xC61D, LONG, 1, long(config.bit_depth.white_level())),
        (0xC621, SRATIONAL, 9, off(OFF_COLOR_MATRIX_1)),
        (0xC628, RATIONAL, 3, off(OFF_AS_SHOT_NEUTRAL)),
        (0xC65A, SHORT, 1, short(config.calibration_illuminant_1)),
        (0xC761, DOUBLE, 2, off(OFF_NOISE_PROFILE)),
    ];

    let mut buf = [0u8; DNG_HEADER_SIZE];
    // TIFF header ("II", magic 42, IFD0 offset 8) + IFD0 count 28; next-IFD stays 0.
    buf[0..10].copy_from_slice(&[b'I', b'I', 42, 0, 8, 0, 0, 0, 28, 0]);

    let mut put = |off: usize, bytes: &[u8]| buf[off..off + bytes.len()].copy_from_slice(bytes);
    for (i, (tag, ty, count, val)) in entries.into_iter().enumerate() {
        let base = 10 + i * 12;
        put(base, &tag.to_le_bytes());
        put(base + 2, &ty.to_le_bytes());
        put(base + 4, &count.to_le_bytes());
        put(base + 8, &val);
    }

    for (i, v) in config.noise_profile.iter().enumerate() {
        put(usize::from(OFF_NOISE_PROFILE) + i * 8, &v.to_le_bytes());
    }
    for (i, e) in config.color_matrix_1.iter().enumerate() {
        let base = usize::from(OFF_COLOR_MATRIX_1) + i * 8;
        put(base, &e.num.to_le_bytes());
        put(base + 4, &e.den.to_le_bytes());
    }
    for (i, e) in config.as_shot_neutral.iter().enumerate() {
        let base = usize::from(OFF_AS_SHOT_NEUTRAL) + i * 8;
        put(base, &e.num.to_le_bytes());
        put(base + 4, &e.den.to_le_bytes());
    }
    put(usize::from(OFF_RESOLUTION), &72u32.to_le_bytes());
    put(usize::from(OFF_RESOLUTION) + 4, &1u32.to_le_bytes());
    for (offset, bytes) in [
        (OFF_MAKE, MAKE_ASCII),
        (OFF_MODEL, MODEL_ASCII),
        (OFF_UNIQUE_MODEL, UNIQUE_CAMERA_MODEL_ASCII),
    ] {
        put(usize::from(offset), bytes);
    }

    buf
}
