//! 4-bit anti-aliased proportional sans-serif typography and geometric primitives.
//!
//! Pure integer arithmetic with zero heap allocation and zero floating-point operations.
//! Glyph alpha bitmaps in `assets/aa_fonts.bin` were rasterized offline from Liberation Sans
//! (`LiberationSans-Regular.ttf` and `LiberationSans-Bold.ttf`, SIL OFL-1.1).

use crate::canvas::{Rgb565Canvas, ViewportRect};

/// Packed binary font table (`AAF1` magic + 3 directory entries + 7-byte glyphs + 4-bit bitmaps).
const AA_FONTS_BIN: &[u8] = include_bytes!("../assets/aa_fonts.bin");

/// Metadata for a single 4-bit anti-aliased proportional glyph in an [`AaFont`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AaGlyph {
    pub offset: u16,
    pub width: u8,
    pub height: u8,
    pub x_offset: i8,
    pub y_offset: i8,
    pub x_advance: u8,
}

/// Static 4-bit (16-level) anti-aliased proportional font table backed by `assets/aa_fonts.bin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AaFont {
    pub first_char: u8,
    pub last_char: u8,
    pub ascent: u8,
    pub descent: u8,
    glyphs_off: usize,
    bitmap_off: usize,
    bitmap_len: usize,
}

const fn u16_le(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([bytes[off], bytes[off + 1]])
}

impl AaFont {
    const fn from_pack(index: usize) -> Self {
        let b = AA_FONTS_BIN;
        assert!(b.len() >= 4 && b[0] == b'A' && b[1] == b'A' && b[2] == b'F' && b[3] == b'1');
        let dir = 4 + index * 10;
        assert!(dir + 10 <= b.len());
        let (first_char, last_char) = (b[dir], b[dir + 1]);
        assert!(last_char >= first_char);
        let glyphs_off = u16_le(b, dir + 4) as usize;
        let bitmap_off = u16_le(b, dir + 6) as usize;
        let bitmap_len = u16_le(b, dir + 8) as usize;
        assert!(glyphs_off + ((last_char - first_char) as usize + 1) * 7 <= b.len());
        assert!(bitmap_off + bitmap_len <= b.len());
        Self {
            first_char,
            last_char,
            ascent: b[dir + 2],
            descent: b[dir + 3],
            glyphs_off,
            bitmap_off,
            bitmap_len,
        }
    }

    /// Looks up the [`AaGlyph`] for `ch`, returning `None` if outside this font's ASCII range.
    #[must_use]
    pub fn glyph(&self, ch: char) -> Option<AaGlyph> {
        let code = ch.is_ascii().then_some(ch as u8)?;
        if code < self.first_char || code > self.last_char {
            return None;
        }
        let off = self.glyphs_off + usize::from(code - self.first_char) * 7;
        let rec = AA_FONTS_BIN.get(off..off + 7)?;
        Some(AaGlyph {
            offset: u16::from_le_bytes([rec[0], rec[1]]),
            width: rec[2],
            height: rec[3],
            x_offset: i8::from_ne_bytes([rec[4]]),
            y_offset: i8::from_ne_bytes([rec[5]]),
            x_advance: rec[6],
        })
    }

    /// Returns this font's packed 4-bit alpha bitmap slice.
    #[must_use]
    pub fn bitmap(&self) -> &'static [u8] {
        AA_FONTS_BIN
            .get(self.bitmap_off..self.bitmap_off + self.bitmap_len)
            .unwrap_or(&[])
    }
}

pub const SANS_11: AaFont = AaFont::from_pack(0);
pub const SANS_15: AaFont = AaFont::from_pack(1);
pub const SANS_22_BOLD: AaFont = AaFont::from_pack(2);

#[inline]
const fn blend_rgb565_scaled(bg: u16, fg: u16, alpha: u32, max: u32) -> u16 {
    if alpha == 0 {
        return bg;
    }
    if alpha >= max {
        return fg;
    }
    let (inv, half) = (max - alpha, max / 2);
    let r = (((bg >> 11) & 0x1F) as u32 * inv + ((fg >> 11) & 0x1F) as u32 * alpha + half) / max;
    let g = (((bg >> 5) & 0x3F) as u32 * inv + ((fg >> 5) & 0x3F) as u32 * alpha + half) / max;
    let b = ((bg & 0x1F) as u32 * inv + (fg & 0x1F) as u32 * alpha + half) / max;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "RGB565 channels fit in u16"
    )]
    {
        ((r << 11) | (g << 5) | b) as u16
    }
}

/// Blends RGB565 `fg` over `bg` using a 4-bit alpha (`0..=15`).
#[must_use]
#[inline]
pub const fn blend_rgb565(bg: u16, fg: u16, alpha4: u8) -> u16 {
    blend_rgb565_scaled(bg, fg, alpha4 as u32, 15)
}

/// Blends RGB565 `fg` over `bg` using an 8-bit alpha (`0..=255`).
#[must_use]
#[inline]
pub const fn blend_rgb565_u8(bg: u16, fg: u16, alpha: u8) -> u16 {
    blend_rgb565_scaled(bg, fg, alpha as u32, 255)
}

/// Measures the total horizontal advance width of `text` in pixels when rendered with `font`.
#[must_use]
pub fn measure_text_width(font: &AaFont, text: &str) -> u16 {
    text.chars().fold(0u16, |w, ch| {
        font.glyph(ch)
            .map_or(w, |g| w.saturating_add(u16::from(g.x_advance)))
    })
}

/// Renders an anti-aliased ASCII string with `font` at `(x, baseline_y)` over `bg`.
pub fn draw_text<C: Rgb565Canvas>(
    canvas: &mut C,
    font: &AaFont,
    x: i32,
    baseline_y: i32,
    text: &str,
    fg: u16,
    bg: u16,
) {
    let bitmap = font.bitmap();
    let mut pen_x = x;
    for ch in text.chars() {
        let Some(glyph) = font.glyph(ch) else {
            continue;
        };
        let gw = usize::from(glyph.width);
        let base_x = pen_x + i32::from(glyph.x_offset);
        let base_y = baseline_y + i32::from(glyph.y_offset);
        let start = usize::from(glyph.offset);

        for gy in 0..usize::from(glyph.height) {
            let Ok(py) = u16::try_from(base_y + i32::try_from(gy).unwrap_or(0)) else {
                continue;
            };
            for gx in 0..gw {
                let idx = gy * gw + gx;
                let Some(&packed) = bitmap.get(start + (idx >> 1)) else {
                    break;
                };
                let alpha4 = if (idx & 1) == 0 {
                    packed >> 4
                } else {
                    packed & 0x0F
                };
                if alpha4 != 0 {
                    if let Ok(px) = u16::try_from(base_x + i32::try_from(gx).unwrap_or(0)) {
                        canvas.draw_pixel(px, py, blend_rgb565(bg, fg, alpha4));
                    }
                }
            }
        }
        pen_x += i32::from(glyph.x_advance);
    }
}

/// Draws a filled anti-aliased circle centered at `(cx, cy)` with `radius` over `bg`.
pub fn fill_circle<C: Rgb565Canvas>(
    canvas: &mut C,
    cx: i32,
    cy: i32,
    radius: u16,
    fg: u16,
    bg: u16,
) {
    if radius == 0 {
        return;
    }
    let r = i32::from(radius);
    let r8_sq = (r * 8) * (r * 8);
    let inner_r_sq = if r > 1 { (r - 1) * (r - 1) } else { 0 };
    let outer_r_sq = (r + 1) * (r + 1);

    for dy in -(r + 1)..=(r + 1) {
        let Ok(py) = u16::try_from(cy + dy) else {
            continue;
        };
        let dy_sq = dy * dy;
        if dy_sq > outer_r_sq {
            continue;
        }
        let (mut solid_start, mut solid_end) = (None, 0i32);

        for dx in -(r + 1)..=(r + 1) {
            let d2 = dx * dx + dy_sq;
            if d2 > outer_r_sq {
                continue;
            }
            if r > 1 && d2 < inner_r_sq {
                solid_start.get_or_insert(cx + dx);
                solid_end = cx + dx;
                continue;
            }
            if let Some(sx) = solid_start.take() {
                draw_clipped_span(canvas, sx, solid_end, py, fg);
            }
            let (hits, _) = subpixel_ring_hits(dx * 8, dy * 8, [-3, -1, 1, 3], r8_sq, 0);
            let alpha4 = ratio_to_alpha4(hits, 16);
            if alpha4 > 0 {
                if let Ok(px) = u16::try_from(cx + dx) {
                    canvas.draw_pixel(px, py, blend_rgb565(bg, fg, alpha4));
                }
            }
        }
        if let Some(sx) = solid_start {
            draw_clipped_span(canvas, sx, solid_end, py, fg);
        }
    }
}

/// Fills an axis-aligned rounded rectangle with anti-aliased corners.
pub fn fill_rounded_rect<C: Rgb565Canvas>(
    canvas: &mut C,
    rect: ViewportRect,
    radius: u16,
    fg: u16,
    bg: Option<u16>,
) {
    if rect.w == 0 || rect.h == 0 {
        return;
    }
    let r = radius.min(rect.w / 2).min(rect.h / 2);
    if r == 0 {
        canvas.fill_rect(rect.x, rect.y, rect.w, rect.h, fg);
        return;
    }
    if rect.h > 2 * r {
        canvas.fill_rect(rect.x, rect.y + r, rect.w, rect.h - 2 * r, fg);
    }
    if rect.w > 2 * r {
        canvas.fill_rect(rect.x + r, rect.y, rect.w - 2 * r, r, fg);
        canvas.fill_rect(rect.x + r, rect.y + rect.h - r, rect.w - 2 * r, r, fg);
    }

    let r_i32 = i32::from(r);
    let r8_sq = (r_i32 * 8) * (r_i32 * 8);
    for qy in 0..r {
        for qx in 0..r {
            let (hits, _) = subpixel_ring_hits(
                (i32::from(qx) - r_i32) * 8,
                (i32::from(qy) - r_i32) * 8,
                [1, 3, 5, 7],
                r8_sq,
                0,
            );
            let color = match (hits, bg) {
                (0, _) => None,
                (16, _) => Some(fg),
                (_, Some(bg_col)) => Some(blend_rgb565(bg_col, fg, ratio_to_alpha4(hits, 16))),
                (_, None) => (hits >= 8).then_some(fg),
            };
            if let Some(c) = color {
                plot_four_corners(canvas, rect, qx, qy, c);
            }
        }
    }
}

/// Draws a 1-px rounded rectangle outline inside `rect` with anti-aliased corners.
pub fn stroke_rounded_rect<C: Rgb565Canvas>(
    canvas: &mut C,
    rect: ViewportRect,
    radius: u16,
    color: u16,
    inner_bg: u16,
    outer_bg: Option<u16>,
) {
    if rect.w == 0 || rect.h == 0 {
        return;
    }
    let r = radius.min(rect.w / 2).min(rect.h / 2);
    if r == 0 {
        crate::canvas::stroke_rect(canvas, rect.x, rect.y, rect.w, rect.h, color);
        return;
    }
    if rect.w > 2 * r {
        canvas.fill_rect(rect.x + r, rect.y, rect.w - 2 * r, 1, color);
        canvas.fill_rect(rect.x + r, rect.y + rect.h - 1, rect.w - 2 * r, 1, color);
    }
    if rect.h > 2 * r {
        canvas.fill_rect(rect.x, rect.y + r, 1, rect.h - 2 * r, color);
        canvas.fill_rect(rect.x + rect.w - 1, rect.y + r, 1, rect.h - 2 * r, color);
    }

    let r_i32 = i32::from(r);
    let r_out_sq = (r_i32 * 8) * (r_i32 * 8);
    let r_in_sq = ((r_i32 - 1) * 8) * ((r_i32 - 1) * 8);

    for qy in 0..r {
        for qx in 0..r {
            let (ring, inner) = subpixel_ring_hits(
                (i32::from(qx) - r_i32) * 8,
                (i32::from(qy) - r_i32) * 8,
                [1, 3, 5, 7],
                r_out_sq,
                r_in_sq,
            );
            if ring == 0 {
                continue;
            }
            let pixel = if ring == 16 {
                Some(color)
            } else if let Some(obg) = outer_bg {
                let bg_total = 16 - ring;
                let bg = blend_rgb565(inner_bg, obg, ratio_to_alpha4(bg_total - inner, bg_total));
                Some(blend_rgb565(bg, color, ratio_to_alpha4(ring, 16)))
            } else {
                let covered = ring + inner;
                (covered >= 8)
                    .then(|| blend_rgb565(inner_bg, color, ratio_to_alpha4(ring, covered)))
            };
            if let Some(c) = pixel {
                plot_four_corners(canvas, rect, qx, qy, c);
            }
        }
    }
}

#[inline]
fn draw_clipped_span<C: Rgb565Canvas>(
    canvas: &mut C,
    x_start: i32,
    x_end: i32,
    y: u16,
    color: u16,
) {
    if x_end < 0 || x_end < x_start {
        return;
    }
    let clamped = x_start.max(0);
    if let (Ok(sx), Ok(w)) = (u16::try_from(clamped), u16::try_from(x_end - clamped + 1)) {
        canvas.fill_rect(sx, y, w, 1, color);
    }
}

#[inline]
const fn ratio_to_alpha4(num: u8, den: u8) -> u8 {
    let (n, d) = (num as u16, den as u16);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "num <= den so result <= 15"
    )]
    {
        ((n * 15 + d / 2) / d) as u8
    }
}

#[inline]
fn subpixel_ring_hits(bx: i32, by: i32, sub: [i32; 4], r_out_sq: i32, r_in_sq: i32) -> (u8, u8) {
    let (mut ring, mut inner) = (0u8, 0u8);
    for sy in sub {
        let dy = by + sy;
        let dy_sq = dy * dy;
        for sx in sub {
            let dx = bx + sx;
            let d2 = dx * dx + dy_sq;
            if d2 < r_in_sq {
                inner += 1;
            } else if d2 <= r_out_sq {
                ring += 1;
            }
        }
    }
    (ring, inner)
}

#[inline]
fn plot_four_corners<C: Rgb565Canvas>(
    canvas: &mut C,
    rect: ViewportRect,
    qx: u16,
    qy: u16,
    color: u16,
) {
    let (xl, xr) = (rect.x + qx, rect.x + rect.w - 1 - qx);
    let (yt, yb) = (rect.y + qy, rect.y + rect.h - 1 - qy);
    canvas.draw_pixel(xl, yt, color);
    canvas.draw_pixel(xr, yt, color);
    canvas.draw_pixel(xl, yb, color);
    canvas.draw_pixel(xr, yb, color);
}
