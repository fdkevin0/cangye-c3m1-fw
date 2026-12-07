//! Hardware-independent `no_std` RGB565 UI renderers for the Cangye C3 Mark I (C3M1).
//!
//! Provides two `320 x 240` landscape themes ([`UiTheme::Classic`] and [`UiTheme::Rangefinder`])
//! built over a zero-allocation [`Rgb565Canvas`] abstraction so identical rendering code runs
//! directly on the STM32F103 FSMC LCD bus and in the desktop simulator.

#![no_std]
#![warn(missing_docs)]

pub mod aa_font;
mod canvas;
mod classic;
pub mod palette;
mod peaking;
mod rangefinder;
mod text;

use core::fmt;

use c3m1_core::{Asa, BatteryLevel, CameraState, DialOrientation, ShutterDial, ZoomMode};

#[cfg(feature = "framebuffer")]
pub use canvas::Framebuffer;
pub use canvas::{
    Rgb565Canvas, SliceCanvas, ViewportRect, PIXEL_COUNT, SCREEN_HEIGHT, SCREEN_WIDTH,
};
pub use peaking::{apply_focus_peaking_row, apply_focus_peaking_row_color};

/// Selectable `320 x 240` landscape UI theme for the C3M1 display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UiTheme {
    /// Official C3M1 production look: pure black, green/red telemetry, `320 x 210` viewport.
    #[default]
    Classic,
    /// Restrained minimalist rangefinder aesthetic: jet black, 4-bit AA typography, crimson accent, `320 x 212` viewport.
    Rangefinder,
}

impl UiTheme {
    /// Switches between [`UiTheme::Classic`] and [`UiTheme::Rangefinder`].
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Classic => Self::Rangefinder,
            Self::Rangefinder => Self::Classic,
        }
    }

    /// Returns the human-readable theme label (`"Classic"` or `"Rangefinder"`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Rangefinder => "Rangefinder",
        }
    }
}

impl fmt::Display for UiTheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Immutable snapshot of camera telemetry rendered for a single display frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiSnapshot {
    /// Active camera operating state.
    pub state: CameraState,
    /// Current ISO/ASA sensitivity step.
    pub asa: Asa,
    /// Current 16-position shutter-speed dial reading.
    pub dial: ShutterDial,
    /// Physical top-plate silkscreen orientation of the shutter dial.
    pub dial_orientation: DialOrientation,
    /// Active digital viewfinder magnification mode.
    pub zoom: ZoomMode,
    /// Cumulative captured frame count shown in boot telemetry and the frame counter.
    pub frame_count: u32,
    /// Filtered battery voltage in millivolts.
    pub battery_mv: u16,
    /// Coarse battery health classification.
    pub battery_level: BatteryLevel,
    /// Boot animation/progress step (`0..=9` for `Classic` POST lines, `0..=15` for `Rangefinder` fade reveal).
    pub boot_step: u8,
    /// Whether the transient `1X`/`4X` zoom indicator overlay is visible over live view.
    pub zoom_overlay_active: bool,
    /// Whether focus-peaking edge highlight is enabled for live-view scanlines.
    pub focus_peaking: bool,
}

impl Default for UiSnapshot {
    fn default() -> Self {
        Self {
            state: CameraState::LiveView,
            asa: Asa::Iso100,
            dial: ShutterDial::default(),
            dial_orientation: DialOrientation::Normal,
            zoom: ZoomMode::Normal1x,
            frame_count: 0,
            battery_mv: 3820,
            battery_level: BatteryLevel::Normal,
            boot_step: 11,
            zoom_overlay_active: false,
            focus_peaking: false,
        }
    }
}

/// Returns the live camera viewfinder rectangle for `theme`.
///
/// - [`UiTheme::Classic`]: `320 x 210` (`y = 0..=209`)
/// - [`UiTheme::Rangefinder`]: `320 x 212` (`y = 0..=211`)
#[must_use]
pub const fn viewport_rect(theme: UiTheme) -> ViewportRect {
    match theme {
        UiTheme::Classic => ViewportRect {
            x: 0,
            y: 0,
            w: SCREEN_WIDTH,
            h: classic::VIEWPORT_HEIGHT,
        },
        UiTheme::Rangefinder => ViewportRect {
            x: 0,
            y: 0,
            w: SCREEN_WIDTH,
            h: rangefinder::VIEWPORT_HEIGHT,
        },
    }
}

/// Renders a complete `320 x 240` screen from scratch for `theme` and `snap`.
///
/// For live-view streaming without clearing camera pixels, blit camera data into
/// [`viewport_rect`] first and then invoke [`render_hud_overlay`].
pub fn render_screen<C: Rgb565Canvas>(canvas: &mut C, theme: UiTheme, snap: &UiSnapshot) {
    match theme {
        UiTheme::Classic => classic::render_screen(canvas, snap),
        UiTheme::Rangefinder => rangefinder::render_screen(canvas, snap),
    }
}

/// Renders the bottom HUD strip and transient/state overlays without clearing the live viewport.
///
/// Full-screen states ([`CameraState::Boot`], [`CameraState::NoCard`], and [`CameraState::Sleep`])
/// still paint the entire `320 x 240` canvas.
pub fn render_hud_overlay<C: Rgb565Canvas>(canvas: &mut C, theme: UiTheme, snap: &UiSnapshot) {
    match theme {
        UiTheme::Classic => classic::render_hud_overlay(canvas, snap),
        UiTheme::Rangefinder => rangefinder::render_hud_overlay(canvas, snap),
    }
}
