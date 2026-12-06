//! Host unit tests for exposure, filenames, camera FSM, and integer battery conversion.

use c3m1_core::battery::{
    adc_raw_to_millivolts, average_adc_samples, classify_battery, format_volts_hundredths,
    is_low_battery, BatteryLevel, DEFAULT_LOW_BATTERY_MV,
};
use c3m1_core::exposure::{Asa, DialOrientation, InvalidDialPositionError, ShutterDial};
use c3m1_core::filename::{
    max_capture_index_from_names, next_capture_index, CaptureFilename, FilenameError,
    MAX_CAPTURE_INDEX,
};
use c3m1_core::fsm::{CameraAction, CameraEvent, CameraFsm, CameraState, CardStatus, ZoomMode};

#[test]
fn asa_maps_gain_registers_and_wraps_cleanly() {
    assert_eq!(
        (Asa::Iso100.iso_value(), Asa::Iso100.gain_reg()),
        (100, 0x00)
    );
    assert_eq!(
        (Asa::Iso200.iso_value(), Asa::Iso200.gain_reg()),
        (200, 0x10)
    );
    assert_eq!(
        (Asa::Iso400.iso_value(), Asa::Iso400.gain_reg()),
        (400, 0x30)
    );
    assert_eq!(
        (Asa::Iso800.iso_value(), Asa::Iso800.gain_reg()),
        (800, 0x70)
    );

    assert_eq!(Asa::Iso100.next(), Asa::Iso200);
    assert_eq!(Asa::Iso200.next(), Asa::Iso400);
    assert_eq!(Asa::Iso400.next(), Asa::Iso800);
    assert_eq!(Asa::Iso800.next(), Asa::Iso100);
    assert_eq!(Asa::Iso400.to_string(), "400");
}

#[test]
fn shutter_dial_covers_all_16_bcd_positions_monotonically() {
    let d0 = ShutterDial::try_from_bcd(0, DialOrientation::Normal).unwrap();
    let d1 = ShutterDial::try_from_bcd(1, DialOrientation::Normal).unwrap();
    let d2 = ShutterDial::try_from_bcd(2, DialOrientation::Normal).unwrap();
    let d3 = ShutterDial::try_from_bcd(3, DialOrientation::Normal).unwrap();
    let d4 = ShutterDial::try_from_bcd(4, DialOrientation::Normal).unwrap();
    let d5 = ShutterDial::try_from_bcd(5, DialOrientation::Normal).unwrap();
    let d6 = ShutterDial::try_from_bcd(6, DialOrientation::Normal).unwrap();
    let d7 = ShutterDial::try_from_bcd(7, DialOrientation::Normal).unwrap();
    let d8 = ShutterDial::try_from_bcd(8, DialOrientation::Normal).unwrap();
    let d9 = ShutterDial::try_from_bcd(9, DialOrientation::Normal).unwrap();
    let d10 = ShutterDial::try_from_bcd(10, DialOrientation::Normal).unwrap();
    let d11 = ShutterDial::try_from_bcd(11, DialOrientation::Normal).unwrap();
    let d12 = ShutterDial::try_from_bcd(12, DialOrientation::Normal).unwrap();
    let d13 = ShutterDial::try_from_bcd(13, DialOrientation::Normal).unwrap();
    let d14 = ShutterDial::try_from_bcd(14, DialOrientation::Normal).unwrap();
    let d15 = ShutterDial::try_from_bcd(15, DialOrientation::Normal).unwrap();

    // Exposure lines strictly increase across all 16 positions (no dead slots 9..=15).
    let lines = [
        d0.setting().exposure_lines(),
        d1.setting().exposure_lines(),
        d2.setting().exposure_lines(),
        d3.setting().exposure_lines(),
        d4.setting().exposure_lines(),
        d5.setting().exposure_lines(),
        d6.setting().exposure_lines(),
        d7.setting().exposure_lines(),
        d8.setting().exposure_lines(),
        d9.setting().exposure_lines(),
        d10.setting().exposure_lines(),
        d11.setting().exposure_lines(),
        d12.setting().exposure_lines(),
        d13.setting().exposure_lines(),
        d14.setting().exposure_lines(),
        d15.setting().exposure_lines(),
    ];
    assert!(lines.is_sorted_by(|a, b| a < b));

    // Shutter denominators strictly decrease from 1/8000 down to 1/4.
    let denoms = [
        d0.denominator(),
        d1.denominator(),
        d2.denominator(),
        d3.denominator(),
        d4.denominator(),
        d5.denominator(),
        d6.denominator(),
        d7.denominator(),
        d8.denominator(),
        d9.denominator(),
        d10.denominator(),
        d11.denominator(),
        d12.denominator(),
        d13.denominator(),
        d14.denominator(),
        d15.denominator(),
    ];
    assert!(denoms.is_sorted_by(|a, b| a > b));

    assert_eq!((d0.denominator(), d0.aechh(), d0.aec()), (8000, 0x00, 0x04));
    assert_eq!((d8.denominator(), d8.aechh(), d8.aec()), (50, 0x01, 0x50));
    assert_eq!((d9.denominator(), d9.aechh(), d9.aec()), (30, 0x01, 0xC0));
    assert_eq!((d15.denominator(), d15.aechh(), d15.aec()), (4, 0x0B, 0x40));

    // Reversed silkscreen mirrors raw position p -> 15 - p.
    let rev0 = ShutterDial::try_from_bcd(0, DialOrientation::ReversedSilkscreen).unwrap();
    let rev15 = ShutterDial::try_from_bcd(15, DialOrientation::ReversedSilkscreen).unwrap();
    assert_eq!(rev0.position(), 15);
    assert_eq!(rev15.position(), 0);
    assert_eq!(
        ShutterDial::try_from_bcd(16, DialOrientation::Normal),
        Err(InvalidDialPositionError { raw: 16 })
    );
    assert_eq!(
        ShutterDial::from_gpio_nibble(0xF3, DialOrientation::Normal).position(),
        3
    );
}

#[test]
fn capture_filename_enforces_strict_8_3_through_99999() {
    assert_eq!(CaptureFilename::format(1).unwrap().as_str(), "C3_00001.DNG");
    assert_eq!(
        CaptureFilename::format(9_999).unwrap().as_str(),
        "C3_09999.DNG"
    );
    assert_eq!(
        CaptureFilename::format(10_000).unwrap().as_str(),
        "C3_10000.DNG"
    );
    assert_eq!(
        CaptureFilename::format(MAX_CAPTURE_INDEX).unwrap().as_str(),
        "C3_99999.DNG"
    );

    assert_eq!(
        CaptureFilename::format(0),
        Err(FilenameError::IndexOutOfRange { index: 0 })
    );
    assert_eq!(
        CaptureFilename::format(100_000),
        Err(FilenameError::IndexOutOfRange { index: 100_000 })
    );

    assert_eq!(CaptureFilename::parse_index("C3_00001.DNG"), Some(1));
    assert_eq!(CaptureFilename::parse_index("c3_10042.dng"), Some(10_042));
    assert_eq!(CaptureFilename::parse_index("C3_00000.DNG"), None);
    assert_eq!(CaptureFilename::parse_index("CDI_10000.DNG"), None);
    assert_eq!(CaptureFilename::parse_index("C3_0001.DNG"), None);
    assert_eq!(CaptureFilename::parse_index("C3_00001.JPG"), None);

    assert_eq!(next_capture_index(None), Ok(1));
    assert_eq!(next_capture_index(Some(9_999)), Ok(10_000));
    assert_eq!(
        next_capture_index(Some(MAX_CAPTURE_INDEX)),
        Err(FilenameError::IndexExhausted)
    );

    let max = max_capture_index_from_names([
        "README.TXT",
        "C3_00003.DNG",
        "C3_12345.dng",
        "CDI_99999.DNG",
        "C3_00099.DNG",
    ]);
    assert_eq!(max, Some(12_345));
}

#[test]
fn fsm_executes_capture_lever_sleep_and_card_recovery_cleanly() {
    let dial0 = ShutterDial::from_gpio_nibble(0, DialOrientation::Normal);
    let dial5 = ShutterDial::from_gpio_nibble(5, DialOrientation::Normal);
    let mut fsm = CameraFsm::with_timeouts(Asa::Iso100, dial0, 60_000, 30_000);

    assert_eq!(fsm.state(), CameraState::Boot);
    assert_eq!(
        fsm.handle_event(CameraEvent::BootComplete(CardStatus::Absent)),
        CameraAction::ShowNoCardWarning
    );
    assert_eq!(fsm.state(), CameraState::NoCard);

    // Hot-inserting card recovers directly into LiveView (no reboot/Error_Handler lockup).
    assert_eq!(
        fsm.handle_event(CameraEvent::CardInserted),
        CameraAction::StartLiveView {
            asa: Asa::Iso100,
            dial: dial0,
            zoom: ZoomMode::Normal1x,
        }
    );
    assert_eq!(fsm.state(), CameraState::LiveView);

    // Exposure adjustments update registers; redundant dial events are deduplicated.
    assert_eq!(
        fsm.handle_event(CameraEvent::IsoPressed),
        CameraAction::ApplyExposure {
            asa: Asa::Iso200,
            dial: dial0,
        }
    );
    assert_eq!(
        fsm.handle_event(CameraEvent::DialChanged(dial5)),
        CameraAction::ApplyExposure {
            asa: Asa::Iso200,
            dial: dial5,
        }
    );
    assert_eq!(
        fsm.handle_event(CameraEvent::DialChanged(dial5)),
        CameraAction::None
    );
    assert_eq!(
        fsm.handle_event(CameraEvent::ZoomToggled),
        CameraAction::ApplyZoom(ZoomMode::Digital4x)
    );

    // Shutter -> Capturing -> WaitAdvanceLever; duplicate shutter ignored until lever pulled.
    assert_eq!(
        fsm.handle_event(CameraEvent::ShutterPressed),
        CameraAction::BeginCapture {
            asa: Asa::Iso200,
            dial: dial5,
        }
    );
    assert_eq!(fsm.state(), CameraState::Capturing);
    assert_eq!(
        fsm.handle_event(CameraEvent::CaptureFinished),
        CameraAction::PromptAdvanceLever
    );
    assert_eq!(fsm.state(), CameraState::WaitAdvanceLever);
    assert_eq!(
        fsm.handle_event(CameraEvent::ShutterPressed),
        CameraAction::None
    );

    // Lever pull restores LiveView with consistent zoom state.
    assert_eq!(
        fsm.handle_event(CameraEvent::AdvanceLeverPulled),
        CameraAction::StartLiveView {
            asa: Asa::Iso200,
            dial: dial5,
            zoom: ZoomMode::Digital4x,
        }
    );
    assert_eq!(fsm.state(), CameraState::LiveView);

    // Stuck or ignored advance lever still honors timeout -> Sleep (no battery drain hang).
    assert_eq!(
        fsm.handle_event(CameraEvent::ShutterPressed),
        CameraAction::BeginCapture {
            asa: Asa::Iso200,
            dial: dial5,
        }
    );
    assert_eq!(
        fsm.handle_event(CameraEvent::CaptureFinished),
        CameraAction::PromptAdvanceLever
    );
    assert_eq!(fsm.tick_ms(29_999), CameraAction::None);
    assert_eq!(fsm.tick_ms(1), CameraAction::EnterSleep);
    assert_eq!(fsm.state(), CameraState::Sleep);

    // Wake preserves zoom state consistently.
    assert_eq!(
        fsm.handle_event(CameraEvent::WakeTriggered),
        CameraAction::WakeFromSleep {
            asa: Asa::Iso200,
            dial: dial5,
            zoom: ZoomMode::Digital4x,
        }
    );
    assert_eq!(fsm.state(), CameraState::LiveView);

    // Card removal while asleep wakes into NoCard cleanly.
    assert_eq!(fsm.tick_ms(60_000), CameraAction::EnterSleep);
    assert_eq!(
        fsm.handle_event(CameraEvent::CardRemoved),
        CameraAction::None
    );
    assert_eq!(
        fsm.handle_event(CameraEvent::WakeTriggered),
        CameraAction::ShowNoCardWarning
    );
    assert_eq!(fsm.state(), CameraState::NoCard);
}

#[test]
fn battery_integer_math_matches_1_to_2_divider_at_3300mv() {
    assert_eq!(adc_raw_to_millivolts(0), 0);
    assert_eq!(adc_raw_to_millivolts(2048), 3301);
    assert_eq!(adc_raw_to_millivolts(2110), 3401);
    assert_eq!(adc_raw_to_millivolts(2295), 3699);
    assert_eq!(adc_raw_to_millivolts(2606), 4200);
    assert_eq!(adc_raw_to_millivolts(4095), 6600);
    assert_eq!(adc_raw_to_millivolts(5000), 6600);

    assert_eq!(average_adc_samples(&[]), None);
    assert_eq!(average_adc_samples(&[2600, 2605, 2608, 2611]), Some(2606));
    assert_eq!(average_adc_samples(&[4095, 5000]), Some(4095));

    assert!(is_low_battery(3400, DEFAULT_LOW_BATTERY_MV));
    assert!(!is_low_battery(3401, DEFAULT_LOW_BATTERY_MV));
    assert_eq!(classify_battery(3250), BatteryLevel::Critical);
    assert_eq!(classify_battery(3400), BatteryLevel::Low);
    assert_eq!(classify_battery(3700), BatteryLevel::Normal);

    assert_eq!(format_volts_hundredths(3746), (3, 75));
    assert_eq!(format_volts_hundredths(4199), (4, 20));
    assert_eq!(format_volts_hundredths(0), (0, 0));
}
