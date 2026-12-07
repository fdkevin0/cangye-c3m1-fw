//! Hardware-independent RGB565 canvas trait and slice-backed implementation.

pub const SCREEN_WIDTH: u16 = 320;
pub const SCREEN_HEIGHT: u16 = 240;
pub const PIXEL_COUNT: usize = (SCREEN_WIDTH as usize) * (SCREEN_HEIGHT as usize);

/// Axis-aligned pixel rectangle describing a UI or live-viewfinder region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewportRect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl ViewportRect {
    #[must_use]
    pub const fn new(x: u16, y: u16, w: u16, h: u16) -> Self {
        Self { x, y, w, h }
    }
}

/// Immediate-mode RGB565 drawing sink usable on STM32 FSMC LCDs and host buffers.
pub trait Rgb565Canvas {
    fn fill_rect(&mut self, x: u16, y: u16, w: u16, h: u16, color: u16);
    fn draw_pixel(&mut self, x: u16, y: u16, color: u16);

    fn blit_rgb565(&mut self, x: u16, y: u16, w: u16, h: u16, pixels: &[u16]) {
        let width = usize::from(w);
        for row in 0..usize::from(h) {
            let Some(row_start) = row.checked_mul(width) else {
                break;
            };
            let Some(py) = u16::try_from(row).ok().and_then(|r| y.checked_add(r)) else {
                break;
            };
            for col in 0..width {
                let Some(&color) = pixels.get(row_start + col) else {
                    return;
                };
                if let Some(px) = u16::try_from(col).ok().and_then(|c| x.checked_add(c)) {
                    self.draw_pixel(px, py, color);
                }
            }
        }
    }
}

/// Zero-allocation `no_std` canvas backed by a caller-owned `320 x 240` RGB565 slice.
#[derive(Debug)]
pub struct SliceCanvas<'buf> {
    pixels: &'buf mut [u16],
}

impl<'buf> SliceCanvas<'buf> {
    /// Wraps a mutable slice of at least [`PIXEL_COUNT`] (`320 * 240`) RGB565 pixels.
    ///
    /// # Panics
    ///
    /// Panics if `pixels.len() < PIXEL_COUNT`.
    #[must_use]
    pub fn new(pixels: &'buf mut [u16]) -> Self {
        assert!(
            pixels.len() >= PIXEL_COUNT,
            "slice canvas requires at least {PIXEL_COUNT} pixels, got {}",
            pixels.len()
        );
        Self {
            pixels: &mut pixels[..PIXEL_COUNT],
        }
    }

    /// Returns the underlying `320 * 240` row-major RGB565 pixel buffer.
    #[must_use]
    pub fn pixels(&self) -> &[u16] {
        self.pixels
    }

    /// Reads the RGB565 pixel at `(x, y)`, returning `None` when out of bounds.
    #[must_use]
    pub fn pixel(&self, x: u16, y: u16) -> Option<u16> {
        self.pixels.get(pixel_index(x, y)?).copied()
    }
}

impl Rgb565Canvas for SliceCanvas<'_> {
    fn fill_rect(&mut self, x: u16, y: u16, w: u16, h: u16, color: u16) {
        if w == 0 || h == 0 || x >= SCREEN_WIDTH || y >= SCREEN_HEIGHT {
            return;
        }
        let x0 = usize::from(x);
        let x1 = usize::from(x.saturating_add(w).min(SCREEN_WIDTH));
        let y1 = usize::from(y.saturating_add(h).min(SCREEN_HEIGHT));
        let stride = usize::from(SCREEN_WIDTH);

        for py in usize::from(y)..y1 {
            let row = py * stride;
            self.pixels[row + x0..row + x1].fill(color);
        }
    }

    fn draw_pixel(&mut self, x: u16, y: u16, color: u16) {
        if let Some(idx) = pixel_index(x, y) {
            self.pixels[idx] = color;
        }
    }

    fn blit_rgb565(&mut self, x: u16, y: u16, w: u16, h: u16, pixels: &[u16]) {
        if w == 0 || h == 0 || x >= SCREEN_WIDTH || y >= SCREEN_HEIGHT {
            return;
        }
        let src_w = usize::from(w);
        let copy_w = usize::from(x.saturating_add(w).min(SCREEN_WIDTH) - x);
        let copy_h = usize::from(y.saturating_add(h).min(SCREEN_HEIGHT) - y);
        let dst_x = usize::from(x);
        let stride = usize::from(SCREEN_WIDTH);

        for row in 0..copy_h {
            let src_start = row * src_w;
            let dst_start = (usize::from(y) + row) * stride + dst_x;
            let Some(src_row) = pixels.get(src_start..src_start + copy_w) else {
                if let Some(partial) = pixels.get(src_start..) {
                    let count = partial.len().min(copy_w);
                    self.pixels[dst_start..dst_start + count].copy_from_slice(&partial[..count]);
                }
                return;
            };
            self.pixels[dst_start..dst_start + copy_w].copy_from_slice(src_row);
        }
    }
}

#[inline]
fn pixel_index(x: u16, y: u16) -> Option<usize> {
    (x < SCREEN_WIDTH && y < SCREEN_HEIGHT)
        .then(|| usize::from(y) * usize::from(SCREEN_WIDTH) + usize::from(x))
}

/// Draws a 1-px hollow axis-aligned rectangle outline inside `(x, y, w, h)`.
pub(crate) fn stroke_rect<C: Rgb565Canvas>(
    canvas: &mut C,
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    color: u16,
) {
    if w == 0 || h == 0 {
        return;
    }
    canvas.fill_rect(x, y, w, 1, color);
    if h > 1 {
        canvas.fill_rect(x, y.saturating_add(h - 1), w, 1, color);
    }
    if h > 2 {
        canvas.fill_rect(x, y.saturating_add(1), 1, h - 2, color);
        if w > 1 {
            canvas.fill_rect(
                x.saturating_add(w - 1),
                y.saturating_add(1),
                1,
                h - 2,
                color,
            );
        }
    }
}

/// Draws four 1-px inward L-shaped corner brackets of length `tick` on `(x0, y0)..=(x1, y1)`.
pub(crate) fn draw_corner_ticks<C: Rgb565Canvas>(
    canvas: &mut C,
    x0: u16,
    y0: u16,
    x1: u16,
    y1: u16,
    tick: u16,
    color: u16,
) {
    if x1 < x0 || y1 < y0 || tick == 0 {
        return;
    }
    let horiz = tick.min(x1 - x0 + 1);
    let vert = tick.min(y1 - y0 + 1);

    for (hx, vx, y, vy) in [
        (x0, x0, y0, y0),
        (x1 + 1 - horiz, x1, y0, y0),
        (x0, x0, y1, y1 + 1 - vert),
        (x1 + 1 - horiz, x1, y1, y1 + 1 - vert),
    ] {
        canvas.fill_rect(hx, y, horiz, 1, color);
        canvas.fill_rect(vx, vy, 1, vert, color);
    }
}
