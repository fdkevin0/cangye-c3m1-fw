//! Deterministic, hardware-free camera finite-state machine.
//!
//! Models the full C3M1 operating lifecycle (`Boot -> LiveView / NoCard -> Capturing ->
//! WaitAdvanceLever -> Sleep`) with explicit idle timeouts and non-blocking advance-lever
//! transitions, preventing stock firmware's missing-card lockup, stuck-lever hang, and
//! stale `4X` zoom state bugs.

use crate::exposure::{Asa, ShutterDial};

/// Default inactivity timeout in `LiveView` and `NoCard` before entering sleep (60 seconds).
pub const DEFAULT_SLEEP_TIMEOUT_MS: u32 = 60_000;

/// Default inactivity timeout in `WaitAdvanceLever` before entering sleep (60 seconds).
pub const DEFAULT_LEVER_TIMEOUT_MS: u32 = 60_000;

/// SD-card insertion state reported by `PB7` (`SDOK`, active-low).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CardStatus {
    /// SD card is physically seated in the slot.
    Present,
    /// SD card slot is empty.
    Absent,
}

/// Digital viewfinder zoom mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ZoomMode {
    /// Full-frame 1x viewfinder framing.
    #[default]
    Normal1x,
    /// Center-crop 4x focus-assist magnification.
    Digital4x,
}

impl ZoomMode {
    /// Toggles between `Normal1x` and `Digital4x`.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Normal1x => Self::Digital4x,
            Self::Digital4x => Self::Normal1x,
        }
    }
}

/// Operating states of the C3M1 camera state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CameraState {
    /// Initial state while peripherals and storage probe run.
    Boot,
    /// Recoverable missing-card warning state (never locks up in an error handler).
    NoCard,
    /// Active viewfinder streaming, ready for shutter press or setting changes.
    LiveView,
    /// Capturing raw Bayer frame from OV7725/AL422B and streaming DNG to storage.
    Capturing,
    /// Post-shot state awaiting mechanical film-advance lever pull (`PF10`), with timeout.
    WaitAdvanceLever,
    /// Low-power sleep state (backlight off, sensor standby, CPU in `WFI`).
    Sleep,
}

/// External events fed into [`CameraFsm::handle_event`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CameraEvent {
    /// Hardware initialization completed with the observed SD-card status.
    BootComplete(CardStatus),
    /// Card-detect transition indicating an SD card was inserted.
    CardInserted,
    /// Card-detect transition indicating the SD card was removed.
    CardRemoved,
    /// Debounced shutter button release/press (`PF2`).
    ShutterPressed,
    /// Raw capture and DNG flush completed successfully.
    CaptureFinished,
    /// Capture or DNG write failed (for example, card I/O failure or full card).
    CaptureFailed,
    /// Mechanical film-advance lever actuated (`PF10`).
    AdvanceLeverPulled,
    /// Debounced ISO button pressed (`PF1`).
    IsoPressed,
    /// Debounced 4x zoom button pressed (`PF3`).
    ZoomToggled,
    /// Shutter-speed BCD dial moved to a new detent (`PF6..PF9`).
    DialChanged(ShutterDial),
    /// Explicit inactivity timeout trigger.
    IdleTimeout,
    /// User interaction requesting wake from [`CameraState::Sleep`].
    WakeTriggered,
}

/// Side-effect command returned by [`CameraFsm`] for the firmware shell to execute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CameraAction {
    /// No hardware side effect required.
    None,
    /// Display the non-blocking missing-card warning screen.
    ShowNoCardWarning,
    /// Start or resume live viewfinder streaming with the specified camera settings.
    StartLiveView {
        /// Active ISO sensitivity.
        asa: Asa,
        /// Active shutter-dial setting.
        dial: ShutterDial,
        /// Active digital zoom mode.
        zoom: ZoomMode,
    },
    /// Capture a raw DNG frame using the specified exposure settings.
    BeginCapture {
        /// Active ISO sensitivity.
        asa: Asa,
        /// Active shutter-dial setting.
        dial: ShutterDial,
    },
    /// Prompt the user to pull the film-advance lever.
    PromptAdvanceLever,
    /// Display a non-fatal capture/write error before returning to live view.
    ShowCaptureError,
    /// Update OV7725 exposure registers without restarting viewfinder streaming.
    ApplyExposure {
        /// Updated ISO sensitivity.
        asa: Asa,
        /// Updated shutter-dial setting.
        dial: ShutterDial,
    },
    /// Apply updated viewfinder magnification mode.
    ApplyZoom(ZoomMode),
    /// Power down backlight, place sensor in standby, and enter `WFI` sleep.
    EnterSleep,
    /// Wake sensor and backlight, restoring consistent viewfinder settings.
    WakeFromSleep {
        /// Active ISO sensitivity.
        asa: Asa,
        /// Active shutter-dial setting.
        dial: ShutterDial,
        /// Active digital zoom mode.
        zoom: ZoomMode,
    },
}

/// Deterministic finite-state machine governing C3M1 camera control flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameraFsm {
    state: CameraState,
    card: CardStatus,
    asa: Asa,
    dial: ShutterDial,
    zoom: ZoomMode,
    idle_elapsed_ms: u32,
    sleep_timeout_ms: u32,
    lever_timeout_ms: u32,
}

impl Default for CameraFsm {
    fn default() -> Self {
        Self::new(Asa::default(), ShutterDial::default())
    }
}

impl CameraFsm {
    /// Creates a new state machine in [`CameraState::Boot`] with default 60 s timeouts.
    #[must_use]
    pub const fn new(asa: Asa, dial: ShutterDial) -> Self {
        Self {
            state: CameraState::Boot,
            card: CardStatus::Absent,
            asa,
            dial,
            zoom: ZoomMode::Normal1x,
            idle_elapsed_ms: 0,
            sleep_timeout_ms: DEFAULT_SLEEP_TIMEOUT_MS,
            lever_timeout_ms: DEFAULT_LEVER_TIMEOUT_MS,
        }
    }

    /// Creates a new state machine with custom sleep and advance-lever idle timeouts.
    #[must_use]
    pub const fn with_timeouts(
        asa: Asa,
        dial: ShutterDial,
        sleep_timeout_ms: u32,
        lever_timeout_ms: u32,
    ) -> Self {
        Self {
            sleep_timeout_ms,
            lever_timeout_ms,
            ..Self::new(asa, dial)
        }
    }

    /// Returns the current [`CameraState`].
    #[must_use]
    pub const fn state(&self) -> CameraState {
        self.state
    }

    /// Returns the last observed [`CardStatus`].
    #[must_use]
    pub const fn card_status(&self) -> CardStatus {
        self.card
    }

    /// Returns the current [`Asa`] sensitivity.
    #[must_use]
    pub const fn asa(&self) -> Asa {
        self.asa
    }

    /// Returns the current [`ShutterDial`] setting.
    #[must_use]
    pub const fn dial(&self) -> ShutterDial {
        self.dial
    }

    /// Returns the current [`ZoomMode`].
    #[must_use]
    pub const fn zoom(&self) -> ZoomMode {
        self.zoom
    }

    /// Returns elapsed inactivity time in the current state, in milliseconds.
    #[must_use]
    pub const fn idle_elapsed_ms(&self) -> u32 {
        self.idle_elapsed_ms
    }

    /// Advances the internal idle timer by `delta_ms` and triggers sleep when due.
    #[must_use]
    pub fn tick_ms(&mut self, delta_ms: u32) -> CameraAction {
        let timeout = match self.state {
            CameraState::LiveView | CameraState::NoCard => self.sleep_timeout_ms,
            CameraState::WaitAdvanceLever => self.lever_timeout_ms,
            CameraState::Boot | CameraState::Capturing | CameraState::Sleep => {
                return CameraAction::None;
            }
        };

        self.idle_elapsed_ms = self.idle_elapsed_ms.saturating_add(delta_ms);
        if self.idle_elapsed_ms >= timeout {
            self.enter_sleep()
        } else {
            CameraAction::None
        }
    }

    /// Processes a single [`CameraEvent`] and returns the resulting [`CameraAction`].
    #[must_use]
    pub fn handle_event(&mut self, event: CameraEvent) -> CameraAction {
        match (self.state, event) {
            (CameraState::Boot, CameraEvent::BootComplete(card)) => {
                self.card = card;
                self.idle_elapsed_ms = 0;
                match card {
                    CardStatus::Present => {
                        self.state = CameraState::LiveView;
                        self.start_live_view_action()
                    }
                    CardStatus::Absent => {
                        self.state = CameraState::NoCard;
                        CameraAction::ShowNoCardWarning
                    }
                }
            }

            (CameraState::NoCard, CameraEvent::CardInserted) => {
                self.card = CardStatus::Present;
                self.state = CameraState::LiveView;
                self.idle_elapsed_ms = 0;
                self.start_live_view_action()
            }
            (
                CameraState::NoCard | CameraState::LiveView | CameraState::WaitAdvanceLever,
                CameraEvent::IdleTimeout,
            ) => self.enter_sleep(),
            (CameraState::LiveView | CameraState::WaitAdvanceLever, CameraEvent::CardRemoved) => {
                self.card = CardStatus::Absent;
                self.state = CameraState::NoCard;
                self.idle_elapsed_ms = 0;
                CameraAction::ShowNoCardWarning
            }
            (CameraState::Capturing | CameraState::Sleep, CameraEvent::CardRemoved) => {
                self.card = CardStatus::Absent;
                CameraAction::None
            }

            (CameraState::LiveView, event) => self.handle_live_view_event(event),

            (CameraState::Capturing, CameraEvent::CaptureFinished) => {
                self.idle_elapsed_ms = 0;
                if self.card == CardStatus::Absent {
                    self.state = CameraState::NoCard;
                    CameraAction::ShowNoCardWarning
                } else {
                    self.state = CameraState::WaitAdvanceLever;
                    CameraAction::PromptAdvanceLever
                }
            }
            (CameraState::Capturing, CameraEvent::CaptureFailed) => {
                self.idle_elapsed_ms = 0;
                if self.card == CardStatus::Absent {
                    self.state = CameraState::NoCard;
                    CameraAction::ShowNoCardWarning
                } else {
                    self.state = CameraState::LiveView;
                    CameraAction::ShowCaptureError
                }
            }

            (CameraState::WaitAdvanceLever, CameraEvent::AdvanceLeverPulled) => {
                self.state = CameraState::LiveView;
                self.idle_elapsed_ms = 0;
                self.start_live_view_action()
            }

            (CameraState::Sleep, CameraEvent::CardInserted) => {
                self.card = CardStatus::Present;
                CameraAction::None
            }
            (
                CameraState::Sleep,
                CameraEvent::WakeTriggered
                | CameraEvent::ShutterPressed
                | CameraEvent::AdvanceLeverPulled,
            ) => self.wake_from_sleep(),

            // Events inapplicable to the current state are safely ignored.
            _ => CameraAction::None,
        }
    }

    fn handle_live_view_event(&mut self, event: CameraEvent) -> CameraAction {
        match event {
            CameraEvent::ShutterPressed => {
                self.state = CameraState::Capturing;
                self.idle_elapsed_ms = 0;
                CameraAction::BeginCapture {
                    asa: self.asa,
                    dial: self.dial,
                }
            }
            CameraEvent::IsoPressed => {
                self.asa = self.asa.next();
                self.idle_elapsed_ms = 0;
                CameraAction::ApplyExposure {
                    asa: self.asa,
                    dial: self.dial,
                }
            }
            CameraEvent::DialChanged(dial) => {
                if self.dial == dial {
                    CameraAction::None
                } else {
                    self.dial = dial;
                    self.idle_elapsed_ms = 0;
                    CameraAction::ApplyExposure {
                        asa: self.asa,
                        dial: self.dial,
                    }
                }
            }
            CameraEvent::ZoomToggled => {
                self.zoom = self.zoom.toggled();
                self.idle_elapsed_ms = 0;
                CameraAction::ApplyZoom(self.zoom)
            }
            _ => CameraAction::None,
        }
    }

    fn wake_from_sleep(&mut self) -> CameraAction {
        self.idle_elapsed_ms = 0;
        match self.card {
            CardStatus::Present => {
                self.state = CameraState::LiveView;
                CameraAction::WakeFromSleep {
                    asa: self.asa,
                    dial: self.dial,
                    zoom: self.zoom,
                }
            }
            CardStatus::Absent => {
                self.state = CameraState::NoCard;
                CameraAction::ShowNoCardWarning
            }
        }
    }

    fn enter_sleep(&mut self) -> CameraAction {
        self.state = CameraState::Sleep;
        self.idle_elapsed_ms = 0;
        CameraAction::EnterSleep
    }

    const fn start_live_view_action(&self) -> CameraAction {
        CameraAction::StartLiveView {
            asa: self.asa,
            dial: self.dial,
            zoom: self.zoom,
        }
    }
}
