use std::path::Path;
use std::sync::Arc;

use mellos_core::data::node::NodeId;
use mellos_core::data::paths::{RelDirPath, RelFilePath};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::NodeGateState;
use mellos_core::rules::path_ownership::{
    WriteAccessDecision, evaluate_write_access, resolve_dir_owner, resolve_owner,
};
use mellos_core::rules::voice_policy::VoiceEvent;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::id_gen::now_timestamp_ms;
use crate::orchestrator::Orchestrator;
use crate::security::AgentPrincipal;
use crate::workspace_loader::{inspect_directory_contents, node_abs_dir};

#[derive(Debug, Clone, Deserialize)]
pub struct AgentHookRequest {
    pub agent: String,
    pub event: String,
    pub tool_name: Option<String>,
    #[serde(default)]
    pub target_paths: Vec<String>,
    pub command_line: Option<String>,
    #[serde(default)]
    pub raw_payload: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct SuggestedActionDto {
    pub tool: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_node: Option<NodeId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentHookResponse {
    pub decision: &'static str,
    pub reason: Option<String>,
    pub suggested_action: Option<SuggestedActionDto>,
    pub prompt_prefix: Option<String>,
}

impl AgentHookResponse {
    const fn allow(prompt_prefix: Option<String>) -> Self {
        Self {
            decision: "allow",
            reason: None,
            suggested_action: None,
            prompt_prefix,
        }
    }

    fn deny(reason: impl Into<String>, suggested_action: Option<SuggestedActionDto>) -> Self {
        Self {
            decision: "deny",
            reason: Some(reason.into()),
            suggested_action,
            prompt_prefix: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentToolResponse {
    pub ok: bool,
    pub tool: String,
    pub result: Value,
}

impl Orchestrator {
    /// Evaluates a native CLI hook event (`POST /api/v1/agent/hook`) for an authenticated agent.
    pub fn evaluate_agent_hook(
        &self,
        principal: &AgentPrincipal,
        req: &AgentHookRequest,
    ) -> Result<AgentHookResponse, ApiError> {
        let now = now_timestamp_ms();
        let (repo_root, active_branch, tree, gate_state, waivers, unread_boss_msgs) =
            self.with_workspace(&principal.workspace_id, |ws| {
                let live = ws.nodes_runtime.get(&principal.node_id);
                let gate = if ws.emergency_brake_active {
                    NodeGateState::EmergencyBrake {
                        reason: ws.emergency_brake_reason.clone(),
                    }
                } else {
                    live.map_or(NodeGateState::Open, |l| l.gate_state.clone())
                };
                let waivers = self.collect_active_waivers(ws, now)?;
                let recent_boss = live
                    .map(|l| l.boss_inbox.iter().rev().take(2).cloned().collect::<Vec<_>>())
                    .unwrap_or_default();
                Ok((
                    ws.repo_root.clone(),
                    ws.branch.clone(),
                    ws.config.topology.clone(),
                    gate,
                    waivers,
                    recent_boss,
                ))
            })?;

        if active_branch != principal.branch {
            return Ok(AgentHookResponse::deny(
                format!(
                    "Workspace switched branch from '{}' to '{}'. Stop edits and re-attach on the active branch.",
                    principal.branch, active_branch
                ),
                None,
            ));
        }

        match req.event.trim() {
            "user_prompt_submit" => {
                return Ok(build_prompt_submit_response(&gate_state, &unread_boss_msgs));
            }
            "post_tool_use" | "stop" => {
                let _ = self.with_workspace_mut(&principal.workspace_id, |ws| {
                    if let Some(live) = ws.nodes_runtime.get_mut(&principal.node_id) {
                        live.last_active_at = now;
                    }
                    Ok(())
                });
                return Ok(AgentHookResponse::allow(None));
            }
            "pre_tool_use" => {}
            other => {
                return Err(ApiError::invalid_request(format!(
                    "unsupported hook event '{other}'"
                )));
            }
        }

        self.evaluate_pre_tool_use(principal, req, repo_root.as_str(), &tree, &gate_state, &waivers, now)
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_pre_tool_use(
        &self,
        principal: &AgentPrincipal,
        req: &AgentHookRequest,
        repo_root_str: &str,
        tree: &mellos_core::data::tree::TreeTopology,
        gate_state: &NodeGateState,
        waivers: &[mellos_core::data::waiver::Waiver],
        now: mellos_core::data::timestamp::TimestampMs,
    ) -> Result<AgentHookResponse, ApiError> {
        if let Some(cmd_line) = req.command_line.as_deref()
            && let Some(denial) = evaluate_dangerous_command(cmd_line, gate_state)
        {
            self.record_boundary_block(&principal.workspace_id, &principal.node_id, &denial, now);
            return Ok(denial);
        }

        if is_read_only_tool(req.tool_name.as_deref()) {
            if let Some(denial) =
                self.evaluate_read_only_targets(principal, req, repo_root_str, tree)
            {
                self.record_boundary_block(&principal.workspace_id, &principal.node_id, &denial, now);
                return Ok(denial);
            }
            return Ok(AgentHookResponse::allow(None));
        }

        if is_delete_directory_tool(req.tool_name.as_deref()) {
            for raw_target in &req.target_paths {
                if let Some(denial) = self.evaluate_hook_dir_delete(
                    principal,
                    repo_root_str,
                    tree,
                    raw_target,
                    gate_state,
                )? {
                    self.record_boundary_block(
                        &principal.workspace_id,
                        &principal.node_id,
                        &denial,
                        now,
                    );
                    return Ok(denial);
                }
            }
        }

        if is_mutating_tool(req.tool_name.as_deref()) && req.target_paths.is_empty()
            && let Some(denial) = check_gate_block_for_mutating_tool(&principal.node_id, gate_state)
        {
            return Ok(denial);
        }

        for raw_path in &req.target_paths {
            let Some(rel_file) = normalize_target_to_rel_file(repo_root_str, raw_path) else {
                let denial = AgentHookResponse::deny(
                    format!(
                        "Path '{raw_path}' escapes workspace root or targets protected metadata (.git/.mellos)."
                    ),
                    None,
                );
                self.record_boundary_block(&principal.workspace_id, &principal.node_id, &denial, now);
                return Ok(denial);
            };

            let decision =
                evaluate_write_access(tree, &principal.node_id, &rel_file, gate_state, waivers, now);
            if !decision.is_allowed() {
                let denial = format_write_denial(&principal.node_id, &rel_file, &decision);
                self.record_boundary_block(&principal.workspace_id, &principal.node_id, &denial, now);
                return Ok(denial);
            }
        }

        Ok(AgentHookResponse::allow(None))
    }

    fn evaluate_read_only_targets(
        &self,
        principal: &AgentPrincipal,
        req: &AgentHookRequest,
        repo_root_str: &str,
        tree: &mellos_core::data::tree::TreeTopology,
    ) -> Option<AgentHookResponse> {
        let actor_node = tree.get(&principal.node_id)?;
        let actor_is_sandbox = actor_node.mode().is_sandbox();
        let tmp_dir_str = self.paths.tmp_dir.to_string_lossy().replace('\\', "/");

        for raw_path in &req.target_paths {
            if path_is_within_dir(&tmp_dir_str, raw_path) {
                continue;
            }
            if is_repo_mellos_governance_read(repo_root_str, raw_path) {
                continue;
            }
            let Some(owner_id) = resolve_read_target_owner(repo_root_str, tree, raw_path) else {
                return Some(AgentHookResponse::deny(
                    format!(
                        "Read target '{raw_path}' escapes workspace root or targets protected .git metadata."
                    ),
                    None,
                ));
            };
            let Some(owner_node) = tree.get(&owner_id) else {
                continue;
            };
            let target_is_sandbox = owner_node.mode().is_sandbox();
            if !actor_is_sandbox && target_is_sandbox {
                return Some(AgentHookResponse::deny(
                    format!(
                        "Formal node '{}' cannot read from Sandbox node '{}' ('{raw_path}'). Formal code must stay isolated from Sandbox.",
                        principal.node_id, owner_id
                    ),
                    None,
                ));
            }
            if actor_is_sandbox && !target_is_sandbox {
                return Some(AgentHookResponse::deny(
                    format!(
                        "Sandbox node '{}' cannot read formal codebase node '{}' ('{raw_path}').",
                        principal.node_id, owner_id
                    ),
                    None,
                ));
            }
        }
        None
    }

    fn evaluate_hook_dir_delete(
        &self,
        principal: &AgentPrincipal,
        repo_root_str: &str,
        tree: &mellos_core::data::tree::TreeTopology,
        raw_target: &str,
        gate_state: &NodeGateState,
    ) -> Result<Option<AgentHookResponse>, ApiError> {
        match gate_state {
            NodeGateState::EmergencyBrake { .. } => {
                return Ok(Some(AgentHookResponse::deny(
                    "Emergency Brake is active; directory deletion blocked.",
                    None,
                )));
            }
            NodeGateState::SoftPaused { thought_id, .. } => {
                return Ok(Some(AgentHookResponse::deny(
                    format!("Node is Soft-Paused on thought '{thought_id}'; directory deletion blocked."),
                    None,
                )));
            }
            NodeGateState::Open => {}
        }

        let Some(rel_dir) = normalize_target_to_rel_dir(repo_root_str, raw_target) else {
            return Ok(Some(AgentHookResponse::deny(
                format!("Cannot delete path outside workspace root: '{raw_target}'"),
                None,
            )));
        };

        let abs = node_abs_dir(
            &mellos_core::data::paths::RepoRoot::parse(repo_root_str).expect("valid root"),
            &rel_dir,
        );
        let (is_empty, file_count) = inspect_directory_contents(&abs).unwrap_or((false, 1));
        let managed_at = tree.get_by_dir(&rel_dir);
        let managed_desc = tree.managed_descendants_under(&rel_dir);
        let is_managed = managed_at.is_some() || !managed_desc.is_empty();

        if !is_empty || is_managed {
            let reason = NonEmptyText::parse(&format!(
                "Hook intercepted deletion of '{rel_dir}' ({file_count} files, managed={is_managed})"
            ))
            .expect("non-empty");
            let approval = self.create_pending_delete_approval(
                &principal.workspace_id,
                &principal.node_id,
                &rel_dir,
                managed_at.map(|n| n.id().clone()),
                !is_empty,
                is_managed,
                file_count,
                &reason,
            )?;
            return Ok(Some(AgentHookResponse::deny(
                format!(
                    "Non-empty or managed directory '{}' requires BOSS approval (approval_id='{}').",
                    rel_dir, approval.id
                ),
                Some(SuggestedActionDto {
                    tool: "request_delete_directory".to_owned(),
                    to_node: None,
                }),
            )));
        }

        Ok(None)
    }

    fn record_boundary_block(
        &self,
        workspace_id: &mellos_store::workspaces::WorkspaceId,
        node_id: &NodeId,
        denial: &AgentHookResponse,
        now: mellos_core::data::timestamp::TimestampMs,
    ) {
        let _ = self.with_workspace_mut(workspace_id, |ws| {
            *ws.boundary_blocks_count.entry(node_id.clone()).or_insert(0) += 1;
            let display_name = ws
                .config
                .topology
                .get(node_id)
                .map_or_else(
                    || NonEmptyText::parse(node_id.as_str()).expect("non-empty"),
                    |n| n.display_name().clone(),
                );
            if let Some(reason_str) = &denial.reason
                && let Ok(summary) = NonEmptyText::parse(reason_str)
            {
                let evt = VoiceEvent::BoundaryViolation {
                    node_id: node_id.clone(),
                    display_name,
                    summary,
                };
                let _ = self.trigger_voice_event(ws, &evt, now);
            }
            Ok(())
        });
    }

    /// Dispatches one of the 13 isomorphic governance tools (`POST /api/v1/agent/tool/:name`).
    pub async fn dispatch_agent_tool(
        self: &Arc<Self>,
        principal: &AgentPrincipal,
        tool_name: &str,
        payload: Value,
    ) -> Result<AgentToolResponse, ApiError> {
        let result = match tool_name {
            "share_thought" => self.tool_share_thought(principal, payload)?,
            "resolve_thought" => self.tool_resolve_thought(principal, payload)?,
            "report_status" => self.tool_report_status(principal, payload)?,
            "create_directory_unit" => self.tool_create_directory_unit(principal, payload)?,
            "request_delete_directory" => self.tool_request_delete_directory(principal, payload)?,
            "promote_leaf_to_manager" => self.tool_promote_leaf_to_manager(principal, payload)?,
            "open_work_order" => self.tool_open_work_order(principal, payload)?,
            "respond_work_order" => self.tool_respond_work_order(principal, payload)?,
            "list_inbox" => self.tool_list_inbox(principal, payload)?,
            "complete_work_order" => self.tool_complete_work_order(principal, payload).await?,
            "request_waiver" => self.tool_request_waiver(principal, payload)?,
            "get_tree_topology" => self.tool_get_tree_topology(principal, payload)?,
            "run_build_test" => self.tool_run_build_test(principal, payload).await?,
            unknown => {
                return Err(ApiError::not_found(
                    ApiErrorCode::InvalidRequest,
                    format!("unknown agent tool '{unknown}'"),
                ));
            }
        };

        Ok(AgentToolResponse {
            ok: true,
            tool: tool_name.to_owned(),
            result,
        })
    }
}

fn build_prompt_submit_response(
    gate_state: &NodeGateState,
    unread_boss_msgs: &[crate::orchestrator::BossInboxEvent],
) -> AgentHookResponse {
    let mut prefix_lines = Vec::new();
    if let NodeGateState::SoftPaused { thought_id, reason } = gate_state {
        prefix_lines.push(format!(
            "[MELLOS SOFT-PAUSE ACTIVE on {thought_id}: {} — writes blocked until BOSS rules]",
            reason.as_str()
        ));
    } else if matches!(gate_state, NodeGateState::EmergencyBrake { .. }) {
        prefix_lines
            .push("[MELLOS EMERGENCY BRAKE ACTIVE — all writes paused by BOSS]".to_owned());
    }
    for msg in unread_boss_msgs {
        prefix_lines.push(format!("[MELLOS BOSS INBOX]: {}", msg.message));
    }
    let prefix = if prefix_lines.is_empty() {
        None
    } else {
        Some(prefix_lines.join("\n"))
    };
    AgentHookResponse::allow(prefix)
}

fn check_gate_block_for_mutating_tool(
    node_id: &NodeId,
    gate_state: &NodeGateState,
) -> Option<AgentHookResponse> {
    match gate_state {
        NodeGateState::EmergencyBrake { reason } => {
            let msg = reason.as_ref().map_or_else(
                || "Emergency Brake is active; BOSS paused all writes.".to_owned(),
                |r| format!("Emergency Brake active: {}", r.as_str()),
            );
            Some(AgentHookResponse::deny(msg, None))
        }
        NodeGateState::SoftPaused { thought_id, reason } => Some(AgentHookResponse::deny(
            format!(
                "Node '{node_id}' is Soft-Paused pending BOSS ruling on thought '{thought_id}': {}",
                reason.as_str()
            ),
            None,
        )),
        NodeGateState::Open => None,
    }
}

fn evaluate_dangerous_command(
    command_line: &str,
    gate_state: &NodeGateState,
) -> Option<AgentHookResponse> {
    let lower = command_line.to_ascii_lowercase();
    if lower.contains("git push") || lower.contains("git reset --hard") || lower.contains("git clean -f") {
        return Some(AgentHookResponse::deny(
            "Destructive Git operation or `git push` is strictly forbidden for managed agents; only BOSS may push or rewrite history.",
            None,
        ));
    }
    if lower.contains("rm -rf")
        || lower.contains("rmdir /s")
        || (lower.contains("remove-item") && lower.contains("-recurse"))
    {
        return Some(AgentHookResponse::deny(
            "Direct recursive directory deletion via shell is forbidden; call `request_delete_directory` so BOSS approval is enforced.",
            Some(SuggestedActionDto {
                tool: "request_delete_directory".to_owned(),
                to_node: None,
            }),
        ));
    }

    match gate_state {
        NodeGateState::EmergencyBrake { .. } if looks_like_mutating_shell(&lower) => {
            Some(AgentHookResponse::deny(
                "Emergency Brake is active; mutating shell commands are paused by BOSS.",
                None,
            ))
        }
        NodeGateState::SoftPaused { thought_id, .. } if looks_like_mutating_shell(&lower) => {
            Some(AgentHookResponse::deny(
                format!("Soft-Pause active on thought '{thought_id}'; mutating shell commands are blocked pending BOSS ruling."),
                None,
            ))
        }
        _ => None,
    }
}

fn looks_like_mutating_shell(lower: &str) -> bool {
    lower.contains(" > ")
        || lower.contains(" >> ")
        || lower.contains("set-content")
        || lower.contains("out-file")
        || lower.contains("git commit")
        || lower.contains("del ")
        || lower.contains("rm ")
        || lower.contains("mv ")
}

fn is_read_only_tool(tool_name: Option<&str>) -> bool {
    let Some(name) = tool_name else {
        return false;
    };
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "read"
            | "read_file"
            | "readfile"
            | "view_file"
            | "viewfile"
            | "view_file_outline"
            | "view_code_item"
            | "grep"
            | "grep_search"
            | "grepsearch"
            | "glob"
            | "find_by_name"
            | "find_files"
            | "ls"
            | "list_dir"
            | "listdir"
            | "list_files"
            | "search_files"
            | "rg"
            | "ripgrep"
            | "cat"
    )
}

fn path_is_within_dir(base_dir: &str, raw_path: &str) -> bool {
    let normalized = raw_path.trim().replace('\\', "/");
    let base = base_dir.trim_end_matches('/');
    if base.is_empty() || normalized.split('/').any(|seg| seg == "..") {
        return false;
    }
    let (p, b) = if cfg!(windows) {
        (normalized.to_ascii_lowercase(), base.to_ascii_lowercase())
    } else {
        (normalized, base.to_owned())
    };
    p == b || p.starts_with(&format!("{b}/"))
}

fn strip_repo_prefix_for_read(repo_root_str: &str, raw_path: &str) -> Option<String> {
    let normalized = raw_path.trim().replace('\\', "/");
    if normalized.is_empty() || normalized.split('/').any(|seg| seg == "..") {
        return None;
    }
    let root_clean = repo_root_str.trim_end_matches('/');
    let rel = if Path::new(raw_path).is_absolute() || normalized.contains(':') {
        let (a, r) = if cfg!(windows) {
            (normalized.to_ascii_lowercase(), root_clean.to_ascii_lowercase())
        } else {
            (normalized.clone(), root_clean.to_owned())
        };
        if a == r {
            String::new()
        } else if a.starts_with(&format!("{r}/")) {
            normalized[root_clean.len() + 1..].to_owned()
        } else {
            return None;
        }
    } else {
        normalized
    };
    let clean = rel.trim_start_matches("./").trim_end_matches('/').to_owned();
    if clean.split('/').any(|seg| seg.eq_ignore_ascii_case(".git")) {
        return None;
    }
    Some(clean)
}

fn is_repo_mellos_governance_read(repo_root_str: &str, raw_path: &str) -> bool {
    let Some(rel) = strip_repo_prefix_for_read(repo_root_str, raw_path) else {
        return false;
    };
    rel.split('/').any(|seg| seg.eq_ignore_ascii_case(".mellos"))
}

fn resolve_read_target_owner(
    repo_root_str: &str,
    tree: &mellos_core::data::tree::TreeTopology,
    raw_path: &str,
) -> Option<NodeId> {
    let rel = strip_repo_prefix_for_read(repo_root_str, raw_path)?;
    if rel.is_empty() || rel == "." {
        return Some(tree.root_id().clone());
    }
    if let Ok(rel_file) = RelFilePath::parse(&rel) {
        return Some(resolve_owner(tree, &rel_file).owner_id);
    }
    if let Ok(rel_dir) = RelDirPath::parse(&rel) {
        return Some(resolve_dir_owner(tree, &rel_dir).owner_id);
    }
    let static_prefix: Vec<&str> = rel
        .split('/')
        .take_while(|seg| !seg.contains('*') && !seg.contains('?'))
        .collect();
    if static_prefix.is_empty() {
        return Some(tree.root_id().clone());
    }
    let prefix_joined = static_prefix.join("/");
    RelDirPath::parse(&prefix_joined)
        .ok()
        .map(|d| resolve_dir_owner(tree, &d).owner_id)
}

fn is_delete_directory_tool(tool_name: Option<&str>) -> bool {
    let Some(name) = tool_name else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.contains("delete") && (lower.contains("dir") || lower.contains("folder"))
        || lower.contains("rmdir")
        || lower.contains("remove_dir")
}

fn is_mutating_tool(tool_name: Option<&str>) -> bool {
    let Some(name) = tool_name else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.contains("write")
        || lower.contains("edit")
        || lower.contains("patch")
        || lower.contains("replace")
        || lower.contains("create")
        || lower.contains("delete")
        || lower.contains("remove")
}

fn normalize_target_to_rel_file(repo_root_str: &str, raw_path: &str) -> Option<RelFilePath> {
    let normalized = raw_path
        .trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned();
    let root_clean = repo_root_str.trim_end_matches('/');

    let candidate = if Path::new(raw_path).is_absolute() || normalized.contains(':') {
        let (a, r) = if cfg!(windows) {
            (normalized.to_ascii_lowercase(), root_clean.to_ascii_lowercase())
        } else {
            (normalized.clone(), root_clean.to_owned())
        };
        if !a.starts_with(&format!("{r}/")) {
            return None;
        }
        &normalized[root_clean.len() + 1..]
    } else {
        normalized.as_str()
    };

    RelFilePath::parse(candidate).ok()
}

fn normalize_target_to_rel_dir(repo_root_str: &str, raw_path: &str) -> Option<RelDirPath> {
    let normalized = raw_path.trim().replace('\\', "/").trim_end_matches('/').to_owned();
    let root_clean = repo_root_str.trim_end_matches('/');

    let candidate = if Path::new(raw_path).is_absolute() || normalized.contains(':') {
        let (a, r) = if cfg!(windows) {
            (normalized.to_ascii_lowercase(), root_clean.to_ascii_lowercase())
        } else {
            (normalized.clone(), root_clean.to_owned())
        };
        if a == r {
            return Some(RelDirPath::root());
        }
        if !a.starts_with(&format!("{r}/")) {
            return None;
        }
        &normalized[root_clean.len() + 1..]
    } else {
        normalized.as_str()
    };

    RelDirPath::parse(candidate).ok()
}

fn format_write_denial(
    actor: &NodeId,
    target: &RelFilePath,
    decision: &WriteAccessDecision,
) -> AgentHookResponse {
    match decision {
        WriteAccessDecision::DeniedEmergencyPaused => AgentHookResponse::deny(
            "Emergency Brake is active; BOSS has paused all agent writes.",
            None,
        ),
        WriteAccessDecision::DeniedSoftPaused { thought_id, reason } => AgentHookResponse::deny(
            format!(
                "Node '{actor}' is Soft-Paused pending BOSS ruling on thought '{thought_id}': {}",
                reason.as_str()
            ),
            None,
        ),
        WriteAccessDecision::DeniedLeafOutsideOwnSubtree { target_owner }
        | WriteAccessDecision::DeniedOutsideOwnSubtree { target_owner } => AgentHookResponse::deny(
            format!(
                "Path '{}' belongs to node '{target_owner}', not '{actor}'. Use open_work_order(to_node='{target_owner}', ...) instead.",
                target.as_str()
            ),
            Some(SuggestedActionDto {
                tool: "open_work_order".to_owned(),
                to_node: Some(target_owner.clone()),
            }),
        ),
        WriteAccessDecision::DeniedManagerCannotWriteChildSubtree { child_owner } => {
            AgentHookResponse::deny(
                format!(
                    "Manager node '{actor}' cannot directly edit code in child subtree '{child_owner}' ('{}'). Delegate via open_work_order.",
                    target.as_str()
                ),
                Some(SuggestedActionDto {
                    tool: "open_work_order".to_owned(),
                    to_node: Some(child_owner.clone()),
                }),
            )
        }
        WriteAccessDecision::DeniedManagerOutsideOwnWritableGlobs => AgentHookResponse::deny(
            format!(
                "Manager '{actor}' may only write files matching own_writable_globs; '{}' is outside permitted globs.",
                target.as_str()
            ),
            Some(SuggestedActionDto {
                tool: "request_waiver".to_owned(),
                to_node: None,
            }),
        ),
        WriteAccessDecision::DeniedContractRequiresApproval { contract_node, .. } => {
            AgentHookResponse::deny(
                format!(
                    "Path '{}' belongs to Contract node '{contract_node}'. Request approval or open a work order before modifying shared contracts.",
                    target.as_str()
                ),
                Some(SuggestedActionDto {
                    tool: "request_waiver".to_owned(),
                    to_node: Some(contract_node.clone()),
                }),
            )
        }
        WriteAccessDecision::DeniedFormalNodeCannotTouchSandbox { sandbox_node } => {
            AgentHookResponse::deny(
                format!(
                    "Sandbox isolation violation: formal node '{actor}' cannot touch Sandbox '{sandbox_node}' ('{}').",
                    target.as_str()
                ),
                None,
            )
        }
        WriteAccessDecision::DeniedSandboxCannotTouchFormalNode { target_owner } => {
            AgentHookResponse::deny(
                format!(
                    "Sandbox isolation violation: Sandbox node '{actor}' cannot write to formal node '{target_owner}' ('{}').",
                    target.as_str()
                ),
                None,
            )
        }
        WriteAccessDecision::DeniedSandboxExpired { expired_at } => AgentHookResponse::deny(
            format!("Sandbox '{actor}' expired at {}; writes are blocked.", expired_at.to_rfc3339()),
            None,
        ),
        WriteAccessDecision::DeniedTargetFrozen { target_owner } => AgentHookResponse::deny(
            format!(
                "Target path '{}' belongs to Frozen read-only node '{target_owner}'.",
                target.as_str()
            ),
            Some(SuggestedActionDto {
                tool: "request_waiver".to_owned(),
                to_node: None,
            }),
        ),
        WriteAccessDecision::DeniedFrozenActor | WriteAccessDecision::DeniedActorNotFound => {
            AgentHookResponse::deny(
                format!("Actor node '{actor}' is frozen or unknown and cannot write files."),
                None,
            )
        }
        WriteAccessDecision::Allowed | WriteAccessDecision::AllowedByWaiver { .. } => {
            AgentHookResponse::allow(None)
        }
    }
}
