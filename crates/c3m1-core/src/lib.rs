//! Hardware-independent `no_std` domain logic for the Cangye C3 Mark I (C3M1) camera.
//!
//! This crate isolates pure camera policies from STM32F103 peripherals so that DNG 1.4
//! header encoding, exposure mapping, FAT 8.3 capture filenames, finite-state-machine
//! transitions, and integer battery voltage conversion can be verified on the host.

#![no_std]
#![warn(missing_docs)]

pub mod battery;
pub mod dng;
pub mod exposure;
pub mod filename;
pub mod fsm;

pub use battery::{
    adc_to_mv, adc_to_mv_vrefint, average_adc_samples, classify_battery, is_low_battery, median5,
    split_volts_hundredths, voltage_mv_to_soc_percent, BatteryEstimator, BatteryLevel,
    BatteryReading, VREFINT_NOMINAL_MV,
};
pub use dng::{
    build_dng_header, CfaPattern, DngBitDepth, DngConfig, Orientation, Rational, SignedRational,
    DNG_HEADER_SIZE,
};
pub use exposure::{Asa, DialOrientation, InvalidDialPositionError, ShutterDial, ShutterSetting};
pub use filename::{
    max_capture_index_from_names, next_capture_index, CaptureFilename, FilenameError,
    MAX_CAPTURE_INDEX, MIN_CAPTURE_INDEX,
};
pub use fsm::{CameraAction, CameraEvent, CameraFsm, CameraState, CardStatus, ZoomMode};
