//! Host unit tests for exposure, filenames, camera FSM, and integer battery conversion.

use c3m1_core::{
    adc_to_mv, adc_to_mv_vrefint, classify_battery, median5, next_capture_index,
    split_volts_hundredths, voltage_mv_to_soc_percent,
    Asa::{self, Iso100, Iso200, Iso400, Iso800},
    BatteryEstimator, BatteryLevel as L, BatteryReading, CameraAction as A, CameraEvent as E,
    CameraFsm, CameraState as S, CaptureFilename, CardStatus,
    DialOrientation::{Normal, ReversedSilkscreen},
    FilenameError, InvalidDialPositionError, ShutterDial,
    ZoomMode::{Digital4x, Normal1x},
    MAX_CAPTURE_INDEX, VREFINT_NOMINAL_MV,
};

fn br(voltage_mv: u16, soc_percent: u8, level: L) -> BatteryReading {
    BatteryReading {
        voltage_mv,
        soc_percent,
        level,
    }
}

fn run_est<const N: usize>(seq: [u16; N]) -> [BatteryReading; N] {
    let mut est = BatteryEstimator::new();
    seq.map(|mv| est.update_mv(mv))
}

#[test]
fn asa_maps_gain_registers_and_wraps_cleanly() {
    let got = [Iso100, Iso200, Iso400, Iso800].map(|a| (a.iso_value(), a.gain_reg(), a.next()));
    let exp = [
        (100, 0x00, Iso200),
        (200, 0x10, Iso400),
        (400, 0x30, Iso800),
        (800, 0x70, Iso100),
    ];
    assert_eq!(got, exp);
}

#[test]
fn shutter_dial_covers_all_16_bcd_positions_monotonically() {
    let dials: [ShutterDial; 16] = core::array::from_fn(|i| {
        ShutterDial::try_from_bcd(u8::try_from(i).unwrap(), Normal).unwrap()
    });
    assert!(dials
        .map(|d| d.setting().exposure_lines())
        .is_sorted_by(|a, b| a < b));
    assert!(dials
        .map(ShutterDial::denominator)
        .is_sorted_by(|a, b| a > b));

    let pts = [dials[0], dials[8], dials[9], dials[15]].map(|d| {
        let s = d.setting();
        (s.denominator, s.aech, s.aec)
    });
    let exp = [
        (8000, 0x00, 0x04),
        (50, 0x01, 0x50),
        (30, 0x01, 0xC0),
        (4, 0x0B, 0x40),
    ];
    assert_eq!(pts, exp);

    let rev = |p| {
        ShutterDial::try_from_bcd(p, ReversedSilkscreen)
            .unwrap()
            .position()
    };
    assert_eq!([0, 15].map(rev), [15, 0]);
    assert_eq!(
        ShutterDial::try_from_bcd(16, Normal),
        Err(InvalidDialPositionError { raw: 16 })
    );
    assert_eq!(ShutterDial::from_gpio_nibble(0xF3, Normal).position(), 3);
}

#[test]
fn capture_filename_enforces_strict_8_3_through_99999() {
    let fmt = |i| CaptureFilename::format(i).unwrap().to_string();
    let names = [1, 9_999, 10_000, MAX_CAPTURE_INDEX].map(fmt);
    assert_eq!(
        names,
        [
            "C3_00001.DNG",
            "C3_09999.DNG",
            "C3_10000.DNG",
            "C3_99999.DNG"
        ]
    );

    let oob = |index| Err(FilenameError::IndexOutOfRange { index });
    assert_eq!(
        [0, 100_000].map(CaptureFilename::format),
        [oob(0), oob(100_000)]
    );

    let parsed = [
        "C3_00001.DNG",
        "c3_10042.dng",
        "C3_00000.DNG",
        "CDI_10000.DNG",
        "C3_0001.DNG",
        "C3_00001.JPG",
    ]
    .map(CaptureFilename::parse_index);
    assert_eq!(parsed, [Some(1), Some(10_042), None, None, None, None]);

    let nexts = [None, Some(9_999), Some(MAX_CAPTURE_INDEX)].map(next_capture_index);
    assert_eq!(
        nexts,
        [Ok(1), Ok(10_000), Err(FilenameError::IndexExhausted)]
    );
}

#[test]
fn fsm_executes_capture_lever_sleep_and_card_recovery_cleanly() {
    let lv = |asa: Asa, dial, zoom| A::StartLiveView { asa, dial, zoom };
    let exp = |asa, dial| A::ApplyExposure { asa, dial };
    let cap = |asa, dial| A::BeginCapture { asa, dial };
    let d0 = ShutterDial::from_gpio_nibble(0, Normal);
    let d5 = ShutterDial::from_gpio_nibble(5, Normal);
    let mut fsm = CameraFsm::with_timeouts(Iso100, d0, 60_000, 30_000);
    assert_eq!(fsm.state(), S::Boot);

    let mut go = |ev| (fsm.handle_event(ev), fsm.state());
    assert_eq!(
        go(E::BootComplete(CardStatus::Absent)),
        (A::ShowNoCardWarning, S::NoCard)
    );
    assert_eq!(go(E::CardInserted), (lv(Iso100, d0, Normal1x), S::LiveView));
    assert_eq!(go(E::IsoPressed), (exp(Iso200, d0), S::LiveView));
    assert_eq!(go(E::DialChanged(d5)), (exp(Iso200, d5), S::LiveView));
    assert_eq!(go(E::DialChanged(d5)), (A::None, S::LiveView));
    assert_eq!(go(E::ZoomToggled), (A::ApplyZoom(Digital4x), S::LiveView));
    assert_eq!(go(E::ShutterPressed), (cap(Iso200, d5), S::Capturing));
    assert_eq!(
        go(E::CaptureFinished),
        (A::PromptAdvanceLever, S::WaitAdvanceLever)
    );
    assert_eq!(go(E::ShutterPressed), (A::None, S::WaitAdvanceLever));
    assert_eq!(
        go(E::AdvanceLeverPulled),
        (lv(Iso200, d5, Digital4x), S::LiveView)
    );
    assert_eq!(go(E::ShutterPressed), (cap(Iso200, d5), S::Capturing));
    assert_eq!(
        go(E::CaptureFinished),
        (A::PromptAdvanceLever, S::WaitAdvanceLever)
    );

    // Ignored advance lever still honors timeout -> Sleep -> Wake preserves settings.
    assert_eq!(
        (fsm.tick_ms(29_999), fsm.tick_ms(1)),
        (A::None, A::EnterSleep)
    );
    assert_eq!(fsm.state(), S::Sleep);
    let wake = A::WakeFromSleep {
        asa: Iso200,
        dial: d5,
        zoom: Digital4x,
    };
    assert_eq!(
        (fsm.handle_event(E::WakeTriggered), fsm.state()),
        (wake, S::LiveView)
    );

    // Card removal while asleep wakes into NoCard.
    assert_eq!(
        (fsm.tick_ms(60_000), fsm.handle_event(E::CardRemoved)),
        (A::EnterSleep, A::None)
    );
    assert_eq!(
        (fsm.handle_event(E::WakeTriggered), fsm.state()),
        (A::ShowNoCardWarning, S::NoCard)
    );
}

#[test]
fn battery_integer_math_vrefint_median_and_soc_curve() {
    assert_eq!(VREFINT_NOMINAL_MV, 1200);
    let mvs = [0, 2048, 2110, 2295, 2606, 4095, 5000].map(adc_to_mv);
    assert_eq!(mvs, [0, 3301, 3401, 3699, 4200, 6600, 6600]);
    assert_eq!(
        [3250, 3400, 3700].map(classify_battery),
        [L::Critical, L::Low, L::Normal]
    );
    assert_eq!(
        [3746, 4199, 0].map(split_volts_hundredths),
        [(3, 75), (4, 20), (0, 0)]
    );

    let vref = [
        (2432, 1536),
        (2288, 1445),
        (2300, 0),
        (2300, 799),
        (2300, 2201),
        (2300, 4095),
        (1000, 800),
        (2200, 2200),
    ]
    .map(|(a, v)| adc_to_mv_vrefint(a, v));
    let vref_exp = [
        Some(3800),
        Some(3800),
        None,
        None,
        None,
        None,
        Some(3000),
        Some(2400),
    ];
    assert_eq!(vref, vref_exp);
    assert_eq!(adc_to_mv_vrefint(5000, 1489), adc_to_mv_vrefint(4095, 1489));

    let med = [
        [2300, 4095, 2298, 0, 2302],
        [500, 400, 300, 200, 100],
        [10, 50, 20, 40, 30],
        [2100, 2100, 2100, 2100, 2100],
    ]
    .map(median5);
    assert_eq!(med, [2300, 300, 30, 2100]);

    let socs = [
        0, 3200, 3280, 3350, 3420, 3520, 3560, 3600, 3650, 3670, 3690, 3730, 3755, 3780, 3840,
        3880, 3920, 4020, 4070, 4120, 4200,
    ]
    .map(voltage_mv_to_soc_percent);
    let exp_soc = [
        0, 0, 0, 3, 5, 10, 15, 20, 30, 35, 40, 50, 55, 60, 70, 75, 80, 90, 95, 100, 100,
    ];
    assert_eq!(socs, exp_soc);
    assert!(socs.is_sorted());
}

#[test]
fn battery_estimator_rejects_sag_enforces_hysteresis_and_unlocks_on_charge_rise() {
    let mut est = BatteryEstimator::new();
    assert_eq!(est.reading(), None);
    let r0 = est.update_mv(3730);
    assert_eq!(est.reading(), Some(r0));
    let sag = [r0, est.update_mv(3330), est.update_mv(3730)];
    assert_eq!(
        sag,
        [
            br(3730, 50, L::Normal),
            br(3680, 38, L::Normal),
            br(3686, 38, L::Normal)
        ]
    );

    let low_h = run_est([3450, 3050, 3850, 3850]).map(|r| (r.voltage_mv, r.level));
    assert_eq!(
        low_h,
        [
            (3450, L::Normal),
            (3400, L::Low),
            (3456, L::Low),
            (3505, L::Normal)
        ]
    );
    let crit_h = run_est([3300, 2900, 3700, 3700]).map(|r| (r.voltage_mv, r.level));
    assert_eq!(
        crit_h,
        [
            (3300, L::Low),
            (3250, L::Critical),
            (3306, L::Critical),
            (3355, L::Low)
        ]
    );

    // Charge-rise unlock (+80 mV) and high-voltage top-off (>= 4150 mV).
    let ch = run_est([3650, 4050, 4050]).map(|r| (r.voltage_mv, r.soc_percent));
    assert_eq!(ch, [(3650, 30), (3700, 30), (3744, 53)]);
    let top = run_est([4100, 4500]).map(|r| (r.voltage_mv, r.soc_percent));
    assert_eq!(top, [(4100, 98), (4150, 100)]);

    // update_samples combines median5, VREFINT compensation, and nominal 3.3 V fallback.
    let mut sampled = BatteryEstimator::new();
    let s0 = sampled.update_samples([2432, 4095, 2432, 0, 2432], Some(1536));
    let s1 = sampled.update_samples([2606, 0, 2606, 4095, 2606], Some(500));
    assert_eq!(
        (s0, s1.voltage_mv, s1.soc_percent),
        (br(3800, 63, L::Normal), 3850, 63)
    );
}
