# cangye-c3m1-fw

Clean-room, unofficial open-source Rust firmware for the **Cangye C3 Mark I (C3M1)** retro digital camera (`STM32F103ZET6` + `OV7725` + `AL422B` + 2.0" `ST7789` LCD + 4-bit SDIO).

> [!CAUTION]
> **ELECTRICAL HAZARD — DO NOT PLUG A STANDARD 5 V USB CABLE INTO THE MICRO-USB PORT (`USB1`)!**
>
> The C3M1 Micro-USB port (`USB1`) is a repurposed **3.3 V SWD programming header**, **not** a USB port. Pin 1 (`VBUS`) connects directly to the `VCC3.3` rail with **zero over-voltage protection**. Plugging a standard 5 V USB charger or computer USB port into `USB1` will permanently damage the STM32 MCU and 3.3 V circuitry. Use only the **Type-C port (`USB3`)** for 5 V battery charging, and read [docs/flashing-and-recovery.md](docs/flashing-and-recovery.md) before connecting a debug probe.

## Notice & Clean-Room Status

- **Unofficial community project**: Not affiliated with or endorsed by Cangye Technology (CAYE).
- **Zero proprietary blobs**: This repository contains **no** vendor `.hex`/`.bin`/`.elf` binaries, STM32 HAL sources, or third-party FatFs C files. All code is written clean-room in Rust under the [MIT License](LICENSE).
- **Factory recovery**: Official stock firmware (`C3M1生产烧录.hex`) is distributed exclusively by the hardware creator via the [official MakerWorld C3M1 package](https://makerworld.com.cn/zh/models/USc4384bbf33f155). See [docs/flashing-and-recovery.md](docs/flashing-and-recovery.md) for backup and recovery steps.

## Architecture Overview

`cangye-c3m1-fw` follows a **Rust-First + pluggable `Storage` trait** design targeting `STM32F103ZET6` (72 MHz Cortex-M3, 512 KiB Flash, 64 KiB SRAM):

- **Pure, host-testable core (`c3m1-core`)**: 512-byte sector-aligned DNG 1.4 header builder, full 16-position BCD shutter dial & ISO exposure mapping, strict 8.3 filenames (`C3_00001.DNG`..`C3_99999.DNG`), deterministic camera state machine (`CameraFsm`), and integer-only battery ADC math.
- **Pluggable storage layer (`c3m1-storage`)**: `BlockDevice` and `Storage` traits decouple capture logic from the filesystem:
  - `storage-pure-rust` *(default)*: 100% pure-Rust FAT16/FAT32 via `embedded-sdmmc`.
  - `storage-fatfs` *(opt-in)*: Minimal 5-callback `extern "C"` `disk_*` FFI seam for users who supply upstream ChaN FatFs R0.15 (`vendor/fatfs/ff.c` + `ffunicode.c`) to enable exFAT on >32 GB SDXC cards.
- **Embedded firmware (`cangye-c3m1-fw`)**: RTIC v2 firmware implementing verified C3M1 production pin invariants, 8-bit 8080 FSMC ST7789 display driver, open-drain SCCB + OV7725 + AL422B FIFO capture, ES0340-compliant 4-bit SDIO + DMA2 Channel 4 block I/O, IWDG hardware watchdog, and true `WFI` idle sleep.

See [docs/architecture.md](docs/architecture.md) for full details and the complete list of stock-firmware defects resolved.

## Workspace Layout

```text
.
├── Cargo.toml                 # Workspace manifest (default-members: host crates)
├── .cargo/config.toml         # thumbv7m-none-eabi linker & probe-rs runner
├── crates/
│   ├── c3m1-core/             # #![no_std] pure logic (DNG, exposure, FSM, battery)
│   └── c3m1-storage/          # #![no_std] BlockDevice & Storage traits + backends
├── firmware/                  # STM32F103ZET6 RTIC v2 firmware (cangye-c3m1-fw)
└── docs/
    ├── architecture.md        # Rust-First architecture, Storage seam, stock bug fixes
    ├── hardware-pinout.md     # Verified 3-board C3M1 pinout & electrical hazards
    └── flashing-and-recovery.md # Micro-USB SWD wiring, probe-rs/OpenOCD, recovery
```

## Building & Testing

### Prerequisites

```bash
rustup target add thumbv7m-none-eabi
```

### Host Checks & Unit Tests

```bash
cargo fmt --all -- --check
cargo clippy --workspace --exclude cangye-c3m1-fw --all-targets -- -D warnings
cargo test --workspace --exclude cangye-c3m1-fw
```

### Firmware Cross-Compilation

```bash
cargo check -p cangye-c3m1-fw --target thumbv7m-none-eabi
cargo clippy -p cangye-c3m1-fw --target thumbv7m-none-eabi -- -D warnings
cargo build -p cangye-c3m1-fw --target thumbv7m-none-eabi --release
```

### Flashing (3.3 V SWD Only)

Read the [flashing and recovery guide](docs/flashing-and-recovery.md) first, back up your stock Flash, then run with `probe-rs`:

```bash
cargo run -p cangye-c3m1-fw --target thumbv7m-none-eabi --release
```

## Documentation

- [Hardware Pinout & Electrical Hazards](docs/hardware-pinout.md)
- [Architecture & Stock Bug Fixes](docs/architecture.md)
- [Flashing & Factory Recovery](docs/flashing-and-recovery.md)

## Roadmap

- [x] Host-tested `c3m1-core` (aligned DNG 1.4 builder, 16-pos shutter dial, 8.3 filenames, `CameraFsm`, integer battery math)
- [x] Pluggable `c3m1-storage` trait (`embedded-sdmmc` default + FatFs R0.15 FFI seam)
- [x] `STM32F103ZET6` RTIC v2 firmware foundation (verified C3M1 pinout, FSMC LCD, OD SCCB/OV7725/AL422B, ES0340 SDIO+DMA, IWDG, `WFI`)
- [ ] **Milestone 1 — Two-layer simulation & verification**:
  - [ ] Layer 1: `crates/c3m1-sim` interactive + headless desktop simulator sharing `c3m1-app` / `c3m1-core` / `c3m1-storage` behind 4 thin HAL traits (`Display`, `CameraFrameSource`, `Storage`, `Controls`), rendering the 240×320 screen, simulating all controls/dial/lever/card-detect/battery, and emitting real `.dng` files for Lightroom & CI verification
  - [ ] Layer 2: Unmodified upstream `qemu-system-arm -M lm3s6965evb` + semihosting CI smoke tests running `thumbv7m-none-eabi` `c3m1-core` checks
- [ ] End-to-end hardware bring-up on physical C3M1 V1.0 PCB (live viewfinder, 4x zoom crop, DNG capture throughput)
- [ ] Wear-leveled NV config & shutter-counter journaling in reserved `FLASH_NV` (`0x0807_0000..0x0808_0000`)
- [ ] On-screen HUD rendering (battery refresh, ISO/shutter/counter overlays, SD error states)
- [ ] Pure-Rust exFAT write support once ecosystem crate matures

## Governance & License

- [Contributing Guide](CONTRIBUTING.md)
- [Code of Conduct](CODE_OF_CONDUCT.md)
- [Security Policy](SECURITY.md)
- [MIT License](LICENSE)
