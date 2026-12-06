## Problem and change

<!-- Explain the problem and resulting behavior. Link an issue if relevant. -->

## Validation

<!-- List checks performed and whether changes were tested on C3M1 hardware. -->

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --exclude cangye-c3m1-fw --all-targets -- -D warnings`
- [ ] `cargo test --workspace --exclude cangye-c3m1-fw`
- [ ] `cargo check -p cangye-c3m1-fw --target thumbv7m-none-eabi`
- [ ] `cargo clippy -p cangye-c3m1-fw --target thumbv7m-none-eabi -- -D warnings`
- [ ] `cargo build -p cangye-c3m1-fw --target thumbv7m-none-eabi --release`
- [ ] Tested on C3M1 hardware (or N/A — host-only change)
