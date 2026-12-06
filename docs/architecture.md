# Architecture & Stock Firmware Defect Elimination

`cangye-c3m1-fw` is built from first principles as a **Rust-First** embedded workspace with strict hardware/logic separation, host-verifiable invariants, and a pluggable `Storage` trait boundary.

## 1. Layered Workspace Architecture

```text
+-------------------------------------------------------------------+
|  firmware  (cangye-c3m1-fw, thumbv7m-none-eabi, RTIC v2)          |
|  - board.rs: verified C3M1 pinout & electrical invariants         |
|  - drivers/lcd_fsmc.rs: 8-bit 8080 FSMC ST7789V2/V3               |
|  - drivers/ov7725.rs: OD SCCB + OV7725 + AL422B FIFO              |
|  - drivers/sdio_dma.rs: 4-bit SDIO + DMA2 Ch4 (ES0340-compliant)  |
|  - main.rs: 72 MHz HSE PLL, NOJTAG remap, IWDG, true WFI sleep    |
+---------------------------------+---------------------------------+
                                  |
              +-------------------+-------------------+
              v                                       v
+---------------------------+           +---------------------------+
| crates/c3m1-core          |           | crates/c3m1-storage       |
| (#![no_std], host-tested) |           | (#![no_std], host-tested) |
| - dng.rs (512B aligned)   |           | - BlockDevice trait       |
| - exposure.rs (ISO + 16x) |           | - Storage trait           |
| - filename.rs (8.3 safe)  |           | - storage-pure-rust (def) |
| - fsm.rs (CameraFsm)      |           |   -> embedded-sdmmc       |
| - battery.rs (int mV)     |           | - storage-fatfs (opt-in)  |
+---------------------------+           |   -> 5-fn FatFs C seam    |
                                        +---------------------------+
```

### Flash Partitioning (`firmware/memory.x`)

| Region | Address Range | Size | Purpose |
|---|---|---|---|
| `FLASH` | `0x0800_0000 .. 0x0807_0000` | 448 KiB | Firmware image |
| `FLASH_NV` | `0x0807_0000 .. 0x0808_0000` | 64 KiB | Reserved for wear-leveled config & shutter-counter journaling (32 × 2 KiB pages) |
| `RAM` | `0x2000_0000 .. 0x2001_0000` | 64 KiB | Stack, RTIC tasks, sector-aligned DMA buffers |

## 2. Pluggable `Storage` Trait & exFAT Migration Path

SD card filesystems are isolated behind two `no_std` traits in `crates/c3m1-storage`:

1. **`BlockDevice`**: Hardware-agnostic 512-byte block I/O (`read_blocks`, `write_blocks`, `num_blocks`, `is_card_present`), implemented on hardware by `drivers/sdio_dma.rs` and in host tests by `RamBlockDevice`.
2. **`Storage`**: High-level camera file operations (`mount`, `create_file`, `write_aligned`, `close`, `scan_max_index`).

### Backends

- **`storage-pure-rust` (default)**: Wraps `embedded-sdmmc` for 100% pure-Rust FAT16/FAT32 operation with zero C dependencies and zero FFI `unsafe`. Recommended for all SD/SDHC cards (and SDXC cards formatted FAT32).
- **`storage-fatfs` (opt-in FFI seam)**: Exposes the exact 5-callback `extern "C"` `disk_*` interface (`disk_status`, `disk_initialize`, `disk_read`, `disk_write`, `disk_ioctl`) bridging `BlockDevice` to upstream 2-file pure-C ChaN FatFs R0.15 (`ff.c` + `ffunicode.c`) for native exFAT support. Upstream FatFs sources are **not** vendored in this repository; users enabling `--features storage-fatfs` place them in `vendor/fatfs/` (gitignored), and `build.rs` emits an explicit compile-time error if missing.

### Path to 100% Pure-Rust exFAT

Because `firmware` and `c3m1-core` interact only with the `Storage` trait, adopting a mature `no_std` pure-Rust exFAT crate in the future requires adding one adapter behind `Storage` and removing the optional `storage-fatfs` feature—with zero changes to `sdio_dma.rs`, DNG generation, or `CameraFsm`.

## 3. Two-Layer Simulation & Verification Strategy (Milestone 1+)

Hardware bring-up and regression testing are backed by a two-layer simulation strategy that avoids maintaining a custom QEMU peripheral fork:

1. **Layer 1 (Primary) — Native Desktop Simulator (`crates/c3m1-sim`)**:
   - Interactive and headless desktop simulator sharing `c3m1-app`, `c3m1-core`, and `c3m1-storage` behind four thin HAL traits: **`Display`**, **`CameraFrameSource`**, **`Storage`**, and **`Controls`**.
   - Renders the 240×320 LCD viewfinder/HUD, simulates shutter/ISO/4x buttons, 16-position BCD shutter dial, film-advance lever, SD card-detect, and battery voltage, and emits real `.dng` files directly to disk for Lightroom/ACR inspection and automated CI checks.
2. **Layer 2 — Cortex-M3 ABI/ISA Smoke Tests (Upstream QEMU)**:
   - Executes `thumbv7m-none-eabi` tests of `c3m1-core` on unmodified upstream `qemu-system-arm -M lm3s6965evb` with ARM semihosting in CI, catching Cortex-M3 alignment, endianness, stack, and ABI regressions without any custom QEMU board fork.

## 4. Stock Firmware Bugs Eliminated

Static analysis and Thumb-2 disassembly of the shipped production firmware (`C3M1生产烧录.hex`) and vendor source archive (`C3M1_Camera/`) identified severe hardware, storage, DNG, and power defects. Every one is addressed structurally in `cangye-c3m1-fw`:

| # | Stock Defect (`C3M1生产烧录.hex` / `C3M1_Camera/`) | Root Cause in Stock Firmware | Structural Fix in `cangye-c3m1-fw` |
|---|---|---|---|
| 1 | **SD write corruption & `DCRCFAIL`/`TXUNDERR`** | `SDIO->CLKCR[14] = 1` violates STM32F10x Errata **ES0340 §2.13.1**; CPU polling used with zero DMA while `EXTI`/`SysTick` preempt transfers | `drivers/sdio_dma.rs` enforces `HWFC_EN = 0` and uses `DMA2_Channel4` |
| 2 | **SD init failures on strict cards** | `SDIO_INIT_CLK_DIV = 0x76` clocks card identification at `72 MHz / 120 = 600 kHz` (> 400 kHz SD spec limit) | Enforces `CLKDIV >= 178` (`<= 400 kHz` at 72 MHz) during card ID |
| 3 | **Permanent boot hang with no/faulty SD card** | `NO_SD_CARD` screen unconditionally branches into `MX_SDIO_SD_Init` → `Error_Handler` (`cpsid i; b .`); `disk_initialize` latches failure forever; redundant double SD init | Non-blocking `CameraState::NoCard` in `CameraFsm`, single init owner, `PB7` card-detect polling with hot-insert recovery |
| 4 | **Silent photo loss starting at shot `#10,000`** | `0:CDI_%d.dng` exceeds 8.3 SFN limit (`_USE_LFN=0`) at `10000`; every `f_open`/`f_write`/`f_close` return value is ignored | Strict 8.3 names (`C3_00001.DNG`..`C3_99999.DNG`) in `c3m1-core::filename` + checked `Result` propagation |
| 5 | **Mirrored, color-cast & sector-unaligned DNGs** | `StripOffsets = 592` (unaligned); `COM3 = 0x50` (H-mirror) paired with `Orientation = 3` (180°); missing `UniqueCameraModel`, `CalibrationIlluminant1`, `AsShotNeutral`; `WhiteLevel = 65535` vs `65280` max; plus 3 corrupted header bytes in `C3M1_Camera/Core/Src/main.c` | Clean **512-byte sector-aligned** DNG 1.4 builder (`c3m1-core::dng`) verified by a host TIFF/IFD parser unit test; consistent `COM3` + `Orientation = 1` |
| 6 | **Dead shutter dial positions (`9..15`) & SCCB spam** | Only dial positions `0..8` mapped (`9..15` show `SS:0` and leave exposure stale); bit-banged SCCB hammered on every main loop iteration | Full 16-position `ShutterDial` table (`0..=15`) in `c3m1-core::exposure`; write registers only on state change |
| 7 | **Film-advance lever hang & shutter bounce** | Unbounded `while (PF10 == 1)` loop bypasses sleep and leaks `KEY4X`; `PF2` shutter EXTI is release-triggered with zero debounce | Non-blocking `CameraFsm` (`WaitAdvanceLever` + timeout) with debounced input handling |
| 8 | **Fake "sleep" & missing watchdog** | Sleep mode busy-spins CPU at 72 MHz with dead `TIM5`/`TIM6` still active; no `IWDG`/`WWDG` | True Cortex-M `WFI` idle sleep, dead timers removed, hardware `IWDG` enabled |
| 9 | **Flash wear-out & mid-capture stalls** | 2 KiB Flash page erased & rewritten on every shot mid-capture (~60–110 ms stall, 10k-cycle exhaustion); `512 MiB` bounds bug (`0x80000 * 1024`) | Dedicated 64 KiB `FLASH_NV` region (`0x0807_0000`) for decoupled wear-leveled journaling |
| 10 | **Electrical & sensor driver bugs** | `PD3` (`OV_SCL`) driven push-pull into 2.8 V domain; `ov7725_window_set` discards `EXHCH` read; unchecked SCCB ACK/PID; soft-float stale battery reading | Open-drain `PD3`/`PG13`, checked SCCB ACK, fixed `EXHCH`, integer millivolt ADC math (`c3m1-core::battery`) |
