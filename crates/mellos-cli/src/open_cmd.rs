use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use mellos_core::data::text::NonEmptyText;
use mellos_pty::protocol::PtyId;
use mellos_win_shell::window_focus::{FocusOutcome, WindowQuery, focus_desktop_window};
use serde::Serialize;
use thiserror::Error;

use crate::attach_cmd::{AttachError, attach_pty};
use crate::daemon_client::{
    BossDaemonClient, DaemonClientError, OpenPathRequest, OpenPathResponse, OpenedUnit,
};

pub const DESKTOP_WINDOW_TITLE_HINT: &str = "Mellos Workstation";

#[derive(Debug, Error)]
pub enum OpenError {
    #[error("failed to resolve path '{path}': {detail}")]
    InvalidPath { path: PathBuf, detail: String },
    #[error("daemon request failed: {0}")]
    Daemon(#[from] DaemonClientError),
    #[error("daemon returned invalid pty_id '{raw}': {detail}")]
    InvalidPtyId { raw: String, detail: String },
    #[error("terminal attach failed: {0}")]
    Attach(#[from] AttachError),
    #[error("the desktop app is not installed next to the CLI: no mellos-desktop.exe in '{dir}'")]
    DesktopBinaryNotFound { dir: PathBuf },
    #[error("failed to start the desktop app '{binary}': {detail}")]
    DesktopLaunchFailed { binary: PathBuf, detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenOptions {
    pub path: PathBuf,
    pub popup: bool,
    pub terminal: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum OpenCommandOutcome {
    FocusedDesktop {
        opened: OpenedUnit,
        launched_binary: PathBuf,
        launch_args: Vec<String>,
        focus_outcome: Option<FocusOutcome>,
    },
    LaunchedPopup {
        opened: OpenedUnit,
        launched_binary: PathBuf,
        launch_args: Vec<String>,
    },
    AttachedTerminal {
        opened: OpenedUnit,
        exit_code: Option<i32>,
    },
    UnmanagedDirectory {
        abs_path: String,
        guidance: String,
    },
}

/// The arguments `apps/desktop/src-tauri/src/window_launch.rs::parse_launch_args` reads:
/// `[--popup] --workspace <ws_id> --node <node_id> [--clicked-path <rel_path>]`.
pub fn build_desktop_launch_args(opened: &OpenedUnit, popup: bool) -> Vec<String> {
    let mut args = Vec::new();
    if popup {
        args.push("--popup".to_owned());
    }
    args.extend([
        "--workspace".to_owned(),
        opened.workspace_id.clone(),
        "--node".to_owned(),
        opened.node_id.clone(),
    ]);
    if let Some(clicked_path) = &opened.clicked_rel_path {
        args.extend(["--clicked-path".to_owned(), clicked_path.clone()]);
    }
    args
}

/// Normalizes a user-supplied filesystem path into a canonical absolute POSIX-slash string.
pub fn normalize_open_path(raw: &Path) -> Result<String, OpenError> {
    let abs = if raw.exists() {
        std::fs::canonicalize(raw).map_err(|err| OpenError::InvalidPath {
            path: raw.to_path_buf(),
            detail: err.to_string(),
        })?
    } else if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|err| OpenError::InvalidPath {
                path: raw.to_path_buf(),
                detail: err.to_string(),
            })?
            .join(raw)
    };

    let text = abs.to_string_lossy();
    let stripped = text
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!("//{rest}"))
        .or_else(|| text.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or_else(|| text.into_owned());
    Ok(stripped.replace('\\', "/"))
}

/// Locates the desktop executable installed next to the CLI.
pub fn find_sibling_desktop_binary(cli_exe: &Path) -> Option<PathBuf> {
    let candidates: &[&str] = if cfg!(windows) {
        &["mellos-desktop.exe", "Mellos Workstation.exe"]
    } else {
        &["mellos-desktop"]
    };
    let parent = cli_exe.parent()?;
    for name in candidates {
        let candidate = parent.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Executes `mellos open <path> [--popup] [--terminal]`.
pub async fn run_open_command(
    client: &BossDaemonClient,
    options: &OpenOptions,
    cli_exe: &Path,
) -> Result<OpenCommandOutcome, OpenError> {
    let abs_path = normalize_open_path(&options.path)?;
    let response = client
        .open_path(&OpenPathRequest {
            abs_path: abs_path.clone(),
        })
        .await?;
    let opened = match response {
        OpenPathResponse::UnmanagedDirectory => {
            return Ok(OpenCommandOutcome::UnmanagedDirectory {
                guidance: format!(
                    "Directory '{abs_path}' is not part of a Mellos workspace yet. Run `mellos init \"{abs_path}\"` to make it one."
                ),
                abs_path,
            });
        }
        OpenPathResponse::AttachedLive(opened)
        | OpenPathResponse::ResumedDormant(opened)
        | OpenPathResponse::StartedFresh(opened) => opened,
    };

    if options.terminal {
        let pty_id = PtyId::parse(&opened.pty_id).map_err(|err| OpenError::InvalidPtyId {
            raw: opened.pty_id.clone(),
            detail: err.to_string(),
        })?;
        let attach_result = attach_pty(client, &pty_id).await?;
        return Ok(OpenCommandOutcome::AttachedTerminal {
            opened,
            exit_code: attach_result.exit_code,
        });
    }

    let launch_args = build_desktop_launch_args(&opened, options.popup);
    // A second desktop process hands its arguments to the running one and exits
    // (tauri-plugin-single-instance), so launching is also how a running window is retargeted.
    let launched_binary = launch_desktop_with_args(cli_exe, &launch_args)?;
    if options.popup {
        return Ok(OpenCommandOutcome::LaunchedPopup {
            opened,
            launched_binary,
            launch_args,
        });
    }
    Ok(OpenCommandOutcome::FocusedDesktop {
        opened,
        launched_binary,
        launch_args,
        focus_outcome: try_focus_running_desktop(),
    })
}

fn try_focus_running_desktop() -> Option<FocusOutcome> {
    let title = NonEmptyText::parse(DESKTOP_WINDOW_TITLE_HINT)
        .expect("DESKTOP_WINDOW_TITLE_HINT is non-empty");
    focus_desktop_window(&WindowQuery::by_title(title)).ok()
}

#[allow(clippy::zombie_processes)]
fn launch_desktop_with_args(cli_exe: &Path, args: &[String]) -> Result<PathBuf, OpenError> {
    let desktop_bin =
        find_sibling_desktop_binary(cli_exe).ok_or_else(|| OpenError::DesktopBinaryNotFound {
            dir: cli_exe.parent().unwrap_or(cli_exe).to_path_buf(),
        })?;
    let child = Command::new(&desktop_bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| OpenError::DesktopLaunchFailed {
            binary: desktop_bin.clone(),
            detail: err.to_string(),
        })?;
    drop(child);
    Ok(desktop_bin)
}
