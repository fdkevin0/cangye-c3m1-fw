//! Pure-integer battery voltage conversion, Li-ion `SoC` estimation, and threshold helpers.
//!
//! C3M1 routes `VBAT` through an equal 1:2 resistive divider (`R17`/`R18`) into
//! `ADC1_IN1` (`PA1`) on the STM32F103 (`12-bit`, `0..=4095`). Ratiometric
//! compensation against the internal `1.20 V` bandgap (`VREFINT`, `ADC1_IN17`)
//! cancels `AMS1117-3.3` LDO tolerance drift without touching floating point
//! (`__aeabi_f*` / `__aeabi_d*`).
//!
//! [`BatteryEstimator`] layers 5-sample median spike rejection, `alpha = 1/8`
//! integer IIR smoothing, a 12-point `~0.35C` under-load 1S Li-ion `SoC` curve,
//! Schmitt-trigger level hysteresis, and a monotonic discharge guard with
//! USB-C charge-rise exemption.

/// Maximum 12-bit STM32F103 ADC output code.
pub const ADC_MAX_12BIT: u16 = 4095;

/// Nominal reference voltage in millivolts (`3.3 V`) when `VREFINT` is unavailable.
pub const ADC_VREF_MV: u32 = 3300;

/// Full-scale battery voltage in millivolts across the 1:2 divider (`3300 mV * 2`).
pub const BATTERY_FULL_SCALE_MV: u32 = ADC_VREF_MV * 2;

/// Nominal STM32F103 internal bandgap reference voltage in millivolts (`1.20 V`).
pub const VREFINT_NOMINAL_MV: u32 = 1200;

/// Minimum plausible 12-bit `VREFINT` ADC code (rejects shorted or unpowered reference).
pub const VREFINT_MIN_RAW: u16 = 800;

/// Maximum plausible 12-bit `VREFINT` ADC code (rejects collapsed `VDDA` or open circuit).
pub const VREFINT_MAX_RAW: u16 = 2200;

/// Default low-battery warning threshold in millivolts (`3.40 V`).
pub const DEFAULT_LOW_BATTERY_MV: u16 = 3400;

/// Hysteresis recovery threshold from [`BatteryLevel::Low`] back to [`BatteryLevel::Normal`] (`3.50 V`).
pub const DEFAULT_LOW_RECOVERY_MV: u16 = 3500;

/// Default critical-battery shutdown threshold in millivolts (`3.25 V`).
pub const DEFAULT_CRITICAL_BATTERY_MV: u16 = 3250;

/// Hysteresis recovery threshold from [`BatteryLevel::Critical`] back to [`BatteryLevel::Low`] (`3.35 V`).
pub const DEFAULT_CRITICAL_RECOVERY_MV: u16 = 3350;

/// Sustained voltage rise above the low-water anchor that unlocks upward `SoC` updates (`+80 mV`).
pub const CHARGE_RISE_UNLOCK_DELTA_MV: u16 = 80;

/// High-voltage threshold that always unlocks upward `SoC` updates during charging (`4.15 V`).
pub const CHARGE_UNLOCK_MV: u16 = 4150;

/// 12-point `~0.35C` under-load 1S Li-ion discharge curve for C3M1 (~350 mA load).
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
    /// Battery voltage is critically low; avoid flash/SD writes and enter sleep.
    Critical,
    /// Battery voltage is below [`DEFAULT_LOW_BATTERY_MV`]; display low-battery warning.
    Low,
    /// Battery voltage is healthy for normal operation.
    Normal,
}

/// Filtered battery telemetry snapshot produced by [`BatteryEstimator`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BatteryReading {
    /// IIR-smoothed battery voltage in millivolts.
    pub voltage_mv: u16,
    /// Estimated state of charge in percent (`0..=100`).
    pub soc_percent: u8,
    /// Hysteresis-qualified battery health level.
    pub level: BatteryLevel,
}

/// Converts a 12-bit `ADC1_IN1` reading into battery voltage in rounded millivolts.
///
/// Assumes nominal `VDDA = 3300 mV` across the 1:2 resistive divider.
/// Inputs above [`ADC_MAX_12BIT`] (`4095`) are clamped to `4095` (`6600 mV`).
#[must_use]
pub const fn adc_to_mv(raw_adc: u16) -> u16 {
    let clamped = if raw_adc > ADC_MAX_12BIT {
        ADC_MAX_12BIT
    } else {
        raw_adc
    };
    let scaled = (clamped as u32) * BATTERY_FULL_SCALE_MV;
    let rounded = (scaled + (ADC_MAX_12BIT as u32) / 2) / (ADC_MAX_12BIT as u32);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped <= 4095 so rounded <= 6600, which fits in u16"
    )]
    {
        rounded as u16
    }
}

/// Converts a 12-bit `ADC1_IN1` reading into battery millivolts using ratiometric `VREFINT`.
///
/// Computes `round(raw_adc * 2 * 1200 / raw_vrefint)`, canceling `AMS1117-3.3` LDO
/// supply drift. Returns `None` when `raw_vrefint` falls outside the plausible
/// `800..=2200` range so callers can fall back to [`adc_to_mv`].
#[must_use]
pub const fn adc_to_mv_vrefint(raw_adc: u16, raw_vrefint: u16) -> Option<u16> {
    if raw_vrefint < VREFINT_MIN_RAW || raw_vrefint > VREFINT_MAX_RAW {
        return None;
    }

    let clamped_bat = if raw_adc > ADC_MAX_12BIT {
        ADC_MAX_12BIT
    } else {
        raw_adc
    };
    let numerator = (clamped_bat as u32) * 2 * VREFINT_NOMINAL_MV;
    let denom = raw_vrefint as u32;
    let rounded = (numerator + denom / 2) / denom;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped_bat <= 4095 and raw_vrefint >= 800 so rounded <= 12285, fitting in u16"
    )]
    {
        Some(rounded as u16)
    }
}

/// Returns the median of 5 `u16` samples without heap allocation for ADC spike rejection.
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

/// Averages a slice of 12-bit ADC readings with integer rounding.
///
/// Returns `None` if `samples` is empty. Readings above `4095` are clamped prior to averaging.
#[must_use]
pub fn average_adc_samples(samples: &[u16]) -> Option<u16> {
    if samples.is_empty() {
        return None;
    }

    let mut sum: u32 = 0;
    for &sample in samples {
        let clamped = sample.min(ADC_MAX_12BIT);
        sum = sum.saturating_add(u32::from(clamped));
    }

    let count = u32::try_from(samples.len()).ok()?;
    let rounded = (sum + count / 2) / count;
    u16::try_from(rounded).ok()
}

/// Maps under-load 1S Li-ion battery voltage in millivolts to state of charge (`0..=100`).
///
/// Uses rounded integer piecewise-linear interpolation over a 12-point `~0.35C`
/// discharge curve tuned for C3M1's ~350 mA boost load, clamped at `0..=100`.
#[must_use]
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
            let offset = (voltage_mv - v_lo) as u32;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "offset <= dv so interpolated delta <= dsoc <= 10, fitting in u8"
            )]
            let delta = ((offset * dsoc + dv / 2) / dv) as u8;
            return soc_lo + delta;
        }
        i += 1;
    }

    0
}

/// Returns `true` when `voltage_mv` is at or below `threshold_mv`.
#[must_use]
pub const fn is_low_battery(voltage_mv: u16, threshold_mv: u16) -> bool {
    voltage_mv <= threshold_mv
}

/// Classifies battery voltage against the default C3M1 Li-ion thresholds.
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

/// Splits millivolts into `(whole_volts, hundredths)` rounded to the nearest `0.01 V`.
///
/// For example, `3746 mV` splits into `(3, 75)` (`3.75V`) rather than truncating to `3.74V`.
#[must_use]
pub const fn split_volts_hundredths(voltage_mv: u16) -> (u8, u8) {
    let centivolts = ((voltage_mv as u32) + 5) / 10;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "voltage_mv <= 65535 so whole volts <= 65"
    )]
    let whole = (centivolts / 100) as u8;
    let frac = (centivolts % 100) as u8;
    (whole, frac)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct EstimatorState {
    filtered_mv: u16,
    reported_soc: u8,
    level: BatteryLevel,
    anchor_mv: u16,
}

/// Stateful pure-integer Li-ion battery estimator with IIR smoothing, hysteresis,
/// and a monotonic discharge guard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct BatteryEstimator {
    state: Option<EstimatorState>,
}

impl BatteryEstimator {
    /// Creates an uninitialized battery estimator.
    #[must_use]
    pub const fn new() -> Self {
        Self { state: None }
    }

    /// Returns the most recent filtered [`BatteryReading`], or `None` before the first sample.
    #[must_use]
    pub const fn reading(&self) -> Option<BatteryReading> {
        match self.state {
            Some(s) => Some(BatteryReading {
                voltage_mv: s.filtered_mv,
                soc_percent: s.reported_soc,
                level: s.level,
            }),
            None => None,
        }
    }

    /// Incorporates a new battery voltage measurement in millivolts and returns the updated reading.
    ///
    /// The first sample initializes internal state directly. Subsequent updates apply
    /// `alpha = 1/8` integer IIR smoothing, Schmitt-trigger hysteresis on [`BatteryLevel`],
    /// and a monotonic discharge guard that unlocks upward `SoC` updates only on a sustained
    /// charging rise (`>= anchor_mv + 80 mV` or `>= 4150 mV`).
    pub fn update_mv(&mut self, sample_mv: u16) -> BatteryReading {
        let next = match self.state {
            None => EstimatorState {
                filtered_mv: sample_mv,
                reported_soc: voltage_mv_to_soc_percent(sample_mv),
                level: classify_battery(sample_mv),
                anchor_mv: sample_mv,
            },
            Some(prev) => {
                let filtered = (7 * u32::from(prev.filtered_mv) + u32::from(sample_mv) + 4) / 8;
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "weighted average of two u16 values is <= u16::MAX"
                )]
                let filtered_mv = filtered as u16;
                let level = next_level_with_hysteresis(prev.level, filtered_mv);
                let raw_soc = voltage_mv_to_soc_percent(filtered_mv);
                let (reported_soc, anchor_mv) = if filtered_mv
                    >= prev.anchor_mv.saturating_add(CHARGE_RISE_UNLOCK_DELTA_MV)
                    || filtered_mv >= CHARGE_UNLOCK_MV
                {
                    (raw_soc, filtered_mv)
                } else {
                    (
                        prev.reported_soc.min(raw_soc),
                        prev.anchor_mv.min(filtered_mv),
                    )
                };

                EstimatorState {
                    filtered_mv,
                    reported_soc,
                    level,
                    anchor_mv,
                }
            }
        };

        self.state = Some(next);
        BatteryReading {
            voltage_mv: next.filtered_mv,
            soc_percent: next.reported_soc,
            level: next.level,
        }
    }

    /// Filters a 5-sample `ADC1_IN1` burst with [`median5`], applies optional `VREFINT`
    /// ratiometric compensation (falling back to nominal 3.3 V conversion if absent or
    /// implausible), and updates the estimator state.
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

/// Advances [`BatteryLevel`] with 100 mV hysteresis bands to prevent warning flicker under load.
const fn next_level_with_hysteresis(prev: BatteryLevel, filtered_mv: u16) -> BatteryLevel {
    match prev {
        BatteryLevel::Normal => {
            if filtered_mv <= DEFAULT_CRITICAL_BATTERY_MV {
                BatteryLevel::Critical
            } else if filtered_mv <= DEFAULT_LOW_BATTERY_MV {
                BatteryLevel::Low
            } else {
                BatteryLevel::Normal
            }
        }
        BatteryLevel::Low => {
            if filtered_mv <= DEFAULT_CRITICAL_BATTERY_MV {
                BatteryLevel::Critical
            } else if filtered_mv >= DEFAULT_LOW_RECOVERY_MV {
                BatteryLevel::Normal
            } else {
                BatteryLevel::Low
            }
        }
        BatteryLevel::Critical => {
            if filtered_mv >= DEFAULT_LOW_RECOVERY_MV {
                BatteryLevel::Normal
            } else if filtered_mv >= DEFAULT_CRITICAL_RECOVERY_MV {
                BatteryLevel::Low
            } else {
                BatteryLevel::Critical
            }
        }
    }
}
