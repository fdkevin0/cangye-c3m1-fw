//! Pure-integer battery voltage conversion, Li-ion `SoC` estimation, and hysteresis filtering.
//!
//! Compensates `PA1` (`ADC1_IN1`, 1:2 `VBAT` divider) against the internal `1.20 V`
//! bandgap (`VREFINT`) without soft-float (`__aeabi_f*`/`__aeabi_d*`).

/// Maximum 12-bit STM32F103 ADC code.
pub const ADC_MAX_12BIT: u16 = 4095;
/// Nominal `VDDA` reference voltage in millivolts (`3.3 V`).
pub const ADC_VREF_MV: u32 = 3300;
/// Full-scale battery voltage across the 1:2 resistive divider (`6600 mV`).
pub const BATTERY_FULL_SCALE_MV: u32 = ADC_VREF_MV * 2;
/// Nominal STM32F103 internal bandgap voltage in millivolts (`1.20 V`).
pub const VREFINT_NOMINAL_MV: u32 = 1200;
/// Minimum plausible 12-bit `VREFINT` ADC code.
pub const VREFINT_MIN_RAW: u16 = 800;
/// Maximum plausible 12-bit `VREFINT` ADC code.
pub const VREFINT_MAX_RAW: u16 = 2200;
/// Low-battery warning entry threshold (`3.40 V`).
pub const DEFAULT_LOW_BATTERY_MV: u16 = 3400;
/// Recovery threshold from `Low` to `Normal` (`3.50 V`).
pub const DEFAULT_LOW_RECOVERY_MV: u16 = 3500;
/// Critical-battery shutdown entry threshold (`3.25 V`).
pub const DEFAULT_CRITICAL_BATTERY_MV: u16 = 3250;
/// Recovery threshold from `Critical` to `Low` (`3.35 V`).
pub const DEFAULT_CRITICAL_RECOVERY_MV: u16 = 3350;
/// Voltage rise above low-water anchor that unlocks upward `SoC` updates (`+80 mV`).
pub const CHARGE_RISE_UNLOCK_DELTA_MV: u16 = 80;
/// High-voltage threshold that always unlocks upward `SoC` updates (`4.15 V`).
pub const CHARGE_UNLOCK_MV: u16 = 4150;

// 12-point ~0.35C under-load 1S Li-ion discharge curve (~350 mA boost load).
const SOC_CURVE: [(u16, u8); 12] = [
    (4120, 100),
    (4020, 90),
    (3920, 80),
    (3840, 70),
    (3780, 60),
    (3730, 50),
    (3690, 40),
    (3650, 30),
    (3600, 20),
    (3520, 10),
    (3420, 5),
    (3280, 0),
];

/// Coarse battery health classification for UI warnings and write protection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BatteryLevel {
    Critical,
    Low,
    Normal,
}

/// Filtered battery telemetry snapshot produced by [`BatteryEstimator`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BatteryReading {
    pub voltage_mv: u16,
    pub soc_percent: u8,
    pub level: BatteryLevel,
}

/// Converts a 12-bit `ADC1_IN1` code into battery millivolts assuming nominal `3.3 V` `VDDA`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped <= 4095 -> <= 6600"
)]
pub const fn adc_to_mv(raw_adc: u16) -> u16 {
    let clamped = if raw_adc > ADC_MAX_12BIT {
        ADC_MAX_12BIT
    } else {
        raw_adc
    } as u32;
    ((clamped * BATTERY_FULL_SCALE_MV + (ADC_MAX_12BIT as u32) / 2) / (ADC_MAX_12BIT as u32)) as u16
}

/// Converts a 12-bit `ADC1_IN1` code to battery millivolts via ratiometric `VREFINT`, returning
/// `None` if `raw_vrefint` falls outside `800..=2200`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped <= 4095, vref >= 800 -> <= 12285"
)]
pub const fn adc_to_mv_vrefint(raw_adc: u16, raw_vrefint: u16) -> Option<u16> {
    if raw_vrefint < VREFINT_MIN_RAW || raw_vrefint > VREFINT_MAX_RAW {
        return None;
    }
    let clamped = if raw_adc > ADC_MAX_12BIT {
        ADC_MAX_12BIT
    } else {
        raw_adc
    } as u32;
    let denom = raw_vrefint as u32;
    Some(((clamped * 2 * VREFINT_NOMINAL_MV + denom / 2) / denom) as u16)
}

/// Returns the median of 5 `u16` ADC samples for spike rejection.
#[must_use]
pub const fn median5(mut samples: [u16; 5]) -> u16 {
    let mut i = 1;
    while i < samples.len() {
        let key = samples[i];
        let mut j = i;
        while j > 0 && samples[j - 1] > key {
            samples[j] = samples[j - 1];
            j -= 1;
        }
        samples[j] = key;
        i += 1;
    }
    samples[2]
}

/// Maps under-load 1S Li-ion battery millivolts to state of charge (`0..=100`).
#[must_use]
#[expect(clippy::cast_possible_truncation, reason = "delta <= dsoc <= 10")]
pub const fn voltage_mv_to_soc_percent(voltage_mv: u16) -> u8 {
    if voltage_mv >= SOC_CURVE[0].0 {
        return SOC_CURVE[0].1;
    }
    let last = SOC_CURVE.len() - 1;
    if voltage_mv <= SOC_CURVE[last].0 {
        return SOC_CURVE[last].1;
    }
    let mut i = 0;
    while i < last {
        let (v_hi, soc_hi) = SOC_CURVE[i];
        let (v_lo, soc_lo) = SOC_CURVE[i + 1];
        if voltage_mv >= v_lo {
            let dv = (v_hi - v_lo) as u32;
            let dsoc = (soc_hi - soc_lo) as u32;
            return soc_lo + (((voltage_mv - v_lo) as u32 * dsoc + dv / 2) / dv) as u8;
        }
        i += 1;
    }
    0
}

/// Classifies battery voltage against default C3M1 Li-ion thresholds.
#[must_use]
pub const fn classify_battery(voltage_mv: u16) -> BatteryLevel {
    if voltage_mv <= DEFAULT_CRITICAL_BATTERY_MV {
        BatteryLevel::Critical
    } else if voltage_mv <= DEFAULT_LOW_BATTERY_MV {
        BatteryLevel::Low
    } else {
        BatteryLevel::Normal
    }
}

/// Splits millivolts into `(whole_volts, hundredths)` rounded to nearest `0.01 V`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "voltage_mv <= 65535 -> whole <= 65"
)]
pub const fn split_volts_hundredths(voltage_mv: u16) -> (u8, u8) {
    let centivolts = ((voltage_mv as u32) + 5) / 10;
    ((centivolts / 100) as u8, (centivolts % 100) as u8)
}

/// Stateful Li-ion estimator with `alpha = 1/8` IIR smoothing, hysteresis, and monotonic `SoC` guard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct BatteryEstimator {
    state: Option<(BatteryReading, u16)>, // (last reading, low-water anchor_mv)
}

impl BatteryEstimator {
    /// Creates an uninitialized battery estimator.
    #[must_use]
    pub const fn new() -> Self {
        Self { state: None }
    }

    /// Returns the most recent filtered [`BatteryReading`], if initialized.
    #[must_use]
    pub const fn reading(&self) -> Option<BatteryReading> {
        match self.state {
            Some((reading, _)) => Some(reading),
            None => None,
        }
    }

    /// Incorporates a voltage measurement in millivolts and returns the updated reading.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "IIR average of two u16 fits in u16"
    )]
    pub fn update_mv(&mut self, sample_mv: u16) -> BatteryReading {
        let (reading, anchor_mv) = match self.state {
            None => (
                BatteryReading {
                    voltage_mv: sample_mv,
                    soc_percent: voltage_mv_to_soc_percent(sample_mv),
                    level: classify_battery(sample_mv),
                },
                sample_mv,
            ),
            Some((prev, prev_anchor)) => {
                let voltage_mv =
                    ((7 * u32::from(prev.voltage_mv) + u32::from(sample_mv) + 4) / 8) as u16;
                let level = next_level_with_hysteresis(prev.level, voltage_mv);
                let raw_soc = voltage_mv_to_soc_percent(voltage_mv);
                let (soc_percent, anchor) = if voltage_mv
                    >= prev_anchor.saturating_add(CHARGE_RISE_UNLOCK_DELTA_MV)
                    || voltage_mv >= CHARGE_UNLOCK_MV
                {
                    (raw_soc, voltage_mv)
                } else {
                    (prev.soc_percent.min(raw_soc), prev_anchor.min(voltage_mv))
                };
                (
                    BatteryReading {
                        voltage_mv,
                        soc_percent,
                        level,
                    },
                    anchor,
                )
            }
        };
        self.state = Some((reading, anchor_mv));
        reading
    }

    /// Applies [`median5`] and optional `VREFINT` compensation (falling back to nominal `3.3 V`)
    /// to a 5-sample ADC burst and updates the estimator.
    pub fn update_samples(
        &mut self,
        raw_adc: [u16; 5],
        raw_vrefint: Option<u16>,
    ) -> BatteryReading {
        let med_adc = median5(raw_adc);
        let sample_mv = raw_vrefint
            .and_then(|vref| adc_to_mv_vrefint(med_adc, vref))
            .unwrap_or_else(|| adc_to_mv(med_adc));
        self.update_mv(sample_mv)
    }
}

const fn next_level_with_hysteresis(prev: BatteryLevel, mv: u16) -> BatteryLevel {
    match prev {
        BatteryLevel::Normal => classify_battery(mv),
        BatteryLevel::Low if mv <= DEFAULT_CRITICAL_BATTERY_MV => BatteryLevel::Critical,
        BatteryLevel::Low | BatteryLevel::Critical if mv >= DEFAULT_LOW_RECOVERY_MV => {
            BatteryLevel::Normal
        }
        BatteryLevel::Low => BatteryLevel::Low,
        BatteryLevel::Critical if mv >= DEFAULT_CRITICAL_RECOVERY_MV => BatteryLevel::Low,
        BatteryLevel::Critical => BatteryLevel::Critical,
    }
}
