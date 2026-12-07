# cangye-c3m1-fw

Clean-room, unofficial open-source Rust firmware for the **Cangye C3 Mark I (C3M1)** retro digital camera (`STM32F103ZET6` + `OV7725` + `AL422B` + 2.0" `ST7789` `320×240` landscape IPS + 4-bit SDIO).

![Classic vs Rangefinder UI themes](docs/assets/ui/theme-comparison.png)

> [!CAUTION]
> **ELECTRICAL HAZARD — DO NOT PLUG A 5 V USB CABLE INTO THE MICRO-USB PORT (`USB1`)!**
>
> `USB1` is a repurposed **3.3 V SWD debug header**, **not** a USB port. Pin 1 (`VBUS`) connects directly to `VCC3.3` with zero over-voltage protection; applying 5 V will permanently damage the STM32 MCU. Use **Type-C (`USB3`)** for 5 V battery charging, and read [docs/flashing-and-recovery.md](docs/flashing-and-recovery.md) before connecting a debug probe.

## Notice & Clean-Room Status

- **Unofficial community firmware**: Not affiliated with or endorsed by Cangye Technology (CAYE).
- **100% clean-room Rust**: Zero vendor `.hex`/`.bin`/`.elf` blobs, STM32 HAL C files, or vendored FatFs sources. Licensed under [MIT](LICENSE).
- **Factory recovery**: Official stock firmware (`C3M1生产烧录.hex`) is distributed exclusively via the [official MakerWorld C3M1 package](https://makerworld.com.cn/zh/models/USc4384bbf33f155). Back up your camera's Flash first—see [docs/flashing-and-recovery.md](docs/flashing-and-recovery.md).

## Controls & Features

- **Dual `320×240` landscape UI themes** (`Classic` official layout & `Rangefinder` minimalist 4-bit anti-aliased typography with crimson accent and smooth 16-frame boot animation) rendered by `#![no_std]` `c3m1-ui` with zero framebuffer RAM overhead.
- **Tactile controls**:
  - **`KEYISO` (`PF1`)**: Short-press cycles ISO (`100` → `200` → `400` → `800`); **long-press (~800 ms)** switches `Classic` ↔ `Rangefinder` theme.
  - **`KEY4X` (`PF3`)**: Short-press toggles `1X`/`4X` digital zoom; **long-press (~800 ms)** toggles integer luminance **Focus Peaking** (`CRIMSON`); **hold at boot** opens the **Hardware Self-Test** screen (`self_test.rs`).
  - **`KEYSHOT` (`PF2`) & Advance Lever (`PF10`)**: Debounced shutter capture followed by a non-blocking advance-lever prompt with auto-sleep timeout.
  - **16-position BCD Shutter Dial (`PF6..PF9`)**: Full `1/8000`..`1/4` table across all 16 detents (eliminating stock dead slots `9..15`), with `Normal` / `ReversedSilkscreen` support.
- **Reliable storage & DNG 1.4**: 512-byte sector-aligned DNG 1.4 (`C3_00001.DNG`..`C3_99999.DNG`), ES0340-compliant 4-bit SDIO + `DMA2_Channel4`, recoverable hot-swap `NoCard` state, and pluggable `Storage` trait (`SdmmcStorage` via `embedded-sdmmc` default + optional `FatFs` R0.15 `exFAT` FFI seam).
- **Power, battery telemetry & persistence**: First-principles integer Li-ion telemetry (`VREFINT` ratiometric LDO compensation, 5-sample median spike rejection, 12-point `~0.35C` under-load OCV-SoC curve, and `BatteryEstimator` with IIR smoothing, hysteresis, and monotonic discharge guard), wear-leveled append-only settings journal in reserved `FLASH_NV` (`0x0807_0000`, never written on shutter clicks), true Cortex-M3 `WFI` sleep, and `IWDG` hardware watchdog.

<p align="center">
  <img src="docs/assets/ui/rangefinder-boot.gif" alt="Rangefinder 16-frame boot animation" width="320" />
</p>

## Quick Start

```bash
# Install the Cortex-M3 target (needed for firmware and QEMU smoke tests)
rustup target add thumbv7m-none-eabi

# Run host unit & integration tests (c3m1-core, c3m1-storage, c3m1-ui, c3m1-sim)
cargo test

# Render all 13 dual-theme UI assets (PNGs + rangefinder-boot.gif) into docs/assets/ui/
cargo run -p c3m1-sim -- render-docs

# Launch the interactive desktop simulator window (640x480)
cargo run -p c3m1-sim --features window -- run

# Cross-compile the release STM32F103ZET6 firmware ELF
cargo build -p cangye-c3m1-fw --target thumbv7m-none-eabi --release
```

Ready to flash a physical camera? Back up your stock Flash and follow [docs/hardware-bringup-checklist.md](docs/hardware-bringup-checklist.md) and [docs/flashing-and-recovery.md](docs/flashing-and-recovery.md).

## Documentation Map

| Guide | What You'll Find |
|---|---|
| [UI Themes & Screenshots](docs/ui-themes.md) | `Classic` vs `Rangefinder` layout comparison, animated boot GIF, all rendered screens, RGB565 palettes, and runtime controls |
| [Simulator & Verification](docs/simulator.md) | Desktop simulator (`c3m1-sim`) keymap, headless E2E DNG check, and upstream QEMU Cortex-M3 smoke tests |
| [Hardware Bring-Up Checklist](docs/hardware-bringup-checklist.md) | Day-one checklist from 3.3 V SWD polarity check and Self-Test through DNG validation and recovery |
| [Flashing & Factory Recovery](docs/flashing-and-recovery.md) | `USB1` 3.3 V SWD pinout, Flash backup, `probe-rs`/OpenOCD flashing, and restoring `C3M1生产烧录.hex` |
| [Architecture & Stock Fixes](docs/architecture.md) | Workspace crate boundaries, `FLASH_NV` wear-leveling, pluggable `Storage` trait, and 10 stock bugs eliminated |
| [Hardware Pinout & Electrical Invariants](docs/hardware-pinout.md) | Authoritative 3-board C3M1 V1.0 pinout truth table, mirrored FPC headers, and electrical caveats |

## Governance & License

- [Contributing Guide](CONTRIBUTING.md)
- [Code of Conduct](CODE_OF_CONDUCT.md)
- [Security Policy](SECURITY.md)
- [MIT License](LICENSE)
