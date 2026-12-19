use std::path::PathBuf;

use mellos_core::data::node::{AgentKind, ManagedNode, NodeId};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::text::NonEmptyText;
use mellos_core::rules::path_ownership::resolve_dir_owner;
use mellos_store::workspaces::WorkspaceId;
use serde::Deserialize;
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::id_gen::generate_prefixed_id;
use crate::orchestrator::Orchestrator;
use crate::workspace_loader::write_unit_files;

/// The directory is relative to the repository root.
#[derive(Debug, Clone, Deserialize)]
pub struct NewUnitRequest {
    pub rel_dir: String,
    pub display_name: String,
    pub agent: String,
    pub mission: String,
}

impl Orchestrator {
    /// Makes the directory a unit directly under `superior`, creating the directory when it
    /// does not exist, and returns the new unit's id.
    pub fn create_unit(
        &self,
        workspace_id: &WorkspaceId,
        superior: &NodeId,
        req: &NewUnitRequest,
    ) -> Result<NodeId, ApiError> {
        let dir = RelDirPath::parse(&req.rel_dir)
            .map_err(|err| ApiError::invalid_request(format!("invalid rel_dir: {err}")))?;
        let display_name = NonEmptyText::parse(&req.display_name)
            .map_err(|_| ApiError::invalid_request("display_name cannot be empty"))?;
        let agent = AgentKind::parse(&req.agent).map_err(|err| {
            ApiError::invalid_request(format!("invalid agent '{}': {err}", req.agent))
        })?;

        let (repo_root, node) = self.with_workspace(workspace_id, |ws| {
            let tree = &ws.config.topology;
            let owner = resolve_dir_owner(tree, &dir);
            if owner.owner_dir == dir {
                return Err(refused(format!(
                    "'{dir}' is already the unit '{}'",
                    owner.owner_id
                )));
            }
            if &owner.owner_id != superior {
                return Err(refused(format!(
                    "'{dir}' lies in the unit '{}', so the new unit would be its subordinate, \
                     not a subordinate of '{superior}'",
                    owner.owner_id
                )));
            }
            let derived = derive_node_id_from_dir(&dir);
            let id = if tree.get(&derived).is_some() {
                generated_node_id()
            } else {
                derived
            };
            Ok((
                ws.repo_root.clone(),
                ManagedNode::new(id, display_name, dir.clone(), agent),
            ))
        })?;

        if let Some(file) = dir
            .segments()
            .scan(PathBuf::from(repo_root.as_str()), |path, segment| {
                path.push(segment);
                Some(path.clone())
            })
            .find(|path| path.is_file())
        {
            return Err(refused(format!(
                "'{}' is a file, so '{dir}' cannot be a directory",
                file.display()
            )));
        }
        write_unit_files(&repo_root, &node, &req.mission)
            .map_err(|err| ApiError::internal(format!("cannot write the unit's files: {err}")))?;
        self.reload_workspace(workspace_id)?;
        self.with_workspace(workspace_id, |ws| match &ws.topology_error {
            None => Ok(node.id().clone()),
            Some(error) => Err(refused(format!(
                "the unit's files are written, but the tree does not load: {error}"
            ))),
        })
    }
}

fn refused(message: String) -> ApiError {
    ApiError::unprocessable(ApiErrorCode::TopologyValidationFailed, message, json!({}))
}

/// The directory's path in lower-case kebab segments, e.g. `Source/GameCore` gives
/// `source/game-core`. A path with no ASCII letters or digits gives a generated id.
fn derive_node_id_from_dir(dir: &RelDirPath) -> NodeId {
    let segments: Vec<String> = dir
        .segments()
        .map(slugify_segment)
        .filter(|segment| !segment.is_empty())
        .collect();
    NodeId::parse(&segments.join("/")).unwrap_or_else(|_| generated_node_id())
}

fn generated_node_id() -> NodeId {
    let id = generate_prefixed_id("unit")
        .to_ascii_lowercase()
        .replace('_', "-");
    NodeId::parse(&id).expect("a generated id is a valid node id")
}

fn slugify_segment(seg: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for ch in seg.chars() {
        if ch.is_ascii_uppercase() {
            if prev_lower && !out.ends_with('-') {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            prev_lower = false;
        } else if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_lower = ch.is_ascii_lowercase();
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
            prev_lower = false;
        }
    }
    out.trim_matches('-').to_owned()
}
