//! Virtual C3M1 camera combining `CameraFsm`, `SdmmcStorage`, and `c3m1-ui`.

use c3m1_core::{
    build_dng_header, classify_battery, next_capture_index, Asa, CameraAction, CameraEvent,
    CameraFsm, CameraState, CaptureFilename, CardStatus, DialOrientation, DngConfig, ShutterDial,
    DNG_HEADER_SIZE,
};
use c3m1_storage::{BlockDevice, RamBlockDevice, SdmmcStorage, Storage, BLOCK_SIZE};
use c3m1_ui::{
    apply_focus_peaking_row, render_hud_overlay, render_screen, viewport_rect, SliceCanvas,
    UiSnapshot, UiTheme, PIXEL_COUNT, SCREEN_WIDTH,
};

use crate::scene::{synthesize_bayer_vga, synthesize_viewfinder_rgb565};
use crate::SimError;

/// Default BT.601 luminance gradient threshold for focus-peaking highlights.
pub const DEFAULT_PEAKING_THRESHOLD: u16 = 52;
const SIM_DISK_SECTORS: u32 = 8_400; // ~4.2 MiB FAT16 image, fits >12 VGA DNGs

/// Result of one completed virtual DNG capture written to the in-memory FAT16 card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureRecord {
    pub filename: CaptureFilename,
    pub header: [u8; DNG_HEADER_SIZE],
    pub raw_payload: Vec<u8>,
}

/// Complete virtual C3M1 camera instance for headless verification and interactive GUI use.
pub struct VirtualCamera {
    pub fsm: CameraFsm,
    storage: SdmmcStorage<RamBlockDevice>,
    pub theme: UiTheme,
    pub frame_count: u32,
    pub battery_mv: u16,
    pub boot_step: u8,
    pub zoom_overlay_active: bool,
    pub focus_peaking: bool,
    pub peaking_threshold: u16,
}

impl Default for VirtualCamera {
    fn default() -> Self {
        Self::new()
    }
}

impl VirtualCamera {
    #[must_use]
    pub fn new() -> Self {
        let dial = ShutterDial::from_gpio_nibble(4, DialOrientation::Normal);
        Self {
            fsm: CameraFsm::new(Asa::Iso100, dial),
            storage: SdmmcStorage::new(RamBlockDevice::formatted_fat16(SIM_DISK_SECTORS)),
            theme: UiTheme::Classic,
            frame_count: 0,
            battery_mv: 3820,
            boot_step: 11,
            zoom_overlay_active: false,
            focus_peaking: false,
            peaking_threshold: DEFAULT_PEAKING_THRESHOLD,
        }
    }

    pub fn cycle_battery(&mut self) {
        self.battery_mv = match self.battery_mv {
            4050 => 3820,
            3820 => 3350,
            3350 => 3050,
            _ => 4050,
        };
    }

    fn mount_and_scan(&mut self) -> Result<(), SimError> {
        self.storage.mount()?;
        self.frame_count = self.storage.scan_max_index()?.unwrap_or(0);
        Ok(())
    }

    /// Completes camera boot, mounting the FAT16 card when seated.
    ///
    /// # Errors
    /// Returns [`SimError::Storage`] if mounting or scanning the card fails.
    pub fn boot(&mut self) -> Result<CameraAction, SimError> {
        let status = if self.storage.with_device_mut(|d| d.is_card_present()) {
            self.mount_and_scan()?;
            CardStatus::Present
        } else {
            CardStatus::Absent
        };
        Ok(self.fsm.handle_event(CameraEvent::BootComplete(status)))
    }

    /// Moves the 16-position shutter-speed dial to detent `position` (`0..=15`).
    ///
    /// # Errors
    /// Returns [`SimError::InvalidState`] if `position > 15`.
    pub fn set_dial_position(&mut self, position: u8) -> Result<CameraAction, SimError> {
        let dial = ShutterDial::try_from_bcd(position, DialOrientation::Normal)
            .map_err(|_| SimError::InvalidState("shutter dial position exceeds 15"))?;
        Ok(self.fsm.handle_event(CameraEvent::DialChanged(dial)))
    }

    pub fn step_dial(&mut self, delta: i8) -> CameraAction {
        let cur = self.fsm.dial().position();
        let next = if delta.is_negative() {
            cur.saturating_sub(delta.unsigned_abs())
        } else {
            cur.saturating_add(delta.unsigned_abs())
                .min(ShutterDial::MAX_POSITION)
        };
        let dial = ShutterDial::from_gpio_nibble(next, DialOrientation::Normal);
        self.fsm.handle_event(CameraEvent::DialChanged(dial))
    }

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
    /// Returns [`SimError::Storage`] if reinserting fails to remount FAT16.
    pub fn toggle_card(&mut self) -> Result<CameraAction, SimError> {
        if self.storage.with_device_mut(|d| d.is_card_present()) {
            self.storage.with_device_mut(RamBlockDevice::remove_card);
            self.storage.unmount();
            Ok(self.fsm.handle_event(CameraEvent::CardRemoved))
        } else {
            self.storage.with_device_mut(RamBlockDevice::insert_card);
            self.mount_and_scan()?;
            Ok(self.fsm.handle_event(CameraEvent::CardInserted))
        }
    }

    /// Executes shutter press -> RAW capture -> FAT16 DNG write -> `WaitAdvanceLever`.
    ///
    /// # Errors
    /// Returns [`SimError::InvalidState`] outside `LiveView`, or storage/filename error.
    pub fn capture_dng(&mut self) -> Result<CaptureRecord, SimError> {
        let CameraAction::BeginCapture { asa, dial } =
            self.fsm.handle_event(CameraEvent::ShutterPressed)
        else {
            return Err(SimError::InvalidState("shutter press requires LiveView"));
        };
        match self.write_capture(asa, dial) {
            Ok(rec) => {
                self.frame_count = self.frame_count.saturating_add(1);
                let _ = self.fsm.handle_event(CameraEvent::CaptureFinished);
                Ok(rec)
            }
            Err(err) => {
                let _ = self.fsm.handle_event(CameraEvent::CaptureFailed);
                Err(err)
            }
        }
    }

    fn write_capture(&mut self, asa: Asa, dial: ShutterDial) -> Result<CaptureRecord, SimError> {
        let idx = next_capture_index(self.storage.scan_max_index()?)?;
        let filename = CaptureFilename::format(idx)?;
        let header = build_dng_header(&DngConfig::vga_8bit());
        let raw_payload = synthesize_bayer_vga(asa, dial);
        let mut handle = self.storage.create_file(&filename)?;
        self.storage.write_aligned(&mut handle, &header)?;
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

    /// Reads a capture file back directly from the underlying FAT16 RAM disk.
    ///
    /// # Errors
    /// Propagates any FAT16 read error from [`RamBlockDevice::read_root_file`].
    pub fn read_root_file(&self, filename: &str) -> Result<Vec<u8>, SimError> {
        self.storage
            .with_device_mut(|d| d.read_root_file(filename))
            .map_err(SimError::from)
    }

    #[must_use]
    pub fn snapshot(&self) -> UiSnapshot {
        UiSnapshot {
            state: self.fsm.state(),
            asa: self.fsm.asa(),
            dial: self.fsm.dial(),
            dial_orientation: DialOrientation::Normal,
            zoom: self.fsm.zoom(),
            frame_count: self.frame_count,
            battery_mv: self.battery_mv,
            battery_level: classify_battery(self.battery_mv),
            boot_step: self.boot_step.min(15),
            zoom_overlay_active: self.zoom_overlay_active,
            focus_peaking: self.focus_peaking,
        }
    }

    /// Renders a `320 x 240` RGB565 frame into `dst` (at least `PIXEL_COUNT` pixels).
    ///
    /// # Panics
    /// Panics if `dst.len() < PIXEL_COUNT`.
    pub fn render_rgb565(&self, dst: &mut [u16]) {
        assert!(dst.len() >= PIXEL_COUNT, "fb too small: {}", dst.len());
        let snap = self.snapshot();
        let st = snap.state;
        if matches!(
            st,
            CameraState::Boot | CameraState::NoCard | CameraState::Sleep
        ) {
            render_screen(&mut SliceCanvas::new(dst), self.theme, &snap);
            return;
        }
        let rows = usize::from(viewport_rect(self.theme).h);
        let w = usize::from(SCREEN_WIDTH);
        let scene = synthesize_viewfinder_rgb565(snap.zoom, snap.asa, snap.dial);
        dst[..rows * w].copy_from_slice(&scene[..rows * w]);
        if snap.focus_peaking && snap.state == CameraState::LiveView && rows >= 3 {
            let mut row = [0u16; SCREEN_WIDTH as usize];
            for y in 1..(rows - 1) {
                apply_focus_peaking_row(
                    &scene[(y - 1) * w..y * w],
                    &scene[y * w..(y + 1) * w],
                    &scene[(y + 1) * w..(y + 2) * w],
                    &mut row,
                    self.peaking_threshold,
                );
                dst[y * w..(y + 1) * w].copy_from_slice(&row);
            }
        }
        render_hud_overlay(&mut SliceCanvas::new(dst), self.theme, &snap);
    }
}
