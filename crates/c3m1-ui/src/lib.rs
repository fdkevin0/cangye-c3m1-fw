//! Hardware-independent `no_std` RGB565 UI renderers for the Cangye C3 Mark I (C3M1).

#![no_std]

pub mod aa_font;
mod canvas;
mod classic;
mod peaking;
mod rangefinder;
pub mod text;

use core::fmt;

use c3m1_core::{Asa, BatteryLevel, CameraState, DialOrientation, ShutterDial, ZoomMode};

pub use canvas::{
    Rgb565Canvas, SliceCanvas, ViewportRect, PIXEL_COUNT, SCREEN_HEIGHT, SCREEN_WIDTH,
};
pub use peaking::apply_focus_peaking_row;

/// RGB565 color palettes for both C3M1 UI themes.
pub mod palette {
    /// Official C3M1 production palette (`Classic` theme).
    pub mod classic {
        pub const BLACK: u16 = 0x0000;
        pub const GREEN: u16 = 0x07E0;
        pub const RED: u16 = 0xF800;
        pub const BANNER_RED: u16 = 0xF000;
        pub const WHITE: u16 = 0xFFFF;
    }

    /// Restrained rangefinder-inspired RGB565 palette (`Rangefinder` theme).
    pub mod rangefinder {
        pub const JET_BLACK: u16 = 0x0000;
        pub const CRIMSON: u16 = 0xE022;
        pub const PURE_WHITE: u16 = 0xFFFF;
        pub const SILVER: u16 = 0xAD55;
        pub const MUTED: u16 = 0x6B4D;
        pub const HAIRLINE: u16 = 0x2124;
        pub const PILL_BG: u16 = 0x1082;
        pub const PILL_BORDER: u16 = 0x39E7;
        pub const WARN_AMBER: u16 = 0xFD84;
    }
}

/// Selectable `320 x 240` landscape UI theme for the C3M1 display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UiTheme {
    #[default]
    Classic,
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
    pub state: CameraState,
    pub asa: Asa,
    pub dial: ShutterDial,
    pub dial_orientation: DialOrientation,
    pub zoom: ZoomMode,
    pub frame_count: u32,
    pub battery_mv: u16,
    pub battery_level: BatteryLevel,
    pub boot_step: u8,
    pub zoom_overlay_active: bool,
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
#[must_use]
pub const fn viewport_rect(theme: UiTheme) -> ViewportRect {
    let h = match theme {
        UiTheme::Classic => classic::VIEWPORT_HEIGHT,
        UiTheme::Rangefinder => rangefinder::VIEWPORT_HEIGHT,
    };
    ViewportRect::new(0, 0, SCREEN_WIDTH, h)
}

/// Renders a complete `320 x 240` screen from scratch for `theme` and `snap`.
pub fn render_screen<C: Rgb565Canvas>(canvas: &mut C, theme: UiTheme, snap: &UiSnapshot) {
    match theme {
        UiTheme::Classic => classic::render_screen(canvas, snap),
        UiTheme::Rangefinder => rangefinder::render_screen(canvas, snap),
    }
}

/// Renders the bottom HUD strip and transient/state overlays without clearing the live viewport.
pub fn render_hud_overlay<C: Rgb565Canvas>(canvas: &mut C, theme: UiTheme, snap: &UiSnapshot) {
    match theme {
        UiTheme::Classic => classic::render_hud_overlay(canvas, snap),
        UiTheme::Rangefinder => rangefinder::render_hud_overlay(canvas, snap),
    }
}
