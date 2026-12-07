//! Zero-peripheral Cortex-M3 (`thumbv7m-none-eabi`) QEMU semihosting smoke test for `c3m1-core`.

#![no_std]
#![no_main]

use core::hint::black_box as bb;

use c3m1_core::fsm::DEFAULT_SLEEP_TIMEOUT_MS;
use c3m1_core::{
    adc_to_mv, adc_to_mv_vrefint, build_dng_header, classify_battery, median5, next_capture_index,
    split_volts_hundredths, voltage_mv_to_soc_percent, Asa, BatteryEstimator, BatteryLevel as L,
    CameraAction as A, CameraEvent as E, CameraFsm, CameraState, CaptureFilename, CardStatus,
    DialOrientation::{Normal, ReversedSilkscreen},
    DngConfig, FilenameError, InvalidDialPositionError, ShutterDial, ZoomMode, DNG_HEADER_SIZE,
    MAX_CAPTURE_INDEX,
};
use cortex_m_rt::entry;
use cortex_m_semihosting::{debug, hprintln};
use panic_semihosting as _;

fn ifd_u32(h: &[u8; DNG_HEADER_SIZE], entry: usize) -> u32 {
    let o = 10 + entry * 12 + 8;
    u32::from_le_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]])
}

fn check_dng_exposure_filename() -> ShutterDial {
    for (cfg, bits, strip, white) in [
        (DngConfig::vga_8bit(), 8u32, 307_200u32, 255u32),
        (DngConfig::vga_16bit(), 16, 614_400, 65_280),
    ] {
        let cfg = bb(cfg);
        let h = build_dng_header(&cfg);
        assert_eq!(&h[0..10], &[b'I', b'I', 42, 0, 8, 0, 0, 0, 28, 0]);
        assert_eq!(ifd_u32(&h, 3) & 0xFFFF, bits);
        assert_eq!(
            (ifd_u32(&h, 8), ifd_u32(&h, 12), ifd_u32(&h, 23)),
            (512, strip, white)
        );
        assert_eq!(
            (cfg.total_file_size(), &h[490..507]),
            (512 + strip, b"Cangye C3 Mark I\0".as_slice())
        );
    }

    let d0 = ShutterDial::try_from_bcd(bb(0), Normal).expect("dial 0");
    let d15 = ShutterDial::try_from_bcd(bb(15), Normal).expect("dial 15");
    let rev = ShutterDial::try_from_bcd(bb(0), ReversedSilkscreen).expect("rev");
    assert_eq!(
        (d0.denominator(), d15.denominator(), rev.position()),
        (8000, 4, 15)
    );
    assert!(d15.setting().exposure_lines() > d0.setting().exposure_lines());
    assert_eq!(
        ShutterDial::try_from_bcd(bb(16), Normal),
        Err(InvalidDialPositionError { raw: 16 })
    );
    assert_eq!(
        ShutterDial::from_gpio_nibble(bb(0xF5), Normal).position(),
        5
    );

    let iso = bb(Asa::Iso100);
    assert_eq!(
        (
            iso.iso_value(),
            iso.gain_reg(),
            iso.next().next().next().next()
        ),
        (100, 0, Asa::Iso100)
    );

    let f10k = CaptureFilename::format(bb(10_000)).expect("format 10000");
    assert_eq!(f10k.as_str(), "C3_10000.DNG");
    assert_eq!(
        CaptureFilename::parse_index(bb(f10k.as_str())),
        Some(10_000)
    );
    assert_eq!(CaptureFilename::parse_index(bb("C3_00000.DNG")), None);
    assert_eq!(
        CaptureFilename::format(bb(0)),
        Err(FilenameError::IndexOutOfRange { index: 0 })
    );
    assert_eq!(next_capture_index(bb(Some(9_999))), Ok(10_000));
    assert_eq!(
        next_capture_index(bb(Some(MAX_CAPTURE_INDEX))),
        Err(FilenameError::IndexExhausted)
    );
    d0
}

fn check_fsm_and_battery(d0: ShutterDial) {
    let mut fsm = bb(CameraFsm::new(Asa::Iso100, d0));
    assert!(matches!(
        fsm.handle_event(E::BootComplete(CardStatus::Present)),
        A::StartLiveView { .. }
    ));
    assert_eq!(
        fsm.handle_event(E::ZoomToggled),
        A::ApplyZoom(ZoomMode::Digital4x)
    );
    assert!(matches!(
        fsm.handle_event(E::ShutterPressed),
        A::BeginCapture { .. }
    ));
    assert_eq!(fsm.handle_event(E::CaptureFinished), A::PromptAdvanceLever);
    assert!(matches!(
        fsm.handle_event(E::AdvanceLeverPulled),
        A::StartLiveView { .. }
    ));
    assert_eq!(fsm.tick_ms(bb(DEFAULT_SLEEP_TIMEOUT_MS)), A::EnterSleep);
    assert!(matches!(
        fsm.handle_event(E::WakeTriggered),
        A::WakeFromSleep { .. }
    ));
    assert_eq!(
        (fsm.handle_event(E::CardRemoved), fsm.state()),
        (A::ShowNoCardWarning, CameraState::NoCard)
    );

    assert_eq!(adc_to_mv(bb(2606)), 4200);
    assert_eq!(adc_to_mv_vrefint(bb(2432), bb(1536)), Some(3800));
    assert_eq!(adc_to_mv_vrefint(bb(2300), bb(700)), None);
    assert_eq!(median5(bb([2300, 4095, 2298, 0, 2302])), 2300);
    assert_eq!(voltage_mv_to_soc_percent(bb(3730)), 50);
    assert_eq!(classify_battery(bb(3250)), L::Critical);
    assert_eq!(split_volts_hundredths(bb(3746)), (3, 75));

    let mut est = BatteryEstimator::new();
    let r0 = est.update_samples(bb([2432, 4095, 2432, 0, 2432]), bb(Some(1536)));
    let r1 = est.update_mv(bb(3400));
    assert_eq!(
        (r0.voltage_mv, r0.soc_percent, r0.level),
        (3800, 63, L::Normal)
    );
    assert_eq!((r1.voltage_mv, r1.level), (3750, L::Normal));
}

#[entry]
fn main() -> ! {
    let d0 = check_dng_exposure_filename();
    check_fsm_and_battery(d0);

    hprintln!("c3m1-qemu-smoke: PASS (5/5: dng, exposure, filename, fsm, battery)");
    debug::exit(debug::EXIT_SUCCESS);
    loop {
        cortex_m::asm::wfi();
    }
}
