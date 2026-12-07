//! Host unit tests for exposure, filenames, camera FSM, and integer battery conversion.

use c3m1_core::battery::{
    adc_to_mv, adc_to_mv_vrefint, average_adc_samples, classify_battery, is_low_battery, median5,
    split_volts_hundredths, voltage_mv_to_soc_percent, BatteryEstimator, BatteryLevel,
    BatteryReading, DEFAULT_LOW_BATTERY_MV, VREFINT_NOMINAL_MV,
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

    assert_eq!((d0.denominator(), d0.aech(), d0.aec()), (8000, 0x00, 0x04));
    assert_eq!((d8.denominator(), d8.aech(), d8.aec()), (50, 0x01, 0x50));
    assert_eq!((d9.denominator(), d9.aech(), d9.aec()), (30, 0x01, 0xC0));
    assert_eq!((d15.denominator(), d15.aech(), d15.aec()), (4, 0x0B, 0x40));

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
    assert_eq!(adc_to_mv(0), 0);
    assert_eq!(adc_to_mv(2048), 3301);
    assert_eq!(adc_to_mv(2110), 3401);
    assert_eq!(adc_to_mv(2295), 3699);
    assert_eq!(adc_to_mv(2606), 4200);
    assert_eq!(adc_to_mv(4095), 6600);
    assert_eq!(adc_to_mv(5000), 6600);

    assert_eq!(average_adc_samples(&[]), None);
    assert_eq!(average_adc_samples(&[2600, 2605, 2608, 2611]), Some(2606));
    assert_eq!(average_adc_samples(&[4095, 5000]), Some(4095));

    assert!(is_low_battery(3400, DEFAULT_LOW_BATTERY_MV));
    assert!(!is_low_battery(3401, DEFAULT_LOW_BATTERY_MV));
    assert_eq!(classify_battery(3250), BatteryLevel::Critical);
    assert_eq!(classify_battery(3400), BatteryLevel::Low);
    assert_eq!(classify_battery(3700), BatteryLevel::Normal);

    assert_eq!(split_volts_hundredths(3746), (3, 75));
    assert_eq!(split_volts_hundredths(4199), (4, 20));
    assert_eq!(split_volts_hundredths(0), (0, 0));
}

#[test]
fn battery_vrefint_compensation_eliminates_vdda_drift_and_median_rejects_spikes() {
    assert_eq!(VREFINT_NOMINAL_MV, 1200);

    // VBAT = 3800 mV (1900 mV after 1:2 divider) sampled under drifted VDDA = 3.20 V vs 3.40 V:
    // - At 3.20 V: raw_vrefint = 1536, raw_adc = 2432
    // - At 3.40 V: raw_vrefint = 1445, raw_adc = 2288
    let at_3200mv_vdda = adc_to_mv_vrefint(2432, 1536);
    let at_3400mv_vdda = adc_to_mv_vrefint(2288, 1445);
    assert_eq!(at_3200mv_vdda, Some(3800));
    assert_eq!(at_3400mv_vdda, Some(3800));

    // Implausible VREFINT readings outside 800..=2200 are rejected cleanly.
    assert_eq!(adc_to_mv_vrefint(2300, 0), None);
    assert_eq!(adc_to_mv_vrefint(2300, 799), None);
    assert_eq!(adc_to_mv_vrefint(2300, 2201), None);
    assert_eq!(adc_to_mv_vrefint(2300, 4095), None);
    assert_eq!(adc_to_mv_vrefint(1000, 800), Some(3000));
    assert_eq!(adc_to_mv_vrefint(2200, 2200), Some(2400));

    // Battery code above 4095 clamps to 12-bit full scale.
    assert_eq!(adc_to_mv_vrefint(5000, 1489), adc_to_mv_vrefint(4095, 1489));

    // 5-sample median rejects single and double outlier spikes in any position.
    assert_eq!(median5([2300, 4095, 2298, 0, 2302]), 2300);
    assert_eq!(median5([500, 400, 300, 200, 100]), 300);
    assert_eq!(median5([10, 50, 20, 40, 30]), 30);
    assert_eq!(median5([2100, 2100, 2100, 2100, 2100]), 2100);
}

#[test]
fn battery_soc_curve_is_monotonic_across_endpoints_and_knots() {
    assert_eq!(voltage_mv_to_soc_percent(0), 0);
    assert_eq!(voltage_mv_to_soc_percent(3200), 0);
    assert_eq!(voltage_mv_to_soc_percent(3280), 0);
    assert_eq!(voltage_mv_to_soc_percent(3420), 5);
    assert_eq!(voltage_mv_to_soc_percent(3520), 10);
    assert_eq!(voltage_mv_to_soc_percent(3600), 20);
    assert_eq!(voltage_mv_to_soc_percent(3650), 30);
    assert_eq!(voltage_mv_to_soc_percent(3690), 40);
    assert_eq!(voltage_mv_to_soc_percent(3730), 50);
    assert_eq!(voltage_mv_to_soc_percent(3780), 60);
    assert_eq!(voltage_mv_to_soc_percent(3840), 70);
    assert_eq!(voltage_mv_to_soc_percent(3920), 80);
    assert_eq!(voltage_mv_to_soc_percent(4020), 90);
    assert_eq!(voltage_mv_to_soc_percent(4120), 100);
    assert_eq!(voltage_mv_to_soc_percent(4200), 100);

    // Midpoint linear interpolation checks.
    assert_eq!(voltage_mv_to_soc_percent(4070), 95);
    assert_eq!(voltage_mv_to_soc_percent(3880), 75);
    assert_eq!(voltage_mv_to_soc_percent(3755), 55);
    assert_eq!(voltage_mv_to_soc_percent(3670), 35);
    assert_eq!(voltage_mv_to_soc_percent(3560), 15);
    assert_eq!(voltage_mv_to_soc_percent(3350), 3);

    // Strictly non-decreasing across representative discharge voltages.
    let sampled_soc = [
        voltage_mv_to_soc_percent(3250),
        voltage_mv_to_soc_percent(3280),
        voltage_mv_to_soc_percent(3350),
        voltage_mv_to_soc_percent(3420),
        voltage_mv_to_soc_percent(3470),
        voltage_mv_to_soc_percent(3520),
        voltage_mv_to_soc_percent(3560),
        voltage_mv_to_soc_percent(3600),
        voltage_mv_to_soc_percent(3625),
        voltage_mv_to_soc_percent(3650),
        voltage_mv_to_soc_percent(3670),
        voltage_mv_to_soc_percent(3690),
        voltage_mv_to_soc_percent(3710),
        voltage_mv_to_soc_percent(3730),
        voltage_mv_to_soc_percent(3755),
        voltage_mv_to_soc_percent(3780),
        voltage_mv_to_soc_percent(3810),
        voltage_mv_to_soc_percent(3840),
        voltage_mv_to_soc_percent(3880),
        voltage_mv_to_soc_percent(3920),
        voltage_mv_to_soc_percent(3970),
        voltage_mv_to_soc_percent(4020),
        voltage_mv_to_soc_percent(4070),
        voltage_mv_to_soc_percent(4120),
        voltage_mv_to_soc_percent(4200),
    ];
    assert!(sampled_soc.is_sorted());
}

#[test]
fn battery_estimator_rejects_sag_enforces_hysteresis_and_unlocks_on_charge_rise() {
    let mut est = BatteryEstimator::new();
    assert_eq!(est.reading(), None);

    // First sample initializes state directly.
    let r0 = est.update_mv(3730);
    assert_eq!(
        r0,
        BatteryReading {
            voltage_mv: 3730,
            soc_percent: 50,
            level: BatteryLevel::Normal,
        }
    );
    assert_eq!(est.reading(), Some(r0));

    // Transient 400 mV load sag is heavily damped by alpha = 1/8 IIR -> 3680 mV (still Normal).
    let r1 = est.update_mv(3330);
    assert_eq!(
        r1,
        BatteryReading {
            voltage_mv: 3680,
            soc_percent: 38,
            level: BatteryLevel::Normal,
        }
    );

    // Post-burst voltage rebound (+6 mV filtered, below +80 mV charge threshold) does not jump SoC upward.
    let r2 = est.update_mv(3730);
    assert_eq!(
        r2,
        BatteryReading {
            voltage_mv: 3686,
            soc_percent: 38,
            level: BatteryLevel::Normal,
        }
    );

    // Hysteresis: Low enters at <= 3400 mV, holds through 3456 mV, recovers at >= 3500 mV.
    let mut hyst = BatteryEstimator::new();
    assert_eq!(hyst.update_mv(3450).level, BatteryLevel::Normal);
    let low_entry = hyst.update_mv(3050);
    assert_eq!(low_entry.voltage_mv, 3400);
    assert_eq!(low_entry.level, BatteryLevel::Low);

    let low_hold = hyst.update_mv(3850);
    assert_eq!(low_hold.voltage_mv, 3456);
    assert_eq!(low_hold.level, BatteryLevel::Low);

    let normal_recov = hyst.update_mv(3850);
    assert_eq!(normal_recov.voltage_mv, 3505);
    assert_eq!(normal_recov.level, BatteryLevel::Normal);

    // Hysteresis: Critical enters at <= 3250 mV, holds through 3306 mV, recovers to Low at >= 3350 mV.
    let mut crit = BatteryEstimator::new();
    assert_eq!(crit.update_mv(3300).level, BatteryLevel::Low);
    let crit_entry = crit.update_mv(2900);
    assert_eq!(crit_entry.voltage_mv, 3250);
    assert_eq!(crit_entry.level, BatteryLevel::Critical);

    let crit_hold = crit.update_mv(3700);
    assert_eq!(crit_hold.voltage_mv, 3306);
    assert_eq!(crit_hold.level, BatteryLevel::Critical);

    let low_recov = crit.update_mv(3700);
    assert_eq!(low_recov.voltage_mv, 3355);
    assert_eq!(low_recov.level, BatteryLevel::Low);

    // Sustained USB-C charging rise (>= anchor_mv + 80 mV) unlocks upward SoC updates.
    let mut charge = BatteryEstimator::new();
    assert_eq!(charge.update_mv(3650).soc_percent, 30);
    let sub_threshold = charge.update_mv(4050);
    assert_eq!(sub_threshold.voltage_mv, 3700);
    assert_eq!(sub_threshold.soc_percent, 30);
    let unlocked = charge.update_mv(4050);
    assert_eq!(unlocked.voltage_mv, 3744);
    assert_eq!(unlocked.soc_percent, 53);

    // High-voltage charge exemption (>= 4150 mV) unlocks even when delta < 80 mV.
    let mut top_off = BatteryEstimator::new();
    assert_eq!(top_off.update_mv(4100).soc_percent, 98);
    let full = top_off.update_mv(4500);
    assert_eq!(full.voltage_mv, 4150);
    assert_eq!(full.soc_percent, 100);

    // update_samples combines 5-sample median, VREFINT compensation, and nominal fallback.
    let mut sampled = BatteryEstimator::new();
    let s0 = sampled.update_samples([2432, 4095, 2432, 0, 2432], Some(1536));
    assert_eq!(
        s0,
        BatteryReading {
            voltage_mv: 3800,
            soc_percent: 63,
            level: BatteryLevel::Normal,
        }
    );
    // Implausible VREFINT falls back to 3.3 V nominal (2606 -> 4200 mV); IIR: (7*3800+4200+4)/8 = 3850.
    let s1 = sampled.update_samples([2606, 0, 2606, 4095, 2606], Some(500));
    assert_eq!(s1.voltage_mv, 3850);
    assert_eq!(s1.soc_percent, 63);
}
