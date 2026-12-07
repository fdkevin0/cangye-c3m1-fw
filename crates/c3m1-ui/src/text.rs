//! Clean-room `no_std` bitmap text rendering and stack formatting buffer.

use core::convert::Infallible;
use core::fmt;

use embedded_graphics::draw_target::DrawTarget;
use embedded_graphics::geometry::{OriginDimensions, Point, Size};
use embedded_graphics::image::ImageDrawable;
use embedded_graphics::mono_font::ascii::{FONT_10X20, FONT_6X12, FONT_8X13_BOLD, FONT_9X15_BOLD};
use embedded_graphics::mono_font::MonoFont;
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::primitives::Rectangle;
use embedded_graphics::Pixel;

use crate::canvas::{Rgb565Canvas, SCREEN_HEIGHT, SCREEN_WIDTH};

/// Built-in monospace ASCII bitmap fonts for Classic HUD and firmware diagnostic screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MonoFontId {
    Font6x12,
    Font8x13Bold,
    Font9x15Bold,
    Font10x20,
}

impl MonoFontId {
    const fn font(self) -> &'static MonoFont<'static> {
        match self {
            Self::Font6x12 => &FONT_6X12,
            Self::Font8x13Bold => &FONT_8X13_BOLD,
            Self::Font9x15Bold => &FONT_9X15_BOLD,
            Self::Font10x20 => &FONT_10X20,
        }
    }
}

/// Foreground, optional opaque background, font, and integer scale for [`draw_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextStyle {
    pub font: MonoFontId,
    pub fg: u16,
    pub bg: Option<u16>,
    pub scale: u16,
}

impl TextStyle {
    #[must_use]
    pub const fn new(font: MonoFontId, fg: u16, bg: Option<u16>) -> Self {
        Self::scaled(font, fg, bg, 1)
    }

    #[must_use]
    pub const fn scaled(font: MonoFontId, fg: u16, bg: Option<u16>, scale: u16) -> Self {
        Self {
            font,
            fg,
            bg,
            scale,
        }
    }
}

/// Renders an ASCII string at `(x, y)` using `style` (`bg: None` keeps unset pixels transparent).
pub fn draw_text<C: Rgb565Canvas>(canvas: &mut C, x: u16, y: u16, text: &str, style: TextStyle) {
    let font = style.font.font();
    let (gw, gh, sp) = (
        font.character_size.width,
        font.character_size.height,
        font.character_spacing,
    );
    let cols = font.image.size().width.checked_div(gw).unwrap_or(0);
    if gw == 0 || gh == 0 || cols == 0 || style.scale == 0 {
        return;
    }
    let scale_u16 = |v: u32| {
        u16::try_from(v)
            .ok()
            .and_then(|n| n.checked_mul(style.scale))
    };
    let (Some(advance), Some(scaled_w), Some(scaled_h)) =
        (scale_u16(gw + sp), scale_u16(gw), scale_u16(gh))
    else {
        return;
    };

    let mut cursor_x = x;
    for ch in text.chars() {
        let Ok(idx) = u32::try_from(font.glyph_mapping.index(ch)) else {
            continue;
        };
        let (Ok(sx), Ok(sy)) = (
            i32::try_from((idx % cols) * gw),
            i32::try_from((idx / cols) * gh),
        ) else {
            continue;
        };
        let mut target = GlyphTarget {
            canvas,
            origin_x: cursor_x,
            origin_y: y,
            style,
        };
        let _ = font.image.draw_sub_image(
            &mut target,
            &Rectangle::new(Point::new(sx, sy), font.character_size),
        );
        if let (Some(bg), Some(gap)) = (style.bg, scale_u16(sp).filter(|&w| w > 0)) {
            canvas.fill_rect(cursor_x.saturating_add(scaled_w), y, gap, scaled_h, bg);
        }
        cursor_x = cursor_x.saturating_add(advance);
    }
}

struct GlyphTarget<'a, C> {
    canvas: &'a mut C,
    origin_x: u16,
    origin_y: u16,
    style: TextStyle,
}

impl<C> OriginDimensions for GlyphTarget<'_, C> {
    fn size(&self) -> Size {
        Size::new(u32::from(SCREEN_WIDTH), u32::from(SCREEN_HEIGHT))
    }
}

impl<C: Rgb565Canvas> DrawTarget for GlyphTarget<'_, C> {
    type Color = BinaryColor;
    type Error = Infallible;

    fn draw_iter<I: IntoIterator<Item = Pixel<BinaryColor>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Infallible> {
        let s = self.style.scale;
        for Pixel(pt, bit) in pixels {
            let color = match bit {
                BinaryColor::On => Some(self.style.fg),
                BinaryColor::Off => self.style.bg,
            };
            let (Some(rgb565), Ok(gx), Ok(gy)) = (color, u16::try_from(pt.x), u16::try_from(pt.y))
            else {
                continue;
            };
            let (Some(px), Some(py)) = (
                gx.checked_mul(s).and_then(|d| self.origin_x.checked_add(d)),
                gy.checked_mul(s).and_then(|d| self.origin_y.checked_add(d)),
            ) else {
                continue;
            };
            if s == 1 {
                self.canvas.draw_pixel(px, py, rgb565);
            } else {
                self.canvas.fill_rect(px, py, s, s, rgb565);
            }
        }
        Ok(())
    }
}

/// Fixed-capacity stack string buffer for heap-free `core::fmt::Write` formatting.
#[derive(Clone)]
pub struct StackStr<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> Default for StackStr<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> fmt::Debug for StackStr<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl<const N: usize> StackStr<N> {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> fmt::Write for StackStr<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let copy = bytes.len().min(N.saturating_sub(self.len));
        self.buf[self.len..self.len + copy].copy_from_slice(&bytes[..copy]);
        self.len += copy;
        Ok(())
    }
}
