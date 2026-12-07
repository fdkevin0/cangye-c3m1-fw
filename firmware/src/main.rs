//! Clean-room RTIC v2 production firmware for the Cangye C3 Mark I (C3M1)
//! retro digital camera (`STM32F103ZET6` + `OV7725` + `AL422B` + `ST7789`).
//!
//! Runtime architecture:
//! - 8 MHz HSE x 9 PLL = 72 MHz SYSCLK, NOJTAG SWD remap (`SWJ_CFG = 0b010`), 4 s `IWDG`.
//! - Wear-leveled settings persistence in reserved `FLASH_NV` (`0x0807_0000`, never written
//!   on shutter clicks).
//! - Optional hardware self-test diagnostic screen when `KEY4X` (`PF3`) is held at boot.
//! - Zero-framebuffer `320 x 240` landscape UI (`Classic` / `Rangefinder`) rendered directly
//!   over 8-bit 8080 FSMC (`MADCTL = 0xA0`) via `c3m1-ui`.
//! - Non-blocking VSYNC-framed live view with 4x digital zoom row extraction and optional
//!   3-row BT.601 luminance focus peaking (`c3m1_ui::apply_focus_peaking_row`).
//! - 640 x 480 8-bit Raw Bayer capture streamed in an 8 KiB aligned sector buffer into
//!   512-byte aligned DNG 1.4 files (`C3_XXXXX.DNG`) over 4-bit SDIO + `DMA2_Channel4`.
//! - True Cortex-M3 `WFI` low-power sleep in `#[idle]` with LCD `SLPIN` and OV7725 reset.

#![no_std]
#![no_main]

mod board;
mod drivers;
mod self_test;

use defmt_rtt as _;
use panic_probe as _;

use core::sync::atomic::AtomicU32;

use c3m1_core::{
    build_dng_header, next_capture_index, split_volts_hundredths, Asa, BatteryEstimator,
    BatteryLevel, CameraAction, CameraEvent, CameraFsm, CameraState, CaptureFilename, CardStatus,
    DngBitDepth, DngConfig, ShutterDial, ZoomMode,
};
use c3m1_storage::{SdmmcStorage, Storage, StorageError};
use c3m1_ui::{
    apply_focus_peaking_row, render_hud_overlay, render_screen, viewport_rect, UiSnapshot, UiTheme,
};
use cortex_m::peripheral::syst::SystClkSource;
use stm32f1::stm32f103 as pac;

use crate::board::{BatteryAdc, StatusLed, UserInputs, Watchdog};
use crate::drivers::lcd_fsmc::{LcdFsmc, LcdOrientation};
use crate::drivers::nv_flash::{NvSettingsStore, PersistedSettings};
use crate::drivers::ov7725::{
    Al422bFifo, OutputMode, Ov7725, SccbBus, LIVE_VIEW_HEIGHT, LIVE_VIEW_WIDTH, RAW_CAPTURE_HEIGHT,
    RAW_CAPTURE_WIDTH,
};
use crate::drivers::sdio_dma::SdioDmaBlockDevice;

/// Periodic `SysTick` interval in milliseconds (20 Hz).
const TICK_PERIOD_MS: u32 = 50;
/// `SysTick` reload value for 50 ms at `HCLK / 8 = 9 MHz` (`450_000 - 1`).
const SYSTICK_RELOAD_50MS: u32 = (board::HCLK_HZ / 8) / (1_000 / TICK_PERIOD_MS) - 1;
/// Hardware `IWDG` watchdog timeout in milliseconds (4 seconds).
const WATCHDOG_TIMEOUT_MS: u16 = 4_000;
/// Battery ADC refresh interval in 50 ms ticks (`100 * 50 ms = 5.0 s`).
const BATTERY_POLL_TICKS: u32 = 100;
/// Short/long press threshold in milliseconds (`KEYISO` theme toggle, `KEY4X` focus peaking).
const LONG_PRESS_MS: u32 = 800;
/// Button release debounce cooldown in 50 ms ticks (`3 * 50 ms = 150 ms`).
const BUTTON_DEBOUNCE_TICKS: u8 = 3;
/// Transient `1X`/`4X` zoom bracket overlay duration in milliseconds.
const ZOOM_OVERLAY_DURATION_MS: u32 = 300;
/// BT.601 luminance gradient threshold for `CRIMSON` focus-peaking highlights.
const FOCUS_PEAKING_THRESHOLD: u16 = 40;
/// Frame interval in milliseconds for the 16-frame `Rangefinder` boot animation (`~40 ms/frame`).
const RANGEFINDER_BOOT_FRAME_MS: u32 = 40;
/// Final step index of the 16-frame `Rangefinder` boot animation (`0..=15`).
const RANGEFINDER_BOOT_MAX_STEP: u8 = 15;
/// Number of VGA RAW frames discarded after mode switch so exposure/timing settle.
const RAW_STABILIZE_FRAMES: u32 = 2;
/// Bounded timeout waiting for one `OV_VSYNC` edge during capture (ms).
const VSYNC_TIMEOUT_MS: u32 = 500;
/// Sector-aligned DNG streaming buffer size (8 KiB = 16 SD sectors).
const CAPTURE_BUF_SIZE: usize = 8 * 1024;
/// Total VGA RAW pixels (`640 * 480 = 307,200`).
const VGA_PIXEL_COUNT: usize = RAW_CAPTURE_WIDTH * RAW_CAPTURE_HEIGHT;

/// 4-byte aligned 8 KiB sector buffer kept in static RAM (never on the stack) for DNG writes.
#[repr(align(4))]
struct AlignedCaptureBuf {
    bytes: [u8; CAPTURE_BUF_SIZE],
}

impl AlignedCaptureBuf {
    const fn new() -> Self {
        Self {
            bytes: [0u8; CAPTURE_BUF_SIZE],
        }
    }
}

/// 3-row RGB565 ring buffer + output row kept in static RAM (2.5 KiB) for live-view peaking.
struct LiveViewRowBuffers {
    ring: [[u16; LIVE_VIEW_WIDTH]; 3],
    out: [u16; LIVE_VIEW_WIDTH],
}

impl LiveViewRowBuffers {
    const fn new() -> Self {
        Self {
            ring: [[0u16; LIVE_VIEW_WIDTH]; 3],
            out: [0u16; LIVE_VIEW_WIDTH],
        }
    }
}

/// Non-blocking VSYNC frame acquisition state for live-view AL422B streaming.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FifoFramePhase {
    Idle,
    ArmedForStart,
    CapturingFrame,
}

/// Press classification emitted by [`HoldButton`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ButtonOutcome {
    None,
    ShortPress,
    LongPress,
}

/// Deterministic short-press / long-press (~800 ms) tracker for active-low tactile buttons.
#[derive(Clone, Copy, Debug, Default)]
struct HoldButton {
    active: bool,
    hold_ms: u32,
    long_fired: bool,
    suppress_until_release: bool,
    cooldown_ticks: u8,
}

impl HoldButton {
    const fn new() -> Self {
        Self {
            active: false,
            hold_ms: 0,
            long_fired: false,
            suppress_until_release: false,
            cooldown_ticks: 0,
        }
    }

    /// Registers an EXTI falling-edge press event (catches fast taps between ticks).
    fn on_irq_press(&mut self) {
        if self.cooldown_ticks == 0 && !self.active && !self.suppress_until_release {
            self.active = true;
            self.hold_ms = 0;
            self.long_fired = false;
        }
    }

    /// Suppresses short/long events until the currently held key is released (e.g. after wake).
    fn suppress_current_press(&mut self) {
        self.active = false;
        self.hold_ms = 0;
        self.long_fired = false;
        self.suppress_until_release = true;
        self.cooldown_ticks = BUTTON_DEBOUNCE_TICKS;
    }

    /// Advances the button state on each 50 ms `SysTick` given the live GPIO pressed state.
    fn on_tick(&mut self, is_pressed: bool) -> ButtonOutcome {
        self.cooldown_ticks = self.cooldown_ticks.saturating_sub(1);

        if self.suppress_until_release {
            if !is_pressed {
                self.suppress_until_release = false;
                self.cooldown_ticks = BUTTON_DEBOUNCE_TICKS;
            }
            return ButtonOutcome::None;
        }

        if is_pressed {
            if !self.active && self.cooldown_ticks == 0 {
                self.active = true;
                self.hold_ms = 0;
                self.long_fired = false;
            }
            if self.active && !self.long_fired {
                self.hold_ms = self.hold_ms.saturating_add(TICK_PERIOD_MS);
                if self.hold_ms >= LONG_PRESS_MS {
                    self.long_fired = true;
                    return ButtonOutcome::LongPress;
                }
            }
            ButtonOutcome::None
        } else if self.active {
            let outcome = if self.long_fired {
                ButtonOutcome::None
            } else {
                ButtonOutcome::ShortPress
            };
            self.active = false;
            self.hold_ms = 0;
            self.long_fired = false;
            self.cooldown_ticks = BUTTON_DEBOUNCE_TICKS;
            outcome
        } else {
            ButtonOutcome::None
        }
    }
}

/// Bitmask flags posted by EXTI/SysTick ISRs and drained lock-free by `idle`.
mod irq_flag {
    pub const TICK: u32 = 1 << 0;
    pub const KEY_ISO: u32 = 1 << 1;
    pub const KEY_SHUTTER: u32 = 1 << 2;
    pub const KEY_ZOOM4X: u32 = 1 << 3;
    pub const VSYNC: u32 = 1 << 4;
}

/// Lock-free ISR-to-idle event flags.
static PENDING_FLAGS: AtomicU32 = AtomicU32::new(0);

/// Camera telemetry tracked alongside [`CameraFsm`] for `c3m1-ui` rendering.
struct Telemetry {
    frame_count: u32,
    battery_mv: u16,
    battery_level: BatteryLevel,
    boot_step: u8,
    zoom_overlay_ms: u32,
    hud_dirty: bool,
    full_redraw_needed: bool,
}

impl Telemetry {
    fn snapshot(&self, fsm: &CameraFsm, settings: PersistedSettings) -> UiSnapshot {
        UiSnapshot {
            state: fsm.state(),
            asa: fsm.asa(),
            dial: fsm.dial(),
            dial_orientation: settings.dial_orientation,
            zoom: fsm.zoom(),
            frame_count: self.frame_count,
            battery_mv: self.battery_mv,
            battery_level: self.battery_level,
            boot_step: self.boot_step,
            zoom_overlay_active: self.zoom_overlay_ms > 0,
            focus_peaking: settings.focus_peaking,
        }
    }
}

/// Bundles mutable peripheral handles passed to action execution and capture helpers.
struct CameraRuntime<'a> {
    fsm: &'a mut CameraFsm,
    lcd: &'a mut LcdFsmc,
    camera: &'a mut Option<Ov7725>,
    fifo: &'a mut Al422bFifo,
    storage: &'a mut SdmmcStorage<SdioDmaBlockDevice>,
    led: &'a mut StatusLed,
    watchdog: &'a mut Watchdog,
    settings: &'a mut PersistedSettings,
    telemetry: &'a mut Telemetry,
    fifo_phase: &'a mut FifoFramePhase,
}

/// Constructs a temporary [`CameraRuntime`] borrow view from `idle::Context`.
macro_rules! runtime_from_idle {
    ($cx:expr) => {
        CameraRuntime {
            fsm: $cx.local.fsm,
            lcd: $cx.local.lcd,
            camera: $cx.local.camera,
            fifo: $cx.local.fifo,
            storage: $cx.local.storage,
            led: $cx.local.led,
            watchdog: $cx.local.watchdog,
            settings: $cx.local.settings,
            telemetry: $cx.local.telemetry,
            fifo_phase: $cx.local.fifo_phase,
        }
    };
}

#[rtic::app(device = stm32f1::stm32f103, peripherals = true)]
mod app {
    use super::{
        apply_focus_peaking_row, board, build_dng_header, irq_flag, next_capture_index, pac,
        render_hud_overlay, render_screen, self_test, split_volts_hundredths, viewport_rect,
        Al422bFifo, AlignedCaptureBuf, Asa, BatteryAdc, BatteryEstimator, BatteryLevel,
        ButtonOutcome, CameraAction, CameraEvent, CameraFsm, CameraRuntime, CameraState,
        CaptureFilename, CardStatus, DngBitDepth, DngConfig, FifoFramePhase, HoldButton, LcdFsmc,
        LcdOrientation, LiveViewRowBuffers, NvSettingsStore, OutputMode, Ov7725, PersistedSettings,
        SccbBus, SdioDmaBlockDevice, SdmmcStorage, ShutterDial, StatusLed, Storage, StorageError,
        SystClkSource, Telemetry, UiSnapshot, UiTheme, UserInputs, Watchdog, ZoomMode,
        BATTERY_POLL_TICKS, BUTTON_DEBOUNCE_TICKS, CAPTURE_BUF_SIZE, FOCUS_PEAKING_THRESHOLD,
        LIVE_VIEW_HEIGHT, LIVE_VIEW_WIDTH, PENDING_FLAGS, RANGEFINDER_BOOT_FRAME_MS,
        RANGEFINDER_BOOT_MAX_STEP, RAW_STABILIZE_FRAMES, SYSTICK_RELOAD_50MS, TICK_PERIOD_MS,
        VGA_PIXEL_COUNT, VSYNC_TIMEOUT_MS, WATCHDOG_TIMEOUT_MS, ZOOM_OVERLAY_DURATION_MS,
    };
    use core::sync::atomic::Ordering;

    #[shared]
    struct Shared {}

    #[local]
    struct Local {
        fsm: CameraFsm,
        lcd: LcdFsmc,
        camera: Option<Ov7725>,
        fifo: Al422bFifo,
        storage: SdmmcStorage<SdioDmaBlockDevice>,
        nv_store: NvSettingsStore,
        settings: PersistedSettings,
        telemetry: Telemetry,
        battery_estimator: BatteryEstimator,
        inputs: UserInputs,
        led: StatusLed,
        adc: BatteryAdc,
        watchdog: Watchdog,
        last_dial: ShutterDial,
        last_card_present: bool,
        last_lever_active: bool,
        fifo_phase: FifoFramePhase,
        capture_buf: AlignedCaptureBuf,
        row_bufs: LiveViewRowBuffers,
    }

    #[init]
    fn init(mut cx: init::Context) -> (Shared, Local) {
        let dp = cx.device;

        // 1. Configure 72 MHz HSE PLL clocks and enable DWT microsecond timer.
        if let Err(err) = board::init_clocks(&dp.RCC, &dp.FLASH) {
            defmt::panic!("clock init failed: {}", err);
        }
        board::enable_cycle_counter(&mut cx.core.DCB, &mut cx.core.DWT);

        // 2. Apply NOJTAG SWD remap and configure all verified C3M1 production pins.
        board::init_gpio(
            &dp.RCC,
            &dp.AFIO,
            &board::GpioPorts {
                a: &dp.GPIOA,
                b: &dp.GPIOB,
                c: &dp.GPIOC,
                d: &dp.GPIOD,
                e: &dp.GPIOE,
                f: &dp.GPIOF,
                g: &dp.GPIOG,
            },
        );
        board::init_exti(&dp.EXTI);

        // 3. Start independent hardware watchdog (4 s) before touching external peripherals.
        let mut watchdog = Watchdog::start(dp.IWDG, WATCHDOG_TIMEOUT_MS);

        // 4. Load wear-leveled persisted settings from reserved FLASH_NV (0x0807_0000).
        let nv_store = NvSettingsStore::init(dp.FLASH);
        let settings = nv_store.settings();

        let inputs = UserInputs::new();
        let mut led = StatusLed::new();
        led.turn_off();

        let mut adc = BatteryAdc::init(dp.ADC1);
        let mut battery_estimator = BatteryEstimator::new();
        let initial_mv = adc.read_compensated_mv().unwrap_or(3_820);
        let initial_battery = battery_estimator.update_mv(initial_mv);
        let (whole, frac) = split_volts_hundredths(initial_battery.voltage_mv);
        defmt::info!(
            "C3M1 boot: VBAT={}.{:02}V ({} mV, {}% SoC)",
            whole,
            frac,
            initial_battery.voltage_mv,
            initial_battery.soc_percent
        );

        // 5. Initialize 8-bit 8080 FSMC ST7789 display in 320x240 landscape (MADCTL = 0xA0).
        let mut lcd = LcdFsmc::init(dp.FSMC, LcdOrientation::default());
        lcd.backlight_on();
        watchdog.feed();

        let mut sdio = SdioDmaBlockDevice::new(dp.SDIO, dp.DMA2);
        let mut sccb = SccbBus::new();

        // 6. If KEY4X (PF3) is held at boot, run the interactive hardware self-test screen.
        if inputs.is_zoom4x_pressed() {
            defmt::info!("KEY4X held at boot: entering hardware self-test screen");
            self_test::run(
                &mut lcd,
                &mut sccb,
                &mut sdio,
                &inputs,
                &mut adc,
                &mut watchdog,
                settings.dial_orientation,
            );
        }

        let initial_dial = ShutterDial::from_gpio_nibble(
            inputs.read_shutter_dial_bcd(),
            settings.dial_orientation,
        );
        let mut fsm = CameraFsm::new(settings.asa, initial_dial);
        let mut telemetry = Telemetry {
            frame_count: 0,
            battery_mv: initial_battery.voltage_mv,
            battery_level: initial_battery.level,
            boot_step: if settings.theme == UiTheme::Classic {
                2
            } else {
                0
            },
            zoom_overlay_ms: 0,
            hud_dirty: true,
            full_redraw_needed: true,
        };

        // 7. Render initial Boot screen via c3m1-ui as camera and storage initialize.
        render_boot_progress(&mut lcd, settings, &fsm, &telemetry);

        // Probe OV7725 over strictly Open-Drain SCCB (PD3/PG13); never hang if unplugged.
        let mut camera = match Ov7725::init(sccb) {
            Ok(sensor) => {
                let id = sensor.sensor_id();
                defmt::info!(
                    "OV7725 ready (PID=0x{:02X} VER=0x{:02X} MID=0x{:04X})",
                    id.pid,
                    id.ver,
                    id.mid()
                );
                Some(sensor)
            }
            Err(err) => {
                defmt::warn!("OV7725 init failed (continuing without sensor): {}", err);
                None
            }
        };
        let mut fifo = Al422bFifo::new();
        fifo.disable_capture();
        watchdog.feed();

        if settings.theme == UiTheme::Classic {
            telemetry.boot_step = 5;
            render_boot_progress(&mut lcd, settings, &fsm, &telemetry);
        }

        // 8. Mount FAT16/FAT32 SD card via SdmmcStorage<SdioDmaBlockDevice> and scan index.
        let mut storage = SdmmcStorage::new(sdio);
        let card_present = inputs.is_sd_card_present();
        let card_status = if card_present {
            if let Ok(max_idx) = mount_and_scan_storage(&mut storage) {
                telemetry.frame_count = max_idx.unwrap_or(0);
                defmt::info!("SD mounted (max capture index = {})", telemetry.frame_count);
                CardStatus::Present
            } else {
                defmt::warn!("SD card mount failed; entering recoverable NoCard");
                CardStatus::Absent
            }
        } else {
            defmt::info!("No SD card seated on boot; entering recoverable NoCard");
            CardStatus::Absent
        };
        watchdog.feed();

        match settings.theme {
            UiTheme::Classic => {
                telemetry.boot_step = 9;
                render_boot_progress(&mut lcd, settings, &fsm, &telemetry);

                // Hold final Boot POST readout briefly (~300 ms) while feeding IWDG.
                for _ in 0..6 {
                    watchdog.feed();
                    board::delay_ms(50);
                }
            }
            UiTheme::Rangefinder => {
                // Smooth 16-frame emblem fade-in -> hold -> settle (~40 ms/frame), feeding IWDG.
                for step in 0..=RANGEFINDER_BOOT_MAX_STEP {
                    telemetry.boot_step = step;
                    render_boot_progress(&mut lcd, settings, &fsm, &telemetry);
                    watchdog.feed();
                    board::delay_ms(RANGEFINDER_BOOT_FRAME_MS);
                }
            }
        }

        // 9. Transition FSM out of Boot into LiveView or recoverable NoCard.
        let mut fifo_phase = FifoFramePhase::Idle;
        let mut settings_mut = settings;
        let boot_action = fsm.handle_event(CameraEvent::BootComplete(card_status));
        {
            let mut rt = CameraRuntime {
                fsm: &mut fsm,
                lcd: &mut lcd,
                camera: &mut camera,
                fifo: &mut fifo,
                storage: &mut storage,
                led: &mut led,
                watchdog: &mut watchdog,
                settings: &mut settings_mut,
                telemetry: &mut telemetry,
                fifo_phase: &mut fifo_phase,
            };
            execute_action(boot_action, &mut rt);
        }

        // Clear any EXTI flags latched during boot/self-test before starting SysTick.
        PENDING_FLAGS.store(0, Ordering::Release);

        // 10. Configure 50 ms periodic SysTick interrupt to wake `idle` from `WFI`.
        cx.core.SYST.set_clock_source(SystClkSource::External);
        cx.core.SYST.set_reload(SYSTICK_RELOAD_50MS);
        cx.core.SYST.clear_current();
        cx.core.SYST.enable_interrupt();
        cx.core.SYST.enable_counter();

        let last_lever_active = inputs.is_film_lever_active();

        (
            Shared {},
            Local {
                fsm,
                lcd,
                camera,
                fifo,
                storage,
                nv_store,
                settings: settings_mut,
                telemetry,
                battery_estimator,
                inputs,
                led,
                adc,
                watchdog,
                last_dial: initial_dial,
                last_card_present: card_present,
                last_lever_active,
                fifo_phase,
                capture_buf: AlignedCaptureBuf::new(),
                row_bufs: LiveViewRowBuffers::new(),
            },
        )
    }

    #[idle(local = [
        fsm,
        lcd,
        camera,
        fifo,
        storage,
        nv_store,
        settings,
        telemetry,
        battery_estimator,
        inputs,
        led,
        adc,
        watchdog,
        last_dial,
        last_card_present,
        last_lever_active,
        fifo_phase,
        capture_buf,
        row_bufs,
    ])]
    fn idle(cx: idle::Context) -> ! {
        let mut tick_counter: u32 = 0;
        let mut iso_btn = HoldButton::new();
        let mut zoom_btn = HoldButton::new();
        let mut shutter_cooldown: u8 = 0;

        loop {
            cx.local.watchdog.feed();

            let flags = PENDING_FLAGS.swap(0, Ordering::AcqRel);
            if flags == 0 {
                // True Cortex-M3 low-power WFI sleep until next SysTick or EXTI interrupt.
                cortex_m::asm::wfi();
                continue;
            }

            // 1. Handle immediate button EXTI edges (wake from Sleep or start press timer).
            if (flags & irq_flag::KEY_ISO) != 0 {
                if cx.local.fsm.state() == CameraState::Sleep {
                    iso_btn.suppress_current_press();
                    let action = cx.local.fsm.handle_event(CameraEvent::WakeTriggered);
                    dispatch_action(action, &mut runtime_from_idle!(cx));
                } else {
                    iso_btn.on_irq_press();
                }
            }

            if (flags & irq_flag::KEY_ZOOM4X) != 0 {
                if cx.local.fsm.state() == CameraState::Sleep {
                    zoom_btn.suppress_current_press();
                    let action = cx.local.fsm.handle_event(CameraEvent::WakeTriggered);
                    dispatch_action(action, &mut runtime_from_idle!(cx));
                } else {
                    zoom_btn.on_irq_press();
                }
            }

            if (flags & irq_flag::KEY_SHUTTER) != 0 && shutter_cooldown == 0 {
                shutter_cooldown = BUTTON_DEBOUNCE_TICKS;
                let event = if cx.local.fsm.state() == CameraState::Sleep {
                    CameraEvent::WakeTriggered
                } else {
                    CameraEvent::ShutterPressed
                };
                let action = cx.local.fsm.handle_event(event);
                dispatch_action(action, &mut runtime_from_idle!(cx));

                if matches!(action, CameraAction::BeginCapture { .. }) {
                    let result_event =
                        run_capture_sequence(&mut runtime_from_idle!(cx), cx.local.capture_buf);
                    let next_action = cx.local.fsm.handle_event(result_event);
                    dispatch_action(next_action, &mut runtime_from_idle!(cx));
                }
            }

            // 2. Handle 50 ms periodic SysTick duties.
            if (flags & irq_flag::TICK) != 0 {
                tick_counter = tick_counter.wrapping_add(1);
                shutter_cooldown = shutter_cooldown.saturating_sub(1);

                // Update transient zoom bracket overlay timer.
                if cx.local.telemetry.zoom_overlay_ms > 0 {
                    cx.local.telemetry.zoom_overlay_ms = cx
                        .local
                        .telemetry
                        .zoom_overlay_ms
                        .saturating_sub(TICK_PERIOD_MS);
                    if cx.local.telemetry.zoom_overlay_ms == 0 {
                        cx.local.telemetry.hud_dirty = true;
                    }
                }

                // Short-press KEYISO -> cycle ASA (persisted);
                // Long-press KEYISO (~800 ms) -> toggle Classic/Rangefinder theme (persisted).
                match iso_btn.on_tick(cx.local.inputs.is_iso_pressed()) {
                    ButtonOutcome::None => {}
                    ButtonOutcome::ShortPress => {
                        let action = cx.local.fsm.handle_event(CameraEvent::IsoPressed);
                        if cx.local.settings.asa != cx.local.fsm.asa() {
                            cx.local.settings.asa = cx.local.fsm.asa();
                            persist_settings(cx.local.nv_store, *cx.local.settings);
                        }
                        dispatch_action(action, &mut runtime_from_idle!(cx));
                    }
                    ButtonOutcome::LongPress => {
                        cx.local.settings.theme = cx.local.settings.theme.toggle();
                        persist_settings(cx.local.nv_store, *cx.local.settings);
                        cx.local.telemetry.full_redraw_needed = true;
                        defmt::info!("UI theme toggled");
                    }
                }

                // Short-press KEY4X -> toggle 1X/4X;
                // Long-press KEY4X (~800 ms) -> toggle Focus Peaking (persisted).
                match zoom_btn.on_tick(cx.local.inputs.is_zoom4x_pressed()) {
                    ButtonOutcome::None => {}
                    ButtonOutcome::ShortPress => {
                        let action = cx.local.fsm.handle_event(CameraEvent::ZoomToggled);
                        if matches!(action, CameraAction::ApplyZoom(_)) {
                            cx.local.telemetry.zoom_overlay_ms = ZOOM_OVERLAY_DURATION_MS;
                        }
                        dispatch_action(action, &mut runtime_from_idle!(cx));
                    }
                    ButtonOutcome::LongPress => {
                        cx.local.settings.focus_peaking = !cx.local.settings.focus_peaking;
                        persist_settings(cx.local.nv_store, *cx.local.settings);
                        cx.local.telemetry.hud_dirty = true;
                        defmt::info!("Focus peaking: {}", cx.local.settings.focus_peaking);
                    }
                }

                // Poll hot-swap SD card detect (`PB7`, active-low).
                let card_now = cx.local.inputs.is_sd_card_present();
                if card_now != *cx.local.last_card_present {
                    *cx.local.last_card_present = card_now;
                    let ev = if card_now {
                        if let Ok(max_idx) = mount_and_scan_storage(cx.local.storage) {
                            cx.local.telemetry.frame_count = max_idx.unwrap_or(0);
                            defmt::info!(
                                "SD inserted & mounted (max index = {})",
                                cx.local.telemetry.frame_count
                            );
                            Some(CameraEvent::CardInserted)
                        } else {
                            defmt::warn!("Inserted SD card failed mount");
                            None
                        }
                    } else {
                        defmt::info!("SD card removed");
                        cx.local.storage.unmount();
                        cx.local
                            .storage
                            .with_device_mut(SdioDmaBlockDevice::reset_state);
                        Some(CameraEvent::CardRemoved)
                    };
                    if let Some(event) = ev {
                        let action = cx.local.fsm.handle_event(event);
                        dispatch_action(action, &mut runtime_from_idle!(cx));
                    }
                }

                // Poll 16-position BCD shutter dial (`PF6..PF9`, internal pull-down); update on change only.
                let dial_now = ShutterDial::from_gpio_nibble(
                    cx.local.inputs.read_shutter_dial_bcd(),
                    cx.local.settings.dial_orientation,
                );
                if dial_now != *cx.local.last_dial {
                    *cx.local.last_dial = dial_now;
                    let action = cx
                        .local
                        .fsm
                        .handle_event(CameraEvent::DialChanged(dial_now));
                    dispatch_action(action, &mut runtime_from_idle!(cx));
                }

                // Poll film-advance lever (`PF10`, active-low engagement edge).
                let lever_now = cx.local.inputs.is_film_lever_active();
                if lever_now && !*cx.local.last_lever_active {
                    let action = cx.local.fsm.handle_event(CameraEvent::AdvanceLeverPulled);
                    dispatch_action(action, &mut runtime_from_idle!(cx));
                }
                *cx.local.last_lever_active = lever_now;

                // Periodic VREFINT-compensated battery refresh every 5.0 s (100 * 50 ms)
                // in stable LiveView only (never mid-SD-write).
                if tick_counter.is_multiple_of(BATTERY_POLL_TICKS)
                    && cx.local.fsm.state() == CameraState::LiveView
                {
                    if let Some(sample_mv) = cx.local.adc.read_compensated_mv() {
                        let reading = cx.local.battery_estimator.update_mv(sample_mv);
                        if reading.voltage_mv != cx.local.telemetry.battery_mv
                            || reading.level != cx.local.telemetry.battery_level
                        {
                            cx.local.telemetry.battery_mv = reading.voltage_mv;
                            cx.local.telemetry.battery_level = reading.level;
                            cx.local.telemetry.hud_dirty = true;
                        }
                        if reading.level == BatteryLevel::Critical {
                            defmt::warn!(
                                "Critical battery ({} mV, {}% SoC); entering sleep",
                                reading.voltage_mv,
                                reading.soc_percent
                            );
                            let action = cx.local.fsm.handle_event(CameraEvent::IdleTimeout);
                            dispatch_action(action, &mut runtime_from_idle!(cx));
                        }
                    }
                }

                // Advance FSM idle timeout (covers LiveView, NoCard, and WaitAdvanceLever).
                let tick_action = cx.local.fsm.tick_ms(TICK_PERIOD_MS);
                dispatch_action(tick_action, &mut runtime_from_idle!(cx));
            }

            // 3. Flush dirty UI screens / HUD overlays via c3m1-ui (zero framebuffer).
            if cx.local.telemetry.full_redraw_needed {
                let snap = cx
                    .local
                    .telemetry
                    .snapshot(cx.local.fsm, *cx.local.settings);
                render_screen(cx.local.lcd, cx.local.settings.theme, &snap);
                cx.local.telemetry.full_redraw_needed = false;
                cx.local.telemetry.hud_dirty = false;
            } else if cx.local.telemetry.hud_dirty {
                let snap = cx
                    .local
                    .telemetry
                    .snapshot(cx.local.fsm, *cx.local.settings);
                render_hud_overlay(cx.local.lcd, cx.local.settings.theme, &snap);
                cx.local.telemetry.hud_dirty = false;
            }

            // 4. Non-blocking VSYNC-framed live-view streaming in LiveView state.
            if cx.local.fsm.state() == CameraState::LiveView && cx.local.camera.is_some() {
                if *cx.local.fifo_phase == FifoFramePhase::Idle {
                    *cx.local.fifo_phase = FifoFramePhase::ArmedForStart;
                }
                if (flags & irq_flag::VSYNC) != 0 {
                    match *cx.local.fifo_phase {
                        FifoFramePhase::Idle => {}
                        FifoFramePhase::ArmedForStart => {
                            cx.local.fifo.reset_write_pointer();
                            cx.local.fifo.enable_hardware_capture();
                            *cx.local.fifo_phase = FifoFramePhase::CapturingFrame;
                        }
                        FifoFramePhase::CapturingFrame => {
                            cx.local.fifo.disable_capture();
                            stream_live_view_frame(
                                cx.local.fifo,
                                cx.local.lcd,
                                cx.local.row_bufs,
                                cx.local.settings.theme,
                                cx.local.fsm.zoom(),
                                cx.local.settings.focus_peaking,
                            );
                            // Keep transient zoom brackets crisp over live video while active.
                            if cx.local.telemetry.zoom_overlay_ms > 0 {
                                let snap = cx
                                    .local
                                    .telemetry
                                    .snapshot(cx.local.fsm, *cx.local.settings);
                                render_hud_overlay(cx.local.lcd, cx.local.settings.theme, &snap);
                            }
                            *cx.local.fifo_phase = FifoFramePhase::ArmedForStart;
                        }
                    }
                }
            } else if *cx.local.fifo_phase != FifoFramePhase::Idle {
                cx.local.fifo.disable_capture();
                *cx.local.fifo_phase = FifoFramePhase::Idle;
            }
        }
    }

    #[task(binds = SysTick)]
    fn systick(_cx: systick::Context) {
        PENDING_FLAGS.fetch_or(irq_flag::TICK, Ordering::Release);
    }

    #[task(binds = EXTI1)]
    fn exti1_iso(_cx: exti1_iso::Context) {
        // SAFETY: Writing 1 to EXTI->PR bit 1 atomically clears EXTI1 pending flag.
        unsafe { (*pac::EXTI::ptr()).pr.write(|w| w.pr1().clear()) };
        PENDING_FLAGS.fetch_or(irq_flag::KEY_ISO, Ordering::Release);
    }

    #[task(binds = EXTI2)]
    fn exti2_shutter(_cx: exti2_shutter::Context) {
        // SAFETY: Writing 1 to EXTI->PR bit 2 atomically clears EXTI2 pending flag.
        unsafe { (*pac::EXTI::ptr()).pr.write(|w| w.pr2().clear()) };
        PENDING_FLAGS.fetch_or(irq_flag::KEY_SHUTTER, Ordering::Release);
    }

    #[task(binds = EXTI3)]
    fn exti3_zoom4x(_cx: exti3_zoom4x::Context) {
        // SAFETY: Writing 1 to EXTI->PR bit 3 atomically clears EXTI3 pending flag.
        unsafe { (*pac::EXTI::ptr()).pr.write(|w| w.pr3().clear()) };
        PENDING_FLAGS.fetch_or(irq_flag::KEY_ZOOM4X, Ordering::Release);
    }

    #[task(binds = EXTI9_5)]
    fn exti9_5_vsync(_cx: exti9_5_vsync::Context) {
        // SAFETY: Atomic read/clear of EXTI8 pending bit for PA8 (`OV_VSYNC`).
        let exti = unsafe { &*pac::EXTI::ptr() };
        if exti.pr.read().pr8().bit_is_set() {
            exti.pr.write(|w| w.pr8().clear());
            PENDING_FLAGS.fetch_or(irq_flag::VSYNC, Ordering::Release);
        }
    }

    fn render_boot_progress(
        lcd: &mut LcdFsmc,
        settings: PersistedSettings,
        fsm: &CameraFsm,
        telemetry: &Telemetry,
    ) {
        let snap = UiSnapshot {
            state: CameraState::Boot,
            asa: fsm.asa(),
            dial: fsm.dial(),
            dial_orientation: settings.dial_orientation,
            zoom: fsm.zoom(),
            frame_count: telemetry.frame_count,
            battery_mv: telemetry.battery_mv,
            battery_level: telemetry.battery_level,
            boot_step: telemetry.boot_step,
            zoom_overlay_active: false,
            focus_peaking: settings.focus_peaking,
        };
        render_screen(lcd, settings.theme, &snap);
    }

    fn persist_settings(nv_store: &mut NvSettingsStore, settings: PersistedSettings) {
        if let Err(err) = nv_store.save(settings) {
            defmt::warn!("NV Flash settings save failed: {}", err);
        }
    }

    /// Initializes the SDIO card, mounts FAT16/FAT32 via `SdmmcStorage`, and scans max index.
    fn mount_and_scan_storage(
        storage: &mut SdmmcStorage<SdioDmaBlockDevice>,
    ) -> Result<Option<u32>, ()> {
        let blocks = storage
            .with_device_mut(SdioDmaBlockDevice::init_card)
            .map_err(|err| {
                defmt::warn!("SDIO init_card error: {}", err);
            })?;
        defmt::info!("SDIO 4-bit DMA ready ({} sectors)", blocks);

        storage.mount().map_err(|_| {
            defmt::warn!("FAT mount error");
        })?;

        storage.scan_max_index().map_err(|_| {
            defmt::warn!("Root directory scan error");
        })
    }

    fn dispatch_action(action: CameraAction, rt: &mut CameraRuntime<'_>) {
        if action != CameraAction::None {
            execute_action(action, rt);
        }
    }

    /// Executes side effects emitted by [`CameraFsm`] on the board peripherals and UI.
    fn execute_action(action: CameraAction, rt: &mut CameraRuntime<'_>) {
        match action {
            CameraAction::None => {}
            CameraAction::ShowNoCardWarning => {
                rt.fifo.disable_capture();
                *rt.fifo_phase = FifoFramePhase::Idle;
                rt.led.turn_on();
                rt.lcd.backlight_on();
                rt.telemetry.full_redraw_needed = true;
            }
            CameraAction::StartLiveView { asa, dial, .. } => {
                rt.led.turn_off();
                apply_sensor_settings(rt.camera, asa, dial, OutputMode::Rgb565LiveView);
                rt.lcd.backlight_on();
                *rt.fifo_phase = FifoFramePhase::ArmedForStart;
                rt.telemetry.full_redraw_needed = true;
            }
            CameraAction::BeginCapture { asa, dial } => {
                rt.fifo.disable_capture();
                *rt.fifo_phase = FifoFramePhase::Idle;
                rt.led.turn_on();
                // Draw Capturing HUD over the frozen live frame immediately.
                let snap = rt.telemetry.snapshot(rt.fsm, *rt.settings);
                render_hud_overlay(rt.lcd, rt.settings.theme, &snap);
                rt.telemetry.hud_dirty = false;
                apply_sensor_settings(rt.camera, asa, dial, OutputMode::RawBayerCapture);
            }
            CameraAction::PromptAdvanceLever => {
                rt.led.turn_off();
                rt.telemetry.hud_dirty = true;
            }
            CameraAction::ShowCaptureError => {
                rt.led.turn_on();
                *rt.fifo_phase = FifoFramePhase::ArmedForStart;
                rt.telemetry.hud_dirty = true;
            }
            CameraAction::ApplyExposure { asa, dial } => {
                if let Some(sensor) = rt.camera.as_mut() {
                    let _ = sensor.set_gain(asa.gain_reg());
                    let _ = sensor.set_exposure(dial.setting().exposure_lines());
                }
                rt.telemetry.hud_dirty = true;
            }
            CameraAction::ApplyZoom(_) => {
                // 4X digital zoom is performed cleanly during AL422B FIFO row extraction
                // without disturbing the QVGA sensor window.
                rt.telemetry.hud_dirty = true;
            }
            CameraAction::EnterSleep => {
                defmt::info!("Entering WFI sleep (LCD SLPIN + OV7725 soft reset)");
                rt.fifo.disable_capture();
                *rt.fifo_phase = FifoFramePhase::Idle;
                rt.lcd.enter_sleep();
                if let Some(sensor) = rt.camera.as_mut() {
                    let _ = sensor.enter_sleep();
                }
                // Release PD9 to floating input so LED1 stays off safely against 6.19 V rail.
                rt.led.turn_off();
                rt.telemetry.hud_dirty = false;
                rt.telemetry.full_redraw_needed = false;
            }
            CameraAction::WakeFromSleep { asa, dial, .. } => {
                defmt::info!("Waking from sleep");
                if let Some(sensor) = rt.camera.as_mut() {
                    let _ = sensor.exit_sleep();
                }
                apply_sensor_settings(rt.camera, asa, dial, OutputMode::Rgb565LiveView);
                rt.lcd.exit_sleep();
                *rt.fifo_phase = FifoFramePhase::ArmedForStart;
                rt.telemetry.full_redraw_needed = true;
            }
        }
    }

    /// Updates OV7725 output mode, gain, and exposure using cached SCCB writes.
    fn apply_sensor_settings(
        camera: &mut Option<Ov7725>,
        asa: Asa,
        dial: ShutterDial,
        mode: OutputMode,
    ) {
        let Some(sensor) = camera.as_mut() else {
            return;
        };
        if sensor.output_mode() != mode {
            let _ = sensor.set_output_mode(mode);
        }
        let _ = sensor.set_gain(asa.gain_reg());
        let _ = sensor.set_exposure(dial.setting().exposure_lines());
    }

    /// Streams one frozen `320 x 240` QVGA RGB565 frame from AL422B directly to [`LcdFsmc`].
    ///
    /// - Targets the exact `viewport_rect(theme)` (`320 x 210` Classic or `320 x 212` Rangefinder).
    /// - In `Digital4x`, extracts center `160 x 105` / `160 x 106` and scales 2x horizontally
    ///   and vertically into the full viewport with zero framebuffer allocation.
    /// - When `focus_peaking` is enabled, runs a 3-row ring buffer through
    ///   [`apply_focus_peaking_row`] to highlight sharp edges in `CRIMSON`.
    fn stream_live_view_frame(
        fifo: &mut Al422bFifo,
        lcd: &mut LcdFsmc,
        bufs: &mut LiveViewRowBuffers,
        theme: c3m1_ui::UiTheme,
        zoom: ZoomMode,
        focus_peaking: bool,
    ) {
        let vp = viewport_rect(theme);
        if lcd.begin_window_stream(vp.x, vp.y, vp.w, vp.h).is_err() {
            return;
        }

        fifo.reset_read_pointer();
        let mut reader = fifo.begin_read();
        let vp_h = usize::from(vp.h);

        let (src_rows, repeat_y) = match zoom {
            ZoomMode::Normal1x => (vp_h, 1usize),
            ZoomMode::Digital4x => (vp_h / 2, 2usize),
        };
        let top_skip = LIVE_VIEW_HEIGHT.saturating_sub(src_rows) / 2;
        reader.skip_bytes(top_skip * LIVE_VIEW_WIDTH * 2);

        let mut read_next = |dst: &mut [u16]| match zoom {
            ZoomMode::Normal1x => reader.read_rgb565_row(dst),
            ZoomMode::Digital4x => reader.read_rgb565_row_zoom2x(LIVE_VIEW_WIDTH, dst),
        };

        if !focus_peaking || src_rows < 3 {
            for _ in 0..src_rows {
                read_next(&mut bufs.out);
                write_repeated_row(lcd, &bufs.out, repeat_y);
            }
            return;
        }

        stream_peaked_rows(lcd, bufs, src_rows, repeat_y, read_next);
    }

    /// Runs the 3-row BT.601 luminance focus-peaking ring buffer across `src_rows`.
    fn stream_peaked_rows(
        lcd: &mut LcdFsmc,
        bufs: &mut LiveViewRowBuffers,
        src_rows: usize,
        repeat_y: usize,
        mut read_row: impl FnMut(&mut [u16]),
    ) {
        read_row(&mut bufs.ring[0]);
        read_row(&mut bufs.ring[1]);
        apply_focus_peaking_row(
            &bufs.ring[0],
            &bufs.ring[0],
            &bufs.ring[1],
            &mut bufs.out,
            FOCUS_PEAKING_THRESHOLD,
        );
        write_repeated_row(lcd, &bufs.out, repeat_y);

        for row_idx in 1..(src_rows - 1) {
            let prev_slot = (row_idx - 1) % 3;
            let curr_slot = row_idx % 3;
            let next_slot = (row_idx + 1) % 3;
            read_row(&mut bufs.ring[next_slot]);
            apply_focus_peaking_row(
                &bufs.ring[prev_slot],
                &bufs.ring[curr_slot],
                &bufs.ring[next_slot],
                &mut bufs.out,
                FOCUS_PEAKING_THRESHOLD,
            );
            write_repeated_row(lcd, &bufs.out, repeat_y);
        }

        let prev_slot = (src_rows - 2) % 3;
        let last_slot = (src_rows - 1) % 3;
        apply_focus_peaking_row(
            &bufs.ring[prev_slot],
            &bufs.ring[last_slot],
            &bufs.ring[last_slot],
            &mut bufs.out,
            FOCUS_PEAKING_THRESHOLD,
        );
        write_repeated_row(lcd, &bufs.out, repeat_y);
    }

    #[inline]
    fn write_repeated_row(lcd: &mut LcdFsmc, row: &[u16], repeat_y: usize) {
        for _ in 0..repeat_y {
            lcd.write_rgb565_row(row);
        }
    }

    /// Executes the full bounded `640 x 480` Raw Bayer capture -> DNG 1.4 streaming pipeline.
    ///
    /// Guarantees:
    /// - Discards stabilization frames with bounded timeouts while feeding `IWDG`.
    /// - Streams 512 B aligned DNG 1.4 header + 8 KiB aligned Bayer payload via `c3m1-storage`.
    /// - Advances `frame_count` ONLY after `storage.close(handle)` returns `Ok(())`.
    /// - Always restores OV7725 back to QVGA RGB565 live view before returning.
    fn run_capture_sequence(
        rt: &mut CameraRuntime<'_>,
        capture_buf: &mut AlignedCaptureBuf,
    ) -> CameraEvent {
        let capture_result = execute_raw_dng_capture(rt, capture_buf);

        // Always restore sensor to QVGA RGB565 live view with active manual exposure.
        apply_sensor_settings(
            rt.camera,
            rt.fsm.asa(),
            rt.fsm.dial(),
            OutputMode::Rgb565LiveView,
        );
        rt.watchdog.feed();

        match capture_result {
            Ok(saved_index) => {
                rt.telemetry.frame_count = saved_index;
                rt.telemetry.hud_dirty = true;
                defmt::info!("Captured C3_{:05}.DNG", saved_index);
                CameraEvent::CaptureFinished
            }
            Err(CaptureFailure::CardRemoved) => {
                rt.storage.unmount();
                rt.storage.with_device_mut(SdioDmaBlockDevice::reset_state);
                let _ = rt.fsm.handle_event(CameraEvent::CardRemoved);
                CameraEvent::CaptureFailed
            }
            Err(CaptureFailure::Aborted) => CameraEvent::CaptureFailed,
        }
    }

    enum CaptureFailure {
        CardRemoved,
        Aborted,
    }

    fn execute_raw_dng_capture(
        rt: &mut CameraRuntime<'_>,
        capture_buf: &mut AlignedCaptureBuf,
    ) -> Result<u32, CaptureFailure> {
        if rt.camera.is_none() || !rt.storage.is_mounted() {
            return Err(CaptureFailure::Aborted);
        }

        // 1. Discard bounded stabilization frames after switching OV7725 to 640x480 RAW.
        for _ in 0..RAW_STABILIZE_FRAMES {
            if !wait_vsync_edge(VSYNC_TIMEOUT_MS, rt.watchdog) {
                defmt::warn!("Capture aborted: VSYNC timeout during stabilization");
                return Err(CaptureFailure::Aborted);
            }
        }

        // 2. Freeze one complete 640x480 8-bit Bayer frame in the AL422B FIFO.
        rt.fifo.reset_write_pointer();
        rt.fifo.enable_hardware_capture();
        let captured = wait_vsync_edge(VSYNC_TIMEOUT_MS, rt.watchdog);
        rt.fifo.disable_capture();
        if !captured {
            defmt::warn!("Capture aborted: VSYNC timeout during RAW frame freeze");
            return Err(CaptureFailure::Aborted);
        }

        // 3. Allocate the next strict FAT 8.3 capture filename (`C3_XXXXX.DNG`).
        let existing_max = if rt.telemetry.frame_count == 0 {
            None
        } else {
            Some(rt.telemetry.frame_count)
        };
        let next_idx = next_capture_index(existing_max).map_err(|_| CaptureFailure::Aborted)?;
        let filename = CaptureFilename::format(next_idx).map_err(|_| CaptureFailure::Aborted)?;

        let dng_cfg = match rt.settings.dng_bit_depth {
            DngBitDepth::Bits8 => DngConfig::vga_8bit(),
            DngBitDepth::Bits16 => DngConfig::vga_16bit(),
        };
        let header = build_dng_header(&dng_cfg);

        // 4. Open DNG file and write the 512-byte aligned TIFF/EP + DNG 1.4 header.
        let mut handle = rt
            .storage
            .create_file(&filename)
            .map_err(|err| classify_storage_err(&err))?;

        let write_res = (|| -> Result<(), CaptureFailure> {
            rt.storage
                .write_aligned(&mut handle, &header)
                .map_err(|err| classify_storage_err(&err))?;
            rt.watchdog.feed();

            // 5. Stream 640x480 Bayer payload from AL422B in 8 KiB aligned chunks.
            rt.fifo.reset_read_pointer();
            let mut reader = rt.fifo.begin_read();

            match rt.settings.dng_bit_depth {
                DngBitDepth::Bits8 => {
                    let mut remaining = VGA_PIXEL_COUNT;
                    while remaining > 0 {
                        let chunk_len = remaining.min(CAPTURE_BUF_SIZE);
                        reader.read_raw_bytes(&mut capture_buf.bytes[..chunk_len]);
                        rt.storage
                            .write_aligned(&mut handle, &capture_buf.bytes[..chunk_len])
                            .map_err(|err| classify_storage_err(&err))?;
                        remaining -= chunk_len;
                        rt.watchdog.feed();
                    }
                }
                DngBitDepth::Bits16 => {
                    // Each 8 KiB chunk carries 4,096 shifted 16-bit LE samples (`raw << 8`).
                    let pixels_per_chunk = CAPTURE_BUF_SIZE / 2;
                    let mut remaining_pixels = VGA_PIXEL_COUNT;
                    while remaining_pixels > 0 {
                        let count = remaining_pixels.min(pixels_per_chunk);
                        let byte_len = count * 2;
                        for pair in capture_buf.bytes[..byte_len].chunks_exact_mut(2) {
                            let sample = reader.read_byte();
                            pair[0] = 0x00;
                            pair[1] = sample;
                        }
                        rt.storage
                            .write_aligned(&mut handle, &capture_buf.bytes[..byte_len])
                            .map_err(|err| classify_storage_err(&err))?;
                        remaining_pixels -= count;
                        rt.watchdog.feed();
                    }
                }
            }
            Ok(())
        })();

        // Always close the handle so `SdmmcStorage` never retains a stale open file.
        let close_res = rt
            .storage
            .close(handle)
            .map_err(|err| classify_storage_err(&err));
        write_res?;
        close_res?;
        Ok(next_idx)
    }

    fn classify_storage_err<E>(err: &StorageError<E>) -> CaptureFailure {
        if let StorageError::CardRemoved = err {
            defmt::warn!("SD card removed during DNG capture");
            CaptureFailure::CardRemoved
        } else {
            defmt::warn!("DNG storage write failed");
            CaptureFailure::Aborted
        }
    }

    /// Waits up to `timeout_ms` for a `PA8` (`OV_VSYNC`) rising edge while keeping `IWDG` fed.
    fn wait_vsync_edge(timeout_ms: u32, watchdog: &mut Watchdog) -> bool {
        PENDING_FLAGS.fetch_and(!irq_flag::VSYNC, Ordering::AcqRel);
        for _ in 0..timeout_ms {
            watchdog.feed();
            if (PENDING_FLAGS.load(Ordering::Acquire) & irq_flag::VSYNC) != 0 {
                PENDING_FLAGS.fetch_and(!irq_flag::VSYNC, Ordering::AcqRel);
                return true;
            }
            board::delay_ms(1);
        }
        false
    }
}
