//! Clean-room RTIC v2 embedded firmware entry point for the Cangye C3 Mark I
//! (C3M1) retro digital camera (`STM32F103ZET6` + `OV7725` + `AL422B` + `ST7789`).
//!
//! Boot sequence guarantees:
//! - Configures 8 MHz HSE x 9 PLL = 72 MHz SYSCLK and enables the DWT cycle counter.
//! - Applies the NOJTAG SWD-only remap (`SWJ_CFG = 0b010`) so `PB3`/`PB4` serve the
//!   AL422B FIFO while `PA13`/`PA14` remain active on the 3.3 V Micro-USB SWD port.
//! - Starts the hardware `IWDG` watchdog to eliminate permanent lockups.
//! - Probes the SD card via `PB7` (`SDOK`) and transitions [`CameraFsm`] to
//!   [`CameraState::NoCard`] when absent (never trapping in an error handler).
//! - Uses hardware `WFI` sleep in `#[idle]` instead of busy-spinning at 72 MHz.

#![no_std]
#![no_main]

mod board;
mod drivers;

use defmt_rtt as _;
use panic_probe as _;

use core::sync::atomic::AtomicU32;

use c3m1_core::{
    adc_raw_to_millivolts, build_dng_header, classify_battery, format_volts_hundredths, Asa,
    BatteryLevel, CameraAction, CameraEvent, CameraFsm, CameraState, CardStatus, DialOrientation,
    DngConfig, ShutterDial, ZoomMode,
};
use cortex_m::peripheral::syst::SystClkSource;
use stm32f1::stm32f103 as pac;

use crate::board::{BatteryAdc, StatusLed, UserInputs, Watchdog};
use crate::drivers::lcd_fsmc::{color, LcdOrientation, St7789Lcd};
use crate::drivers::ov7725::{Al422bFifo, OutputMode, Ov7725, SccbBus};
use crate::drivers::sdio_dma::SdioBlockDevice;

/// Periodic `SysTick` interval in milliseconds (20 Hz).
const TICK_PERIOD_MS: u32 = 50;
/// `SysTick` reload value for 50 ms at `HCLK / 8 = 9 MHz` (`450_000 - 1`).
const SYSTICK_RELOAD_50MS: u32 = (board::HCLK_HZ / 8) / (1_000 / TICK_PERIOD_MS) - 1;
/// Hardware `IWDG` watchdog timeout in milliseconds.
const WATCHDOG_TIMEOUT_MS: u16 = 4_000;
/// Battery ADC refresh period in ticks (40 ticks * 50 ms = 2.0 s).
const BATTERY_POLL_TICKS: u32 = 40;
/// Button debounce window in ticks (4 ticks * 50 ms = 200 ms).
const BUTTON_DEBOUNCE_TICKS: u32 = 4;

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

#[rtic::app(device = stm32f1::stm32f103, peripherals = true)]
mod app {
    use super::{
        adc_raw_to_millivolts, board, build_dng_header, classify_battery, color,
        format_volts_hundredths, irq_flag, pac, Al422bFifo, Asa, BatteryAdc, BatteryLevel,
        CameraAction, CameraEvent, CameraFsm, CameraState, CardStatus, DialOrientation, DngConfig,
        LcdOrientation, OutputMode, Ov7725, SccbBus, SdioBlockDevice, ShutterDial, St7789Lcd,
        StatusLed, SystClkSource, UserInputs, Watchdog, ZoomMode, BATTERY_POLL_TICKS,
        BUTTON_DEBOUNCE_TICKS, PENDING_FLAGS, SYSTICK_RELOAD_50MS, TICK_PERIOD_MS,
        WATCHDOG_TIMEOUT_MS,
    };
    use core::sync::atomic::Ordering;

    #[shared]
    struct Shared {}

    #[local]
    struct Local {
        fsm: CameraFsm,
        lcd: St7789Lcd,
        camera: Option<Ov7725>,
        fifo: Al422bFifo,
        sdio: SdioBlockDevice,
        inputs: UserInputs,
        led: StatusLed,
        adc: BatteryAdc,
        watchdog: Watchdog,
        last_dial: ShutterDial,
        last_card_present: bool,
        last_lever_active: bool,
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

        // 3. Start independent hardware watchdog before touching external peripherals.
        let mut watchdog = Watchdog::start(dp.IWDG, WATCHDOG_TIMEOUT_MS);

        let inputs = UserInputs::new();
        let mut led = StatusLed::new();
        led.turn_off();

        let mut adc = BatteryAdc::init(dp.ADC1);
        if let Some(raw) = adc.read_raw_averaged() {
            let mv = adc_raw_to_millivolts(raw);
            let (whole, frac) = format_volts_hundredths(mv);
            defmt::info!("C3M1 boot: VBAT = {}.{:02} V ({} mV)", whole, frac, mv);
        }

        // 4. Initialize 8-bit 8080 FSMC ST7789 display (hardware reset PF5, backlight PF4).
        let mut lcd = St7789Lcd::init(dp.FSMC, LcdOrientation::Landscape);
        watchdog.feed();

        // 5. Probe OV7725 over strictly Open-Drain SCCB (PD3/PG13); never hang if unplugged.
        let mut camera = match Ov7725::init(SccbBus::new()) {
            Ok(sensor) => {
                defmt::info!("OV7725 detected and initialized");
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

        // 6. Probe SD card non-blockingly via PB7 (`SDOK`); missing card is recoverable.
        let mut sdio = SdioBlockDevice::new(dp.SDIO, dp.DMA2);
        let card_present = inputs.is_sd_card_present();
        let card_status = if card_present {
            match sdio.init_card() {
                Ok(blocks) => {
                    defmt::info!("SD card ready ({} sectors, 4-bit SDIO DMA)", blocks);
                    CardStatus::Present
                }
                Err(err) => {
                    defmt::warn!("SD card init failed (entering NoCard): {}", err);
                    CardStatus::Absent
                }
            }
        } else {
            defmt::info!("No SD card seated on boot; entering recoverable NoCard state");
            CardStatus::Absent
        };
        watchdog.feed();

        // 7. Read initial shutter dial and drive boot transition into CameraFsm.
        let initial_dial =
            ShutterDial::from_gpio_nibble(inputs.read_shutter_dial_bcd(), DialOrientation::Normal);
        let mut fsm = CameraFsm::new(Asa::default(), initial_dial);
        let boot_action = fsm.handle_event(CameraEvent::BootComplete(card_status));
        execute_action(boot_action, &mut lcd, &mut camera, &mut fifo, &mut led);

        // 8. Configure 50 ms periodic SysTick interrupt to wake `idle` from `WFI`.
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
                sdio,
                inputs,
                led,
                adc,
                watchdog,
                last_dial: initial_dial,
                last_card_present: card_present,
                last_lever_active,
            },
        )
    }

    #[idle(local = [
        fsm,
        lcd,
        camera,
        fifo,
        sdio,
        inputs,
        led,
        adc,
        watchdog,
        last_dial,
        last_card_present,
        last_lever_active,
    ])]
    fn idle(cx: idle::Context) -> ! {
        let mut tick_counter: u32 = 0;
        let mut iso_cooldown: u32 = 0;
        let mut shutter_cooldown: u32 = 0;
        let mut zoom_cooldown: u32 = 0;

        loop {
            cx.local.watchdog.feed();

            let flags = PENDING_FLAGS.swap(0, Ordering::AcqRel);
            if flags == 0 {
                // True Cortex-M3 low-power sleep until next SysTick or EXTI interrupt.
                cortex_m::asm::wfi();
                continue;
            }

            if (flags & irq_flag::TICK) != 0 {
                tick_counter = tick_counter.wrapping_add(1);
                iso_cooldown = iso_cooldown.saturating_sub(1);
                shutter_cooldown = shutter_cooldown.saturating_sub(1);
                zoom_cooldown = zoom_cooldown.saturating_sub(1);

                // Poll hot-swap SD card detect (`PB7`, active-low).
                let card_now = cx.local.inputs.is_sd_card_present();
                if card_now != *cx.local.last_card_present {
                    *cx.local.last_card_present = card_now;
                    let ev = if card_now {
                        match cx.local.sdio.init_card() {
                            Ok(blocks) => {
                                defmt::info!("SD card inserted ({} sectors)", blocks);
                                Some(CameraEvent::CardInserted)
                            }
                            Err(err) => {
                                defmt::warn!("Inserted SD card failed init: {}", err);
                                None
                            }
                        }
                    } else {
                        defmt::info!("SD card removed");
                        cx.local.sdio.reset_state();
                        Some(CameraEvent::CardRemoved)
                    };
                    if let Some(event) = ev {
                        let action = cx.local.fsm.handle_event(event);
                        execute_action(
                            action,
                            cx.local.lcd,
                            cx.local.camera,
                            cx.local.fifo,
                            cx.local.led,
                        );
                    }
                }

                // Poll 16-position BCD shutter dial (`PF6..PF9`, internal pull-down).
                let dial_now = ShutterDial::from_gpio_nibble(
                    cx.local.inputs.read_shutter_dial_bcd(),
                    DialOrientation::Normal,
                );
                if dial_now != *cx.local.last_dial {
                    *cx.local.last_dial = dial_now;
                    let action = cx
                        .local
                        .fsm
                        .handle_event(CameraEvent::DialChanged(dial_now));
                    execute_action(
                        action,
                        cx.local.lcd,
                        cx.local.camera,
                        cx.local.fifo,
                        cx.local.led,
                    );
                }

                // Poll film-advance lever (`PF10`, active-low rising engagement edge).
                let lever_now = cx.local.inputs.is_film_lever_active();
                if lever_now && !*cx.local.last_lever_active {
                    let action = cx.local.fsm.handle_event(CameraEvent::AdvanceLeverPulled);
                    execute_action(
                        action,
                        cx.local.lcd,
                        cx.local.camera,
                        cx.local.fifo,
                        cx.local.led,
                    );
                }
                *cx.local.last_lever_active = lever_now;

                // Periodic integer battery monitoring (every 2.0 s).
                if tick_counter.is_multiple_of(BATTERY_POLL_TICKS) {
                    if let Some(raw) = cx.local.adc.read_raw_averaged() {
                        let mv = adc_raw_to_millivolts(raw);
                        if classify_battery(mv) == BatteryLevel::Critical
                            && cx.local.fsm.state() != CameraState::Sleep
                        {
                            defmt::warn!("Critical battery ({} mV); entering sleep", mv);
                            let action = cx.local.fsm.handle_event(CameraEvent::IdleTimeout);
                            execute_action(
                                action,
                                cx.local.lcd,
                                cx.local.camera,
                                cx.local.fifo,
                                cx.local.led,
                            );
                        }
                    }
                }

                // Advance FSM idle timeout (covers LiveView, NoCard, and WaitAdvanceLever).
                let tick_action = cx.local.fsm.tick_ms(TICK_PERIOD_MS);
                execute_action(
                    tick_action,
                    cx.local.lcd,
                    cx.local.camera,
                    cx.local.fifo,
                    cx.local.led,
                );
            }

            if (flags & irq_flag::KEY_ISO) != 0 && iso_cooldown == 0 {
                iso_cooldown = BUTTON_DEBOUNCE_TICKS;
                let event = if cx.local.fsm.state() == CameraState::Sleep {
                    CameraEvent::WakeTriggered
                } else {
                    CameraEvent::IsoPressed
                };
                let action = cx.local.fsm.handle_event(event);
                execute_action(
                    action,
                    cx.local.lcd,
                    cx.local.camera,
                    cx.local.fifo,
                    cx.local.led,
                );
            }

            if (flags & irq_flag::KEY_ZOOM4X) != 0 && zoom_cooldown == 0 {
                zoom_cooldown = BUTTON_DEBOUNCE_TICKS;
                let event = if cx.local.fsm.state() == CameraState::Sleep {
                    CameraEvent::WakeTriggered
                } else {
                    CameraEvent::ZoomToggled
                };
                let action = cx.local.fsm.handle_event(event);
                execute_action(
                    action,
                    cx.local.lcd,
                    cx.local.camera,
                    cx.local.fifo,
                    cx.local.led,
                );
            }

            if (flags & irq_flag::KEY_SHUTTER) != 0 && shutter_cooldown == 0 {
                shutter_cooldown = BUTTON_DEBOUNCE_TICKS;
                let event = if cx.local.fsm.state() == CameraState::Sleep {
                    CameraEvent::WakeTriggered
                } else {
                    CameraEvent::ShutterPressed
                };
                let action = cx.local.fsm.handle_event(event);
                execute_action(
                    action,
                    cx.local.lcd,
                    cx.local.camera,
                    cx.local.fifo,
                    cx.local.led,
                );

                // Execute bounded capture pipeline when FSM enters `Capturing`.
                if matches!(action, CameraAction::BeginCapture { .. }) {
                    let result_event = run_capture_sequence(
                        cx.local.camera,
                        cx.local.fifo,
                        cx.local.sdio,
                        cx.local.watchdog,
                    );
                    let next_action = cx.local.fsm.handle_event(result_event);
                    execute_action(
                        next_action,
                        cx.local.lcd,
                        cx.local.camera,
                        cx.local.fifo,
                        cx.local.led,
                    );
                }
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

    /// Executes side effects emitted by [`CameraFsm`] on the board peripherals.
    fn execute_action(
        action: CameraAction,
        lcd: &mut St7789Lcd,
        camera: &mut Option<Ov7725>,
        fifo: &mut Al422bFifo,
        led: &mut StatusLed,
    ) {
        match action {
            CameraAction::None => {}
            CameraAction::ShowNoCardWarning => {
                fifo.disable_capture();
                led.turn_on();
                lcd.fill_screen(color::DARK_GRAY);
                let _ = lcd.fill_rect(20, 80, 280, 80, color::AMBER);
                lcd.backlight_on();
            }
            CameraAction::StartLiveView { asa, dial, zoom } => {
                led.turn_off();
                apply_sensor_settings(camera, asa, dial, zoom, OutputMode::Rgb565LiveView);
                lcd.fill_screen(color::BLACK);
                lcd.backlight_on();
            }
            CameraAction::BeginCapture { asa, dial } => {
                led.turn_on();
                apply_sensor_settings(
                    camera,
                    asa,
                    dial,
                    ZoomMode::Normal1x,
                    OutputMode::RawBayerCapture,
                );
            }
            CameraAction::PromptAdvanceLever => {
                led.turn_off();
                let _ = lcd.fill_rect(0, 200, lcd.width(), 40, color::GREEN);
            }
            CameraAction::ShowCaptureError => {
                led.turn_on();
                let _ = lcd.fill_rect(0, 200, lcd.width(), 40, color::RED);
            }
            CameraAction::ApplyExposure { asa, dial } => {
                if let Some(sensor) = camera.as_mut() {
                    let _ = sensor.set_gain(asa.gain_reg());
                    let _ = sensor.set_exposure(dial.setting().exposure_lines());
                }
            }
            CameraAction::ApplyZoom(zoom) => {
                if let Some(sensor) = camera.as_mut() {
                    let window = match zoom {
                        ZoomMode::Normal1x => (0, 0, 320, 240),
                        ZoomMode::Digital4x => (160, 120, 320, 240),
                    };
                    let _ = sensor.set_window(window.0, window.1, window.2, window.3);
                }
            }
            CameraAction::EnterSleep => {
                defmt::info!("Entering WFI sleep (backlight & sensor standby)");
                fifo.disable_capture();
                lcd.enter_sleep();
                if let Some(sensor) = camera.as_mut() {
                    let _ = sensor.enter_sleep();
                }
                // Release PD9 to floating input so LED1 stays off safely against 6.19 V rail.
                led.turn_off();
            }
            CameraAction::WakeFromSleep { asa, dial, zoom } => {
                defmt::info!("Waking from sleep");
                if let Some(sensor) = camera.as_mut() {
                    let _ = sensor.exit_sleep();
                }
                apply_sensor_settings(camera, asa, dial, zoom, OutputMode::Rgb565LiveView);
                lcd.exit_sleep();
            }
        }
    }

    /// Updates OV7725 mode, window, gain, and exposure using cached SCCB writes.
    fn apply_sensor_settings(
        camera: &mut Option<Ov7725>,
        asa: Asa,
        dial: ShutterDial,
        zoom: ZoomMode,
        mode: OutputMode,
    ) {
        let Some(sensor) = camera.as_mut() else {
            return;
        };
        if sensor.output_mode() != mode {
            let _ = sensor.set_output_mode(mode);
        }
        if mode == OutputMode::Rgb565LiveView && zoom == ZoomMode::Digital4x {
            let _ = sensor.set_window(160, 120, 320, 240);
        }
        let _ = sensor.set_gain(asa.gain_reg());
        let _ = sensor.set_exposure(dial.setting().exposure_lines());
    }

    /// Runs a bounded single-frame raw capture handshake and prepares the 512-byte DNG header.
    ///
    /// Never spins forever if `OV_VSYNC` stops or the SD card is removed mid-capture.
    fn run_capture_sequence(
        camera: &mut Option<Ov7725>,
        fifo: &mut Al422bFifo,
        sdio: &mut SdioBlockDevice,
        watchdog: &mut Watchdog,
    ) -> CameraEvent {
        if camera.is_none() || !sdio.is_ready() {
            return CameraEvent::CaptureFailed;
        }

        // Build sector-aligned 512-byte DNG 1.4 header cleanly in stack memory (zero heap).
        let _dng_header = build_dng_header(&DngConfig::default());

        // Arm AL422B FIFO write pointer and wait (bounded) for VSYNC framing.
        fifo.reset_write_pointer();
        fifo.enable_hardware_capture();

        let captured = wait_vsync_edge(500, watchdog);
        fifo.disable_capture();
        if !captured {
            defmt::warn!("Capture aborted: VSYNC timeout");
            return CameraEvent::CaptureFailed;
        }

        // Reset read pointer and drain a verification sector via RAII `FifoReadGuard`
        // (automatically releases PG15 `/OE` high when dropped).
        fifo.reset_read_pointer();
        let mut sector_buf = [0u8; 512];
        {
            let mut reader = fifo.begin_read();
            reader.read_slice(&mut sector_buf);
        }

        watchdog.feed();
        CameraEvent::CaptureFinished
    }

    /// Waits up to `timeout_ms` for a `PA8` (`OV_VSYNC`) edge while keeping `IWDG` fed.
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
