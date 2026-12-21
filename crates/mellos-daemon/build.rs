//! Records the last commit that changed what the daemon is built from, so a running daemon can
//! say what it is. A commit that touches only the desktop app or the documents leaves the
//! daemon the same program, which an update then has no reason to restart.

use std::path::Path;
use std::process::Command;

fn main() {
    // Read when the script runs: a path compiled into the script stays the old one after the
    // repository and its build directory are moved together.
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .expect("cargo sets CARGO_MANIFEST_DIR for a build script");
    let repo = Path::new(&manifest_dir).join("../..");
    // Every commit, checkout and reset appends to this file.
    println!(
        "cargo:rerun-if-changed={}",
        repo.join(".git/logs/HEAD").display()
    );
    let described = Command::new("git")
        .current_dir(&repo)
        .args([
            "log",
            "-1",
            "--format=%h %cd",
            "--date=format:%Y-%m-%d %H:%M",
            "--",
            "crates/mellos-daemon",
            "crates/mellos-core",
            "crates/mellos-store",
            "crates/mellos-pty",
            "crates/mellos-adapters",
            "Cargo.toml",
            "Cargo.lock",
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok());
    // A source archive has no history to name.
    let commit = described
        .as_deref()
        .map_or("unknown commit", str::trim)
        .to_owned();
    println!("cargo:rustc-env=MELLOS_COMMIT={commit}");
}
