//! What the Explorer right-click entry runs: `mellos open` without a console window.

#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "mellos-open")]
struct Opener {
    path: PathBuf,
    #[arg(long)]
    popup: bool,
}

#[tokio::main]
async fn main() -> ExitCode {
    let Opener { path, popup } = Opener::parse();
    let opened = mellos_cli::open_from_explorer(path, popup).await;
    ExitCode::from(u8::from(!opened))
}
