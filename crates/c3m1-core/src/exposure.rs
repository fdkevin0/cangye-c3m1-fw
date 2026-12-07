//! ASA (ISO) gain and 16-position BCD shutter-speed dial mapping for the OV7725 sensor.

use core::fmt;

/// Discrete ASA (ISO) sensitivity steps mapped to OV7725 `GAIN` (`0x00`) values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Asa {
    #[default]
    Iso100,
    Iso200,
    Iso400,
    Iso800,
}

impl Asa {
    const NEXT: [Self; 4] = [Self::Iso200, Self::Iso400, Self::Iso800, Self::Iso100];
    const GAIN: [u8; 4] = [0x00, 0x10, 0x30, 0x70];
    const ISO: [u16; 4] = [100, 200, 400, 800];

    /// Advances to the next ISO stop, wrapping from ISO 800 back to ISO 100.
    #[must_use]
    pub const fn next(self) -> Self {
        Self::NEXT[self as usize]
    }

    /// Returns the OV7725 `GAIN` (`0x00`) register value for this ISO step.
    #[must_use]
    pub const fn gain_reg(self) -> u8 {
        Self::GAIN[self as usize]
    }

    /// Returns the numeric ISO sensitivity (`100`, `200`, `400`, or `800`).
    #[must_use]
    pub const fn iso_value(self) -> u16 {
        Self::ISO[self as usize]
    }
}

/// Silkscreen orientation of the 16-position BCD shutter-speed dial (`PF6..PF9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DialOrientation {
    #[default]
    Normal,
    /// Mirrors raw BCD position `p` to `15 - p` for reversed top-plate batches.
    ReversedSilkscreen,
}

/// OV7725 manual exposure registers (`AECH`/`AEC`) and nominal shutter denominator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShutterSetting {
    pub denominator: u16,
    pub aech: u8,
    pub aec: u8,
}

impl ShutterSetting {
    const fn new(denominator: u16, exposure_lines: u16) -> Self {
        let [aec, aech] = exposure_lines.to_le_bytes();
        Self {
            denominator,
            aech,
            aec,
        }
    }

    /// Returns the combined 16-bit exposure line count (`(AECH << 8) | AEC`).
    #[must_use]
    pub const fn exposure_lines(self) -> u16 {
        u16::from_be_bytes([self.aech, self.aec])
    }
}

/// Error returned when a raw shutter-dial code exceeds `0..=15`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InvalidDialPositionError {
    pub raw: u8,
}

impl fmt::Display for InvalidDialPositionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "shutter dial position {} out of range 0..=15", self.raw)
    }
}

impl core::error::Error for InvalidDialPositionError {}

// Complete 16-position exposure table (0..=8 preserve 1/8000..1/50; 9..=15 extend to 1/4 s).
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
        Ok(Self::from_gpio_nibble(raw, orientation))
    }

    /// Constructs a [`ShutterDial`] from the low 4 bits of a GPIO nibble (`PF6..PF9`).
    #[must_use]
    pub const fn from_gpio_nibble(nibble: u8, orientation: DialOrientation) -> Self {
        let masked = nibble & 0x0F;
        let position = match orientation {
            DialOrientation::Normal => masked,
            DialOrientation::ReversedSilkscreen => Self::MAX_POSITION - masked,
        };
        Self { position }
    }

    /// Returns the logical detent index (`0` fastest .. `15` slowest).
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
}
