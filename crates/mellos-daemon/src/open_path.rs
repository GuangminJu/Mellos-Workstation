use std::path::Path;
use std::sync::Arc;

use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::workspace::WorkspaceId;
use mellos_core::rules::path_ownership::resolve_dir_owner;
use mellos_core::rules::unit_files::{MELLOS_DIR_NAME, PROJECT_TOML_FILE_NAME};
use mellos_pty::protocol::PtyId;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};

use crate::api_error::ApiError;
use crate::orchestrator::Orchestrator;
use crate::session_lifecycle::WakeNodeRequest;

#[derive(Debug, Clone, Deserialize)]
pub struct OpenPathRequest {
    pub abs_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpenedUnit {
    pub workspace_id: WorkspaceId,
    pub node_id: NodeId,
    pub clicked_rel_path: Option<String>,
    pub agent: AgentKind,
    pub pty_id: PtyId,
    pub session_id: Option<NonEmptyText>,
    pub popup_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum OpenPathResponse {
    /// No directory at or above the path holds `.mellos/project.toml`.
    UnmanagedDirectory,
    AttachedLive(OpenedUnit),
    ResumedDormant(OpenedUnit),
    StartedFresh(OpenedUnit),
}

impl Orchestrator {
    /// Opens the terminal of the unit that owns `abs_path`, starting its agent when needed.
    pub async fn open_path(
        self: &Arc<Self>,
        req: &OpenPathRequest,
    ) -> Result<OpenPathResponse, ApiError> {
        let abs_path = req.abs_path.trim();
        if abs_path.is_empty() {
            return Err(ApiError::invalid_request("abs_path cannot be empty"));
        }
        let Some((workspace_id, clicked_dir, clicked_rel_path)) =
            self.locate_workspace_for_abs_path(abs_path)?
        else {
            return Ok(OpenPathResponse::UnmanagedDirectory);
        };

        let (node_id, was_live, had_session) = self.with_workspace(&workspace_id, |ws| {
            let owner_id = resolve_dir_owner(&ws.config.topology, &clicked_dir).owner_id;
            let live = ws.nodes_runtime.get(&owner_id);
            let was_live = live
                .and_then(|live| live.active_pty_id.as_ref())
                .is_some_and(|pty_id| {
                    self.pty_registry
                        .get(pty_id)
                        .is_some_and(|session| session.is_alive())
                });
            let had_session = live.is_some_and(|live| live.session_id.is_some());
            Ok((owner_id, was_live, had_session))
        })?;

        let wake = self
            .wake_node(
                &workspace_id,
                &node_id,
                &WakeNodeRequest {
                    clicked_rel_path: clicked_rel_path.clone(),
                    ..WakeNodeRequest::default()
                },
            )
            .await?;
        let opened = OpenedUnit {
            popup_url: build_popup_url(&workspace_id, &node_id, clicked_rel_path.as_deref()),
            workspace_id,
            node_id,
            clicked_rel_path,
            agent: wake.agent,
            pty_id: wake.pty_id,
            session_id: wake.session_id,
        };
        Ok(if was_live {
            OpenPathResponse::AttachedLive(opened)
        } else if had_session {
            OpenPathResponse::ResumedDormant(opened)
        } else {
            OpenPathResponse::StartedFresh(opened)
        })
    }

    fn locate_workspace_for_abs_path(
        self: &Arc<Self>,
        abs_path: &str,
    ) -> Result<Option<(WorkspaceId, RelDirPath, Option<String>)>, ApiError> {
        let probe_path = Path::new(abs_path);
        let is_file = probe_path.is_file();

        // The nearest ancestor holding `.mellos/project.toml` is the workspace: a project
        // initialized inside another one is its own workspace, not a unit of the outer one.
        let start = if is_file {
            probe_path.parent()
        } else {
            Some(probe_path)
        };
        let Some(workspace_dir) = start.and_then(|start| {
            start.ancestors().find(|dir| {
                dir.join(MELLOS_DIR_NAME)
                    .join(PROJECT_TOML_FILE_NAME)
                    .exists()
            })
        }) else {
            return Ok(None);
        };

        let opened = self.open_workspace(&workspace_dir.display().to_string())?;
        let (rel_dir, rel_display) =
            relative_dir_from_abs(abs_path, &opened.workspace.repo_root, is_file);
        Ok(Some((opened.workspace.id, rel_dir, rel_display)))
    }
}

fn build_popup_url(
    workspace_id: &WorkspaceId,
    node_id: &NodeId,
    clicked_rel_path: Option<&str>,
) -> String {
    let encoded_node = utf8_percent_encode(node_id.as_str(), NON_ALPHANUMERIC).to_string();
    match clicked_rel_path {
        Some(rel) if !rel.is_empty() => {
            let encoded_path = utf8_percent_encode(rel, NON_ALPHANUMERIC).to_string();
            format!(
                "index.html?mode=popup&workspace={}&node={encoded_node}&clicked_path={encoded_path}",
                workspace_id.as_str()
            )
        }
        _ => format!(
            "index.html?mode=popup&workspace={}&node={encoded_node}",
            workspace_id.as_str()
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PathRoot {
    Posix,
    WindowsDrive(char),
    Unc { server: String, share: String },
}

impl PathRoot {
    fn is_case_insensitive(&self) -> bool {
        matches!(self, Self::WindowsDrive(_) | Self::Unc { .. })
    }

    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Posix, Self::Posix) => true,
            (Self::WindowsDrive(a), Self::WindowsDrive(b)) => a == b,
            (
                Self::Unc {
                    server: s1,
                    share: sh1,
                },
                Self::Unc {
                    server: s2,
                    share: sh2,
                },
            ) => folded_eq(s1, s2) && folded_eq(sh1, sh2),
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
struct ParsedAbsPath {
    root: PathRoot,
    segments: Vec<String>,
}

fn is_windows_drive_prefix(normalized: &str) -> bool {
    let bytes = normalized.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn folded_eq(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

fn segments_match(a: &str, b: &str, case_insensitive: bool) -> bool {
    if case_insensitive {
        folded_eq(a, b)
    } else {
        a == b
    }
}

fn parse_abs_path(raw: &str) -> Option<ParsedAbsPath> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let replaced = trimmed.replace('\\', "/");

    let (root, rest) = if let Some(after_unc) = replaced.strip_prefix("//") {
        let mut parts = after_unc.splitn(3, '/');
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        if server.is_empty() || share.is_empty() {
            return None;
        }
        let tail = parts.next().unwrap_or("");
        (
            PathRoot::Unc {
                server: server.to_owned(),
                share: share.to_owned(),
            },
            tail,
        )
    } else if is_windows_drive_prefix(&replaced) {
        let bytes = replaced.as_bytes();
        if bytes.len() < 3 || bytes[2] != b'/' {
            return None;
        }
        let drive = (bytes[0] as char).to_ascii_uppercase();
        (PathRoot::WindowsDrive(drive), &replaced[3..])
    } else {
        let after_slash = replaced.strip_prefix('/')?;
        (PathRoot::Posix, after_slash)
    };

    let segments = rest
        .split('/')
        .filter(|seg| !seg.is_empty())
        .map(str::to_owned)
        .collect();

    Some(ParsedAbsPath { root, segments })
}

fn relative_dir_from_abs(
    abs_path: &str,
    repo_root: &str,
    is_file: bool,
) -> (RelDirPath, Option<String>) {
    let (Some(abs), Some(root)) = (parse_abs_path(abs_path), parse_abs_path(repo_root)) else {
        return (RelDirPath::root(), None);
    };
    if !abs.root.matches(&root.root) || abs.segments.len() <= root.segments.len() {
        return (RelDirPath::root(), None);
    }

    let case_insensitive = root.root.is_case_insensitive();
    if !abs
        .segments
        .iter()
        .zip(&root.segments)
        .all(|(a, b)| segments_match(a, b, case_insensitive))
    {
        return (RelDirPath::root(), None);
    }

    let remaining = &abs.segments[root.segments.len()..];
    let rel_display = remaining.join("/");
    let dir_segments = if is_file {
        &remaining[..remaining.len() - 1]
    } else {
        remaining
    };
    let rel_dir = if dir_segments.is_empty() {
        RelDirPath::root()
    } else {
        RelDirPath::parse(&dir_segments.join("/")).unwrap_or_else(|_| RelDirPath::root())
    };
    (rel_dir, Some(rel_display))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    use mellos_adapters::generic::{CustomAgentRegistry, CustomAgentSpec};
    use mellos_core::data::node::CustomAgentName;
    use mellos_pty::spawn::SpawnSpec;

    use super::*;
    use crate::server::{DaemonOptions, start_daemon};

    fn long_lived_agent() -> CustomAgentSpec {
        let (program, start_args) = if cfg!(windows) {
            (
                PathBuf::from("cmd.exe"),
                vec![
                    "/Q".to_owned(),
                    "/C".to_owned(),
                    "ping -n 30 127.0.0.1 >nul".to_owned(),
                ],
            )
        } else {
            (
                PathBuf::from("/bin/sh"),
                vec!["-c".to_owned(), "sleep 30".to_owned()],
            )
        };
        CustomAgentSpec {
            name: CustomAgentName::parse("open-path-shell").expect("valid custom agent"),
            program,
            start_args,
            continue_args: None,
            extra_env: BTreeMap::new(),
        }
    }

    fn short_exit_spec() -> SpawnSpec {
        if cfg!(windows) {
            SpawnSpec::new("cmd.exe").expect("cmd").with_args(vec![
                "/Q".to_owned(),
                "/C".to_owned(),
                "exit 0".to_owned(),
            ])
        } else {
            SpawnSpec::new("/bin/sh")
                .expect("sh")
                .with_args(vec!["-c".to_owned(), "exit 0".to_owned()])
        }
    }

    #[tokio::test]
    async fn open_path_treats_exited_active_pty_as_not_live_and_wakes_new_session() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        let data = dir.path().join("data");
        fs::create_dir_all(repo.join(".mellos")).expect("mellos dir");
        fs::write(
            repo.join(".mellos/project.toml"),
            "schema_version = 1\nname = \"Test\"\n",
        )
        .expect("project.toml");
        fs::write(
            repo.join(".mellos/node.toml"),
            "schema_version = 1\nid = \"root\"\ndisplay_name = \"Root\"\nagent = \"open-path-shell\"\n",
        )
        .expect("node.toml");
        fs::write(repo.join(".mellos/CHARTER.md"), "# Root\n").expect("charter");

        let mut custom_agents = CustomAgentRegistry::empty();
        custom_agents.insert(long_lived_agent());

        let daemon = start_daemon(DaemonOptions {
            data_dir: Some(data),
            port: 0,
            fallback_ephemeral_port: true,
            write_discovery_file: false,
            custom_agents: Some(custom_agents),
            ..DaemonOptions::default()
        })
        .await
        .expect("start daemon");

        let orch = daemon.orchestrator();
        let opened_ws = orch
            .open_workspace(&repo.display().to_string())
            .expect("open workspace");
        let ws_id = opened_ws.workspace.id;
        let root_id = NodeId::parse("root").expect("root");

        // Spawn a short-lived PTY directly without the exit monitor so the dead session
        // remains registered in `pty_registry` while `active_pty_id` still points to it.
        let dead_session = orch
            .pty_registry()
            .spawn_session(&short_exit_spec())
            .expect("spawn dead session");
        let mut exit_rx = dead_session.watch_exit();
        while exit_rx.borrow().is_none() {
            tokio::time::timeout(Duration::from_secs(5), exit_rx.changed())
                .await
                .expect("dead session should exit")
                .expect("exit watch open");
        }
        assert!(!dead_session.is_alive());
        let dead_pty_id = dead_session.id().clone();

        // Case 1: previous session_id exists -> ResumedDormant (not AttachedLive).
        orch.with_workspace_mut(&ws_id, |ws| {
            let live = ws.nodes_runtime.get_mut(&root_id).expect("live");
            live.active_pty_id = Some(dead_pty_id.clone());
            live.session_id = Some(NonEmptyText::parse("prior-session").expect("session id"));
            Ok(())
        })
        .expect("seed dead session");

        let resp = orch
            .open_path(&OpenPathRequest {
                abs_path: repo.display().to_string(),
            })
            .await
            .expect("open_path");
        let new_pty_id = match resp {
            OpenPathResponse::ResumedDormant(unit) => {
                assert_ne!(unit.pty_id, dead_pty_id);
                unit.pty_id
            }
            other => panic!("expected ResumedDormant for exited session, got {other:?}"),
        };
        assert!(orch.pty_registry().get(&dead_pty_id).is_none());
        assert!(
            orch.pty_registry()
                .get(&new_pty_id)
                .is_some_and(|session| session.is_alive())
        );

        daemon.shutdown().await;
    }

    #[test]
    fn relative_dir_handles_repeated_slashes_with_multibyte_utf8() {
        let (rel_dir, rel_display) = relative_dir_from_abs("/tmp//中文/sub", "/tmp/中文", false);
        assert_eq!(rel_dir.as_str(), "sub");
        assert_eq!(rel_display.as_deref(), Some("sub"));

        let (rel_dir, rel_display) = relative_dir_from_abs(
            "/tmp//中文工作区///Source//中文模块/文件.rs",
            "/tmp/中文工作区",
            true,
        );
        assert_eq!(rel_dir.as_str(), "Source/中文模块");
        assert_eq!(rel_display.as_deref(), Some("Source/中文模块/文件.rs"));
    }

    #[test]
    fn relative_dir_handles_repeated_slashes_with_ascii() {
        let (rel_dir, rel_display) =
            relative_dir_from_abs("/tmp//repo///Source//GameCore/", "/tmp/repo", false);
        assert_eq!(rel_dir.as_str(), "Source/GameCore");
        assert_eq!(rel_display.as_deref(), Some("Source/GameCore"));
    }

    #[test]
    fn relative_dir_rejects_partial_name_prefix_mismatch() {
        let (rel_dir, rel_display) = relative_dir_from_abs("/tmp/repo2/sub", "/tmp/repo", false);
        assert!(rel_dir.is_root());
        assert_eq!(rel_display, None);
    }

    #[test]
    fn relative_dir_enforces_exact_case_on_posix() {
        let (rel_dir, rel_display) = relative_dir_from_abs("/tmp/Repo/sub", "/tmp/repo", false);
        assert!(rel_dir.is_root());
        assert_eq!(rel_display, None);
    }

    #[test]
    fn relative_dir_handles_windows_drive_casing_and_preserves_rel_case() {
        let (rel_dir, rel_display) = relative_dir_from_abs(
            r"c:\Work\\MyRepo\Source\GameCore\Player.rs",
            "C:/work/myrepo",
            true,
        );
        assert_eq!(rel_dir.as_str(), "Source/GameCore");
        assert_eq!(rel_display.as_deref(), Some("Source/GameCore/Player.rs"));

        let (rel_dir, rel_display) =
            relative_dir_from_abs(r"d:\Work\MyRepo\Sub", "C:/work/myrepo", false);
        assert!(rel_dir.is_root());
        assert_eq!(rel_display, None);
    }

    #[test]
    fn relative_dir_handles_unc_roots() {
        let (rel_dir, rel_display) = relative_dir_from_abs(
            r"\\Server\Share\\Repo\Src\Main.rs",
            "//server/share/repo",
            true,
        );
        assert_eq!(rel_dir.as_str(), "Src");
        assert_eq!(rel_display.as_deref(), Some("Src/Main.rs"));

        let (rel_dir, rel_display) = relative_dir_from_abs(
            r"\\OtherServer\Share\Repo\Src",
            "//server/share/repo",
            false,
        );
        assert!(rel_dir.is_root());
        assert_eq!(rel_display, None);
    }

    #[test]
    fn relative_dir_handles_root_equal_paths() {
        let (rel_dir, rel_display) = relative_dir_from_abs("/tmp//repo/", "/tmp/repo", false);
        assert!(rel_dir.is_root());
        assert_eq!(rel_display, None);

        let (rel_dir, rel_display) = relative_dir_from_abs(r"c:\Repo\", "C:/repo", false);
        assert!(rel_dir.is_root());
        assert_eq!(rel_display, None);
    }

    #[test]
    fn relative_dir_handles_file_directly_in_workspace_root() {
        let (rel_dir, rel_display) =
            relative_dir_from_abs("/tmp/repo/README.md", "/tmp/repo", true);
        assert!(rel_dir.is_root());
        assert_eq!(rel_display.as_deref(), Some("README.md"));
    }
}
