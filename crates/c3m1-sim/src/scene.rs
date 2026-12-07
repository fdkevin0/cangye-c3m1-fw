//! Procedural golden-hour architectural viewfinder and Bayer RAW scene synthesizer.

use c3m1_core::{Asa, ShutterDial, ZoomMode};
use c3m1_ui::{SCREEN_HEIGHT, SCREEN_WIDTH};

/// Full VGA sensor width in pixels (`640`).
pub const SENSOR_WIDTH: usize = 640;

/// Full VGA sensor height in pixels (`480`).
pub const SENSOR_HEIGHT: usize = 480;

const NOMINAL_DIAL_POS: u8 = 4; // 1/500 s paired with ISO 100 for neutral exposure

/// Synthesizes a `320 x 240` RGB565 viewfinder image matching the active zoom and exposure.
#[must_use]
pub fn synthesize_viewfinder_rgb565(zoom: ZoomMode, asa: Asa, dial: ShutterDial) -> Vec<u16> {
    let (w, h) = (usize::from(SCREEN_WIDTH), usize::from(SCREEN_HEIGHT));
    let mut out = vec![0u16; w * h];
    let gain = exposure_scale(asa, dial);

    for py in 0..h {
        for px in 0..w {
            let (u, v) = map_viewfinder_uv(px, py, w, h, zoom);
            let rgb = sample_scene_rgb(u, v, px, py, gain);
            out[py * w + px] = rgb888_to_rgb565(rgb[0], rgb[1], rgb[2]);
        }
    }
    out
}

/// Synthesizes a `640 x 480` 8-bit `BGGR` Bayer RAW sensor frame (`307_200` bytes).
#[must_use]
pub fn synthesize_bayer_vga(asa: Asa, dial: ShutterDial) -> Vec<u8> {
    let mut raw = vec![0u8; SENSOR_WIDTH * SENSOR_HEIGHT];
    let gain = exposure_scale(asa, dial);

    for py in 0..SENSOR_HEIGHT {
        let v = (as_f32(py) + 0.5) / as_f32(SENSOR_HEIGHT);
        for px in 0..SENSOR_WIDTH {
            let u = (as_f32(px) + 0.5) / as_f32(SENSOR_WIDTH);
            let rgb = sample_scene_rgb(u, v, px, py, gain);
            // OV7725 BGGR mosaic: even row B/G, odd row G/R.
            raw[py * SENSOR_WIDTH + px] = match (py & 1, px & 1) {
                (0, 0) => rgb[2],
                (1, 1) => rgb[0],
                _ => rgb[1],
            };
        }
    }
    raw
}

/// Converts a 16-bit RGB565 pixel to 8-bit `[R, G, B]`.
#[must_use]
pub const fn rgb565_to_rgb888(pixel: u16) -> [u8; 3] {
    let r5 = ((pixel >> 11) & 0x1F) as u8;
    let g6 = ((pixel >> 5) & 0x3F) as u8;
    let b5 = (pixel & 0x1F) as u8;
    [
        (r5 << 3) | (r5 >> 2),
        (g6 << 2) | (g6 >> 4),
        (b5 << 3) | (b5 >> 2),
    ]
}

/// Packs 8-bit RGB channels into a single 16-bit RGB565 pixel.
#[must_use]
pub const fn rgb888_to_rgb565(r: u8, g: u8, b: u8) -> u16 {
    (((r as u16) >> 3) << 11) | (((g as u16) >> 2) << 5) | ((b as u16) >> 3)
}

fn map_viewfinder_uv(px: usize, py: usize, w: usize, h: usize, zoom: ZoomMode) -> (f32, f32) {
    let nx = (as_f32(px) + 0.5) / as_f32(w);
    let ny = (as_f32(py) + 0.5) / as_f32(h);
    match zoom {
        ZoomMode::Normal1x => (nx, ny),
        ZoomMode::Digital4x => (0.34 + nx * 0.42, 0.22 + ny * 0.42),
    }
}

fn exposure_scale(asa: Asa, dial: ShutterDial) -> f32 {
    let iso_ev = match asa {
        Asa::Iso100 => 0.0_f32,
        Asa::Iso200 => 0.35_f32,
        Asa::Iso400 => 0.70_f32,
        Asa::Iso800 => 1.05_f32,
    };
    let dial_delta = f32::from(dial.position()) - f32::from(NOMINAL_DIAL_POS);
    let ev = (iso_ev + dial_delta * 0.14).clamp(-0.75, 0.85);
    2.0_f32.powf(ev * 0.55)
}

fn sample_scene_rgb(u: f32, v: f32, px: usize, py: usize, exposure_gain: f32) -> [u8; 3] {
    // Evaluate foreground-to-background so nearer occluders short-circuit.
    let color = sample_streetlamp(u, v)
        .or_else(|| sample_hero_building(u, v))
        .or_else(|| sample_left_building(u, v))
        .or_else(|| (v >= 0.73).then(|| sample_street_plaza(u, v)))
        .or_else(|| sample_distant_skyline(u, v))
        .unwrap_or_else(|| sample_sky(u, v));

    let vignette = compute_vignette(u, v);
    let grain = subtle_grain(px, py);
    [
        tone_map(color[0] * exposure_gain * vignette + grain),
        tone_map(color[1] * exposure_gain * vignette + grain),
        tone_map(color[2] * exposure_gain * vignette + grain * 0.85),
    ]
}

fn sample_sky(u: f32, v: f32) -> [f32; 3] {
    let t = (v / 0.76).clamp(0.0, 1.0);
    let (top, mid, horizon) = (
        [0.14_f32, 0.21, 0.34],
        [0.54_f32, 0.39, 0.37],
        [0.92_f32, 0.67, 0.44],
    );
    let mut sky = if t < 0.55 {
        lerp_rgb(top, mid, t / 0.55)
    } else {
        lerp_rgb(mid, horizon, (t - 0.55) / 0.45)
    };

    let (dx, dy) = ((u - 0.39) * 1.35, v - 0.52);
    let dist_sq = dx * dx + dy * dy;
    let halo = (-dist_sq * 9.5).exp();
    let core = (-dist_sq * 120.0).exp();
    sky[0] += halo * 0.28 + core * 0.35;
    sky[1] += halo * 0.20 + core * 0.30;
    sky[2] += halo * 0.08 + core * 0.18;

    let wave = ((u * 9.0 + v * 4.5).sin() * 0.5 + 0.5) * ((u * 21.0 - v * 12.0).cos() * 0.5 + 0.5);
    let cloud_band = (-((v - 0.28) * 11.0).powi(2)).exp() * wave;
    lerp_rgb(sky, [0.93, 0.72, 0.55], cloud_band * 0.22)
}

fn sample_distant_skyline(u: f32, v: f32) -> Option<[f32; 3]> {
    if v >= 0.74 {
        return None;
    }
    let ridge_y = [(0.35, 0.58), (0.41, 0.52), (0.47, 0.56), (0.54, 0.49)]
        .iter()
        .find_map(|&(edge, y)| (u < edge).then_some(y))
        .unwrap_or(0.55);

    (v >= ridge_y).then(|| {
        let haze = ((v - ridge_y) / (0.74 - ridge_y)).clamp(0.0, 1.0);
        lerp_rgb([0.39, 0.31, 0.34], [0.58, 0.45, 0.41], haze * 0.75)
    })
}

fn sample_street_plaza(u: f32, v: f32) -> [f32; 3] {
    let depth = ((v - 0.73) / 0.27).clamp(0.0, 1.0);
    let center_sheen = (-((u - 0.42) * 3.8).powi(2)).exp() * (1.0 - depth * 0.45);
    let base = lerp_rgb([0.23, 0.21, 0.24], [0.12, 0.12, 0.15], depth);
    let mut col = lerp_rgb(base, [0.58, 0.42, 0.31], center_sheen * 0.45);

    let ray = (u - 0.41) / (v - 0.70).max(0.02);
    if (ray + 1.15).abs() < 0.045 || (ray - 0.95).abs() < 0.045 {
        col = lerp_rgb(col, [0.46, 0.37, 0.31], 0.55);
    }

    let z = 1.0 / (depth + 0.18);
    if z.fract() < 0.045 {
        col = [col[0] * 0.78, col[1] * 0.78, col[2] * 0.80];
    }
    col
}

fn sample_left_building(u: f32, v: f32) -> Option<[f32; 3]> {
    let roof_y = if u < 0.16 {
        0.13 + u * 0.12
    } else if u < 0.255 {
        0.22 + (u - 0.16) * 0.18
    } else if u < 0.285 {
        0.24 + (u - 0.255) * 0.18
    } else {
        return None;
    };
    if v < roof_y || v > 0.78 {
        return None;
    }

    // Sunlit right return strip catching golden raking light.
    if u >= 0.255 {
        if (v - roof_y) < 0.016 {
            return Some([0.95, 0.78, 0.58]);
        }
        return Some(lerp_rgb(
            [0.84, 0.63, 0.44],
            [0.58, 0.42, 0.32],
            (v - roof_y) * 0.9,
        ));
    }

    let grad = ((v - roof_y) / (0.78 - roof_y)).clamp(0.0, 1.0);
    let mut wall = lerp_rgb([0.16, 0.17, 0.22], [0.10, 0.11, 0.15], grad);
    if v > 0.28 && (((v - 0.28) * 10.5).fract() < 0.09) {
        wall = [0.24, 0.23, 0.27];
    }

    let (col_idx, col_f) = grid(u, 0.03, 0.068);
    let (row_idx, row_f) = grid(v, 0.27, 0.095);
    if inside(u, 0.03, 0.235)
        && inside(v, 0.27, 0.71)
        && inside(col_f, 0.18, 0.76)
        && inside(row_f, 0.20, 0.74)
    {
        wall = if (col_idx + row_idx * 3) % 5 == 0 {
            lerp_rgb([0.88, 0.63, 0.35], [0.55, 0.36, 0.22], row_f)
        } else {
            lerp_rgb([0.28, 0.29, 0.35], [0.09, 0.10, 0.14], row_f)
        };
    }
    Some(wall)
}

fn sample_hero_building(u: f32, v: f32) -> Option<[f32; 3]> {
    if !(0.52..=0.91).contains(&u) || v > 0.77 {
        return None;
    }
    let roof_y = if (0.59..=0.79).contains(&u) {
        0.15
    } else if u < 0.59 {
        0.27
    } else {
        0.25 + (u - 0.79) * 0.12
    };
    if v < roof_y {
        return None;
    }
    let height_t = ((v - roof_y) / (0.77 - roof_y)).clamp(0.0, 1.0);

    // Sunlit limestone western facade (`u < 0.72`) vs cool shadowed right flank.
    if u < 0.72 {
        if (v - roof_y) < 0.014 {
            return Some([0.97, 0.85, 0.68]);
        }
        if (v - roof_y) < 0.026 {
            return Some([0.46, 0.34, 0.28]);
        }

        let mut stone = lerp_rgb([0.89, 0.73, 0.56], [0.64, 0.49, 0.39], height_t);
        let (_, bay_x) = grid(u, 0.545, 0.042);
        let (_, bay_y) = grid(v, 0.20, 0.095);
        if inside(u, 0.545, 0.705) && inside(v, roof_y + 0.04, 0.71) {
            if bay_y < 0.12 {
                stone = [0.94, 0.79, 0.62];
            } else if inside(bay_x, 0.20, 0.74) && inside(bay_y, 0.24, 0.82) {
                let glass = lerp_rgb([0.11, 0.13, 0.19], [0.24, 0.23, 0.29], bay_y);
                stone = if (bay_x - 0.47).abs() < 0.055 {
                    [0.72, 0.58, 0.46]
                } else {
                    glass
                };
            }
        }
        if v > 0.69 && inside(grid(u, 0.53, 0.062).1, 0.24, 0.76) {
            stone = [0.13, 0.12, 0.16];
        }
        return Some(stone);
    }

    let mut shadow_wall = lerp_rgb([0.23, 0.25, 0.34], [0.13, 0.15, 0.21], height_t);
    let (bay_col, bay_x) = grid(u, 0.735, 0.048);
    let (bay_row, bay_y) = grid(v, 0.20, 0.095);
    if inside(u, 0.735, 0.895)
        && inside(v, roof_y + 0.04, 0.70)
        && inside(bay_x, 0.22, 0.74)
        && inside(bay_y, 0.24, 0.78)
    {
        shadow_wall = if (bay_col + bay_row * 2).rem_euclid(5) == 1 {
            lerp_rgb([0.74, 0.52, 0.31], [0.48, 0.32, 0.20], bay_y)
        } else {
            [0.09, 0.11, 0.16]
        };
    }
    Some(shadow_wall)
}

fn sample_streetlamp(u: f32, v: f32) -> Option<[f32; 3]> {
    let pole_x = 0.455_f32;
    let dx = (u - pole_x).abs();
    if (0.69..=0.81).contains(&v) && dx < 0.0085 {
        return Some([0.07, 0.07, 0.09]);
    }
    if (0.43..=0.70).contains(&v) && dx < 0.0038 {
        return Some([0.08, 0.08, 0.11]);
    }
    if (0.415..=0.432).contains(&v) && (0.422..=pole_x).contains(&u) {
        return Some([0.08, 0.08, 0.11]);
    }
    let (ldx, ldy) = ((u - 0.422) * 1.33, v - 0.440);
    let r2 = ldx * ldx + ldy * ldy;
    if r2 < 0.000_11 {
        return Some([0.99, 0.89, 0.64]);
    }
    (r2 < 0.000_24 && ldy < 0.0).then_some([0.09, 0.09, 0.12])
}

fn compute_vignette(u: f32, v: f32) -> f32 {
    let (cx, cy) = ((u - 0.5) * 1.15, v - 0.48);
    (1.0 - (cx * cx + cy * cy) * 0.42).clamp(0.74, 1.0)
}

fn subtle_grain(px: usize, py: usize) -> f32 {
    let seed = u32::try_from(px)
        .unwrap_or(0)
        .wrapping_mul(374_761_393)
        .wrapping_add(u32::try_from(py).unwrap_or(0).wrapping_mul(668_265_263));
    let mixed = (seed ^ (seed >> 13)).wrapping_mul(1_274_126_177);
    let byte = f32::from(((mixed ^ (mixed >> 16)) & 0xFF) as u8);
    (byte / 255.0 - 0.5) * 0.016
}

fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn tone_map(linear: f32) -> u8 {
    let clamped = linear.max(0.0);
    let mapped = (clamped / (1.0 + clamped * 0.16)).clamp(0.0, 1.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped 0..=1"
    )]
    {
        (mapped * 255.0).round() as u8
    }
}

fn grid(x: f32, origin: f32, step: f32) -> (i32, f32) {
    let g = (x - origin) / step;
    #[expect(clippy::cast_possible_truncation, reason = "grid indices fit in i32")]
    (g.floor() as i32, g.fract())
}

fn inside(x: f32, lo: f32, hi: f32) -> bool {
    x > lo && x < hi
}

#[expect(clippy::cast_precision_loss, reason = "coords <= 640 fit in f32")]
const fn as_f32(v: usize) -> f32 {
    v as f32
}
