//! Virtual C3M1 camera combining `CameraFsm`, `SdmmcStorage`, and `c3m1-ui`.

use c3m1_core::{
    build_dng_header, classify_battery, next_capture_index, Asa, CameraAction, CameraEvent,
    CameraFsm, CameraState, CaptureFilename, CardStatus, DialOrientation, DngConfig, ShutterDial,
    ZoomMode, DNG_HEADER_SIZE,
};
use c3m1_storage::{SdmmcStorage, Storage, BLOCK_SIZE};
use c3m1_ui::{
    apply_focus_peaking_row, render_hud_overlay, render_screen, viewport_rect, SliceCanvas,
    UiSnapshot, UiTheme, PIXEL_COUNT, SCREEN_WIDTH,
};

use crate::error::SimError;
use crate::fat16::SimFat16Disk;
use crate::scene::{synthesize_bayer_vga, synthesize_viewfinder_rgb565};

/// Default BT.601 luminance gradient threshold for focus-peaking highlights.
pub const DEFAULT_PEAKING_THRESHOLD: u16 = 52;

/// Battery presets cycled in interactive simulation (`Normal`, `Normal`, `Low`, `Critical`).
const BATTERY_PRESETS_MV: [u16; 4] = [4050, 3820, 3350, 3050];

/// Result of one completed virtual DNG capture written to the in-memory FAT16 card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureRecord {
    /// Strict FAT 8.3 capture filename (for example `C3_00001.DNG`).
    pub filename: CaptureFilename,
    /// Exact 512-byte DNG 1.4 header written to storage.
    pub header: [u8; DNG_HEADER_SIZE],
    /// Exact `640 x 480` 8-bit BGGR Bayer RAW payload written after the header.
    pub raw_payload: Vec<u8>,
}

/// Complete virtual C3M1 camera instance for headless verification and interactive GUI use.
pub struct VirtualCamera {
    fsm: CameraFsm,
    storage: SdmmcStorage<SimFat16Disk>,
    theme: UiTheme,
    dial_orientation: DialOrientation,
    frame_count: u32,
    battery_index: usize,
    battery_mv: u16,
    boot_step: u8,
    zoom_overlay_active: bool,
    focus_peaking: bool,
    peaking_threshold: u16,
}

impl Default for VirtualCamera {
    fn default() -> Self {
        Self::new()
    }
}

impl VirtualCamera {
    /// Creates a powered-on virtual camera in [`CameraState::Boot`] with a formatted FAT16 card.
    #[must_use]
    pub fn new() -> Self {
        let default_dial = ShutterDial::from_gpio_nibble(4, DialOrientation::Normal);
        Self {
            fsm: CameraFsm::new(Asa::Iso100, default_dial),
            storage: SdmmcStorage::new(SimFat16Disk::new_formatted()),
            theme: UiTheme::Classic,
            dial_orientation: DialOrientation::Normal,
            frame_count: 0,
            battery_index: 1,
            battery_mv: BATTERY_PRESETS_MV[1],
            boot_step: 11,
            zoom_overlay_active: false,
            focus_peaking: false,
            peaking_threshold: DEFAULT_PEAKING_THRESHOLD,
        }
    }

    /// Returns the active [`CameraState`].
    #[must_use]
    pub const fn state(&self) -> CameraState {
        self.fsm.state()
    }

    /// Returns the active [`UiTheme`].
    #[must_use]
    pub const fn theme(&self) -> UiTheme {
        self.theme
    }

    /// Sets the active [`UiTheme`].
    pub fn set_theme(&mut self, theme: UiTheme) {
        self.theme = theme;
    }

    /// Toggles between [`UiTheme::Classic`] and [`UiTheme::Rangefinder`].
    pub fn toggle_theme(&mut self) {
        self.theme = self.theme.toggle();
    }

    /// Returns the active [`Asa`] ISO setting.
    #[must_use]
    pub const fn asa(&self) -> Asa {
        self.fsm.asa()
    }

    /// Returns the active [`ShutterDial`] setting.
    #[must_use]
    pub const fn dial(&self) -> ShutterDial {
        self.fsm.dial()
    }

    /// Returns the active [`ZoomMode`].
    #[must_use]
    pub const fn zoom(&self) -> ZoomMode {
        self.fsm.zoom()
    }

    /// Returns the cumulative captured frame count.
    #[must_use]
    pub const fn frame_count(&self) -> u32 {
        self.frame_count
    }

    /// Sets the displayed boot progress/animation step (`0..=9` Classic, `0..=15` Rangefinder).
    pub fn set_boot_step(&mut self, step: u8) {
        self.boot_step = step.min(15);
    }

    /// Overrides the displayed frame count (useful for deterministic doc screenshots).
    pub fn set_frame_count(&mut self, count: u32) {
        self.frame_count = count;
    }

    /// Sets the simulated battery voltage in millivolts.
    pub fn set_battery_mv(&mut self, mv: u16) {
        self.battery_mv = mv;
    }

    /// Cycles simulated battery voltage across full, nominal, low, and critical levels.
    pub fn cycle_battery(&mut self) {
        self.battery_index = (self.battery_index + 1) % BATTERY_PRESETS_MV.len();
        self.battery_mv = BATTERY_PRESETS_MV[self.battery_index];
    }

    /// Enables or disables the transient `1X`/`4X` viewfinder zoom overlay.
    pub fn set_zoom_overlay(&mut self, visible: bool) {
        self.zoom_overlay_active = visible;
    }

    /// Toggles live-view focus-peaking edge highlighting.
    pub fn toggle_focus_peaking(&mut self) {
        self.focus_peaking = !self.focus_peaking;
    }

    /// Explicitly configures live-view focus-peaking visibility.
    pub fn set_focus_peaking(&mut self, enabled: bool) {
        self.focus_peaking = enabled;
    }

    /// Completes camera boot, mounting the FAT16 card when seated and scanning existing frames.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Storage`] if a seated card fails to mount or scan.
    pub fn boot(&mut self) -> Result<CameraAction, SimError> {
        let card_present = self
            .storage
            .with_device_mut(|disk| c3m1_storage::BlockDevice::is_card_present(disk));
        if card_present {
            self.storage.mount()?;
            self.frame_count = self.storage.scan_max_index()?.unwrap_or(0);
            Ok(self
                .fsm
                .handle_event(CameraEvent::BootComplete(CardStatus::Present)))
        } else {
            Ok(self
                .fsm
                .handle_event(CameraEvent::BootComplete(CardStatus::Absent)))
        }
    }

    /// Advances ISO sensitivity (`100 -> 200 -> 400 -> 800 -> 100`).
    pub fn press_iso(&mut self) -> CameraAction {
        self.fsm.handle_event(CameraEvent::IsoPressed)
    }

    /// Moves the 16-position shutter-speed dial to an explicit detent (`0..=15`).
    ///
    /// # Errors
    ///
    /// Returns [`SimError::InvalidState`] if `position > 15`.
    pub fn set_dial_position(&mut self, position: u8) -> Result<CameraAction, SimError> {
        let dial = ShutterDial::try_from_bcd(position, self.dial_orientation)
            .map_err(|_| SimError::InvalidState("shutter dial position exceeds 15"))?;
        Ok(self.fsm.handle_event(CameraEvent::DialChanged(dial)))
    }

    /// Steps the shutter-speed dial up or down by one detent, clamping to `0..=15`.
    pub fn step_dial(&mut self, delta: i8) -> CameraAction {
        let current = self.fsm.dial().position();
        let next = if delta.is_negative() {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current
                .saturating_add(delta.unsigned_abs())
                .min(ShutterDial::MAX_POSITION)
        };
        let dial = ShutterDial::from_gpio_nibble(next, DialOrientation::Normal);
        self.fsm.handle_event(CameraEvent::DialChanged(dial))
    }

    /// Toggles `1X`/`4X` digital viewfinder zoom and arms the transient zoom overlay.
    pub fn toggle_zoom(&mut self) -> CameraAction {
        let action = self.fsm.handle_event(CameraEvent::ZoomToggled);
        if matches!(action, CameraAction::ApplyZoom(_)) {
            self.zoom_overlay_active = true;
        }
        action
    }

    /// Simulates hot-removing or reinserting the SD card.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Storage`] if reinserting the card fails to remount the FAT16 volume.
    pub fn toggle_card(&mut self) -> Result<CameraAction, SimError> {
        let was_present = self
            .storage
            .with_device_mut(|disk| c3m1_storage::BlockDevice::is_card_present(disk));
        if was_present {
            self.storage.with_device_mut(SimFat16Disk::remove_card);
            self.storage.unmount();
            Ok(self.fsm.handle_event(CameraEvent::CardRemoved))
        } else {
            self.storage.with_device_mut(SimFat16Disk::insert_card);
            self.storage.mount()?;
            self.frame_count = self.storage.scan_max_index()?.unwrap_or(0);
            Ok(self.fsm.handle_event(CameraEvent::CardInserted))
        }
    }

    /// Toggles between active operation and low-power [`CameraState::Sleep`].
    pub fn toggle_sleep(&mut self) -> CameraAction {
        if self.fsm.state() == CameraState::Sleep {
            self.fsm.handle_event(CameraEvent::WakeTriggered)
        } else {
            self.fsm.handle_event(CameraEvent::IdleTimeout)
        }
    }

    /// Executes a complete shutter press -> RAW capture -> FAT16 DNG write -> `WaitAdvanceLever`.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::InvalidState`] if the camera is not in [`CameraState::LiveView`],
    /// or [`SimError::Storage`] / [`SimError::Filename`] on card or filename failure.
    pub fn capture_dng(&mut self) -> Result<CaptureRecord, SimError> {
        let action = self.fsm.handle_event(CameraEvent::ShutterPressed);
        let CameraAction::BeginCapture { asa, dial } = action else {
            return Err(SimError::InvalidState(
                "shutter press is only valid in LiveView",
            ));
        };

        let write_result = self.write_capture_to_storage(asa, dial);
        match write_result {
            Ok(record) => {
                self.frame_count = self.frame_count.saturating_add(1);
                let _ = self.fsm.handle_event(CameraEvent::CaptureFinished);
                Ok(record)
            }
            Err(err) => {
                let _ = self.fsm.handle_event(CameraEvent::CaptureFailed);
                Err(err)
            }
        }
    }

    /// Pulls the mechanical film-advance lever (`WaitAdvanceLever -> LiveView`).
    pub fn pull_advance_lever(&mut self) -> CameraAction {
        self.fsm.handle_event(CameraEvent::AdvanceLeverPulled)
    }

    /// Reads a capture file back directly from the underlying FAT16 RAM disk.
    ///
    /// # Errors
    ///
    /// Propagates any FAT16 read error from [`SimFat16Disk::read_root_file`].
    pub fn read_root_file(&self, filename: &str) -> Result<Vec<u8>, SimError> {
        self.storage
            .with_device_mut(|disk| disk.read_root_file(filename))
    }

    /// Builds an immutable [`UiSnapshot`] reflecting the current camera telemetry.
    #[must_use]
    pub fn snapshot(&self) -> UiSnapshot {
        UiSnapshot {
            state: self.fsm.state(),
            asa: self.fsm.asa(),
            dial: self.fsm.dial(),
            dial_orientation: self.dial_orientation,
            zoom: self.fsm.zoom(),
            frame_count: self.frame_count,
            battery_mv: self.battery_mv,
            battery_level: classify_battery(self.battery_mv),
            boot_step: self.boot_step,
            zoom_overlay_active: self.zoom_overlay_active,
            focus_peaking: self.focus_peaking,
        }
    }

    /// Renders a complete `320 x 240` RGB565 frame into `dst` (must be at least `76_800` pixels).
    ///
    /// # Panics
    ///
    /// Panics if `dst.len() < PIXEL_COUNT`.
    pub fn render_rgb565(&self, dst: &mut [u16]) {
        assert!(
            dst.len() >= PIXEL_COUNT,
            "RGB565 framebuffer too small: {} < {PIXEL_COUNT}",
            dst.len()
        );
        let snap = self.snapshot();
        match snap.state {
            CameraState::Boot | CameraState::NoCard | CameraState::Sleep => {
                let mut canvas = SliceCanvas::new(dst);
                render_screen(&mut canvas, self.theme, &snap);
            }
            CameraState::LiveView | CameraState::Capturing | CameraState::WaitAdvanceLever => {
                let viewport = viewport_rect(self.theme);
                let scene = synthesize_viewfinder_rgb565(snap.zoom, snap.asa, snap.dial);
                let row_len = usize::from(SCREEN_WIDTH);
                let vp_rows = usize::from(viewport.h);

                // Blit camera pixels into the theme's live viewfinder rectangle first.
                let vp_pixels = vp_rows * row_len;
                dst[..vp_pixels].copy_from_slice(&scene[..vp_pixels]);

                // Apply zero-heap scanline focus peaking across live-view rows when enabled.
                if snap.focus_peaking && snap.state == CameraState::LiveView && vp_rows >= 3 {
                    let mut peaked_row = [0u16; SCREEN_WIDTH as usize];
                    for y in 1..(vp_rows - 1) {
                        let prev = &scene[(y - 1) * row_len..y * row_len];
                        let curr = &scene[y * row_len..(y + 1) * row_len];
                        let next = &scene[(y + 1) * row_len..(y + 2) * row_len];
                        apply_focus_peaking_row(
                            prev,
                            curr,
                            next,
                            &mut peaked_row,
                            self.peaking_threshold,
                        );
                        dst[y * row_len..(y + 1) * row_len].copy_from_slice(&peaked_row);
                    }
                }

                let mut canvas = SliceCanvas::new(dst);
                render_hud_overlay(&mut canvas, self.theme, &snap);
            }
        }
    }

    fn write_capture_to_storage(
        &mut self,
        asa: Asa,
        dial: ShutterDial,
    ) -> Result<CaptureRecord, SimError> {
        let max_existing = self.storage.scan_max_index()?;
        let next_idx = next_capture_index(max_existing)?;
        let filename = CaptureFilename::format(next_idx)?;

        let config = DngConfig::vga_8bit();
        let header = build_dng_header(&config);
        let raw_payload = synthesize_bayer_vga(asa, dial);

        let mut handle = self.storage.create_file(&filename)?;
        self.storage.write_aligned(&mut handle, &header)?;

        // Stream raw Bayer payload in 4 KiB sector-aligned chunks matching STM32 DMA bursts.
        for chunk in raw_payload.chunks(BLOCK_SIZE * 8) {
            self.storage.write_aligned(&mut handle, chunk)?;
        }
        self.storage.close(handle)?;

        Ok(CaptureRecord {
            filename,
            header,
            raw_payload,
        })
    }
}
