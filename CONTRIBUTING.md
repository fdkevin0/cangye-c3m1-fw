# Contributing

Bug reports, hardware verification notes, documentation improvements, and
focused pull requests are welcome. For larger architectural, hardware-driver, or
storage-backend changes, open an issue first to agree on scope and hardware
constraints.

All participation is governed by the [code of conduct](CODE_OF_CONDUCT.md).
Report security vulnerabilities through the [security policy](SECURITY.md)
instead of public issues or pull requests.

## Clean-room policy

This project is an independent clean-room Rust implementation. Do not submit
proprietary vendor blobs, unmodified stock firmware binaries (`.hex`/`.bin`/`.elf`),
decompiled stock C source, or third-party files with incompatible licenses.

## Development

Install the Cortex-M3 cross-compilation target once:

```bash
rustup target add thumbv7m-none-eabi
```

Before opening a pull request, run:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --exclude cangye-c3m1-fw --exclude c3m1-qemu-smoke --all-targets -- -D warnings
cargo test --workspace --exclude cangye-c3m1-fw --exclude c3m1-qemu-smoke
cargo run --locked -p c3m1-sim -- capture-e2e --out /tmp/c3m1_e2e.dng
cargo check -p cangye-c3m1-fw --target thumbv7m-none-eabi
cargo clippy -p cangye-c3m1-fw --target thumbv7m-none-eabi -- -D warnings
cargo build -p cangye-c3m1-fw --target thumbv7m-none-eabi --release
cargo clippy -p c3m1-qemu-smoke --target thumbv7m-none-eabi -- -D warnings
cargo build -p c3m1-qemu-smoke --target thumbv7m-none-eabi --release
```

Add host unit tests in `crates/c3m1-core` or `crates/c3m1-storage` for pure
logic changes, and update relevant docs under `docs/` when hardware invariants
or protocols change. Keep code, comments, commit messages, documentation,
issues, and pull requests in English. Never commit credentials, tokens, or
private data.

## Naming conventions

- **No internal version suffixes (`v1`/`v2`/`Vxxx`)**: Never version internal functions, types, modules, or comments with `v2`/`V2`. Reserve version numbers strictly for external hardware and protocol proper nouns (e.g., `C3M1 V1.0`, `ST7789V2`, `ST-Link V2`, `RTIC v2`, `SD v2.0`).
- **Consistent physical unit suffixes**: Always use `_mv`, `_ms`, `_us`, and `_hz` across fields, parameters, constants, and functions (e.g., `voltage_mv`, `adc_to_mv`, `tick_ms`, `HCLK_HZ`).
- **Rust API Guidelines (`C-CASE`)**: Use `UpperCamelCase` with acronyms treated as single words (`SignedRational`, `DiskResult`, `Sdio`, `Dng`), `snake_case` for functions and compound module filenames (`self_test.rs`), and bare Cargo feature names inside library crates (`sdmmc`, `fatfs`).
- **Format magic for persistence**: Version persisted binary layouts via explicit magic/header tags (such as `RECORD_MAGIC` in `nv_flash.rs` or TIFF/DNG version bytes) rather than versioned Rust type names.
- **Semantic theme and backend names**: Name UI themes, palette tokens, and storage backends by their domain role (`UiTheme::Rangefinder`, `palette::rangefinder::CRIMSON`, `SdmmcStorage`) rather than third-party trademarks or implementation-language labels.

## Pull requests

Create a branch from `main` and keep each pull request focused on one logical
change. Explain the problem, resulting behavior, and validation performed
(including whether changes were tested on C3M1 hardware or host only). All
changes to `main` go through a pull request with passing CI and resolved review
discussions. Pull requests are squash merged.
