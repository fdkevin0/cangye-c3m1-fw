//! Pure-integer battery voltage conversion and low-battery threshold helpers.
//!
//! C3M1 routes `VBAT` through an equal 1:2 resistive divider (`R17`/`R18`) into
//! `ADC1_IN1` (`PA1`) referenced against `VDDA = 3300 mV` (`12-bit`, `0..=4095`).
//! Performing all math in integer millivolts avoids pulling soft-float routines
//! (`__aeabi_f*`) into Flash on the Cortex-M3.

/// Maximum 12-bit STM32F103 ADC output code.
pub const ADC_MAX_12BIT: u16 = 4095;

/// Reference voltage in millivolts (`3.3 V`).
pub const ADC_VREF_MV: u32 = 3300;

/// Full-scale battery voltage in millivolts across the 1:2 divider (`3300 mV * 2`).
pub const BATTERY_FULL_SCALE_MV: u32 = ADC_VREF_MV * 2;

/// Default low-battery warning threshold in millivolts (`3.40 V`).
pub const DEFAULT_LOW_BATTERY_MV: u16 = 3400;

/// Default critical-battery shutdown threshold in millivolts (`3.25 V`).
pub const DEFAULT_CRITICAL_BATTERY_MV: u16 = 3250;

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

/// Converts a 12-bit `ADC1_IN1` reading into battery voltage in rounded millivolts.
///
/// Inputs above [`ADC_MAX_12BIT`] (`4095`) are clamped to `4095` (`6600 mV`).
#[must_use]
pub const fn adc_raw_to_millivolts(raw_12bit: u16) -> u16 {
    let clamped = if raw_12bit > ADC_MAX_12BIT {
        ADC_MAX_12BIT
    } else {
        raw_12bit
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

/// Returns `true` when `millivolts` is at or below `threshold_mv`.
#[must_use]
pub const fn is_low_battery(millivolts: u16, threshold_mv: u16) -> bool {
    millivolts <= threshold_mv
}

/// Classifies battery voltage against the default C3M1 Li-ion thresholds.
#[must_use]
pub const fn classify_battery(millivolts: u16) -> BatteryLevel {
    if millivolts <= DEFAULT_CRITICAL_BATTERY_MV {
        BatteryLevel::Critical
    } else if millivolts <= DEFAULT_LOW_BATTERY_MV {
        BatteryLevel::Low
    } else {
        BatteryLevel::Normal
    }
}

/// Splits millivolts into `(whole_volts, hundredths)` rounded to the nearest `0.01 V`.
///
/// For example, `3746 mV` formats as `(3, 75)` (`3.75V`) rather than truncating to `3.74V`.
#[must_use]
pub const fn format_volts_hundredths(millivolts: u16) -> (u8, u8) {
    let centivolts = ((millivolts as u32) + 5) / 10;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "millivolts <= 65535 so whole volts <= 65"
    )]
    let whole = (centivolts / 100) as u8;
    let frac = (centivolts % 100) as u8;
    (whole, frac)
}
