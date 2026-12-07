//! Zero-peripheral Cortex-M3 (`thumbv7m-none-eabi`) QEMU semihosting smoke test
//! for `c3m1-core`.
//!
//! Designed to execute on unmodified upstream QEMU:
//! `qemu-system-arm -M lm3s6965evb -nographic -semihosting-config enable=on,target=native -kernel <elf>`

#![no_std]
#![no_main]

use core::hint::black_box;

use c3m1_core::battery::{
    adc_to_mv, adc_to_mv_vrefint, average_adc_samples, classify_battery, is_low_battery, median5,
    split_volts_hundredths, voltage_mv_to_soc_percent, BatteryEstimator, BatteryLevel,
    ADC_MAX_12BIT, DEFAULT_CRITICAL_BATTERY_MV, DEFAULT_LOW_BATTERY_MV,
};
use c3m1_core::dng::{
    build_dng_header, DngBitDepth, DngConfig, Orientation, DEFAULT_HEIGHT, DEFAULT_WIDTH,
    DNG_HEADER_SIZE,
};
use c3m1_core::exposure::{
    Asa, DialOrientation, InvalidDialPositionError, ShutterDial, ShutterSetting,
};
use c3m1_core::filename::{
    max_capture_index_from_names, next_capture_index, CaptureFilename, FilenameError,
    CAPTURE_FILENAME_LEN, MAX_CAPTURE_INDEX, MIN_CAPTURE_INDEX,
};
use c3m1_core::fsm::{
    CameraAction, CameraEvent, CameraFsm, CameraState, CardStatus, ZoomMode,
    DEFAULT_LEVER_TIMEOUT_MS, DEFAULT_SLEEP_TIMEOUT_MS,
};
use cortex_m_rt::entry;
use cortex_m_semihosting::{debug, hprintln};
use panic_semihosting as _;

const TAG_IMAGE_WIDTH: u16 = 0x0100;
const TAG_IMAGE_LENGTH: u16 = 0x0101;
const TAG_BITS_PER_SAMPLE: u16 = 0x0102;
const TAG_STRIP_OFFSETS: u16 = 0x0111;
const TAG_ORIENTATION: u16 = 0x0112;
const TAG_STRIP_BYTE_COUNTS: u16 = 0x0117;
const TAG_UNIQUE_CAMERA_MODEL: u16 = 0xC614;
const TAG_WHITE_LEVEL: u16 = 0xC61D;

const TYPE_ASCII: u16 = 2;
const TYPE_SHORT: u16 = 3;
const TYPE_LONG: u16 = 4;

const EXPECTED_IFD_ENTRIES: u16 = 28;
const EXPECTED_UNIQUE_MODEL: &[u8] = b"Cangye C3 Mark I\0";

#[derive(Clone, Copy)]
struct IfdEntry {
    ty: u16,
    count: u32,
    raw_value: [u8; 4],
}

impl IfdEntry {
    fn value_u16(self) -> u16 {
        u16::from_le_bytes([self.raw_value[0], self.raw_value[1]])
    }

    fn value_u32(self) -> u32 {
        u32::from_le_bytes(self.raw_value)
    }
}

fn read_u16_le(buf: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([buf[offset], buf[offset + 1]])
}

fn read_u32_le(buf: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
    ])
}

fn find_ifd_entry(header: &[u8; DNG_HEADER_SIZE], target_tag: u16) -> Option<IfdEntry> {
    let ifd_offset = usize::try_from(read_u32_le(header, 4)).expect("IFD offset fits in usize");
    let count = usize::from(read_u16_le(header, ifd_offset));
    for i in 0..count {
        let base = ifd_offset + 2 + i * 12;
        let tag = read_u16_le(header, base);
        if tag == target_tag {
            return Some(IfdEntry {
                ty: read_u16_le(header, base + 2),
                count: read_u32_le(header, base + 4),
                raw_value: [
                    header[base + 8],
                    header[base + 9],
                    header[base + 10],
                    header[base + 11],
                ],
            });
        }
    }
    None
}

fn verify_dng_variant(config: DngConfig, expected_bits: u16, expected_white: u32) {
    let header = build_dng_header(&black_box(config));
    assert_eq!(header.len(), DNG_HEADER_SIZE, "DNG header must be 512 B");

    // Little-endian TIFF magic ("II", 42) and IFD0 offset 8.
    assert_eq!(
        &header[0..4],
        &[b'I', b'I', 42, 0],
        "TIFF little-endian header mismatch"
    );
    let ifd_offset = read_u32_le(&header, 4);
    assert_eq!(ifd_offset, 8, "IFD0 must begin at offset 8");

    let entry_count = read_u16_le(&header, 8);
    assert_eq!(
        entry_count, EXPECTED_IFD_ENTRIES,
        "unexpected IFD0 entry count"
    );

    // Verify tags are strictly ascending and next-IFD pointer is zero.
    let mut prev_tag = 0u16;
    for i in 0..usize::from(entry_count) {
        let base = 10 + i * 12;
        let tag = read_u16_le(&header, base);
        if i > 0 {
            assert!(tag > prev_tag, "IFD0 tags not strictly ascending");
        }
        prev_tag = tag;
    }
    let next_ifd = read_u32_le(&header, 10 + usize::from(entry_count) * 12);
    assert_eq!(next_ifd, 0, "single-IFD header must have next IFD = 0");

    let width = find_ifd_entry(&header, TAG_IMAGE_WIDTH).expect("missing ImageWidth");
    assert_eq!(width.ty, TYPE_LONG, "ImageWidth type");
    assert_eq!(width.value_u32(), u32::from(DEFAULT_WIDTH), "ImageWidth");

    let height = find_ifd_entry(&header, TAG_IMAGE_LENGTH).expect("missing ImageLength");
    assert_eq!(height.ty, TYPE_LONG, "ImageLength type");
    assert_eq!(height.value_u32(), u32::from(DEFAULT_HEIGHT), "ImageLength");

    let bps = find_ifd_entry(&header, TAG_BITS_PER_SAMPLE).expect("missing BitsPerSample");
    assert_eq!(bps.ty, TYPE_SHORT, "BitsPerSample type");
    assert_eq!(bps.value_u16(), expected_bits, "BitsPerSample value");

    let strip_offsets = find_ifd_entry(&header, TAG_STRIP_OFFSETS).expect("missing StripOffsets");
    assert_eq!(strip_offsets.ty, TYPE_LONG, "StripOffsets type");
    assert_eq!(
        strip_offsets.value_u32(),
        512,
        "StripOffsets must be sector-aligned at 512"
    );

    let orientation = find_ifd_entry(&header, TAG_ORIENTATION).expect("missing Orientation");
    assert_eq!(orientation.ty, TYPE_SHORT, "Orientation type");
    assert_eq!(
        orientation.value_u16(),
        Orientation::TopLeft as u16,
        "Orientation must be 1 (TopLeft)"
    );

    let strip_bytes =
        find_ifd_entry(&header, TAG_STRIP_BYTE_COUNTS).expect("missing StripByteCounts");
    assert_eq!(
        strip_bytes.value_u32(),
        config.strip_byte_count(),
        "StripByteCounts mismatch"
    );

    let white = find_ifd_entry(&header, TAG_WHITE_LEVEL).expect("missing WhiteLevel");
    assert_eq!(white.ty, TYPE_LONG, "WhiteLevel type");
    assert_eq!(white.value_u32(), expected_white, "WhiteLevel mismatch");

    let model =
        find_ifd_entry(&header, TAG_UNIQUE_CAMERA_MODEL).expect("missing UniqueCameraModel");
    assert_eq!(model.ty, TYPE_ASCII, "UniqueCameraModel type");
    let model_len = usize::try_from(model.count).expect("model count fits in usize");
    let model_off = usize::try_from(model.value_u32()).expect("model offset fits in usize");
    assert_eq!(
        model_off % 2,
        0,
        "UniqueCameraModel offset must be halfword-aligned"
    );
    assert!(
        model_off + model_len <= DNG_HEADER_SIZE,
        "UniqueCameraModel exceeds 512-byte header"
    );
    assert_eq!(
        &header[model_off..model_off + model_len],
        EXPECTED_UNIQUE_MODEL,
        "UniqueCameraModel ASCII payload mismatch"
    );
}

fn check_dng() {
    let cfg_8 = DngConfig::vga_8bit();
    assert_eq!(cfg_8.bit_depth, DngBitDepth::Bits8, "vga_8bit bit depth");
    assert_eq!(cfg_8.strip_byte_count(), 307_200, "VGA 8-bit strip bytes");
    assert_eq!(cfg_8.total_file_size(), 307_712, "VGA 8-bit total size");
    verify_dng_variant(cfg_8, 8, 255);

    let cfg_16 = DngConfig::vga_16bit();
    assert_eq!(cfg_16.bit_depth, DngBitDepth::Bits16, "vga_16bit bit depth");
    assert_eq!(cfg_16.strip_byte_count(), 614_400, "VGA 16-bit strip bytes");
    assert_eq!(cfg_16.total_file_size(), 614_912, "VGA 16-bit total size");
    verify_dng_variant(cfg_16, 16, 65_280);
}

fn check_exposure() {
    let mut prev_denom = u16::MAX;
    let mut prev_lines = 0u16;

    for raw in 0..=ShutterDial::MAX_POSITION {
        let dial = ShutterDial::try_from_bcd(black_box(raw), DialOrientation::Normal)
            .expect("valid BCD slot 0..=15");
        assert_eq!(dial.position(), raw, "normal dial position");

        let setting: ShutterSetting = dial.setting();
        assert!(setting.denominator > 0, "shutter denominator must be > 0");
        assert_eq!(
            setting.denominator,
            dial.denominator(),
            "denominator helper agrees with setting"
        );

        let lines = setting.exposure_lines();
        assert!(lines > 0, "OV7725 exposure lines must be > 0");
        assert_eq!(
            u16::from_be_bytes([dial.aech(), dial.aec()]),
            lines,
            "AECH/AEC split matches exposure_lines"
        );
        assert!(
            setting.denominator < prev_denom,
            "shutter denominators must strictly decrease across slots 0..=15"
        );
        assert!(
            lines > prev_lines,
            "OV7725 exposure lines must strictly increase across slots 0..=15"
        );

        prev_denom = setting.denominator;
        prev_lines = lines;

        let reversed =
            ShutterDial::try_from_bcd(black_box(raw), DialOrientation::ReversedSilkscreen)
                .expect("valid reversed BCD slot 0..=15");
        assert_eq!(
            reversed.position(),
            ShutterDial::MAX_POSITION - raw,
            "reversed silkscreen must mirror 0..=15"
        );
    }

    assert_eq!(
        ShutterDial::try_from_bcd(black_box(16), DialOrientation::Normal),
        Err(InvalidDialPositionError { raw: 16 }),
        "BCD code 16 must be rejected"
    );
    assert_eq!(
        ShutterDial::from_gpio_nibble(black_box(0xF5), DialOrientation::Normal).position(),
        5,
        "GPIO nibble must mask low 4 bits"
    );

    let iso100 = black_box(Asa::Iso100);
    assert_eq!(iso100.iso_value(), 100, "ISO 100 value");
    assert_eq!(iso100.gain_reg(), 0x00, "ISO 100 gain reg");
    let iso200 = iso100.next();
    assert_eq!(iso200, Asa::Iso200, "ISO 100 -> 200");
    assert_eq!(iso200.gain_reg(), 0x10, "ISO 200 gain reg");
    let iso400 = iso200.next();
    assert_eq!(iso400, Asa::Iso400, "ISO 200 -> 400");
    assert_eq!(iso400.gain_reg(), 0x30, "ISO 400 gain reg");
    let iso800 = iso400.next();
    assert_eq!(iso800, Asa::Iso800, "ISO 400 -> 800");
    assert_eq!(iso800.gain_reg(), 0x70, "ISO 800 gain reg");
    assert_eq!(iso800.next(), Asa::Iso100, "ISO 800 wraps to 100");
}

fn check_filename() {
    let f1 = CaptureFilename::format(black_box(MIN_CAPTURE_INDEX)).expect("format index 1");
    assert_eq!(f1.as_str(), "C3_00001.DNG", "index 1 filename");
    assert_eq!(f1.as_bytes().len(), CAPTURE_FILENAME_LEN, "8.3 length");
    assert_eq!(
        CaptureFilename::parse_index(f1.as_str()),
        Some(1),
        "parse index 1"
    );

    let f10k = CaptureFilename::format(black_box(10_000)).expect("format index 10000");
    assert_eq!(f10k.as_str(), "C3_10000.DNG", "index 10000 filename");
    assert_eq!(
        CaptureFilename::parse_index(f10k.as_str()),
        Some(10_000),
        "parse index 10000"
    );

    let fmax = CaptureFilename::format(black_box(MAX_CAPTURE_INDEX)).expect("format index 99999");
    assert_eq!(fmax.as_str(), "C3_99999.DNG", "index 99999 filename");
    assert_eq!(
        CaptureFilename::parse_index(fmax.as_str()),
        Some(MAX_CAPTURE_INDEX),
        "parse index 99999"
    );

    assert_eq!(
        CaptureFilename::format(black_box(0)),
        Err(FilenameError::IndexOutOfRange { index: 0 }),
        "index 0 must fail"
    );
    assert_eq!(
        CaptureFilename::format(black_box(MAX_CAPTURE_INDEX + 1)),
        Err(FilenameError::IndexOutOfRange { index: 100_000 }),
        "index 100000 must fail"
    );
    assert_eq!(
        next_capture_index(black_box(None)),
        Ok(MIN_CAPTURE_INDEX),
        "empty card starts at 1"
    );
    assert_eq!(
        next_capture_index(black_box(Some(9_999))),
        Ok(10_000),
        "advance across 10000 boundary"
    );
    assert_eq!(
        next_capture_index(black_box(Some(MAX_CAPTURE_INDEX))).ok(),
        None,
        "overflow at MAX_CAPTURE_INDEX must return None via .ok()"
    );
    assert_eq!(
        CaptureFilename::parse_index(black_box("C3_100000.DNG")),
        None,
        "6-digit overflow filename must parse as None"
    );
    assert_eq!(
        CaptureFilename::parse_index(black_box("C3_00000.DNG")),
        None,
        "zero index filename must parse as None"
    );

    let names = [
        "README.TXT",
        "c3_00005.dng",
        "C3_10000.DNG",
        "CDI_10000.DNG",
    ];
    assert_eq!(
        max_capture_index_from_names(names),
        Some(10_000),
        "max_capture_index_from_names"
    );
}

fn check_fsm() {
    let initial_dial = ShutterDial::try_from_bcd(3, DialOrientation::Normal).expect("dial 3");
    let updated_dial = ShutterDial::try_from_bcd(9, DialOrientation::Normal).expect("dial 9");
    let mut fsm = black_box(CameraFsm::new(Asa::Iso100, initial_dial));

    assert_eq!(fsm.state(), CameraState::Boot, "initial state is Boot");

    let action = fsm.handle_event(CameraEvent::BootComplete(CardStatus::Present));
    assert_eq!(
        action,
        CameraAction::StartLiveView {
            asa: Asa::Iso100,
            dial: initial_dial,
            zoom: ZoomMode::Normal1x,
        },
        "Boot -> LiveView action"
    );
    assert_eq!(fsm.state(), CameraState::LiveView, "state is LiveView");

    assert_eq!(
        fsm.handle_event(CameraEvent::IsoPressed),
        CameraAction::ApplyExposure {
            asa: Asa::Iso200,
            dial: initial_dial,
        },
        "ISO bump in LiveView"
    );
    assert_eq!(
        fsm.handle_event(CameraEvent::DialChanged(updated_dial)),
        CameraAction::ApplyExposure {
            asa: Asa::Iso200,
            dial: updated_dial,
        },
        "dial change in LiveView"
    );
    assert_eq!(
        fsm.handle_event(CameraEvent::ZoomToggled),
        CameraAction::ApplyZoom(ZoomMode::Digital4x),
        "zoom toggle to 4x"
    );

    assert_eq!(
        fsm.handle_event(CameraEvent::ShutterPressed),
        CameraAction::BeginCapture {
            asa: Asa::Iso200,
            dial: updated_dial,
        },
        "LiveView -> Capturing"
    );
    assert_eq!(fsm.state(), CameraState::Capturing, "state is Capturing");

    assert_eq!(
        fsm.handle_event(CameraEvent::CaptureFinished),
        CameraAction::PromptAdvanceLever,
        "Capturing -> WaitAdvanceLever"
    );
    assert_eq!(
        fsm.state(),
        CameraState::WaitAdvanceLever,
        "state is WaitAdvanceLever"
    );

    assert_eq!(
        fsm.handle_event(CameraEvent::AdvanceLeverPulled),
        CameraAction::StartLiveView {
            asa: Asa::Iso200,
            dial: updated_dial,
            zoom: ZoomMode::Digital4x,
        },
        "WaitAdvanceLever -> LiveView"
    );
    assert_eq!(
        fsm.state(),
        CameraState::LiveView,
        "state returned to LiveView"
    );

    check_fsm_sleep_and_timeouts(&mut fsm, updated_dial);
    check_fsm_no_card_recovery(initial_dial);
}

fn check_fsm_sleep_and_timeouts(fsm: &mut CameraFsm, updated_dial: ShutterDial) {
    assert_eq!(
        fsm.tick_ms(DEFAULT_SLEEP_TIMEOUT_MS - 1),
        CameraAction::None,
        "1 ms before sleep timeout stays awake"
    );
    assert_eq!(
        fsm.tick_ms(1),
        CameraAction::EnterSleep,
        "idle timeout enters Sleep"
    );
    assert_eq!(fsm.state(), CameraState::Sleep, "state is Sleep");

    assert_eq!(
        fsm.handle_event(CameraEvent::WakeTriggered),
        CameraAction::WakeFromSleep {
            asa: Asa::Iso200,
            dial: updated_dial,
            zoom: ZoomMode::Digital4x,
        },
        "Sleep -> LiveView preserves settings"
    );
    assert_eq!(fsm.state(), CameraState::LiveView, "woke into LiveView");

    // Non-blocking lever timeout path.
    let _ = fsm.handle_event(CameraEvent::ShutterPressed);
    let _ = fsm.handle_event(CameraEvent::CaptureFinished);
    assert_eq!(
        fsm.tick_ms(DEFAULT_LEVER_TIMEOUT_MS),
        CameraAction::EnterSleep,
        "WaitAdvanceLever must sleep on timeout"
    );
    assert_eq!(fsm.state(), CameraState::Sleep, "lever timeout slept");
    let _ = fsm.handle_event(CameraEvent::WakeTriggered);
    assert_eq!(fsm.state(), CameraState::LiveView, "woke after lever sleep");
}

fn check_fsm_no_card_recovery(initial_dial: ShutterDial) {
    let mut no_card_fsm = black_box(CameraFsm::new(Asa::Iso100, initial_dial));
    assert_eq!(
        no_card_fsm.handle_event(CameraEvent::BootComplete(CardStatus::Absent)),
        CameraAction::ShowNoCardWarning,
        "Boot without card enters NoCard"
    );
    assert_eq!(no_card_fsm.state(), CameraState::NoCard, "state is NoCard");
    assert_eq!(
        no_card_fsm.handle_event(CameraEvent::CardInserted),
        CameraAction::StartLiveView {
            asa: Asa::Iso100,
            dial: initial_dial,
            zoom: ZoomMode::Normal1x,
        },
        "NoCard recovers on CardInserted"
    );
    assert_eq!(
        no_card_fsm.state(),
        CameraState::LiveView,
        "recovered to LiveView"
    );
    assert_eq!(
        no_card_fsm.handle_event(CameraEvent::CardRemoved),
        CameraAction::ShowNoCardWarning,
        "LiveView transitions to NoCard on removal"
    );
    assert_eq!(
        no_card_fsm.state(),
        CameraState::NoCard,
        "back in NoCard after removal"
    );
    assert_eq!(
        no_card_fsm.handle_event(CameraEvent::CardInserted),
        CameraAction::StartLiveView {
            asa: Asa::Iso100,
            dial: initial_dial,
            zoom: ZoomMode::Normal1x,
        },
        "hot re-insert recovers to LiveView"
    );
    assert_eq!(
        no_card_fsm.state(),
        CameraState::LiveView,
        "state is LiveView after hot re-insert"
    );
}

fn check_battery() {
    assert_eq!(adc_to_mv(black_box(0)), 0, "0 ADC -> 0 mV");
    assert_eq!(
        adc_to_mv(black_box(ADC_MAX_12BIT)),
        6600,
        "4095 ADC -> 6600 mV"
    );
    assert_eq!(
        adc_to_mv(black_box(5000)),
        6600,
        "ADC > 4095 clamps to 6600 mV"
    );
    // Representative Li-ion points: ~3.25V, ~3.40V, ~3.71V, ~4.20V.
    assert_eq!(adc_to_mv(black_box(2016)), 3249, "ADC 2016 -> 3249 mV");
    assert_eq!(adc_to_mv(black_box(2109)), 3399, "ADC 2109 -> 3399 mV");
    assert_eq!(adc_to_mv(black_box(2300)), 3707, "ADC 2300 -> 3707 mV");
    assert_eq!(adc_to_mv(black_box(2606)), 4200, "ADC 2606 -> 4200 mV");

    assert_eq!(
        average_adc_samples(black_box(&[])),
        None,
        "empty sample average is None"
    );
    assert_eq!(
        average_adc_samples(black_box(&[2000, 2001, 2002, 2003])),
        Some(2002),
        "rounded integer average of 4 samples"
    );

    assert_eq!(
        classify_battery(black_box(DEFAULT_CRITICAL_BATTERY_MV)),
        BatteryLevel::Critical,
        "3250 mV is Critical"
    );
    assert_eq!(
        classify_battery(black_box(DEFAULT_CRITICAL_BATTERY_MV + 1)),
        BatteryLevel::Low,
        "3251 mV is Low"
    );
    assert_eq!(
        classify_battery(black_box(DEFAULT_LOW_BATTERY_MV)),
        BatteryLevel::Low,
        "3400 mV is Low"
    );
    assert_eq!(
        classify_battery(black_box(DEFAULT_LOW_BATTERY_MV + 1)),
        BatteryLevel::Normal,
        "3401 mV is Normal"
    );
    assert!(
        is_low_battery(black_box(DEFAULT_LOW_BATTERY_MV), DEFAULT_LOW_BATTERY_MV),
        "threshold inclusive"
    );
    assert!(
        !is_low_battery(
            black_box(DEFAULT_LOW_BATTERY_MV + 1),
            DEFAULT_LOW_BATTERY_MV
        ),
        "above threshold is not low"
    );

    assert_eq!(
        split_volts_hundredths(black_box(3746)),
        (3, 75),
        "3746 mV rounds to 3.75V"
    );
    assert_eq!(
        split_volts_hundredths(black_box(4200)),
        (4, 20),
        "4200 mV splits as 4.20V"
    );

    check_battery_estimator();
}

fn check_battery_estimator() {
    // VREFINT ratiometric compensation, median-5, 12-point SoC, and BatteryEstimator.
    assert_eq!(
        adc_to_mv_vrefint(black_box(2432), black_box(1536)),
        Some(3800),
        "VREFINT compensation at 3.20 V VDDA"
    );
    assert_eq!(
        adc_to_mv_vrefint(black_box(2288), black_box(1445)),
        Some(3800),
        "VREFINT compensation at 3.40 V VDDA"
    );
    assert_eq!(
        adc_to_mv_vrefint(black_box(2300), black_box(700)),
        None,
        "implausible low VREFINT rejected"
    );
    assert_eq!(
        median5(black_box([2300, 4095, 2298, 0, 2302])),
        2300,
        "median5 rejects low and high spikes"
    );
    assert_eq!(
        voltage_mv_to_soc_percent(black_box(4120)),
        100,
        "4120 mV is 100% SoC"
    );
    assert_eq!(
        voltage_mv_to_soc_percent(black_box(3730)),
        50,
        "3730 mV is 50% SoC"
    );
    assert_eq!(
        voltage_mv_to_soc_percent(black_box(3280)),
        0,
        "3280 mV is 0% SoC"
    );

    let mut estimator = BatteryEstimator::new();
    let initial = estimator.update_samples(
        black_box([2432, 4095, 2432, 0, 2432]),
        black_box(Some(1536)),
    );
    assert_eq!(initial.voltage_mv, 3800, "initial filtered mV");
    assert_eq!(initial.soc_percent, 63, "initial SoC at 3800 mV");
    assert_eq!(initial.level, BatteryLevel::Normal, "initial level Normal");

    let damped = estimator.update_mv(black_box(3400));
    assert_eq!(damped.voltage_mv, 3750, "alpha=1/8 IIR damps 400 mV sag");
    assert_eq!(damped.level, BatteryLevel::Normal, "sag stays Normal");
}

#[entry]
fn main() -> ! {
    check_dng();
    check_exposure();
    check_filename();
    check_fsm();
    check_battery();

    hprintln!("c3m1-qemu-smoke: PASS (5/5: dng, exposure, filename, fsm, battery)");
    debug::exit(debug::EXIT_SUCCESS);

    loop {
        cortex_m::asm::wfi();
    }
}
