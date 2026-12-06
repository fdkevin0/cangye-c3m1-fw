//! Procedural golden-hour architectural viewfinder and Bayer RAW scene synthesizer.
//!
//! Renders a cohesive, natural photographic street-architecture scene with warm raking
//! golden-hour side light, crisp geometric facade edges (ideal for focus-peaking preview),
//! hazy distant skyline depth, subtle 35mm vintage lens vignetting, and fine organic grain.

use c3m1_core::{Asa, ShutterDial, ZoomMode};
use c3m1_ui::{SCREEN_HEIGHT, SCREEN_WIDTH};

/// Full VGA sensor width in pixels (`640`).
pub const SENSOR_WIDTH: usize = 640;

/// Full VGA sensor height in pixels (`480`).
pub const SENSOR_HEIGHT: usize = 480;

/// Nominal shutter-dial position (`4` = `1/500 s`) paired with ISO 100 for neutral exposure.
const NOMINAL_DIAL_POS: u8 = 4;

/// Synthesizes a `320 x 240` RGB565 viewfinder image matching the active zoom and exposure.
///
/// In [`ZoomMode::Digital4x`], samples a centered 2.5x/4x magnification crop of the hero
/// architectural facade so focus-assist magnification is immediately legible.
#[must_use]
pub fn synthesize_viewfinder_rgb565(zoom: ZoomMode, asa: Asa, dial: ShutterDial) -> Vec<u16> {
    let w = usize::from(SCREEN_WIDTH);
    let h = usize::from(SCREEN_HEIGHT);
    let mut out = vec![0u16; w * h];
    let exposure_gain = exposure_scale(asa, dial);

    for py in 0..h {
        for px in 0..w {
            let (u, v) = map_viewfinder_uv(px, py, w, h, zoom);
            let rgb = sample_scene_rgb(u, v, px, py, exposure_gain);
            out[py * w + px] = rgb888_to_rgb565(rgb[0], rgb[1], rgb[2]);
        }
    }

    out
}

/// Synthesizes a `640 x 480` 8-bit `BGGR` Bayer RAW sensor frame from the same scene.
///
/// The returned buffer length is exactly `640 * 480 = 307_200` bytes (`600` sectors of 512 B).
#[must_use]
pub fn synthesize_bayer_vga(asa: Asa, dial: ShutterDial) -> Vec<u8> {
    let mut raw = vec![0u8; SENSOR_WIDTH * SENSOR_HEIGHT];
    let exposure_gain = exposure_scale(asa, dial);

    for py in 0..SENSOR_HEIGHT {
        let v = (as_f32(py) + 0.5) / as_f32(SENSOR_HEIGHT);
        for px in 0..SENSOR_WIDTH {
            let u = (as_f32(px) + 0.5) / as_f32(SENSOR_WIDTH);
            let rgb = sample_scene_rgb(u, v, px, py, exposure_gain);
            // Native OV7725 BGGR CFA mosaic:
            // row even: B G B G ...
            // row odd:  G R G R ...
            let sample = match (py & 1, px & 1) {
                (0, 0) => rgb[2],
                (1, 1) => rgb[0],
                _ => rgb[1],
            };
            raw[py * SENSOR_WIDTH + px] = sample;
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

    let r8 = (r5 << 3) | (r5 >> 2);
    let g8 = (g6 << 2) | (g6 >> 4);
    let b8 = (b5 << 3) | (b5 >> 2);
    [r8, g8, b8]
}

/// Packs 8-bit RGB channels into a single 16-bit RGB565 pixel.
#[must_use]
pub const fn rgb888_to_rgb565(r: u8, g: u8, b: u8) -> u16 {
    let r5 = (r as u16) >> 3;
    let g6 = (g as u16) >> 2;
    let b5 = (b as u16) >> 3;
    (r5 << 11) | (g6 << 5) | b5
}

fn map_viewfinder_uv(px: usize, py: usize, w: usize, h: usize, zoom: ZoomMode) -> (f32, f32) {
    let nx = (as_f32(px) + 0.5) / as_f32(w);
    let ny = (as_f32(py) + 0.5) / as_f32(h);
    match zoom {
        ZoomMode::Normal1x => (nx, ny),
        ZoomMode::Digital4x => {
            // Magnify the central architectural composition (0.35..0.85 horizontally, 0.20..0.70 vertically).
            let u = 0.34 + nx * 0.42;
            let v = 0.22 + ny * 0.42;
            (u, v)
        }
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
    // Keep interactive exposure changes visually responsive without blowing out to pure white.
    let ev = (iso_ev + dial_delta * 0.14).clamp(-0.75, 0.85);
    2.0_f32.powf(ev * 0.55)
}

fn sample_scene_rgb(u: f32, v: f32, px: usize, py: usize, exposure_gain: f32) -> [u8; 3] {
    let mut color = sample_sky(u, v);

    // Layer 1: Hazy distant city silhouette & low arch across the horizon (soft atmospheric depth).
    if let Some(distant) = sample_distant_skyline(u, v) {
        color = distant;
    }

    // Layer 2: Ground plaza & receding street perspective (y >= 0.73).
    if v >= 0.73 {
        color = sample_street_plaza(u, v);
    }

    // Layer 3: Left foreground modernist stone facade (x <= 0.29).
    if let Some(left_bldg) = sample_left_building(u, v) {
        color = left_bldg;
    }

    // Layer 4: Hero golden-hour stepped modernist tower & terrace (right-of-center).
    if let Some(hero) = sample_hero_building(u, v) {
        color = hero;
    }

    // Layer 5: Crisp iron streetlamp & overhead wire silhouette for rule-of-thirds focus edge.
    if let Some(lamp) = sample_streetlamp(u, v) {
        color = lamp;
    }

    // Apply subtle exposure scaling, warm filmic shoulder, gentle 35mm lens vignette, and fine grain.
    let vignette = compute_vignette(u, v);
    let grain = subtle_grain(px, py);

    let red = tone_map(color[0] * exposure_gain * vignette + grain);
    let green = tone_map(color[1] * exposure_gain * vignette + grain);
    let blue = tone_map(color[2] * exposure_gain * vignette + grain * 0.85);
    [red, green, blue]
}

fn sample_sky(u: f32, v: f32) -> [f32; 3] {
    let t = (v / 0.76).clamp(0.0, 1.0);
    // Deep twilight slate-blue -> muted rose-apricot -> warm amber horizon glow.
    let top = [0.14_f32, 0.21, 0.34];
    let mid = [0.54_f32, 0.39, 0.37];
    let horizon = [0.92_f32, 0.67, 0.44];

    let mut sky = if t < 0.55 {
        lerp_rgb(top, mid, t / 0.55)
    } else {
        lerp_rgb(mid, horizon, (t - 0.55) / 0.45)
    };

    // Soft low golden-hour sun glow off-center left-of-center (u=0.39, v=0.50).
    let dx = (u - 0.39) * 1.35;
    let dy = v - 0.52;
    let dist_sq = dx * dx + dy * dy;
    let halo = (-dist_sq * 9.5).exp();
    let core = (-dist_sq * 120.0).exp();
    sky[0] += halo * 0.28 + core * 0.35;
    sky[1] += halo * 0.20 + core * 0.30;
    sky[2] += halo * 0.08 + core * 0.18;

    // Delicate high-altitude cirrus bands catching warm light.
    let wave = ((u * 9.0 + v * 4.5).sin() * 0.5 + 0.5) * ((u * 21.0 - v * 12.0).cos() * 0.5 + 0.5);
    let cloud_band = (-((v - 0.28) * 11.0).powi(2)).exp() * wave;
    sky = lerp_rgb(sky, [0.93, 0.72, 0.55], cloud_band * 0.22);

    sky
}

fn sample_distant_skyline(u: f32, v: f32) -> Option<[f32; 3]> {
    if v >= 0.74 {
        return None;
    }

    // Soft atmospheric ridge/buildings in the middle gap (low contrast -> ignored by peaking).
    let ridge_y = if u < 0.35 {
        0.58
    } else if u < 0.41 {
        0.52
    } else if u < 0.47 {
        0.56
    } else if u < 0.54 {
        0.49
    } else {
        0.55
    };

    if v >= ridge_y {
        let haze = ((v - ridge_y) / (0.74 - ridge_y)).clamp(0.0, 1.0);
        let base = lerp_rgb([0.39, 0.31, 0.34], [0.58, 0.45, 0.41], haze * 0.75);
        return Some(base);
    }

    None
}

fn sample_street_plaza(u: f32, v: f32) -> [f32; 3] {
    let depth = ((v - 0.73) / 0.27).clamp(0.0, 1.0);
    // Slate stone plaza catching warm golden sky reflection near the center aisle.
    let center_sheen = (-((u - 0.42) * 3.8).powi(2)).exp() * (1.0 - depth * 0.45);
    let base = lerp_rgb([0.23, 0.21, 0.24], [0.12, 0.12, 0.15], depth);
    let mut col = lerp_rgb(base, [0.58, 0.42, 0.31], center_sheen * 0.45);

    // Converging perspective curb & stone expansion joints pointing toward vanishing point (0.41, 0.72).
    let ray = (u - 0.41) / (v - 0.70).max(0.02);
    if (ray + 1.15).abs() < 0.045 || (ray - 0.95).abs() < 0.045 {
        col = lerp_rgb(col, [0.46, 0.37, 0.31], 0.55);
    }

    // Subtle horizontal stone joint bands in perspective.
    let z = 1.0 / (depth + 0.18);
    if (z.fract()) < 0.045 {
        col = [col[0] * 0.78, col[1] * 0.78, col[2] * 0.80];
    }

    col
}

fn sample_left_building(u: f32, v: f32) -> Option<[f32; 3]> {
    // Stepped architectural wing on the left frame edge (u in 0.0..=0.285).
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

    // Side-lit return face on right strip (u in 0.255..0.285) catching golden sunlight!
    if u >= 0.255 {
        let rim = lerp_rgb([0.84, 0.63, 0.44], [0.58, 0.42, 0.32], (v - roof_y) * 0.9);
        // Subtle cornice shadow under parapet
        if (v - roof_y) < 0.016 {
            return Some([0.95, 0.78, 0.58]);
        }
        return Some(rim);
    }

    // Main shadowed brutalist concrete facade (cool deep indigo-charcoal with warm recessed windows).
    let grad = ((v - roof_y) / (0.78 - roof_y)).clamp(0.0, 1.0);
    let mut wall = lerp_rgb([0.16, 0.17, 0.22], [0.10, 0.11, 0.15], grad);

    // Crisp horizontal floor slab ledges
    if v > 0.28 && (((v - 0.28) * 10.5).fract() < 0.09) {
        wall = [0.24, 0.23, 0.27];
    }

    // Recessed architectural window grid with warm golden interior/sky reflections
    let col_idx = ((u - 0.03) / 0.068).floor();
    let col_f = ((u - 0.03) / 0.068).fract();
    let row_idx = ((v - 0.27) / 0.095).floor();
    let row_f = ((v - 0.27) / 0.095).fract();
    if u > 0.03
        && u < 0.235
        && v > 0.27
        && v < 0.71
        && col_f > 0.18
        && col_f < 0.76
        && row_f > 0.20
        && row_f < 0.74
    {
        // Alternate warm lit studio windows and sky-reflecting dark panes
        let lit = (as_i32(col_idx) + as_i32(row_idx) * 3) % 5 == 0;
        wall = if lit {
            lerp_rgb([0.88, 0.63, 0.35], [0.55, 0.36, 0.22], row_f)
        } else {
            lerp_rgb([0.28, 0.29, 0.35], [0.09, 0.10, 0.14], row_f)
        };
    }

    Some(wall)
}

fn sample_hero_building(u: f32, v: f32) -> Option<[f32; 3]> {
    // Iconic terraced modernist tower centered at u=0.52..0.90:
    // - Upper tower crown: u in 0.58..0.81, roof at y=0.14
    // - Sunlit western limestone facade: u in 0.52..0.72, roof at y=0.25 (or 0.14 in crown)
    // - Shadowed northern/right flank: u in 0.72..0.90, roof slopes gently down
    if u < 0.52 || u > 0.91 || v > 0.77 {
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

    // Crisp sunlit limestone western face (u in 0.52..0.72) — strong golden-hour raking light!
    if u < 0.72 {
        let height_t = ((v - roof_y) / (0.77 - roof_y)).clamp(0.0, 1.0);
        let mut stone = lerp_rgb([0.89, 0.73, 0.56], [0.64, 0.49, 0.39], height_t);

        // Crisp parapet highlight & shadow groove
        if (v - roof_y) < 0.014 {
            return Some([0.97, 0.85, 0.68]);
        }
        if (v - roof_y) < 0.026 {
            return Some([0.46, 0.34, 0.28]);
        }

        // Sharp dark vertical window bays + crisp mullions (creates authentic focus-peaking lines!)
        let bay_x = ((u - 0.545) / 0.042).fract();
        let bay_y = ((v - 0.20) / 0.095).fract();
        if u > 0.545 && u < 0.705 && v > roof_y + 0.04 && v < 0.71 {
            // Horizontal limestone belt courses
            if bay_y < 0.12 {
                stone = [0.94, 0.79, 0.62];
            } else if bay_x > 0.20 && bay_x < 0.74 && bay_y > 0.24 && bay_y < 0.82 {
                // Deep dark window reveal with thin warm glass mullion reflection
                let glass = lerp_rgb([0.11, 0.13, 0.19], [0.24, 0.23, 0.29], bay_y);
                stone = if (bay_x - 0.47).abs() < 0.055 {
                    [0.72, 0.58, 0.46]
                } else {
                    glass
                };
            }
        }

        // Ground-floor colonnade arches along y=0.67..0.77
        if v >= 0.67 {
            let arch_f = ((u - 0.53) / 0.062).fract();
            if arch_f > 0.24 && arch_f < 0.76 && v > 0.69 {
                stone = [0.13, 0.12, 0.16];
            }
        }

        return Some(stone);
    }

    // Crisp vertical corner edge at u = 0.72 separating sunlit face from cool shadowed flank!
    let height_t = ((v - roof_y) / (0.77 - roof_y)).clamp(0.0, 1.0);
    let mut shadow_wall = lerp_rgb([0.23, 0.25, 0.34], [0.13, 0.15, 0.21], height_t);

    // Shadowed side windows aligned cleanly to their bay grid with subtle warm interior glow.
    let bay_col = ((u - 0.735) / 0.048).floor();
    let bay_x = ((u - 0.735) / 0.048).fract();
    let bay_row = ((v - 0.20) / 0.095).floor();
    let bay_y = ((v - 0.20) / 0.095).fract();
    if u > 0.735
        && u < 0.895
        && v > roof_y + 0.04
        && v < 0.70
        && bay_x > 0.22
        && bay_x < 0.74
        && bay_y > 0.24
        && bay_y < 0.78
    {
        let warm_room = (as_i32(bay_col) + as_i32(bay_row) * 2).rem_euclid(5) == 1;
        shadow_wall = if warm_room {
            lerp_rgb([0.74, 0.52, 0.31], [0.48, 0.32, 0.20], bay_y)
        } else {
            [0.09, 0.11, 0.16]
        };
    }

    Some(shadow_wall)
}

fn sample_streetlamp(u: f32, v: f32) -> Option<[f32; 3]> {
    // Classic cast-iron streetlamp standing at u=0.455 in the sunlit plaza gap.
    let pole_x = 0.455_f32;
    let dx = (u - pole_x).abs();

    // Base plinth
    if (0.69..=0.81).contains(&v) && dx < 0.0085 {
        return Some([0.07, 0.07, 0.09]);
    }
    // Slender vertical post
    if (0.43..=0.70).contains(&v) && dx < 0.0038 {
        return Some([0.08, 0.08, 0.11]);
    }
    // Curved lantern arm extending left toward the sunlit street
    if (0.415..=0.432).contains(&v) && (0.422..=pole_x).contains(&u) {
        return Some([0.08, 0.08, 0.11]);
    }
    // Warm glowing lantern glass globe at (0.422, 0.438)
    let ldx = (u - 0.422) * 1.33;
    let ldy = v - 0.440;
    let r2 = ldx * ldx + ldy * ldy;
    if r2 < 0.000_11 {
        return Some([0.99, 0.89, 0.64]);
    }
    if r2 < 0.000_24 && ldy < 0.0 {
        return Some([0.09, 0.09, 0.12]);
    }

    None
}

fn compute_vignette(u: f32, v: f32) -> f32 {
    let cx = (u - 0.5) * 1.15;
    let cy = v - 0.48;
    let r2 = cx * cx + cy * cy;
    (1.0 - r2 * 0.42).clamp(0.74, 1.0)
}

fn subtle_grain(px: usize, py: usize) -> f32 {
    let x_u32 = u32::try_from(px).unwrap_or(0);
    let y_u32 = u32::try_from(py).unwrap_or(0);
    let seed = x_u32
        .wrapping_mul(374_761_393)
        .wrapping_add(y_u32.wrapping_mul(668_265_263));
    let mixed = (seed ^ (seed >> 13)).wrapping_mul(1_274_126_177);
    let byte = f32::from(((mixed ^ (mixed >> 16)) & 0xFF) as u8);
    // Tiny ±0.008 amplitude: eliminates 5-bit banding without triggering focus peaking on flat sky.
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
    // Gentle filmic highlight roll-off (Reinhard-inspired soft shoulder)
    let mapped = (clamped / (1.0 + clamped * 0.16)).clamp(0.0, 1.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "mapped is clamped to 0.0..=1.0 so mapped * 255.0 fits cleanly in u8"
    )]
    {
        (mapped * 255.0).round() as u8
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "pixel coordinates <= 640 fit well within exact f32 mantissa precision"
)]
const fn as_f32(v: usize) -> f32 {
    v as f32
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "building grid indices are small integers well within i32 range"
)]
const fn as_i32(v: f32) -> i32 {
    v as i32
}
