//! ASA (ISO) gain and 16-position BCD shutter-speed dial mapping for the OV7725 sensor.

use core::fmt;

/// Discrete ASA (ISO) sensitivity steps mapped to OV7725 `GAIN` (`0x00`) values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Asa {
    /// ISO 100 (1x analog gain, `GAIN = 0x00`).
    #[default]
    Iso100,
    /// ISO 200 (2x analog gain, `GAIN = 0x10`).
    Iso200,
    /// ISO 400 (4x analog gain, `GAIN = 0x30`).
    Iso400,
    /// ISO 800 (8x analog gain, `GAIN = 0x70`).
    Iso800,
}

impl Asa {
    /// Advances to the next ISO stop, wrapping from ISO 800 back to ISO 100.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Iso100 => Self::Iso200,
            Self::Iso200 => Self::Iso400,
            Self::Iso400 => Self::Iso800,
            Self::Iso800 => Self::Iso100,
        }
    }

    /// Returns the OV7725 `GAIN` (`0x00`) register value for this ISO step.
    #[must_use]
    pub const fn gain_reg(self) -> u8 {
        match self {
            Self::Iso100 => 0x00,
            Self::Iso200 => 0x10,
            Self::Iso400 => 0x30,
            Self::Iso800 => 0x70,
        }
    }

    /// Returns the numeric ISO sensitivity value (`100`, `200`, `400`, or `800`).
    #[must_use]
    pub const fn iso_value(self) -> u16 {
        match self {
            Self::Iso100 => 100,
            Self::Iso200 => 200,
            Self::Iso400 => 400,
            Self::Iso800 => 800,
        }
    }
}

impl fmt::Display for Asa {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.iso_value())
    }
}

/// Silkscreen orientation of the 16-position BCD shutter-speed dial (`PF6..PF9`).
///
/// Several production batches shipped with reversed silkscreen markings on the top plate;
/// selecting [`DialOrientation::ReversedSilkscreen`] mirrors raw BCD position `p` to `15 - p`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DialOrientation {
    /// Raw BCD code `0` maps to fastest shutter (`1/8000`) and `15` to slowest (`1/4`).
    #[default]
    Normal,
    /// Reversed top-plate markings: raw BCD code `15` maps to fastest (`1/8000`) and `0` to slowest (`1/4`).
    ReversedSilkscreen,
}

/// OV7725 manual exposure registers and nominal shutter denominator for one dial detent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShutterSetting {
    /// Nominal shutter speed denominator (`1 / denominator` seconds, e.g., `1000` for `1/1000 s`).
    pub denominator: u16,
    /// High byte written to OV7725 `AECHH` (`0x08`).
    pub aechh: u8,
    /// Low byte written to OV7725 `AEC` (`0x10`).
    pub aec: u8,
}

impl ShutterSetting {
    const fn new(denominator: u16, exposure_lines: u16) -> Self {
        let [aec, aechh] = exposure_lines.to_le_bytes();
        Self {
            denominator,
            aechh,
            aec,
        }
    }

    /// Returns the combined 16-bit exposure line count (`(AECHH << 8) | AEC`).
    #[must_use]
    pub const fn exposure_lines(self) -> u16 {
        u16::from_be_bytes([self.aechh, self.aec])
    }
}

/// Error returned when a raw shutter-dial code exceeds the 4-bit BCD range (`0..=15`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InvalidDialPositionError {
    /// The out-of-range raw position value.
    pub raw: u8,
}

impl fmt::Display for InvalidDialPositionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "shutter dial position {} out of range 0..=15", self.raw)
    }
}

impl core::error::Error for InvalidDialPositionError {}

/// Complete 16-position exposure table (`0..=15`) eliminating stock firmware's dead `9..=15` slots.
///
/// Positions `0..=8` preserve the hardware's `1/8000`..`1/50` range; positions `9..=15`
/// extend smoothly down to `1/4` s in strictly increasing exposure-line order.
const SHUTTER_TABLE: [ShutterSetting; 16] = [
    ShutterSetting::new(8000, 0x0004),
    ShutterSetting::new(4000, 0x0009),
    ShutterSetting::new(2000, 0x000B),
    ShutterSetting::new(1000, 0x000F),
    ShutterSetting::new(500, 0x0014),
    ShutterSetting::new(300, 0x0028),
    ShutterSetting::new(150, 0x004B),
    ShutterSetting::new(100, 0x00E6),
    ShutterSetting::new(50, 0x0150),
    ShutterSetting::new(30, 0x01C0),
    ShutterSetting::new(25, 0x0240),
    ShutterSetting::new(20, 0x02D0),
    ShutterSetting::new(15, 0x03C0),
    ShutterSetting::new(10, 0x05A0),
    ShutterSetting::new(8, 0x0780),
    ShutterSetting::new(4, 0x0B40),
];

/// Validated 16-position BCD shutter-speed dial reading (`0..=15`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ShutterDial {
    position: u8,
}

impl ShutterDial {
    /// Maximum valid dial detent index (`15`).
    pub const MAX_POSITION: u8 = 15;

    /// Constructs a [`ShutterDial`] from a raw 4-bit BCD code (`0..=15`).
    ///
    /// # Errors
    ///
    /// Returns [`InvalidDialPositionError`] if `raw > 15`.
    pub const fn try_from_bcd(
        raw: u8,
        orientation: DialOrientation,
    ) -> Result<Self, InvalidDialPositionError> {
        if raw > Self::MAX_POSITION {
            return Err(InvalidDialPositionError { raw });
        }
        let position = match orientation {
            DialOrientation::Normal => raw,
            DialOrientation::ReversedSilkscreen => Self::MAX_POSITION - raw,
        };
        Ok(Self { position })
    }

    /// Constructs a [`ShutterDial`] directly from the low 4 bits of a GPIO nibble (`PF6..PF9`).
    #[must_use]
    pub const fn from_gpio_nibble(nibble: u8, orientation: DialOrientation) -> Self {
        let masked = nibble & 0x0F;
        let position = match orientation {
            DialOrientation::Normal => masked,
            DialOrientation::ReversedSilkscreen => Self::MAX_POSITION - masked,
        };
        Self { position }
    }

    /// Returns the logical detent index (`0..=15`), where `0` is fastest and `15` is slowest.
    #[must_use]
    pub const fn position(self) -> u8 {
        self.position
    }

    /// Returns the OV7725 exposure setting for this dial position.
    #[must_use]
    pub const fn setting(self) -> ShutterSetting {
        SHUTTER_TABLE[self.position as usize]
    }

    /// Returns the nominal shutter speed denominator (`1 / denominator` seconds).
    #[must_use]
    pub const fn denominator(self) -> u16 {
        self.setting().denominator
    }

    /// Returns the OV7725 `AECHH` (`0x08`) register byte.
    #[must_use]
    pub const fn aechh(self) -> u8 {
        self.setting().aechh
    }

    /// Returns the OV7725 `AEC` (`0x10`) register byte.
    #[must_use]
    pub const fn aec(self) -> u8 {
        self.setting().aec
    }
}
