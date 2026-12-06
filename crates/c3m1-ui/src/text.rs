//! Clean-room `no_std` bitmap text rendering backed by `embedded-graphics` ASCII fonts.

use core::convert::Infallible;
use core::fmt;

use embedded_graphics::draw_target::DrawTarget;
use embedded_graphics::geometry::{OriginDimensions, Point, Size};
use embedded_graphics::image::ImageDrawable;
use embedded_graphics::mono_font::MonoFont;
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::primitives::Rectangle;
use embedded_graphics::Pixel;

use crate::canvas::{Rgb565Canvas, SCREEN_HEIGHT, SCREEN_WIDTH};

/// Integer bitmap glyph scaling factor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextScale {
    /// Native 1x glyph pixels.
    X1,
    /// Crisp 2x integer-scaled glyph pixels for headings and wordmarks.
    X2,
}

impl TextScale {
    const fn factor(self) -> u16 {
        match self {
            Self::X1 => 1,
            Self::X2 => 2,
        }
    }
}

/// Renders an ASCII string using a clean-room `embedded-graphics` [`MonoFont`].
///
/// When `bg` is `None`, unset glyph pixels are left untouched (transparent overlay).
/// When `bg` is `Some(color)`, every glyph cell and inter-character gap is filled opaquely.
#[expect(
    clippy::too_many_arguments,
    reason = "private internal glyph renderer keeps all draw parameters explicit without a builder"
)]
pub(crate) fn draw_text<C: Rgb565Canvas>(
    canvas: &mut C,
    font: &MonoFont<'_>,
    x: u16,
    y: u16,
    text: &str,
    fg: u16,
    bg: Option<u16>,
    scale: TextScale,
) {
    let glyph_w = font.character_size.width;
    let glyph_h = font.character_size.height;
    let spacing = font.character_spacing;
    if glyph_w == 0 || glyph_h == 0 {
        return;
    }

    let glyphs_per_row = font.image.size().width / glyph_w;
    if glyphs_per_row == 0 {
        return;
    }

    let scale_px = scale.factor();
    let Some(cell_advance) = u16::try_from(glyph_w + spacing)
        .ok()
        .and_then(|width| width.checked_mul(scale_px))
    else {
        return;
    };
    let Some(scaled_w) = u16::try_from(glyph_w)
        .ok()
        .and_then(|width| width.checked_mul(scale_px))
    else {
        return;
    };
    let Some(scaled_h) = u16::try_from(glyph_h)
        .ok()
        .and_then(|height| height.checked_mul(scale_px))
    else {
        return;
    };

    let mut cursor_x = x;
    for ch in text.chars() {
        let Ok(glyph_idx) = u32::try_from(font.glyph_mapping.index(ch)) else {
            continue;
        };
        let glyph_col = glyph_idx % glyphs_per_row;
        let glyph_row = glyph_idx / glyphs_per_row;
        let Ok(src_x) = i32::try_from(glyph_col * glyph_w) else {
            continue;
        };
        let Ok(src_y) = i32::try_from(glyph_row * glyph_h) else {
            continue;
        };

        let glyph_area = Rectangle::new(Point::new(src_x, src_y), font.character_size);
        let mut target = GlyphTarget {
            canvas,
            origin_x: cursor_x,
            origin_y: y,
            fg,
            bg,
            scale: scale_px,
        };
        let _ = font.image.draw_sub_image(&mut target, &glyph_area);

        if let Some(bg_color) = bg {
            if let Some(gap_w) = u16::try_from(spacing)
                .ok()
                .and_then(|width| width.checked_mul(scale_px))
            {
                if gap_w > 0 {
                    canvas.fill_rect(
                        cursor_x.saturating_add(scaled_w),
                        y,
                        gap_w,
                        scaled_h,
                        bg_color,
                    );
                }
            }
        }

        cursor_x = cursor_x.saturating_add(cell_advance);
    }
}

/// Private `embedded-graphics` [`DrawTarget`] adapter that projects a single monochrome glyph
/// onto an [`Rgb565Canvas`] with optional 2x integer scaling.
struct GlyphTarget<'a, C> {
    canvas: &'a mut C,
    origin_x: u16,
    origin_y: u16,
    fg: u16,
    bg: Option<u16>,
    scale: u16,
}

impl<C> OriginDimensions for GlyphTarget<'_, C> {
    fn size(&self) -> Size {
        Size::new(u32::from(SCREEN_WIDTH), u32::from(SCREEN_HEIGHT))
    }
}

impl<C: Rgb565Canvas> DrawTarget for GlyphTarget<'_, C> {
    type Color = BinaryColor;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(point, color) in pixels {
            if let (Ok(gx), Ok(gy)) = (u16::try_from(point.x), u16::try_from(point.y)) {
                self.paint_glyph_pixel(gx, gy, color);
            }
        }
        Ok(())
    }

    fn fill_contiguous<I>(&mut self, area: &Rectangle, colors: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Self::Color>,
    {
        let Ok(width) = u16::try_from(area.size.width) else {
            return Ok(());
        };
        if width == 0 {
            return Ok(());
        }
        let Ok(base_x) = u16::try_from(area.top_left.x) else {
            return Ok(());
        };
        let Ok(base_y) = u16::try_from(area.top_left.y) else {
            return Ok(());
        };

        let mut col: u16 = 0;
        let mut row: u16 = 0;
        for color in colors {
            self.paint_glyph_pixel(
                base_x.saturating_add(col),
                base_y.saturating_add(row),
                color,
            );
            col += 1;
            if col == width {
                col = 0;
                row = row.saturating_add(1);
            }
        }
        Ok(())
    }
}

impl<C: Rgb565Canvas> GlyphTarget<'_, C> {
    #[inline]
    fn paint_glyph_pixel(&mut self, gx: u16, gy: u16, bit: BinaryColor) {
        let color = match bit {
            BinaryColor::On => Some(self.fg),
            BinaryColor::Off => self.bg,
        };
        let Some(rgb565) = color else {
            return;
        };
        let Some(px) = gx
            .checked_mul(self.scale)
            .and_then(|dx| self.origin_x.checked_add(dx))
        else {
            return;
        };
        let Some(py) = gy
            .checked_mul(self.scale)
            .and_then(|dy| self.origin_y.checked_add(dy))
        else {
            return;
        };

        if self.scale == 1 {
            self.canvas.draw_pixel(px, py, rgb565);
        } else {
            self.canvas
                .fill_rect(px, py, self.scale, self.scale, rgb565);
        }
    }
}

/// Fixed-capacity stack string buffer for heap-free `core::fmt::Write` formatting.
pub(crate) struct StackStr<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackStr<N> {
    /// Creates an empty stack buffer.
    pub(crate) const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    /// Returns the formatted UTF-8 contents.
    pub(crate) fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> fmt::Write for StackStr<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let remaining = N.saturating_sub(self.len);
        let copy_len = bytes.len().min(remaining);
        self.buf[self.len..self.len + copy_len].copy_from_slice(&bytes[..copy_len]);
        self.len += copy_len;
        Ok(())
    }
}
