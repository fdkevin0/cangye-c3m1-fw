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

/// Restrained retro-industrial 8-token RGB565 palette (`Industrial` theme).
pub mod industrial {
    /// Matte black HUD bar and screen ground (`#000000`).
    pub const MATTE_BLACK: u16 = 0x0000;
    /// Dark anodized slate fill for modal plates (`#101418`).
    pub const PANEL_SURFACE: u16 = 0x10A3;
    /// Precision 1-px divider, counter window, and battery shell (`#393C41`).
    pub const HAIRLINE: u16 = 0x39E8;
    /// Quiet micro-label gray for secondary captions (`#8B8D94`).
    pub const MUTED_LABEL: u16 = 0x8C72;
    /// Warm off-white primary readout ink (`#F6F2EE`).
    pub const INK_WHITE: u16 = 0xF79D;
    /// Sole bold accent: `4X` pill, capture pulse, lever accent, focus peaking (`#FF6918`).
    pub const SIGNAL_ORANGE: u16 = 0xFB43;
    /// Low-battery warning amber (`<= 3400 mV`, `#FFB220`).
    pub const WARN_AMBER: u16 = 0xFD84;
    /// Critical-battery and missing-card alert red (`<= 3250 mV`, `#EE3029`).
    pub const ALERT_RED: u16 = 0xE985;
}
