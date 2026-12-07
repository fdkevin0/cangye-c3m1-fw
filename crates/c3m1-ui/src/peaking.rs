//! Pure-integer luminance gradient focus-peaking filter for RGB565 scanlines.

use crate::palette::rangefinder::CRIMSON;

/// Highlights high-contrast focus edges along one RGB565 scanline in [`CRIMSON`].
///
/// Uses a zero-allocation, integer-only BT.601 luminance 4-neighbor gradient estimator so
/// the same row filter runs both scanline-by-scanline on STM32F103 and on full frames in
/// the desktop simulator.
///
/// Border pixels (`col == 0` and `col == len - 1`) are copied unchanged. If the four slices
/// differ in length, processing stops at the shortest slice length without panicking.
/// When `threshold == 0`, only pixels with a non-zero luminance gradient are highlighted.
pub fn apply_focus_peaking_row(
    prev_row: &[u16],
    curr_row: &[u16],
    next_row: &[u16],
    out_row: &mut [u16],
    threshold: u16,
) {
    apply_focus_peaking_row_color(prev_row, curr_row, next_row, out_row, threshold, CRIMSON);
}

/// Highlights high-contrast focus edges along one RGB565 scanline using `highlight_color`.
///
/// Behaves identically to [`apply_focus_peaking_row`] while allowing callers to select
/// a custom RGB565 focus-peaking accent color.
pub fn apply_focus_peaking_row_color(
    prev_row: &[u16],
    curr_row: &[u16],
    next_row: &[u16],
    out_row: &mut [u16],
    threshold: u16,
    highlight_color: u16,
) {
    let len = prev_row
        .len()
        .min(curr_row.len())
        .min(next_row.len())
        .min(out_row.len());
    if len == 0 {
        return;
    }

    out_row[0] = curr_row[0];
    if len == 1 {
        return;
    }
    out_row[len - 1] = curr_row[len - 1];
    if len == 2 {
        return;
    }

    let min_grad = u16::max(threshold, 1);
    let mut luma_left = rgb565_luma(curr_row[0]);
    let mut luma_curr = rgb565_luma(curr_row[1]);

    for col in 1..(len - 1) {
        let luma_right = rgb565_luma(curr_row[col + 1]);
        let luma_up = rgb565_luma(prev_row[col]);
        let luma_down = rgb565_luma(next_row[col]);

        let gx = luma_curr
            .abs_diff(luma_left)
            .max(luma_curr.abs_diff(luma_right));
        let gy = luma_curr
            .abs_diff(luma_up)
            .max(luma_curr.abs_diff(luma_down));
        let gradient = gx + gy;

        out_row[col] = if gradient >= min_grad {
            highlight_color
        } else {
            curr_row[col]
        };

        luma_left = luma_curr;
        luma_curr = luma_right;
    }
}

/// Approximates BT.601 luminance (`0..=255`) from an RGB565 pixel using integer math only.
#[inline]
const fn rgb565_luma(pixel: u16) -> u16 {
    let r5 = (pixel >> 11) & 0x1F;
    let g6 = (pixel >> 5) & 0x3F;
    let b5 = pixel & 0x1F;

    let r8 = (r5 << 3) | (r5 >> 2);
    let g8 = (g6 << 2) | (g6 >> 4);
    let b8 = (b5 << 3) | (b5 >> 2);

    // 77/256 ~= 0.301, 150/256 ~= 0.586, 29/256 ~= 0.113; max = (255 * 256) >> 8 = 255.
    let weighted = 77 * (r8 as u32) + 150 * (g8 as u32) + 29 * (b8 as u32);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "weighted <= 255 * 256 so (weighted >> 8) <= 255, which fits in u16"
    )]
    {
        (weighted >> 8) as u16
    }
}
