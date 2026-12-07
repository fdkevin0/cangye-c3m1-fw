//! Clean-room bare-metal production firmware for the Cangye C3 Mark I (C3M1)
//! retro digital camera (`STM32F103ZET6` + `OV7725` + `AL422B` + `ST7789`).

#![no_std]
#![no_main]

mod board;
mod drivers;
mod self_test;

use defmt_rtt as _;
use panic_probe as _;

use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicU32, Ordering};

use c3m1_core::{
    build_dng_header, next_capture_index, split_volts_hundredths, Asa, BatteryEstimator,
    BatteryLevel, BatteryReading, CameraAction, CameraEvent, CameraFsm, CameraState,
    CaptureFilename, CardStatus, DngBitDepth, DngConfig, ShutterDial, ZoomMode,
};
use c3m1_storage::{SdmmcStorage, Storage, StorageError};
use c3m1_ui::{
    apply_focus_peaking_row, render_hud_overlay, render_screen, viewport_rect, UiSnapshot, UiTheme,
};
use cortex_m::peripheral::syst::SystClkSource;
use cortex_m_rt::{entry, exception};
use pac::interrupt;
use stm32f1::stm32f103 as pac;

use crate::board::{BatteryAdc, StatusLed, UserInputs, Watchdog};
use crate::drivers::{
    lcd_fsmc::LcdFsmc,
    nv_flash::{NvSettingsStore, PersistedSettings},
    ov7725::{
        Al422bFifo, OutputMode, Ov7725, SccbBus, LIVE_VIEW_HEIGHT, LIVE_VIEW_WIDTH,
        RAW_CAPTURE_HEIGHT, RAW_CAPTURE_WIDTH,
    },
    sdio_dma::SdioDmaBlockDevice,
};

const TICK_MS: u32 = 50; // 20 Hz SysTick
const DEBOUNCE_TICKS: u8 = 3; // 150 ms
const CAPTURE_BUF_SIZE: usize = 8 * 1024; // 16 SD sectors
const IRQ_TICK: u32 = 1 << 0;
const IRQ_ISO: u32 = 1 << 1;
const IRQ_SHUTTER: u32 = 1 << 2;
const IRQ_ZOOM: u32 = 1 << 3;
const IRQ_VSYNC: u32 = 1 << 4;

static PENDING_FLAGS: AtomicU32 = AtomicU32::new(0);

#[repr(align(4))]
struct StaticBufs {
    capture: [u8; CAPTURE_BUF_SIZE],
    ring: [[u16; LIVE_VIEW_WIDTH]; 3],
    out: [u16; LIVE_VIEW_WIDTH],
}
static mut STATIC_BUFS: StaticBufs = StaticBufs {
    capture: [0; CAPTURE_BUF_SIZE],
    ring: [[0; LIVE_VIEW_WIDTH]; 3],
    out: [0; LIVE_VIEW_WIDTH],
};

#[derive(Clone, Copy, Eq, PartialEq)]
enum FifoPhase {
    Idle,
    Armed,
    Capturing,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Redraw {
    None,
    Hud,
    Full,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Press {
    None,
    Short,
    Long,
}

/// Short-press / long-press (~800 ms) state machine for active-low tactile buttons.
#[derive(Clone, Copy)]
enum HoldBtn {
    Idle(u8),
    Held(u16, bool),
    Suppressed,
}

impl HoldBtn {
    fn on_irq(&mut self, sleeping: bool) -> bool {
        if sleeping {
            *self = Self::Suppressed;
            return true;
        }
        if matches!(*self, Self::Idle(0)) {
            *self = Self::Held(0, false);
        }
        false
    }

    fn on_tick(&mut self, pressed: bool) -> Press {
        let (next, out) = match *self {
            Self::Suppressed if !pressed => (Self::Idle(DEBOUNCE_TICKS), Press::None),
            Self::Suppressed => (Self::Suppressed, Press::None),
            Self::Idle(0) if pressed => (Self::Held(50, false), Press::None),
            Self::Idle(cd) => (Self::Idle(cd.saturating_sub(1)), Press::None),
            Self::Held(ms, fired) if pressed => {
                let next = ms.saturating_add(50);
                let long = !fired && next >= 800;
                (
                    Self::Held(next, fired || long),
                    if long { Press::Long } else { Press::None },
                )
            }
            Self::Held(_, fired) => (
                Self::Idle(DEBOUNCE_TICKS),
                if fired { Press::None } else { Press::Short },
            ),
        };
        *self = next;
        out
    }
}

struct CameraApp {
    fsm: CameraFsm,
    lcd: LcdFsmc,
    camera: Option<Ov7725>,
    fifo: Al422bFifo,
    storage: SdmmcStorage<SdioDmaBlockDevice>,
    nv_store: NvSettingsStore,
    settings: PersistedSettings,
    battery: BatteryEstimator,
    bat: BatteryReading,
    inputs: UserInputs,
    led: StatusLed,
    adc: BatteryAdc,
    watchdog: Watchdog,
    frame_count: u32,
    zoom_overlay_ms: u16,
    redraw: Redraw,
    last_dial: ShutterDial,
    last_card: bool,
    last_lever: bool,
    fifo_phase: FifoPhase,
    ticks: u32,
    iso_btn: HoldBtn,
    zoom_btn: HoldBtn,
    shutter_cd: u8,
    bufs: &'static mut StaticBufs,
}

#[entry]
fn main() -> ! {
    let dp = pac::Peripherals::take().unwrap_or_else(|| defmt::panic!("PAC taken"));
    let mut cp = cortex_m::Peripherals::take().unwrap_or_else(|| defmt::panic!("core taken"));
    // SAFETY: `#[entry]` runs once and never returns, uniquely borrowing static `.bss` buffers.
    let bufs = unsafe { &mut *addr_of_mut!(STATIC_BUFS) };
    CameraApp::boot(dp, &mut cp, bufs).run()
}

#[exception]
fn SysTick() {
    PENDING_FLAGS.fetch_or(IRQ_TICK, Ordering::Release);
}

macro_rules! exti_btn_isr {
    ($name:ident, $pr:ident, $flag:expr) => {
        #[interrupt]
        fn $name() {
            // SAFETY: W1C clear of EXTI pending bit; lock-free atomic flag post.
            unsafe { (*pac::EXTI::ptr()).pr.write(|w| w.$pr().clear()) };
            PENDING_FLAGS.fetch_or($flag, Ordering::Release);
        }
    };
}
exti_btn_isr!(EXTI1, pr1, IRQ_ISO);
exti_btn_isr!(EXTI2, pr2, IRQ_SHUTTER);
exti_btn_isr!(EXTI3, pr3, IRQ_ZOOM);

#[interrupt]
fn EXTI9_5() {
    // SAFETY: Atomic read/clear of EXTI8 pending bit for PA8 (`OV_VSYNC`).
    let exti = unsafe { &*pac::EXTI::ptr() };
    if exti.pr.read().pr8().bit_is_set() {
        exti.pr.write(|w| w.pr8().clear());
        PENDING_FLAGS.fetch_or(IRQ_VSYNC, Ordering::Release);
    }
}

impl CameraApp {
    fn boot(
        dp: pac::Peripherals,
        cp: &mut cortex_m::Peripherals,
        bufs: &'static mut StaticBufs,
    ) -> Self {
        if let Err(err) = board::init_clocks(&dp.RCC, &dp.FLASH) {
            defmt::panic!("clock init: {}", err);
        }
        board::enable_cycle_counter(&mut cp.DCB, &mut cp.DWT);
        board::init_gpio(&dp);
        board::init_exti(&dp.EXTI);

        let mut watchdog = Watchdog::start(dp.IWDG, 4_000);
        let nv_store = NvSettingsStore::init(dp.FLASH);
        let settings = nv_store.settings();
        let inputs = UserInputs::new();
        let mut led = StatusLed::new();
        led.turn_off();

        let mut adc = BatteryAdc::init(dp.ADC1);
        let mut battery = BatteryEstimator::new();
        let bat = match adc.read_raw_samples() {
            Some((raw, vref)) => battery.update_samples(raw, vref),
            None => battery.update_mv(3_820),
        };
        let (w, f) = split_volts_hundredths(bat.voltage_mv);
        defmt::info!("C3M1 boot: VBAT={}.{:02}V ({}%)", w, f, bat.soc_percent);

        let mut lcd = LcdFsmc::init(dp.FSMC);
        lcd.backlight_on();
        watchdog.feed();

        let mut sdio = SdioDmaBlockDevice::new(dp.SDIO, dp.DMA2);
        let mut sccb = SccbBus::new();
        if inputs.is_zoom4x_pressed() {
            let orient = settings.dial_orientation;
            self_test::run(
                &mut lcd,
                &mut sccb,
                &mut sdio,
                &inputs,
                &mut adc,
                &mut watchdog,
                orient,
            );
        }

        let dial0 = ShutterDial::from_gpio_nibble(
            inputs.read_shutter_dial_bcd(),
            settings.dial_orientation,
        );
        let mut app = Self {
            fsm: CameraFsm::new(settings.asa, dial0),
            lcd,
            camera: None,
            fifo: Al422bFifo::new(),
            storage: SdmmcStorage::new(sdio),
            nv_store,
            settings,
            battery,
            bat,
            inputs,
            led,
            adc,
            watchdog,
            frame_count: 0,
            zoom_overlay_ms: 0,
            redraw: Redraw::Full,
            last_dial: dial0,
            last_card: false,
            last_lever: false,
            fifo_phase: FifoPhase::Idle,
            ticks: 0,
            iso_btn: HoldBtn::Idle(0),
            zoom_btn: HoldBtn::Idle(0),
            shutter_cd: 0,
            bufs,
        };
        app.finish_boot(sccb, &dp.EXTI, cp);
        app
    }

    fn finish_boot(&mut self, sccb: SccbBus, exti: &pac::EXTI, cp: &mut cortex_m::Peripherals) {
        use pac::Interrupt::{EXTI1, EXTI2, EXTI3, EXTI9_5};
        let is_classic = self.settings.theme == UiTheme::Classic;
        self.render_boot(if is_classic { 2 } else { 0 });
        self.camera = Ov7725::init(sccb)
            .map_err(|e| defmt::warn!("OV7725 init: {}", e))
            .ok();
        if let Some(id) = self.camera.as_ref().map(Ov7725::sensor_id) {
            defmt::info!("OV7725 OK ({:02X}/{:02X} {:04X})", id.pid, id.ver, id.mid());
        }
        self.fifo.disable_capture();
        self.watchdog.feed();

        if is_classic {
            self.render_boot(5);
        }
        self.last_card = self.inputs.is_sd_card_present();
        let card_status = if self.last_card && self.mount_card() {
            defmt::info!("SD mounted (max={})", self.frame_count);
            CardStatus::Present
        } else {
            CardStatus::Absent
        };
        self.watchdog.feed();

        let (steps, ms) = if is_classic {
            (0..6u8, 50)
        } else {
            (0..16, 40)
        };
        for s in steps {
            if !is_classic || s == 0 {
                self.render_boot(if is_classic { 9 } else { s });
            }
            self.watchdog.feed();
            board::delay_ms(ms);
        }

        self.dispatch(CameraEvent::BootComplete(card_status));
        self.last_lever = self.inputs.is_film_lever_active();

        board::clear_exti_pending(exti);
        PENDING_FLAGS.store(0, Ordering::Release);
        for irq in [EXTI1, EXTI2, EXTI3, EXTI9_5] {
            pac::NVIC::unpend(irq);
            // SAFETY: ISRs only clear EXTI->PR and set atomic `PENDING_FLAGS`.
            unsafe { pac::NVIC::unmask(irq) };
        }
        cp.SYST.set_clock_source(SystClkSource::External);
        cp.SYST
            .set_reload((board::HCLK_HZ / 8) / (1_000 / TICK_MS) - 1);
        cp.SYST.clear_current();
        cp.SYST.enable_interrupt();
        cp.SYST.enable_counter();
    }

    fn run(&mut self) -> ! {
        loop {
            self.watchdog.feed();
            let flags = PENDING_FLAGS.swap(0, Ordering::AcqRel);
            if flags == 0 {
                cortex_m::asm::wfi();
                continue;
            }
            self.handle_button_irqs(flags);
            if (flags & IRQ_TICK) != 0 {
                self.handle_tick();
            }
            self.flush_ui();
            self.service_live_view(flags);
        }
    }

    fn snapshot(&self, boot_step: u8) -> UiSnapshot {
        UiSnapshot {
            state: self.fsm.state(),
            asa: self.fsm.asa(),
            dial: self.fsm.dial(),
            dial_orientation: self.settings.dial_orientation,
            zoom: self.fsm.zoom(),
            frame_count: self.frame_count,
            battery_mv: self.bat.voltage_mv,
            battery_level: self.bat.level,
            boot_step,
            zoom_overlay_active: self.zoom_overlay_ms > 0,
            focus_peaking: self.settings.focus_peaking,
        }
    }

    fn render_boot(&mut self, step: u8) {
        let mut snap = self.snapshot(step);
        (snap.state, snap.zoom_overlay_active) = (CameraState::Boot, false);
        render_screen(&mut self.lcd, self.settings.theme, &snap);
    }

    fn mark_hud(&mut self) {
        if self.redraw == Redraw::None {
            self.redraw = Redraw::Hud;
        }
    }

    fn stop_fifo(&mut self) {
        self.fifo.disable_capture();
        self.fifo_phase = FifoPhase::Idle;
    }

    fn configure_sensor(&mut self, asa: Asa, dial: ShutterDial, mode: Option<OutputMode>) {
        let Some(s) = self.camera.as_mut() else {
            return;
        };
        if let Some(m) = mode.filter(|&m| s.output_mode() != m) {
            let _ = s.set_output_mode(m);
        }
        let _ = s.set_gain(asa.gain_reg());
        let _ = s.set_exposure(dial.setting().exposure_lines());
    }

    fn mount_card(&mut self) -> bool {
        if let Err(e) = self.storage.with_device_mut(SdioDmaBlockDevice::init_card) {
            defmt::warn!("SDIO init_card: {}", e);
            return false;
        }
        let Ok(max_idx) = self
            .storage
            .mount()
            .and_then(|()| self.storage.scan_max_index())
        else {
            defmt::warn!("FAT mount/scan error");
            return false;
        };
        self.frame_count = max_idx.unwrap_or(0);
        true
    }

    fn unmount_card(&mut self) {
        self.storage.unmount();
        self.storage
            .with_device_mut(SdioDmaBlockDevice::reset_state);
    }

    fn dispatch(&mut self, event: CameraEvent) -> CameraAction {
        let action = self.fsm.handle_event(event);
        self.execute_action(action);
        action
    }

    fn handle_button_irqs(&mut self, flags: u32) {
        if (flags & IRQ_ISO) != 0 && self.iso_btn.on_irq(self.fsm.state() == CameraState::Sleep) {
            self.dispatch(CameraEvent::WakeTriggered);
        }
        if (flags & IRQ_ZOOM) != 0 && self.zoom_btn.on_irq(self.fsm.state() == CameraState::Sleep) {
            self.dispatch(CameraEvent::WakeTriggered);
        }
        if (flags & IRQ_SHUTTER) != 0 && self.shutter_cd == 0 {
            self.shutter_cd = DEBOUNCE_TICKS;
            let ev = if self.fsm.state() == CameraState::Sleep {
                CameraEvent::WakeTriggered
            } else {
                CameraEvent::ShutterPressed
            };
            if matches!(self.dispatch(ev), CameraAction::BeginCapture { .. }) {
                let res = self.run_capture_sequence();
                self.dispatch(res);
            }
        }
    }

    fn handle_tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        self.shutter_cd = self.shutter_cd.saturating_sub(1);
        if self.zoom_overlay_ms > 0 {
            self.zoom_overlay_ms = self.zoom_overlay_ms.saturating_sub(50);
            if self.zoom_overlay_ms == 0 {
                self.mark_hud();
            }
        }

        match self.iso_btn.on_tick(self.inputs.is_iso_pressed()) {
            Press::Short => {
                self.dispatch(CameraEvent::IsoPressed);
                if self.settings.asa != self.fsm.asa() {
                    self.settings.asa = self.fsm.asa();
                    self.persist_settings();
                }
            }
            Press::Long => {
                self.settings.theme = self.settings.theme.toggle();
                self.persist_settings();
                self.redraw = Redraw::Full;
            }
            Press::None => {}
        }

        match self.zoom_btn.on_tick(self.inputs.is_zoom4x_pressed()) {
            Press::Short
                if matches!(
                    self.dispatch(CameraEvent::ZoomToggled),
                    CameraAction::ApplyZoom(_)
                ) =>
            {
                self.zoom_overlay_ms = 300;
            }
            Press::Long => {
                self.settings.focus_peaking = !self.settings.focus_peaking;
                self.persist_settings();
                self.mark_hud();
            }
            Press::Short | Press::None => {}
        }

        let card_now = self.inputs.is_sd_card_present();
        if card_now != self.last_card {
            self.last_card = card_now;
            if card_now && self.mount_card() {
                self.dispatch(CameraEvent::CardInserted);
            } else if !card_now {
                self.unmount_card();
                self.dispatch(CameraEvent::CardRemoved);
            }
        }

        let dial = ShutterDial::from_gpio_nibble(
            self.inputs.read_shutter_dial_bcd(),
            self.settings.dial_orientation,
        );
        if dial != self.last_dial {
            self.last_dial = dial;
            self.dispatch(CameraEvent::DialChanged(dial));
        }

        let lever = self.inputs.is_film_lever_active();
        if lever && !self.last_lever {
            self.dispatch(CameraEvent::AdvanceLeverPulled);
        }
        self.last_lever = lever;

        // VREFINT-compensated battery refresh every 5.0 s in stable LiveView only.
        if self.ticks.is_multiple_of(100) && self.fsm.state() == CameraState::LiveView {
            if let Some((raw, vref)) = self.adc.read_raw_samples() {
                let r = self.battery.update_samples(raw, vref);
                if r.voltage_mv != self.bat.voltage_mv || r.level != self.bat.level {
                    self.bat = r;
                    self.mark_hud();
                }
                if r.level == BatteryLevel::Critical {
                    defmt::warn!("Critical battery ({} mV); sleep", r.voltage_mv);
                    self.dispatch(CameraEvent::IdleTimeout);
                }
            }
        }

        let tick_action = self.fsm.tick_ms(TICK_MS);
        self.execute_action(tick_action);
    }

    fn flush_ui(&mut self) {
        if self.redraw == Redraw::None {
            return;
        }
        let snap = self.snapshot(0);
        if self.redraw == Redraw::Full {
            render_screen(&mut self.lcd, self.settings.theme, &snap);
        } else {
            render_hud_overlay(&mut self.lcd, self.settings.theme, &snap);
        }
        self.redraw = Redraw::None;
    }

    fn service_live_view(&mut self, flags: u32) {
        if self.fsm.state() != CameraState::LiveView || self.camera.is_none() {
            if self.fifo_phase != FifoPhase::Idle {
                self.stop_fifo();
            }
            return;
        }
        if self.fifo_phase == FifoPhase::Idle {
            self.fifo_phase = FifoPhase::Armed;
        }
        if (flags & IRQ_VSYNC) == 0 {
            return;
        }
        if self.fifo_phase == FifoPhase::Armed {
            self.fifo.reset_write_pointer();
            self.fifo.enable_hardware_capture();
            self.fifo_phase = FifoPhase::Capturing;
        } else {
            self.fifo.disable_capture();
            self.stream_live_view();
            if self.zoom_overlay_ms > 0 {
                let snap = self.snapshot(0);
                render_hud_overlay(&mut self.lcd, self.settings.theme, &snap);
            }
            self.fifo_phase = FifoPhase::Armed;
        }
    }

    fn stream_live_view(&mut self) {
        let vp = viewport_rect(self.settings.theme);
        if self
            .lcd
            .begin_window_stream(vp.x, vp.y, vp.w, vp.h)
            .is_err()
        {
            return;
        }
        self.fifo.reset_read_pointer();
        let mut reader = self.fifo.begin_read();
        let zoom = self.fsm.zoom();
        let (src_rows, rep_y) = match zoom {
            ZoomMode::Normal1x => (usize::from(vp.h), 1),
            ZoomMode::Digital4x => (usize::from(vp.h) / 2, 2),
        };
        reader.skip_bytes((LIVE_VIEW_HEIGHT.saturating_sub(src_rows) / 2) * LIVE_VIEW_WIDTH * 2);

        let mut read_next = |dst: &mut [u16]| match zoom {
            ZoomMode::Normal1x => reader.read_rgb565_row(dst),
            ZoomMode::Digital4x => reader.read_rgb565_row_zoom2x(LIVE_VIEW_WIDTH, dst),
        };
        let bufs = &mut *self.bufs;
        let peaking = self.settings.focus_peaking && src_rows >= 3;
        if peaking {
            read_next(&mut bufs.ring[0]);
        }
        for y in 0..src_rows {
            if peaking {
                if y + 1 < src_rows {
                    read_next(&mut bufs.ring[(y + 1) % 3]);
                }
                apply_focus_peaking_row(
                    &bufs.ring[y.saturating_sub(1) % 3],
                    &bufs.ring[y % 3],
                    &bufs.ring[(y + 1).min(src_rows - 1) % 3],
                    &mut bufs.out,
                    40,
                );
            } else {
                read_next(&mut bufs.out);
            }
            for _ in 0..rep_y {
                self.lcd.write_rgb565_row(&bufs.out);
            }
        }
    }

    fn persist_settings(&mut self) {
        if let Err(err) = self.nv_store.save(self.settings) {
            defmt::warn!("NV Flash save failed: {}", err);
        }
    }

    fn execute_action(&mut self, action: CameraAction) {
        match action {
            CameraAction::None => {}
            CameraAction::ShowNoCardWarning => {
                self.stop_fifo();
                self.led.turn_on();
                self.lcd.backlight_on();
                self.redraw = Redraw::Full;
            }
            CameraAction::StartLiveView { asa, dial, .. } => {
                self.led.turn_off();
                self.configure_sensor(asa, dial, Some(OutputMode::Rgb565LiveView));
                self.lcd.backlight_on();
                (self.fifo_phase, self.redraw) = (FifoPhase::Armed, Redraw::Full);
            }
            CameraAction::BeginCapture { asa, dial } => {
                self.stop_fifo();
                self.led.turn_on();
                let snap = self.snapshot(0);
                render_hud_overlay(&mut self.lcd, self.settings.theme, &snap);
                self.redraw = Redraw::None;
                self.configure_sensor(asa, dial, Some(OutputMode::RawBayerCapture));
            }
            CameraAction::PromptAdvanceLever => {
                self.led.turn_off();
                self.mark_hud();
            }
            CameraAction::ShowCaptureError => {
                self.led.turn_on();
                self.fifo_phase = FifoPhase::Armed;
                self.mark_hud();
            }
            CameraAction::ApplyExposure { asa, dial } => {
                self.configure_sensor(asa, dial, None);
                self.mark_hud();
            }
            CameraAction::ApplyZoom(_) => self.mark_hud(),
            CameraAction::EnterSleep => {
                self.stop_fifo();
                self.lcd.enter_sleep();
                if let Some(s) = self.camera.as_mut() {
                    let _ = s.enter_sleep();
                }
                self.led.turn_off();
                self.redraw = Redraw::None;
            }
            CameraAction::WakeFromSleep { asa, dial, .. } => {
                if let Some(s) = self.camera.as_mut() {
                    let _ = s.exit_sleep();
                }
                self.configure_sensor(asa, dial, Some(OutputMode::Rgb565LiveView));
                self.lcd.exit_sleep();
                (self.fifo_phase, self.redraw) = (FifoPhase::Armed, Redraw::Full);
            }
        }
    }

    /// Runs the bounded `640 x 480` RAW -> DNG 1.4 capture pipeline and always restores `LiveView`.
    fn run_capture_sequence(&mut self) -> CameraEvent {
        let res = self.capture_dng();
        self.configure_sensor(
            self.fsm.asa(),
            self.fsm.dial(),
            Some(OutputMode::Rgb565LiveView),
        );
        self.watchdog.feed();
        match res {
            Ok(idx) => {
                self.frame_count = idx;
                self.mark_hud();
                defmt::info!("Captured C3_{:05}.DNG", idx);
                CameraEvent::CaptureFinished
            }
            Err(true) => {
                self.unmount_card();
                let _ = self.fsm.handle_event(CameraEvent::CardRemoved);
                CameraEvent::CaptureFailed
            }
            Err(false) => CameraEvent::CaptureFailed,
        }
    }

    /// Returns `Err(true)` on card removal, `Err(false)` on other capture/storage aborts.
    fn capture_dng(&mut self) -> Result<u32, bool> {
        if self.camera.is_none()
            || !self.storage.is_mounted()
            || !(0..2).all(|_| wait_vsync_edge(500, &mut self.watchdog))
        {
            return Err(false);
        }
        self.fifo.reset_write_pointer();
        self.fifo.enable_hardware_capture();
        let ok = wait_vsync_edge(500, &mut self.watchdog);
        self.fifo.disable_capture();
        if !ok {
            return Err(false);
        }

        let prev = (self.frame_count != 0).then_some(self.frame_count);
        let next_idx = next_capture_index(prev).map_err(|_| false)?;
        let name = CaptureFilename::format(next_idx).map_err(|_| false)?;
        let header = build_dng_header(&match self.settings.dng_bit_depth {
            DngBitDepth::Bits8 => DngConfig::vga_8bit(),
            DngBitDepth::Bits16 => DngConfig::vga_16bit(),
        });
        let is_removed = |e: StorageError<_>| matches!(e, StorageError::CardRemoved);

        let mut handle = self.storage.create_file(&name).map_err(is_removed)?;
        let write_res = (|| -> Result<(), bool> {
            self.storage
                .write_aligned(&mut handle, &header)
                .map_err(is_removed)?;
            self.watchdog.feed();

            self.fifo.reset_read_pointer();
            let mut reader = self.fifo.begin_read();
            let bpp = usize::from(self.settings.dng_bit_depth == DngBitDepth::Bits16) + 1;
            let mut rem = RAW_CAPTURE_WIDTH * RAW_CAPTURE_HEIGHT;
            while rem > 0 {
                let count = rem.min(CAPTURE_BUF_SIZE / bpp);
                let buf = &mut self.bufs.capture[..count * bpp];
                if bpp == 1 {
                    reader.read_raw_bytes(buf);
                } else {
                    for pair in buf.chunks_exact_mut(2) {
                        (pair[0], pair[1]) = (0, reader.read_byte());
                    }
                }
                self.storage
                    .write_aligned(&mut handle, buf)
                    .map_err(is_removed)?;
                rem -= count;
                self.watchdog.feed();
            }
            Ok(())
        })();

        // Always close handle; counter increments ONLY when both write and close succeed.
        let close_res = self.storage.close(handle).map_err(is_removed);
        write_res?;
        close_res?;
        Ok(next_idx)
    }
}

fn wait_vsync_edge(timeout_ms: u32, watchdog: &mut Watchdog) -> bool {
    PENDING_FLAGS.fetch_and(!IRQ_VSYNC, Ordering::AcqRel);
    for _ in 0..timeout_ms {
        watchdog.feed();
        if (PENDING_FLAGS.load(Ordering::Acquire) & IRQ_VSYNC) != 0 {
            PENDING_FLAGS.fetch_and(!IRQ_VSYNC, Ordering::AcqRel);
            return true;
        }
        board::delay_ms(1);
    }
    false
}
