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
cargo clippy --workspace --exclude cangye-c3m1-fw --all-targets -- -D warnings
cargo test --workspace --exclude cangye-c3m1-fw
cargo check -p cangye-c3m1-fw --target thumbv7m-none-eabi
cargo clippy -p cangye-c3m1-fw --target thumbv7m-none-eabi -- -D warnings
cargo build -p cangye-c3m1-fw --target thumbv7m-none-eabi --release
```

Add host unit tests in `crates/c3m1-core` or `crates/c3m1-storage` for pure
logic changes, and update relevant docs under `docs/` when hardware invariants
or protocols change. Keep code, comments, commit messages, documentation,
issues, and pull requests in English. Never commit credentials, tokens, or
private data.

## Pull requests

Create a branch from `main` and keep each pull request focused on one logical
change. Explain the problem, resulting behavior, and validation performed
(including whether changes were tested on C3M1 hardware or host only). All
changes to `main` go through a pull request with passing CI and resolved review
discussions. Pull requests are squash merged.
