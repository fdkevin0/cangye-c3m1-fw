//! CLI entry point for the C3M1 desktop simulator and headless screenshot/E2E runner.

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use c3m1_sim::{render_docs_assets, run_capture_e2e, SimError};

enum Command {
    RenderDocs { out_dir: PathBuf },
    CaptureE2e { out: PathBuf },
    RunWindow,
    Help,
}

fn main() -> ExitCode {
    match parse_args(env::args().skip(1)) {
        Ok(Command::Help) => {
            print_usage();
            ExitCode::SUCCESS
        }
        Ok(cmd) => match execute(cmd) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        Err(msg) => {
            eprintln!("error: {msg}");
            print_usage();
            ExitCode::FAILURE
        }
    }
}

fn execute(cmd: Command) -> Result<(), SimError> {
    match cmd {
        Command::RenderDocs { out_dir } => {
            let files = render_docs_assets(&out_dir)?;
            println!(
                "rendered {} UI assets to {}",
                files.len(),
                out_dir.display()
            );
            Ok(())
        }
        Command::CaptureE2e { out } => {
            let report = run_capture_e2e(&out)?;
            println!(
                "verified {} ({} bytes) -> {}",
                report.filename,
                report.total_bytes,
                report.output_path.display()
            );
            Ok(())
        }
        Command::RunWindow => run_window_command(),
        Command::Help => Ok(()),
    }
}

#[cfg(feature = "window")]
fn run_window_command() -> Result<(), SimError> {
    c3m1_sim::run_interactive_window()
}

#[cfg(not(feature = "window"))]
fn run_window_command() -> Result<(), SimError> {
    Err(SimError::InvalidState(
        "interactive window requires `--features window`",
    ))
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Command, String> {
    let Some(sub) = args.next() else {
        return Ok(Command::Help);
    };
    match sub.as_str() {
        "-h" | "--help" | "help" => Ok(Command::Help),
        "render-docs" => {
            let mut out_dir = PathBuf::from("docs/assets/ui");
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--out-dir" => {
                        let value = args
                            .next()
                            .ok_or_else(|| "missing value after --out-dir".to_owned())?;
                        out_dir = PathBuf::from(value);
                    }
                    other => return Err(format!("unexpected argument `{other}` for render-docs")),
                }
            }
            Ok(Command::RenderDocs { out_dir })
        }
        "capture-e2e" => {
            let mut out: Option<PathBuf> = None;
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--out" => {
                        let value = args
                            .next()
                            .ok_or_else(|| "missing value after --out".to_owned())?;
                        out = Some(PathBuf::from(value));
                    }
                    other => return Err(format!("unexpected argument `{other}` for capture-e2e")),
                }
            }
            let out = out.ok_or_else(|| "capture-e2e requires `--out <path>`".to_owned())?;
            Ok(Command::CaptureE2e { out })
        }
        "run" => Ok(Command::RunWindow),
        other => Err(format!("unknown subcommand `{other}`")),
    }
}

fn print_usage() {
    println!(
        "Usage:\n  \
         c3m1-sim render-docs [--out-dir <dir>]\n  \
         c3m1-sim capture-e2e --out <path>\n  \
         c3m1-sim run                       (requires --features window)"
    );
}
