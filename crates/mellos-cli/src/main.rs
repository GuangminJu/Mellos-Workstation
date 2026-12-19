#![forbid(unsafe_code)]

use std::process::ExitCode;

use clap::Parser;
use mellos_cli::{Cli, run_cli};

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let code = run_cli(cli).await;
    let clamped = u8::try_from(code).unwrap_or(1);
    ExitCode::from(clamped)
}
