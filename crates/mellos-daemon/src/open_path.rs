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
                .is_some_and(|pty_id| self.pty_registry.get(pty_id).is_some());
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
        let (rel_dir, rel_display) = relative_dir_from_abs(
            &normalize_windows_path(abs_path),
            &opened.workspace.repo_root,
            is_file,
        );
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

fn normalize_windows_path(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned()
}

fn relative_dir_from_abs(
    abs_norm: &str,
    root_norm: &str,
    is_file: bool,
) -> (RelDirPath, Option<String>) {
    let root_clean = root_norm.trim_end_matches('/');
    if abs_norm.len() <= root_clean.len() {
        return (RelDirPath::root(), None);
    }
    let rel_raw = abs_norm[root_clean.len()..].trim_start_matches('/');
    if rel_raw.is_empty() {
        return (RelDirPath::root(), None);
    }
    let dir_part = if is_file {
        rel_raw.rsplit_once('/').map_or("", |(parent, _)| parent)
    } else {
        rel_raw
    };
    let rel_dir = if dir_part.is_empty() {
        RelDirPath::root()
    } else {
        RelDirPath::parse(dir_part).unwrap_or_else(|_| RelDirPath::root())
    };
    (rel_dir, Some(rel_raw.to_owned()))
}
