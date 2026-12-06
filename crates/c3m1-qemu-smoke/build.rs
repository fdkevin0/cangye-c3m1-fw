//! Build script that places the LM3S6965 `memory.x` on the linker search path
//! and selects the standalone `cortex-m-rt` linker script (`link.x`).

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR must be set by Cargo"));
    let memory_x = include_bytes!("memory.x");

    fs::write(out_dir.join("memory.x"), memory_x)
        .expect("failed to copy memory.x into Cargo OUT_DIR");

    println!("cargo:rustc-link-search={}", out_dir.display());
    println!("cargo:rustc-link-arg=-Tlink.x");
    println!("cargo:rerun-if-changed=memory.x");
    println!("cargo:rerun-if-changed=build.rs");
}
