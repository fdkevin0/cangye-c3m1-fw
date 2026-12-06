//! Hardware-independent RGB565 canvas trait and slice/framebuffer implementations.

/// Landscape display width in pixels (`320 px`).
pub const SCREEN_WIDTH: u16 = 320;

/// Landscape display height in pixels (`240 px`).
pub const SCREEN_HEIGHT: u16 = 240;

/// Total pixel count of a full `320 x 240` RGB565 frame (`76_800` pixels).
pub const PIXEL_COUNT: usize = (SCREEN_WIDTH as usize) * (SCREEN_HEIGHT as usize);

/// Axis-aligned pixel rectangle describing the live camera viewfinder region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewportRect {
    /// Left edge in pixels.
    pub x: u16,
    /// Top edge in pixels.
    pub y: u16,
    /// Width in pixels.
    pub w: u16,
    /// Height in pixels.
    pub h: u16,
}

/// Immediate-mode RGB565 drawing sink usable on both STM32 FSMC LCDs and host buffers.
///
/// Implementations clip all writes against the `320 x 240` display bounds rather than panicking.
pub trait Rgb565Canvas {
    /// Fills the axis-aligned rectangle `(x, y, w, h)` with a solid RGB565 `color`.
    fn fill_rect(&mut self, x: u16, y: u16, w: u16, h: u16, color: u16);

    /// Writes a single RGB565 pixel at `(x, y)`. Out-of-bounds coordinates are ignored.
    fn draw_pixel(&mut self, x: u16, y: u16, color: u16);

    /// Blits a row-major RGB565 pixel slice into `(x, y, w, h)`.
    ///
    /// Stops early if `pixels` contains fewer than `w * h` elements.
    fn blit_rgb565(&mut self, x: u16, y: u16, w: u16, h: u16, pixels: &[u16]) {
        let width = usize::from(w);
        let height = usize::from(h);
        for row in 0..height {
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

/// Zero-allocation `no_std` canvas backed by a caller-owned `320 x 240` RGB565 pixel slice.
#[derive(Debug)]
pub struct SliceCanvas<'buf> {
    pixels: &'buf mut [u16],
}

impl<'buf> SliceCanvas<'buf> {
    /// Wraps a mutable slice of at least [`PIXEL_COUNT`] (`320 * 240`) RGB565 pixels.
    ///
    /// # Panics
    ///
    /// Panics if `pixels.len() < PIXEL_COUNT`. Use [`SliceCanvas::try_new`] for fallible setup.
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

    /// Wraps a mutable slice of at least [`PIXEL_COUNT`] RGB565 pixels, returning `None` if short.
    #[must_use]
    pub fn try_new(pixels: &'buf mut [u16]) -> Option<Self> {
        let slice = pixels.get_mut(..PIXEL_COUNT)?;
        Some(Self { pixels: slice })
    }

    /// Returns the underlying `320 * 240` row-major RGB565 pixel buffer.
    #[must_use]
    pub fn pixels(&self) -> &[u16] {
        self.pixels
    }

    /// Returns a mutable reference to the underlying `320 * 240` row-major RGB565 pixel buffer.
    #[must_use]
    pub fn pixels_mut(&mut self) -> &mut [u16] {
        self.pixels
    }

    /// Reads the RGB565 pixel at `(x, y)`, returning `None` when out of bounds.
    #[must_use]
    pub fn pixel(&self, x: u16, y: u16) -> Option<u16> {
        let idx = pixel_index(x, y)?;
        self.pixels.get(idx).copied()
    }

    /// Fills the entire `320 x 240` canvas with `color`.
    pub fn clear(&mut self, color: u16) {
        self.pixels.fill(color);
    }
}

impl Rgb565Canvas for SliceCanvas<'_> {
    fn fill_rect(&mut self, x: u16, y: u16, w: u16, h: u16, color: u16) {
        if w == 0 || h == 0 || x >= SCREEN_WIDTH || y >= SCREEN_HEIGHT {
            return;
        }
        let x_end = x.saturating_add(w).min(SCREEN_WIDTH);
        let y_end = y.saturating_add(h).min(SCREEN_HEIGHT);
        let x_start = usize::from(x);
        let x_stop = usize::from(x_end);
        let stride = usize::from(SCREEN_WIDTH);

        for py in usize::from(y)..usize::from(y_end) {
            let row_start = py * stride;
            self.pixels[row_start + x_start..row_start + x_stop].fill(color);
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
            let Some(src_row) = pixels.get(src_start..src_start + copy_w) else {
                // Fall back to partial trailing row when the caller passed a truncated slice.
                if let Some(partial) = pixels.get(src_start..) {
                    let dst_start = (usize::from(y) + row) * stride + dst_x;
                    let count = partial.len().min(copy_w);
                    self.pixels[dst_start..dst_start + count].copy_from_slice(&partial[..count]);
                }
                return;
            };
            let dst_start = (usize::from(y) + row) * stride + dst_x;
            self.pixels[dst_start..dst_start + copy_w].copy_from_slice(src_row);
        }
    }
}

/// Owned `320 x 240` RGB565 framebuffer (~153.6 KB) gated behind the `framebuffer` feature.
///
/// Embedded targets with tight RAM budgets should keep this feature disabled and render
/// directly to an LCD controller through [`Rgb565Canvas`] or a [`SliceCanvas`].
#[cfg(feature = "framebuffer")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Framebuffer {
    pixels: [u16; PIXEL_COUNT],
}

#[cfg(feature = "framebuffer")]
impl Default for Framebuffer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "framebuffer")]
impl Framebuffer {
    /// Creates a zero-initialized (pure black) `320 x 240` RGB565 framebuffer.
    #[expect(
        clippy::large_stack_arrays,
        reason = "opt-in desktop/test owned 320x240 framebuffer behind `framebuffer` feature; embedded callers use SliceCanvas or Rgb565Canvas"
    )]
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pixels: [0; PIXEL_COUNT],
        }
    }

    /// Returns the underlying `320 * 240` row-major RGB565 pixel array.
    #[must_use]
    pub fn pixels(&self) -> &[u16] {
        &self.pixels
    }

    /// Returns a mutable slice over the `320 * 240` row-major RGB565 pixel array.
    #[must_use]
    pub fn pixels_mut(&mut self) -> &mut [u16] {
        &mut self.pixels
    }

    /// Reads the RGB565 pixel at `(x, y)`, returning `None` when out of bounds.
    #[must_use]
    pub fn pixel(&self, x: u16, y: u16) -> Option<u16> {
        let idx = pixel_index(x, y)?;
        self.pixels.get(idx).copied()
    }

    /// Borrows this framebuffer as a [`SliceCanvas`].
    #[must_use]
    pub fn as_slice_canvas(&mut self) -> SliceCanvas<'_> {
        SliceCanvas::new(&mut self.pixels)
    }
}

#[cfg(feature = "framebuffer")]
impl Rgb565Canvas for Framebuffer {
    fn fill_rect(&mut self, x: u16, y: u16, w: u16, h: u16, color: u16) {
        self.as_slice_canvas().fill_rect(x, y, w, h, color);
    }

    fn draw_pixel(&mut self, x: u16, y: u16, color: u16) {
        self.as_slice_canvas().draw_pixel(x, y, color);
    }

    fn blit_rgb565(&mut self, x: u16, y: u16, w: u16, h: u16, pixels: &[u16]) {
        self.as_slice_canvas().blit_rgb565(x, y, w, h, pixels);
    }
}

#[inline]
fn pixel_index(x: u16, y: u16) -> Option<usize> {
    if x >= SCREEN_WIDTH || y >= SCREEN_HEIGHT {
        return None;
    }
    Some(usize::from(y) * usize::from(SCREEN_WIDTH) + usize::from(x))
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

    // Top-left
    canvas.fill_rect(x0, y0, horiz, 1, color);
    canvas.fill_rect(x0, y0, 1, vert, color);
    // Top-right
    canvas.fill_rect(x1 + 1 - horiz, y0, horiz, 1, color);
    canvas.fill_rect(x1, y0, 1, vert, color);
    // Bottom-left
    canvas.fill_rect(x0, y1, horiz, 1, color);
    canvas.fill_rect(x0, y1 + 1 - vert, 1, vert, color);
    // Bottom-right
    canvas.fill_rect(x1 + 1 - horiz, y1, horiz, 1, color);
    canvas.fill_rect(x1, y1 + 1 - vert, 1, vert, color);
}
