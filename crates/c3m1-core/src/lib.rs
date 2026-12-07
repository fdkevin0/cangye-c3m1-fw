//! Hardware-independent `no_std` domain logic for the Cangye C3 Mark I (C3M1) camera.

#![no_std]

pub mod battery;
pub mod dng;
pub mod exposure;
pub mod filename;
pub mod fsm;

pub use battery::{
    adc_to_mv, adc_to_mv_vrefint, classify_battery, median5, split_volts_hundredths,
    voltage_mv_to_soc_percent, BatteryEstimator, BatteryLevel, BatteryReading, VREFINT_NOMINAL_MV,
};
pub use dng::{
    build_dng_header, CfaPattern, DngBitDepth, DngConfig, Orientation, Rational, SignedRational,
    DNG_HEADER_SIZE,
};
pub use exposure::{Asa, DialOrientation, InvalidDialPositionError, ShutterDial, ShutterSetting};
pub use filename::{
    next_capture_index, CaptureFilename, FilenameError, MAX_CAPTURE_INDEX, MIN_CAPTURE_INDEX,
};
pub use fsm::{CameraAction, CameraEvent, CameraFsm, CameraState, CardStatus, ZoomMode};
