#![forbid(unsafe_code)]

use mellos_daemon::server::{DaemonOptions, start_daemon};

#[tokio::main]
async fn main() {
    let options = DaemonOptions::default();
    let handle = match start_daemon(options).await {
        Ok(h) => h,
        Err(err) => {
            eprintln!("mellosd startup failed: {err}");
            std::process::exit(1);
        }
    };

    eprintln!(
        "mellosd listening on {} (discovery: {})",
        handle.base_url(),
        handle.paths().daemon_json_path.display()
    );

    if let Err(err) = tokio::signal::ctrl_c().await {
        eprintln!("mellosd signal wait error: {err}");
    }

    handle.shutdown().await;
}
