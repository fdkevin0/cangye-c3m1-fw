# Dual-Theme UI Design & Rendered Screenshots

`crates/c3m1-ui` is a zero-allocation `#![no_std]` RGB565 UI engine shared identically by the STM32F103 firmware (streaming directly over 8-bit 8080 FSMC via `Rgb565Canvas`) and the desktop simulator (`crates/c3m1-sim`). Both themes target the verified **`320×240` Landscape (`MADCTL = 0xA0`)** orientation of the C3M1's 2.0" `ST7789` IPS display.

![Classic vs Rangefinder live-view comparison](assets/ui/theme-comparison.png)

## Theme Comparison

| Aspect | `Classic` (Theme 1) | `Rangefinder` (Theme 2) |
|---|---|---|
| **Design intent** | Pixel-accurate clean-room recreation of the official C3M1 production layout | Restrained rangefinder minimalism with pure-integer 4-bit anti-aliased proportional typography |
| **Live viewport** | `320×210` (`y = 0..=209`) | `320×212` (`y = 0..=211`, +2 px unobstructed viewfinder, zero top bar) |
| **Bottom HUD** | `30 px` solid black bar (`ASA:`, `SS:`, `[XX]` raw BCD hex, `X.XXV`) | `1 px` hairline (`y = 212`) + `27 px` jet-black bar (`1/500`, `ISO 100`, `DNG`/`RAW`, `4X`, `0042`, proportional battery + `SoC%`) |
| **Typography** | Fixed-width bitmap fonts (`FONT_8X13_BOLD`, `FONT_9X15_BOLD`, `FONT_10X20`) | 4-bit (16-level) anti-aliased proportional Liberation Sans (`SANS_11`, `SANS_15`, `SANS_22_BOLD`, `12.01 KiB` packed `assets/aa_fonts.bin`, zero float) |
| **Color philosophy** | Pure black + saturated green telemetry + red status/alerts | Pure jet black + crisp white/silver hierarchy + **single** `CRIMSON` (`#E20613`) accent |
| **Zoom cue (`1X`↔`4X`)** | 300 ms transient white hollow frame + `4X`/`1X` text | 300 ms transient 12-px optical rangefinder corner L-brackets (`CRIMSON` for `4X`, `PURE_WHITE` for `1X`) + rounded crimson `4X` pill |
| **Focus peaking** | Supported (highlights high-contrast edges in `CRIMSON`) | Native `CRIMSON` luminance-gradient edge overlay (`apply_focus_peaking_row`) |
| **Capturing state** | Transparent red `Ready...` over frozen frame | `y = 212` hairline pulses `CRIMSON` + anti-aliased crimson dot + `RAW` in bottom bar |
| **Advance lever state** | Transparent red `Ready...` + `Push Film Advance Lever` | Floating matte charcoal capsule (`● Advance film lever`) with transparent corners over the frozen frame |
| **Missing SD card** | Iconic red `FBI WARNING` banner + `NO_SD_CARD` (non-blocking) | Pure jet-black screen with anti-aliased white SD outline + crimson dot, active battery cluster, and auto-recovery on insert |
| **Boot screen** | `C3M1_OpenFW` header + 9-line green POST log + red `NUM:` counter | Smooth 16-frame (`~40 ms/frame`) crimson `C3` emblem fade-in + wide-tracked silver `C 3   M A R K   I` subtitle -> hold -> settle |

## Theme 1: `Classic`

Clean-room reproduction of the shipped C3M1 UI geometry and typography (`FONT_8X13_BOLD`, `FONT_9X15_BOLD`, `FONT_10X20`), paired with structural firmware fixes (all 16 shutter dial detents populated, periodic `VREFINT`-compensated battery refresh, non-blocking `NoCard` and `WaitAdvanceLever` states).

| Boot / POST | Live View (`320×210` viewport) |
|---|---|
| ![Classic Boot screen](assets/ui/classic-boot.png) | ![Classic Live View screen](assets/ui/classic-live.png) |
| `C3M1_OpenFW` header, 9 sequential POST lines, red `NUM:42` counter | `ASA:100`, `SS:500`, raw BCD `[04]`, live battery `3.82V` |

| `4X` Digital Zoom | Wait Advance Lever |
|---|---|
| ![Classic 4X Zoom screen](assets/ui/classic-zoom4x.png) | ![Classic Advance Lever screen](assets/ui/classic-lever.png) |
| 300 ms white hollow zoom frame (`80, 60`) over cropped center | Transparent red `Ready...` + `Push Film Advance Lever` overlay |

| Missing SD Card (Recoverable) | |
|---|---|
| ![Classic No SD Card screen](assets/ui/classic-nocard.png) | Non-blocking `CameraState::NoCard`: inserting a FAT32 card immediately recovers to `LiveView` without rebooting. |

## Theme 2: `Rangefinder`

Built around maximum unobstructed composition (`320×212`), pure-integer 4-bit anti-aliased proportional typography (`crates/c3m1-ui/src/aa_font.rs`, rasterized offline from Liberation Sans under SIL OFL 1.1), disciplined negative space, and zero decorative clutter. Secondary data stays silent until needed: the `4X` slot stays clean jet-black negative space in `1X` live view, and the rounded hollow battery icon renders a continuous proportional charge bar paired with Li-ion state of charge (`voltage_mv_to_soc_percent`) from `BatteryEstimator`.

| Boot Animation (`boot_step = 0..=15`) | Boot Peak Frame (`boot_step = 11`) |
|---|---|
| ![Rangefinder Boot animation](assets/ui/rangefinder-boot.gif) | ![Rangefinder Boot screen](assets/ui/rangefinder-boot.png) |
| 16-frame smooth crimson emblem fade-in -> staggered subtitle -> hold -> settle | Ø 64 px anti-aliased crimson `C3` badge + wide-tracked silver `C 3   M A R K   I` |

| Live View (`320×212` viewport) | Focus Peaking (`CRIMSON`) |
|---|---|
| ![Rangefinder Live View screen](assets/ui/rangefinder-live.png) | ![Rangefinder Focus Peaking screen](assets/ui/rangefinder-peaking.png) |
| `1/500`, `ISO 100`, `DNG`, quiet silver `0042`, continuous battery bar + `67%` | Pure-integer BT.601 4-neighbor gradient highlighting sharp focus edges in `CRIMSON` |

| `4X` Digital Zoom | Wait Advance Lever |
|---|---|
| ![Rangefinder 4X Zoom screen](assets/ui/rangefinder-zoom4x.png) | ![Rangefinder Advance Lever screen](assets/ui/rangefinder-lever.png) |
| 12-px crimson corner L-brackets + crisp `4X` micro-tag + persistent `4X` bar pill | Floating matte capsule (`● Advance film lever`) keeps the captured frame visible |

| Missing SD Card (Recoverable) | |
|---|---|
| ![Rangefinder No SD Card screen](assets/ui/rangefinder-nocard.png) | Pure jet-black screen with anti-aliased white SD outline + crimson dot, keeping live battery telemetry visible until a FAT32 card is inserted. |

## RGB565 Palettes

Defined in `crates/c3m1-ui/src/lib.rs` (`pub mod palette`):

### `Classic` Palette (`palette::classic`)

| Token | RGB565 | Approx. sRGB | Usage |
|---|---|---|---|
| `BLACK` | `0x0000` | `#000000` | Screen background and 30-px HUD bar |
| `GREEN` | `0x07E0` | `#00FF00` | Boot POST lines and live HUD readouts |
| `RED` | `0xF800` | `#FF0000` | `NUM:` counter, `Ready...`, and advance-lever prompt |
| `BANNER_RED` | `0xF000` | `#F60000` | `FBI WARNING` header box fill |
| `WHITE` | `0xFFFF` | `#FFFFFF` | Warning body, `NO_SD_CARD`, and transient zoom frame |

### `Rangefinder` Palette (`palette::rangefinder`)

| Token | RGB565 | Approx. sRGB | Usage |
|---|---|---|---|
| `JET_BLACK` | `0x0000` | `#000000` | Screen ground and 27-px instrument bar |
| `CRIMSON` | `0xE022` | `#E20613` | Sole accent: boot badge, `4X` pill, capture dot/hairline, focus peaking, critical battery (`<= 15%` or `Critical`) |
| `PURE_WHITE` | `0xFFFF` | `#FFFFFF` | Primary HUD values (`1/500`, `100`), boot mark, `1X` brackets, battery charge fill |
| `SILVER` | `0xAD55` | `#AEAEB2` | Quiet secondary telemetry: frame counter, battery percent/shell, subtitles |
| `MUTED` | `0x6B4D` | `#6E6E73` | Subtle captions (`ISO`, `DNG`) |
| `HAIRLINE` | `0x2124` | `#242426` | Ultra-fine 1-px viewport divider at `y = 212` |
| `PILL_BG` | `0x1082` | `#121214` | Matte charcoal fill for floating non-blocking pills and zoom micro-tags |
| `PILL_BORDER` | `0x39E7` | `#3A3A3C` | Refined titanium 1-px outline for floating pills |
| `WARN_AMBER` | `0xFD84` | `#FFB220` | Low-battery warning (`<= 3400 mV`) |

## Runtime Switching & Persistence

On C3M1 hardware, UI preferences switch live without rebooting and persist in the wear-leveled `FLASH_NV` journal (`0x0807_0000`, never written during shutter capture):

| Control | Action | Persisted in `FLASH_NV`? |
|---|---|---|
| **`KEYISO` (`PF1`) — Long-press (~800 ms)** | Toggle `Classic` ↔ `Rangefinder` and immediately redraw full screen | Yes |
| **`KEY4X` (`PF3`) — Long-press (~800 ms)** | Toggle live-view Focus Peaking (`apply_focus_peaking_row`) | Yes |
| **`KEYISO` (`PF1`) — Short-press** | Cycle ISO `100` → `200` → `400` → `800` | Yes |
| **`KEY4X` (`PF3`) — Short-press** | Toggle `1X` ↔ `4X` digital zoom | No (session state) |

## Regenerating Screenshots & Boot GIF

All 13 documentation assets in `docs/assets/ui/` are rendered deterministically at `2×` nearest-neighbor scale (`640×480` per frame, plus `rangefinder-boot.gif` and the framed side-by-side `theme-comparison.png`) from the exact `c3m1-ui` renderer:

```bash
cargo run -p c3m1-sim -- render-docs
# Or write to a custom directory:
cargo run -p c3m1-sim -- render-docs --out-dir /tmp/c3m1-ui-preview
```

See [docs/simulator.md](simulator.md) for interactive keyboard controls and automated verification workflows.
