# Architecture & Stock Firmware Defect Elimination

`cangye-c3m1-fw` is built from first principles as a **Rust-First** embedded workspace with strict hardware/logic separation, host-verifiable invariants, shared `#![no_std]` UI rendering, and a pluggable `Storage` trait boundary.

## 1. Layered Workspace Architecture

```text
+------------------------------------------------------------------------------+
|  firmware (cangye-c3m1-fw, thumbv7m-none-eabi, cortex-m-rt + AtomicU32 ISRs) |
|  - board.rs: verified C3M1 pinout, 72 MHz HSE PLL, NOJTAG remap, IWDG        |
|  - drivers/lcd_fsmc.rs: 8-bit 8080 FSMC ST7789 (320x240, MADCTL=0xA0)        |
|    + zero-framebuffer c3m1_ui::Rgb565Canvas streaming                        |
|  - drivers/ov7725.rs: OD SCCB + OV7725 (QVGA/VGA RAW) + AL422B FIFO          |
|  - drivers/sdio_dma.rs: 4-bit SDIO + DMA2 Ch4 (ES0340-compliant)             |
|  - drivers/nv_flash.rs: wear-leveled FLASH_NV settings journal (0x0807_0000) |
|  - self_test.rs: interactive hardware bring-up diagnostic screen              |
|  - main.rs: #[entry] + 5 AtomicU32 ISRs, live view, 8 KiB DNG, WFI sleep     |
+--------------------------------------+---------------------------------------+
                                       |
      +--------------------------------+--------------------------------+
      v                                v                                v
+---------------------+      +-------------------+      +----------------------+
| crates/c3m1-core    |      | crates/c3m1-ui    |      | crates/c3m1-storage  |
| (#![no_std], 0 dep) |<-----| (#![no_std])      |      | (#![no_std])         |
| - dng.rs (512B)     |      | - Rgb565Canvas    |      | - BlockDevice trait  |
| - exposure.rs (16x) |      | - Classic theme   |      | - Storage trait      |
| - filename.rs (8.3) |      | - Rangefinder     |      | - sdmmc              |
| - fsm.rs            |      | - 4-bit AA fonts  |      |   (SdmmcStorage)     |
| - battery.rs (mV)   |      | - Focus peaking   |      | - fatfs              |
+---------------------+      +-------------------+      |   (5-fn FatFs seam)  |
      ^                                ^                +----------------------+
      |                                +------------------------+       ^
      |                                                         |       |
+-----+-------------------------+                   +-----------+-------+------+
| crates/c3m1-qemu-smoke        |                   | crates/c3m1-sim          |
| (thumbv7m-none-eabi, no_std)  |                   | (host interactive & CI)  |
| - upstream qemu-system-arm    |                   | - render-docs (13 files) |
|   -M lm3s6965evb semihosting  |                   | - capture-e2e (FAT16)    |
+-------------------------------+                   | - --features window GUI  |
                                                    +--------------------------+
```

### Flash Partitioning & `nv_flash` Wear-Leveling (`firmware/memory.x`)

| Region | Address Range | Size | Purpose |
|---|---|---|---|
| `FLASH` | `0x0800_0000 .. 0x0807_0000` | 448 KiB | Firmware image |
| `FLASH_NV` | `0x0807_0000 .. 0x0808_0000` | 64 KiB | Wear-leveled settings journal (`drivers/nv_flash.rs`, 32 × 2 KiB pages) |
| `RAM` | `0x2000_0000 .. 0x2001_0000` | 64 KiB | Stack, static `.bss` state, 3-row peaking ring buffer, 8 KiB sector-aligned DNG/DMA buffer |

`firmware/src/drivers/nv_flash.rs` stores `PersistedSettings` (`UiTheme`, `Asa`, `DialOrientation`, `DngBitDepth`, `focus_peaking`) as append-only 8-byte records protected by a `MAGIC` tag and `CRC16` inside `FLASH_NV`:

- **256 records per 2 KiB page**: Each settings change appends to the next erased halfword slot rather than erasing the page, delivering **> 2.5 million** updates within STM32F103's 10,000-cycle Flash endurance.
- **Zero shutter-click Flash writes**: Unlike stock firmware, `FLASH_NV` is **never** written when taking a photo—the next shot index is derived cleanly from `Storage::scan_max_index()` at SD mount.
- **Hard address guard**: All erase/program operations verify bounds strictly inside `0x0807_0000..0x0808_0000` and check `FLASH->SR` (`PGERR` / `WRPRTERR`).

### Display Architecture (`crates/c3m1-ui` + `drivers/lcd_fsmc.rs`)

Both the STM32 firmware and desktop simulator render through `c3m1_ui::Rgb565Canvas` at the verified C3M1 production orientation of **`320×240` Landscape (`MADCTL = 0xA0`)**. On STM32, `LcdFsmc` implements `Rgb565Canvas` directly over 8-bit 8080 FSMC (`0x6000_0000` REG / `0x6000_0400` RAM) and streams live viewfinder rows (`320×210` in `Classic`, `320×212` in `Rangefinder`) line-by-line (optionally passing through a 3-row ring buffer into `apply_focus_peaking_row` with `CRIMSON` highlights), avoiding a 153 KiB framebuffer in 64 KiB SRAM. `Rangefinder` pairs this with pure-integer 4-bit anti-aliased proportional typography (`aa_font.rs` + `assets/aa_fonts.bin`, `12.01 KiB` Flash) and a 16-frame boot animation (`~40 ms/frame`, feeding `IWDG`). See [docs/ui-themes.md](ui-themes.md) for theme layouts and palettes.

### First-Principles Battery Telemetry (`crates/c3m1-core::battery` + `board::BatteryAdc`)

Because C3M1 lacks a dedicated fuel-gauge IC and feeds `VBAT` through a 1:2 divider (`PA1` / `ADC1_IN1`) under a `~350 mA` boost load with an `AMS1117-3.3` LDO (`±2%` `VDDA` drift), battery estimation is modeled end-to-end in pure integer arithmetic (zero `__aeabi_[fd]*` soft-float symbols):

- **Ratiometric `VREFINT` compensation**: `BatteryAdc::read_compensated_mv()` samples both `ADC1_IN1` (`PA1`) and `ADC1_IN17` (`1.20 V` internal bandgap, `239.5`-cycle sample time) in 5-sample bursts, applies `median5` spike rejection, and computes `round(raw_adc * 2 * 1200 / raw_vrefint)` (`adc_to_mv_vrefint`), canceling `VDDA` tolerance drift with automatic fallback to nominal `3.3 V` (`adc_to_mv`) if `VREFINT` is outside `800..=2200`.
- **12-point `~0.35C` under-load OCV-SoC curve**: `voltage_mv_to_soc_percent()` interpolates piecewise-linearly from `4120 mV` (`100%`) down to `3280 mV` (`0%`) matching a 1S Li-ion cell under C3M1's steady live-view load.
- **Stateful `BatteryEstimator`**: Applies `alpha = 1/8` integer IIR smoothing, `100 mV` Schmitt-trigger hysteresis (`Low` `<= 3400 mV` / recover `>= 3500 mV`; `Critical` `<= 3250 mV` / recover `>= 3350 mV`), and a monotonic discharge guard that suppresses post-burst voltage rebound while unlocking upward `SoC` updates on sustained USB-C charging (`>= anchor_mv + 80 mV` or `>= 4150 mV`).
- **Load-gated sampling**: `firmware/src/main.rs` refreshes the estimator every `5 s` strictly inside stable `CameraState::LiveView`—never during SDIO DNG writes—so capture current spikes cannot distort battery readings.

## 2. Pluggable `Storage` Trait & exFAT Migration Path

SD card filesystems are isolated behind two `no_std` traits in `crates/c3m1-storage`:

1. **`BlockDevice`**: Hardware-agnostic 512-byte block I/O (`read_blocks`, `write_blocks`, `num_blocks`, `is_card_present`), implemented on hardware by `drivers/sdio_dma.rs` and in host tests/simulator by `RamBlockDevice`.
2. **`Storage`**: High-level camera file operations (`mount`, `create_file`, `write_aligned`, `close`, `scan_max_index`).

### Backends

- **`sdmmc` / `storage-sdmmc` (default)**: `SdmmcStorage` (`crates/c3m1-storage/src/sdmmc.rs`) wraps `embedded-sdmmc` for 100% pure-Rust FAT16/FAT32 operation with zero C dependencies and zero FFI `unsafe`. Recommended for all SD/SDHC cards (and SDXC cards formatted FAT32).
- **`fatfs` / `storage-fatfs` (opt-in FFI seam)**: Exposes the exact 5-callback `extern "C"` `disk_*` interface (`disk_status`, `disk_initialize`, `disk_read`, `disk_write`, `disk_ioctl` returning `DiskResult`) bridging `BlockDevice` to upstream 2-file pure-C ChaN FatFs R0.15 (`ff.c` + `ffunicode.c`) for native exFAT support. Upstream FatFs sources are **not** vendored in this repository; users enabling `--features storage-fatfs` place them in `vendor/fatfs/` (gitignored), and `build.rs` emits an explicit compile-time error if missing.

### Path to 100% Pure-Rust exFAT

Because `firmware` and `c3m1-core` interact only with the `Storage` trait, adopting a mature `no_std` pure-Rust exFAT crate in the future requires adding one adapter behind `Storage` and removing the optional `fatfs` / `storage-fatfs` feature—with zero changes to `sdio_dma.rs`, DNG generation, or `CameraFsm`.

## 3. Two-Layer Simulation & Verification Strategy

Hardware bring-up and CI regression testing use two complementary verification layers with zero custom QEMU forks (see [docs/simulator.md](simulator.md) for commands and keymaps):

1. **Layer 1 — Native Desktop Simulator (`crates/c3m1-sim`)**:
   - Shares `c3m1-core`, `c3m1-storage`, and `c3m1-ui` directly on the host over an in-memory FAT16 image (`RamBlockDevice`) and a synthetic golden-hour scene.
   - Renders the `320×240` landscape UI (`render-docs` exports all 13 `2×` assets: 11 theme PNGs, `rangefinder-boot.gif`, and `theme-comparison.png`), supports interactive control simulation (`--features window -- run`), and runs headless `capture-e2e` in CI to write, read back, and binary-parse a complete `C3_00001.DNG` from FAT16.
2. **Layer 2 — Cortex-M3 Semihosting Smoke Tests (`crates/c3m1-qemu-smoke`)**:
   - Executes `thumbv7m-none-eabi` assertions of `c3m1-core` on unmodified upstream `qemu-system-arm -M lm3s6965evb` with ARM semihosting in CI, catching Cortex-M3 alignment, endianness, stack, and accidental soft-float regressions.

## 4. Stock Firmware Bugs Eliminated

Static analysis and Thumb-2 disassembly of the shipped production firmware (`C3M1生产烧录.hex`) and vendor source archive (`C3M1_Camera/`) identified severe hardware, storage, DNG, and power defects. Every one is addressed structurally in `cangye-c3m1-fw`:

| # | Stock Defect (`C3M1生产烧录.hex` / `C3M1_Camera/`) | Root Cause in Stock Firmware | Structural Fix in `cangye-c3m1-fw` |
|---|---|---|---|
| 1 | **SD write corruption & `DCRCFAIL`/`TXUNDERR`** | `SDIO->CLKCR[14] = 1` violates STM32F10x Errata **ES0340 §2.13.1**; CPU polling used with zero DMA while `EXTI`/`SysTick` preempt transfers | `drivers/sdio_dma.rs` enforces `HWFC_EN = 0` and uses `DMA2_Channel4` |
| 2 | **SD init failures on strict cards** | `SDIO_INIT_CLK_DIV = 0x76` clocks card identification at `72 MHz / 120 = 600 kHz` (> 400 kHz SD spec limit) | Enforces `CLKDIV >= 178` (`<= 400 kHz` at 72 MHz) during card ID |
| 3 | **Permanent boot hang with no/faulty SD card** | `NO_SD_CARD` screen unconditionally branches into `MX_SDIO_SD_Init` → `Error_Handler` (`cpsid i; b .`); `disk_initialize` latches failure forever; redundant double SD init | Non-blocking `CameraState::NoCard` in `CameraFsm`, single init owner, `PB7` card-detect polling with hot-insert recovery |
| 4 | **Silent photo loss starting at shot `#10,000`** | `0:CDI_%d.dng` exceeds 8.3 SFN limit (`_USE_LFN=0`) at `10000`; every `f_open`/`f_write`/`f_close` return value is ignored | Strict 8.3 names (`C3_00001.DNG`..`C3_99999.DNG`) in `c3m1-core::filename` + checked `Result` propagation |
| 5 | **Mirrored, color-cast & sector-unaligned DNGs** | `StripOffsets = 592` (unaligned); `COM3 = 0x50` (H-mirror) paired with `Orientation = 3` (180°); missing `UniqueCameraModel`, `CalibrationIlluminant1`, `AsShotNeutral`; `WhiteLevel = 65535` vs `65280` max; plus 3 corrupted header bytes in `C3M1_Camera/Core/Src/main.c` | Clean **512-byte sector-aligned** DNG 1.4 builder (`c3m1-core::dng`) verified by host & QEMU TIFF/IFD parsers; consistent `COM3` + `Orientation = 1` |
| 6 | **Dead shutter dial positions (`9..15`) & SCCB spam** | Only dial positions `0..8` mapped (`9..15` show `SS:0` and leave exposure stale); bit-banged SCCB hammered on every main loop iteration | Full 16-position `ShutterDial` table (`0..=15`) in `c3m1-core::exposure`; write registers only on state change |
| 7 | **Film-advance lever hang & shutter bounce** | Unbounded `while (PF10 == 1)` loop bypasses sleep and leaks `KEY4X`; `PF2` shutter EXTI is release-triggered with zero debounce | Non-blocking `CameraFsm` (`WaitAdvanceLever` + timeout) with debounced input handling |
| 8 | **Fake "sleep" & missing watchdog** | Sleep mode busy-spins CPU at 72 MHz with dead `TIM5`/`TIM6` still active; no `IWDG`/`WWDG` | True Cortex-M `WFI` idle sleep, dead timers removed, hardware `IWDG` enabled |
| 9 | **Flash wear-out & mid-capture stalls** | 2 KiB Flash page erased & rewritten on every shot mid-capture (~60–110 ms stall, 10k-cycle exhaustion); `512 MiB` bounds bug (`0x80000 * 1024`) | Dedicated 64 KiB `FLASH_NV` (`0x0807_0000`) wear-leveled `nv_flash.rs` journal (256 slots/page, never written on capture) |
| 10 | **Electrical & sensor driver bugs** | `PD3` (`OV_SCL`) driven push-pull into 2.8 V domain; `ov7725_window_set` discards `EXHCH` read; unchecked SCCB ACK/PID; soft-float stale battery reading | Open-drain `PD3`/`PG13`, checked SCCB ACK, fixed `EXHCH`, integer millivolt ADC math (`c3m1-core::battery`) |

## Related Guides

- [Dual-Theme UI Design & Screenshots](ui-themes.md)
- [Desktop Simulator & QEMU Verification](simulator.md)
- [Hardware Pinout & Electrical Invariants](hardware-pinout.md)
- [First-Time Hardware Bring-Up Checklist](hardware-bringup-checklist.md)
- [Flashing & Factory Recovery](flashing-and-recovery.md)
