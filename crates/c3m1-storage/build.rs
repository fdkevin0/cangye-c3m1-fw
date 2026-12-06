//! Build script for the optional `storage-fatfs` pure-C `FatFs` R0.15 FFI backend.
//!
//! When `storage-fatfs` is not enabled, this script exits immediately without invoking a C
//! compiler. When `storage-fatfs` is enabled, it requires user-supplied `FatFs` R0.15 sources
//! (`vendor/fatfs/ff.c` and `vendor/fatfs/ffunicode.c`) so this repository ships zero
//! third-party C blobs.

use std::env;
use std::path::PathBuf;
use std::process;

fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_STORAGE_FATFS");

    if env::var_os("CARGO_FEATURE_STORAGE_FATFS").is_none() {
        return;
    }

    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is always set by Cargo"),
    );
    let fatfs_dir = manifest_dir.join("vendor").join("fatfs");
    let ff_c = fatfs_dir.join("ff.c");
    let ffunicode_c = fatfs_dir.join("ffunicode.c");

    println!("cargo:rerun-if-changed={}", fatfs_dir.display());

    if !ff_c.is_file() || !ffunicode_c.is_file() {
        eprintln!(
            "error: feature `storage-fatfs` enabled, but FatFs R0.15 sources were not found.\n\
             Expected:\n  - {}\n  - {}\n\
             Place Chan's FatFs R0.15 (`ff.c`, `ffunicode.c`, `ff.h`, `ffconf.h`, `diskio.h`)\n\
             under `{}` or use the default pure-Rust `storage-pure-rust` feature.",
            ff_c.display(),
            ffunicode_c.display(),
            fatfs_dir.display()
        );
        process::exit(1);
    }

    cc::Build::new()
        .file(&ff_c)
        .file(&ffunicode_c)
        .include(&fatfs_dir)
        .flag_if_supported("-Os")
        .compile("c3m1_fatfs");
}
