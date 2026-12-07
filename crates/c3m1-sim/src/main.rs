//! CLI entry point for the C3M1 desktop simulator and headless screenshot/E2E runner.

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use c3m1_sim::{render_docs_assets, run_capture_e2e};

const USAGE: &str = "\
Usage:
  c3m1-sim render-docs [--out-dir <dir>]
  c3m1-sim capture-e2e --out <path>
  c3m1-sim run                       (requires --features window)";

fn main() -> ExitCode {
    match run(env::args().skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn run(mut args: impl Iterator<Item = String>) -> Result<(), String> {
    match args.next().as_deref() {
        None | Some("-h" | "--help" | "help") => println!("{USAGE}"),
        Some("render-docs") => {
            let dir = parse_flag(args, "--out-dir", "render-docs")?
                .unwrap_or_else(|| PathBuf::from("docs/assets/ui"));
            let files = render_docs_assets(&dir).map_err(|e| e.to_string())?;
            println!("rendered {} UI assets to {}", files.len(), dir.display());
        }
        Some("capture-e2e") => {
            let out = parse_flag(args, "--out", "capture-e2e")?
                .ok_or_else(|| format!("capture-e2e requires `--out <path>`\n{USAGE}"))?;
            let r = run_capture_e2e(&out).map_err(|e| e.to_string())?;
            println!(
                "verified {} ({} bytes) -> {}",
                r.filename,
                r.total_bytes,
                r.output_path.display()
            );
        }
        Some("run") => {
            #[cfg(feature = "window")]
            c3m1_sim::run_interactive_window().map_err(|e| e.to_string())?;
            #[cfg(not(feature = "window"))]
            return Err("interactive window requires `--features window`".into());
        }
        Some(other) => return Err(format!("unknown subcommand `{other}`\n{USAGE}")),
    }
    Ok(())
}

fn parse_flag(
    mut args: impl Iterator<Item = String>,
    flag: &str,
    sub: &str,
) -> Result<Option<PathBuf>, String> {
    let mut val = None;
    while let Some(arg) = args.next() {
        if arg != flag {
            return Err(format!("unexpected argument `{arg}` for {sub}\n{USAGE}"));
        }
        let next = args
            .next()
            .ok_or_else(|| format!("missing value after {flag}\n{USAGE}"))?;
        val = Some(PathBuf::from(next));
    }
    Ok(val)
}
