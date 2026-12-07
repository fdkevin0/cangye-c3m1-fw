//! Deterministic, hardware-free camera finite-state machine.

use crate::exposure::{Asa, ShutterDial};

/// Default inactivity timeout in `LiveView` and `NoCard` before sleep (60 s).
pub const DEFAULT_SLEEP_TIMEOUT_MS: u32 = 60_000;
/// Default inactivity timeout in `WaitAdvanceLever` before sleep (60 s).
pub const DEFAULT_LEVER_TIMEOUT_MS: u32 = 60_000;

/// SD-card insertion state reported by `PB7` (`SDOK`, active-low).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CardStatus {
    Present,
    Absent,
}

/// Digital viewfinder zoom mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ZoomMode {
    #[default]
    Normal1x,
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
    Boot,
    NoCard,
    LiveView,
    Capturing,
    WaitAdvanceLever,
    Sleep,
}

/// External events fed into [`CameraFsm::handle_event`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CameraEvent {
    BootComplete(CardStatus),
    CardInserted,
    CardRemoved,
    ShutterPressed,
    CaptureFinished,
    CaptureFailed,
    AdvanceLeverPulled,
    IsoPressed,
    ZoomToggled,
    DialChanged(ShutterDial),
    IdleTimeout,
    WakeTriggered,
}

/// Side-effect command returned by [`CameraFsm`] for the firmware shell to execute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CameraAction {
    None,
    ShowNoCardWarning,
    StartLiveView {
        asa: Asa,
        dial: ShutterDial,
        zoom: ZoomMode,
    },
    BeginCapture {
        asa: Asa,
        dial: ShutterDial,
    },
    PromptAdvanceLever,
    ShowCaptureError,
    ApplyExposure {
        asa: Asa,
        dial: ShutterDial,
    },
    ApplyZoom(ZoomMode),
    EnterSleep,
    WakeFromSleep {
        asa: Asa,
        dial: ShutterDial,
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
    /// Creates a state machine in [`CameraState::Boot`] with default 60 s timeouts.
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

    /// Creates a state machine with custom sleep and advance-lever idle timeouts.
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

    /// Returns the current [`CameraState`], [`Asa`], [`ShutterDial`], or [`ZoomMode`].
    #[must_use]
    pub const fn state(&self) -> CameraState {
        self.state
    }
    #[must_use]
    pub const fn asa(&self) -> Asa {
        self.asa
    }
    #[must_use]
    pub const fn dial(&self) -> ShutterDial {
        self.dial
    }
    #[must_use]
    pub const fn zoom(&self) -> ZoomMode {
        self.zoom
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
            self.transition(CameraState::Sleep, CameraAction::EnterSleep)
        } else {
            CameraAction::None
        }
    }

    /// Processes a single [`CameraEvent`] and returns the resulting [`CameraAction`].
    #[must_use]
    pub fn handle_event(&mut self, event: CameraEvent) -> CameraAction {
        use CameraAction as A;
        use CameraEvent as E;
        use CameraState as S;

        match (self.state, event) {
            (S::Boot, E::BootComplete(card)) => {
                self.card = card;
                if card == CardStatus::Present {
                    self.transition(S::LiveView, self.live_view())
                } else {
                    self.transition(S::NoCard, A::ShowNoCardWarning)
                }
            }
            (S::NoCard, E::CardInserted) => {
                self.card = CardStatus::Present;
                self.transition(S::LiveView, self.live_view())
            }
            (S::NoCard | S::LiveView | S::WaitAdvanceLever, E::IdleTimeout) => {
                self.transition(S::Sleep, A::EnterSleep)
            }
            (S::LiveView | S::WaitAdvanceLever, E::CardRemoved) => {
                self.card = CardStatus::Absent;
                self.transition(S::NoCard, A::ShowNoCardWarning)
            }
            (S::Capturing | S::Sleep, E::CardRemoved) => {
                self.card = CardStatus::Absent;
                A::None
            }
            (S::LiveView, E::ShutterPressed) => self.transition(
                S::Capturing,
                A::BeginCapture {
                    asa: self.asa,
                    dial: self.dial,
                },
            ),
            (S::LiveView, E::IsoPressed) => {
                self.asa = self.asa.next();
                self.transition(S::LiveView, self.apply_exposure())
            }
            (S::LiveView, E::DialChanged(dial)) if self.dial != dial => {
                self.dial = dial;
                self.transition(S::LiveView, self.apply_exposure())
            }
            (S::LiveView, E::ZoomToggled) => {
                self.zoom = self.zoom.toggled();
                self.transition(S::LiveView, A::ApplyZoom(self.zoom))
            }
            (S::Capturing, E::CaptureFinished) if self.card == CardStatus::Present => {
                self.transition(S::WaitAdvanceLever, A::PromptAdvanceLever)
            }
            (S::Capturing, E::CaptureFailed) if self.card == CardStatus::Present => {
                self.transition(S::LiveView, A::ShowCaptureError)
            }
            (S::Capturing, E::CaptureFinished | E::CaptureFailed) => {
                self.transition(S::NoCard, A::ShowNoCardWarning)
            }
            (S::WaitAdvanceLever, E::AdvanceLeverPulled) => {
                self.transition(S::LiveView, self.live_view())
            }
            (S::Sleep, E::CardInserted) => {
                self.card = CardStatus::Present;
                A::None
            }
            (S::Sleep, E::WakeTriggered | E::ShutterPressed | E::AdvanceLeverPulled) => {
                if self.card == CardStatus::Present {
                    let wake = A::WakeFromSleep {
                        asa: self.asa,
                        dial: self.dial,
                        zoom: self.zoom,
                    };
                    self.transition(S::LiveView, wake)
                } else {
                    self.transition(S::NoCard, A::ShowNoCardWarning)
                }
            }
            _ => A::None,
        }
    }

    fn transition(&mut self, state: CameraState, action: CameraAction) -> CameraAction {
        self.state = state;
        self.idle_elapsed_ms = 0;
        action
    }

    const fn live_view(&self) -> CameraAction {
        CameraAction::StartLiveView {
            asa: self.asa,
            dial: self.dial,
            zoom: self.zoom,
        }
    }

    const fn apply_exposure(&self) -> CameraAction {
        CameraAction::ApplyExposure {
            asa: self.asa,
            dial: self.dial,
        }
    }
}
