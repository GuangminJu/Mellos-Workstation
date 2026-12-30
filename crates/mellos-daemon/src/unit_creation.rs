use std::path::PathBuf;

use mellos_core::data::node::{AgentKind, ManagedNode, ModelName, NodeId};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::workspace::WorkspaceId;
use mellos_core::rules::path_ownership::resolve_dir_owner;
use mellos_core::rules::unit_files::{
    AUDITOR_DEFAULT_DISPLAY_NAME, AUDITOR_DEFAULT_ID, AUDITOR_UNIT_MISSION, derive_node_id_from_dir,
};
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
    #[serde(default)]
    pub model: Option<String>,
    pub mission: String,
}

/// Request body for creating the workspace's independent auditor unit in `.mellos/auditor/`.
#[derive(Debug, Clone, Deserialize)]
pub struct CreateAuditorRequest {
    #[serde(default)]
    pub display_name: Option<String>,
    pub agent: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub mission: Option<String>,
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
        let model = req
            .model
            .as_deref()
            .map(str::trim)
            .filter(|raw| !raw.is_empty())
            .map(|raw| {
                ModelName::parse(raw).map_err(|err| {
                    ApiError::invalid_request(format!("invalid model '{raw}': {err}"))
                })
            })
            .transpose()?;

        let (repo_root, node) = self.with_workspace(workspace_id, |ws| {
            let tree = &ws.config.topology;
            if tree.is_auditor(superior) {
                return Err(refused(
                    "the auditor unit cannot have subordinate units".to_owned(),
                ));
            }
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
            let id = derive_node_id_from_dir(&dir)
                .filter(|derived| tree.get(derived).is_none())
                .unwrap_or_else(generated_node_id);
            Ok((
                ws.repo_root.clone(),
                ManagedNode::new(id, display_name, dir.clone(), agent).with_model(model),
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

    /// Creates the workspace's independent auditor unit at `.mellos/auditor/`.
    pub fn create_auditor(
        &self,
        workspace_id: &WorkspaceId,
        req: &CreateAuditorRequest,
    ) -> Result<NodeId, ApiError> {
        let raw_name = req
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(AUDITOR_DEFAULT_DISPLAY_NAME);
        let display_name = NonEmptyText::parse(raw_name)
            .map_err(|_| ApiError::invalid_request("display_name cannot be empty"))?;
        let agent = AgentKind::parse(&req.agent).map_err(|err| {
            ApiError::invalid_request(format!("invalid agent '{}': {err}", req.agent))
        })?;
        let model = req
            .model
            .as_deref()
            .map(str::trim)
            .filter(|raw| !raw.is_empty())
            .map(|raw| {
                ModelName::parse(raw).map_err(|err| {
                    ApiError::invalid_request(format!("invalid model '{raw}': {err}"))
                })
            })
            .transpose()?;
        let mission = req
            .mission
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .unwrap_or(AUDITOR_UNIT_MISSION);

        let (repo_root, node) = self.with_workspace(workspace_id, |ws| {
            let tree = &ws.config.topology;
            if let Some(existing) = tree.auditor_id() {
                return Err(refused(format!(
                    "this workspace already has an auditor unit ('{existing}')"
                )));
            }
            let preferred_id = NodeId::parse(AUDITOR_DEFAULT_ID).expect("default auditor id");
            let id = if tree.get(&preferred_id).is_none() {
                preferred_id
            } else {
                generated_node_id()
            };
            Ok((
                ws.repo_root.clone(),
                ManagedNode::new(id, display_name, RelDirPath::auditor(), agent).with_model(model),
            ))
        })?;

        write_unit_files(&repo_root, &node, mission).map_err(|err| {
            ApiError::internal(format!("cannot write the auditor's files: {err}"))
        })?;
        self.reload_workspace(workspace_id)?;
        self.with_workspace(workspace_id, |ws| match &ws.topology_error {
            None => Ok(node.id().clone()),
            Some(error) => Err(refused(format!(
                "the auditor's files are written, but the tree does not load: {error}"
            ))),
        })
    }
}

fn refused(message: String) -> ApiError {
    ApiError::unprocessable(ApiErrorCode::TopologyValidationFailed, message, json!({}))
}

fn generated_node_id() -> NodeId {
    let id = generate_prefixed_id("unit")
        .to_ascii_lowercase()
        .replace('_', "-");
    NodeId::parse(&id).expect("a generated id is a valid node id")
}
