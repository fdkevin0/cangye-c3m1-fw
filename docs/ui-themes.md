# Dual-Theme UI Design & Rendered Screenshots

`crates/c3m1-ui` is a zero-allocation `#![no_std]` RGB565 UI engine shared identically by the STM32F103 firmware (streaming directly over 8-bit 8080 FSMC via `Rgb565Canvas`) and the desktop simulator (`crates/c3m1-sim`). Both themes target the verified **`320×240` Landscape (`MADCTL = 0xA0`)** orientation of the C3M1's 2.0" `ST7789` IPS display.

![Classic vs Industrial live-view comparison](assets/ui/theme-comparison.png)

## Theme Comparison

| Aspect | `Classic` (Theme 1) | `Industrial` (Theme 2) |
|---|---|---|
| **Design intent** | Pixel-accurate clean-room recreation of the official C3M1 production layout | Restrained retro-industrial minimalism inspired by Braun / Dieter Rams / Leica M |
| **Live viewport** | `320×210` (`y = 0..=209`) | `320×214` (`y = 0..=213`, +4 px unobstructed viewfinder, zero top bar) |
| **Bottom HUD** | `30 px` solid black bar (`ASA:`, `SS:`, `[XX]` raw BCD hex, `X.XXV`) | `1 px` hairline (`y = 214`) + `25 px` instrument bar (`1/500`, `ISO 100`, recessed `0042` counter, 4-segment battery) |
| **Color philosophy** | Pure black + saturated green telemetry + red status/alerts | Matte black + warm off-white ink + muted steel labels + **single** `SIGNAL_ORANGE` accent |
| **Zoom cue (`1X`↔`4X`)** | 300 ms transient white hollow frame + `4X`/`1X` text | 300 ms transient 8-px corner L-ticks (`SIGNAL_ORANGE` for `4X`, `INK_WHITE` for `1X`) + solid `4X` bar pill |
| **Focus peaking** | Supported (highlights high-contrast edges in `SIGNAL_ORANGE`) | Native `SIGNAL_ORANGE` luminance-gradient edge overlay (`apply_focus_peaking_row`) |
| **Capturing state** | Transparent red `Ready...` over frozen frame | `y = 214` hairline pulses `SIGNAL_ORANGE` + compact `RAW` dot in HUD bar |
| **Advance lever state** | Transparent red `Ready...` + `Push Film Advance Lever` | Unobtrusive bottom-anchored floating `Advance lever >` plate leaving captured frame visible |
| **Missing SD card** | Iconic red `FBI WARNING` banner + `NO_SD_CARD` (non-blocking) | Centered precision plate with beveled SD icon, active battery gauge, and auto-recovery on insert |
| **Boot screen** | `C3M1_OpenFW` header + 9-line green POST log + red `NUM:` counter | Centered `C3M1` wordmark + orange register square, 1-px progress hairline, voltage & frame count |

## Theme 1: `Classic`

Clean-room reproduction of the shipped C3M1 UI geometry and typography (`FONT_8X13_BOLD`, `FONT_9X15_BOLD`, `FONT_10X20`), paired with structural firmware fixes (all 16 shutter dial detents populated, periodic battery refresh, non-blocking `NoCard` and `WaitAdvanceLever` states).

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

## Theme 2: `Industrial`

Built around maximum unobstructed composition (`320×214`), disciplined negative space, high legibility on the C3M1's waist-level IPS panel, and zero decorative clutter. Secondary data stays silent until needed: the `4X`/`RAW` slot is blank in `1X` live view, and the numeric battery voltage appears only when battery health drops to `Low` (`<= 3400 mV`) or `Critical` (`<= 3250 mV`).

| Boot Screen | Live View (`320×214` viewport) |
|---|---|
| ![Industrial Boot screen](assets/ui/industrial-boot.png) | ![Industrial Live View screen](assets/ui/industrial-live.png) |
| `C3M1` wordmark, 1-px orange progress hairline, voltage & shot count | Clean `1/500`, `ISO 100`, negative-space status slot, recessed `0042` counter, 4-segment battery |

| Focus Peaking (`SIGNAL_ORANGE`) | `4X` Digital Zoom |
|---|---|
| ![Industrial Focus Peaking screen](assets/ui/industrial-peaking.png) | ![Industrial 4X Zoom screen](assets/ui/industrial-zoom4x.png) |
| Pure-integer BT.601 4-neighbor gradient highlighting sharp focus edges | 8-px orange corner L-ticks (300 ms) + persistent `4X` pill in HUD bar |

| Wait Advance Lever | Missing SD Card (Recoverable) |
|---|---|
| ![Industrial Advance Lever screen](assets/ui/industrial-lever.png) | ![Industrial No SD Card screen](assets/ui/industrial-nocard.png) |
| Compact bottom-anchored plate keeps the frozen frame unobstructed | Anodized plate with alert-red top rule, beveled SD glyph, and live battery cluster |

## RGB565 Palettes

Defined in `crates/c3m1-ui/src/palette.rs`:

### `Classic` Palette (`palette::classic`)

| Token | RGB565 | Approx. sRGB | Usage |
|---|---|---|---|
| `BLACK` | `0x0000` | `#000000` | Screen background and 30-px HUD bar |
| `GREEN` | `0x07E0` | `#00FF00` | Boot POST lines and live HUD readouts |
| `RED` | `0xF800` | `#FF0000` | `NUM:` counter, `Ready...`, and advance-lever prompt |
| `BANNER_RED` | `0xF000` | `#F60000` | `FBI WARNING` header box fill |
| `WHITE` | `0xFFFF` | `#FFFFFF` | Warning body, `NO_SD_CARD`, and transient zoom frame |

### `Industrial` Palette (`palette::industrial`)

| Token | RGB565 | Approx. sRGB | Usage |
|---|---|---|---|
| `MATTE_BLACK` | `0x0000` | `#000000` | Screen ground and 25-px instrument bar |
| `PANEL_SURFACE` | `0x10A3` | `#101418` | Dark anodized slate fill for modal plates |
| `HAIRLINE` | `0x39E8` | `#393C41` | 1-px viewport divider, counter frame, battery shell |
| `MUTED_LABEL` | `0x8C72` | `#8B8D94` | Quiet micro-labels (`ISO`, boot metadata, hint copy) |
| `INK_WHITE` | `0xF79D` | `#F6F2EE` | Warm off-white primary readouts and normal battery bars |
| `SIGNAL_ORANGE` | `0xFB43` | `#FF6918` | Sole bold accent: `4X` pill, capture pulse, lever bar, focus peaking |
| `WARN_AMBER` | `0xFD84` | `#FFB220` | Low-battery warning (`<= 3400 mV`) |
| `ALERT_RED` | `0xE985` | `#EE3029` | Critical battery (`<= 3250 mV`) and missing-card accent |

## Runtime Switching & Persistence

On C3M1 hardware, UI preferences switch live without rebooting and persist in the wear-leveled `FLASH_NV` journal (`0x0807_0000`, never written during shutter capture):

| Control | Action | Persisted in `FLASH_NV`? |
|---|---|---|
| **`KEYISO` (`PF1`) — Long-press (~800 ms)** | Toggle `Classic` ↔ `Industrial` and immediately redraw full screen | Yes |
| **`KEY4X` (`PF3`) — Long-press (~800 ms)** | Toggle live-view Focus Peaking (`apply_focus_peaking_row`) | Yes |
| **`KEYISO` (`PF1`) — Short-press** | Cycle ISO `100` → `200` → `400` → `800` | Yes |
| **`KEY4X` (`PF3`) — Short-press** | Toggle `1X` ↔ `4X` digital zoom | No (session state) |

## Regenerating Screenshots

All 12 screenshots in `docs/assets/ui/` are rendered deterministically at `2×` nearest-neighbor scale (`640×480` per frame, plus the framed side-by-side `theme-comparison.png`) from the exact `c3m1-ui` renderer:

```bash
cargo run -p c3m1-sim -- render-docs
# Or write to a custom directory:
cargo run -p c3m1-sim -- render-docs --out-dir /tmp/c3m1-ui-preview
```

See [docs/simulator.md](simulator.md) for interactive keyboard controls and automated verification workflows.
