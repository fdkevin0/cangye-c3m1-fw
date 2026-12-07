# Desktop Simulator & Verification Strategy

`cangye-c3m1-fw` verifies camera logic, UI rendering, FAT storage, DNG generation, and Cortex-M3 codegen without maintaining a custom QEMU peripheral fork. Verification is split into two complementary layers:

1. **Layer 1 (`crates/c3m1-sim`)**: Native desktop simulator running the exact `c3m1-core`, `c3m1-storage`, and `c3m1-ui` crates over an in-memory FAT16 block device and synthetic golden-hour scene—supporting an interactive GUI window, headless E2E DNG capture verification, and documentation screenshot export.
2. **Layer 2 (`crates/c3m1-qemu-smoke`)**: Bare-metal `thumbv7m-none-eabi` binary executing on unmodified upstream `qemu-system-arm` (`lm3s6965evb`) via ARM semihosting in CI to validate real 32-bit Cortex-M3 instructions, alignment, endianness, and zero soft-float codegen.

## Layer 1: Native Desktop Simulator (`crates/c3m1-sim`)

### Interactive Window (`--features window`)

Launches a `640×480` (`2×` nearest-neighbor scaled `320×240`) live desktop window using `minifb`:

```bash
cargo run -p c3m1-sim --features window -- run
```

#### Keyboard Map

| Key | Camera Control | Behavior |
|---|---|---|
| `Space` | `KEYSHOT` (Shutter) | Captures a 512-byte-aligned `640×480` Bayer DNG to the virtual FAT16 card and enters `WaitAdvanceLever` |
| `A` | `FILMKEY` (Advance Lever) | Pulls the mechanical film-advance lever to return from `WaitAdvanceLever` to `LiveView` |
| `I` | `KEYISO` (Short-press) | Cycles ISO sensitivity (`100` → `200` → `400` → `800`) |
| `Z` | `KEY4X` (Short-press) | Toggles `1X` ↔ `4X` digital zoom with the 300 ms transient overlay |
| `P` | `KEY4X` (Long-press) | Toggles integer BT.601 luminance Focus Peaking (`CRIMSON`) |
| `T` | `KEYISO` (Long-press) | Toggles UI theme (`Classic` ↔ `Rangefinder`) |
| `Left` / `Right` | 16-pos BCD Dial | Steps shutter speed across all 16 detents (`1/8000`..`1/4`) |
| `C` | `PB7` (`SDOK`) | Simulates SD card removal / hot re-insertion (`NoCard` ↔ `LiveView`) |
| `B` | `BAT_ADC` (`PA1`) | Cycles battery voltage presets (`Normal` / `Low` / `Critical`) |
| `S` | Power / Idle | Toggles `Sleep` ↔ wake |
| `Esc` | — | Quits the simulator |

### Headless E2E DNG Verification (`capture-e2e`)

Executes a full end-to-end camera workflow in CI without a display server and writes the read-back DNG file to disk for inspection in Adobe Lightroom, RawTherapee, darktable, or `exiftool`:

```bash
cargo run -p c3m1-sim -- capture-e2e --out /tmp/c3m1_e2e.dng
```

What `capture-e2e` asserts:
- Deterministic FSM transitions: `Boot` → `LiveView` → ISO `400` → Dial slot `5` (`1/300`) → `Capturing` → `WaitAdvanceLever` → `AdvanceLeverPulled` → `LiveView`.
- Writes `C3_00001.DNG` into a freshly formatted in-memory FAT16 `SdmmcStorage<RamBlockDevice>` (`512` B DNG 1.4 header + `307,200` B `640×480` 8-bit `BGGR` Bayer RAW = `307,712` bytes total).
- Reads `C3_00001.DNG` back directly from the FAT16 image, verifies byte-for-byte equality, and independently parses all 28 ascending IFD0 TIFF/EP + DNG 1.4 tags (`ImageWidth = 640`, `ImageLength = 480`, `BitsPerSample = 8`, `PhotometricInterpretation = 32803`, `StripOffsets = 512`, `StripByteCounts = 307200`, `CFAPattern = BGGR`, `DNGVersion = 1.4.0.0`, `UniqueCameraModel = "Cangye C3 Mark I"`, `WhiteLevel = 255`).

### Documentation Screenshot & GIF Export (`render-docs`)

Regenerates all 13 `2×`-scaled documentation assets in `docs/assets/ui/` (5 `Classic` PNGs, 6 `Rangefinder` PNGs, `rangefinder-boot.gif`, and `theme-comparison.png`):

```bash
cargo run -p c3m1-sim -- render-docs
# Optional custom output directory:
cargo run -p c3m1-sim -- render-docs --out-dir /tmp/ui-out
```

See [docs/ui-themes.md](ui-themes.md) to preview every generated screen.

## Layer 2: Cortex-M3 QEMU Semihosting Smoke Tests (`crates/c3m1-qemu-smoke`)

`crates/c3m1-qemu-smoke` compiles `c3m1-core` directly for `thumbv7m-none-eabi` (the same Cortex-M3 ISA as `STM32F103ZET6`) and executes assertions under unmodified upstream QEMU (`lm3s6965evb`, 256 KiB Flash / 64 KiB RAM). Any assertion panic exits QEMU immediately with a non-zero exit code via `panic-semihosting` (`features = ["exit"]`).

### Suites Verified on Cortex-M3

1. **`dng`**: Both `DngConfig::vga_8bit()` (`307,712` B, `WhiteLevel = 255`) and `DngConfig::vga_16bit()` (`614,912` B, `WhiteLevel = 65280`), 512-byte alignment, ascending IFD0 tags, `Orientation = 1`, `UniqueCameraModel`.
2. **`exposure`**: Monotonic denominators and OV7725 `AECH`/`AEC` lines across all 16 BCD detents (`0..=15`) in both `Normal` and `ReversedSilkscreen` orientations, plus `Asa` gain steps.
3. **`filename`**: Strict 8.3 formatting (`C3_00001.DNG`, `C3_10000.DNG`, `C3_99999.DNG`), parsing, and clean overflow/exhaustion handling.
4. **`fsm`**: Full capture cycle, `WaitAdvanceLever` timeout to `Sleep`, wake preservation of ISO/dial/zoom, and `NoCard` boot + hot-swap recovery.
5. **`battery`**: Integer-only millivolt conversion, `VREFINT` ratiometric LDO compensation, 5-sample median spike rejection, 12-point `~0.35C` SoC interpolation, `BatteryEstimator` IIR/hysteresis, and hundredths rounding (verified zero `__aeabi_f*`/`__aeabi_d*` soft-float symbols).

### Running Locally (Exact CI Command)

Install `qemu-system-arm` (e.g., `sudo apt-get install -y qemu-system-arm` on Debian/Ubuntu) and `thumbv7m-none-eabi`, then run:

```bash
cargo build -p c3m1-qemu-smoke --target thumbv7m-none-eabi --release
timeout 30 qemu-system-arm \
  -cpu cortex-m3 \
  -machine lm3s6965evb \
  -nographic \
  -semihosting-config enable=on,target=native \
  -kernel target/thumbv7m-none-eabi/release/c3m1-qemu-smoke
```

Expected output (exit code `0`):

```text
c3m1-qemu-smoke: PASS (5/5: dng, exposure, filename, fsm, battery)
```

## Full Local CI Verification Pass

Run the same checks enforced on pull requests (`.github/workflows/ci.yml`):

```bash
cargo fmt --all -- --check
cargo clippy --workspace --exclude cangye-c3m1-fw --exclude c3m1-qemu-smoke --all-targets -- -D warnings
cargo test --workspace --exclude cangye-c3m1-fw --exclude c3m1-qemu-smoke
cargo run --locked -p c3m1-sim -- capture-e2e --out /tmp/c3m1_e2e.dng
cargo clippy -p cangye-c3m1-fw --target thumbv7m-none-eabi -- -D warnings
cargo build -p cangye-c3m1-fw --target thumbv7m-none-eabi --release
cargo clippy -p c3m1-qemu-smoke --target thumbv7m-none-eabi -- -D warnings
cargo build -p c3m1-qemu-smoke --target thumbv7m-none-eabi --release
```

See [docs/architecture.md](architecture.md) for the workspace dependency diagram and [docs/hardware-bringup-checklist.md](hardware-bringup-checklist.md) for physical C3M1 verification.
