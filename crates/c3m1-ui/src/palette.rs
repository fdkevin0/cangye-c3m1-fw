//! RGB565 color palettes for both C3M1 UI themes.

/// Official C3M1 production palette (`Classic` theme).
pub mod classic {
    /// Pure black background (`#000000`).
    pub const BLACK: u16 = 0x0000;
    /// Saturated green used for boot POST lines and live HUD readouts (`#00FF00`).
    pub const GREEN: u16 = 0x07E0;
    /// Saturated red used for `NUM:` counter, `Ready...`, and lever prompt (`#FF0000`).
    pub const RED: u16 = 0xF800;
    /// Banner red fill for the `FBI WARNING` header box (`#F60000`).
    pub const BANNER_RED: u16 = 0xF000;
    /// Pure white used for warning text and transient zoom brackets (`#FFFFFF`).
    pub const WHITE: u16 = 0xFFFF;
}

/// Restrained rangefinder-inspired RGB565 palette (`Rangefinder` theme).
pub mod rangefinder {
    /// Pure jet black screen ground and HUD bar (`#000000`).
    pub const JET_BLACK: u16 = 0x0000;
    /// Crimson accent for boot badge, `4X` pill, capture dot, and focus peaking (`#E20613`).
    pub const CRIMSON: u16 = 0xE022;
    /// Pure white primary HUD values, boot mark, and rangefinder brackets (`#FFFFFF`).
    pub const PURE_WHITE: u16 = 0xFFFF;
    /// Quiet silver secondary telemetry: frame counter, battery percent, and subtitles (`#AEAEB2`).
    pub const SILVER: u16 = 0xAD55;
    /// Subtle muted label gray for `ISO` and `DNG` captions (`#6E6E73`).
    pub const MUTED: u16 = 0x6B4D;
    /// Ultra-fine 1-px divider hairline between viewport and instrument bar (`#242426`).
    pub const HAIRLINE: u16 = 0x2124;
    /// Matte charcoal fill for floating non-blocking pills (`#121214`).
    pub const PILL_BG: u16 = 0x1082;
    /// Refined titanium 1-px outline for floating pills (`#3A3A3C`).
    pub const PILL_BORDER: u16 = 0x39E7;
    /// Low-battery warning amber (`<= 3400 mV`, `#FFB220`).
    pub const WARN_AMBER: u16 = 0xFD84;
}
