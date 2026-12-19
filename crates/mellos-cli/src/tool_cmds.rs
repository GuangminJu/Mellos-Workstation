use clap::Subcommand;
use serde_json::{Map, Value, json};
use thiserror::Error;

use crate::daemon_client::{AgentDaemonClient, AgentToolResponse, DaemonClientError};
use crate::tool_catalog::is_known_governance_tool;

#[derive(Debug, Error)]
pub enum ToolCommandError {
    #[error("unknown governance tool '{name}'")]
    UnknownTool { name: String },
    #[error("invalid JSON argument for '{field}': {detail}")]
    InvalidJsonArg { field: &'static str, detail: String },
    #[error("rejecting a work order requires --violated-rule, --alternative, and --tradeoff")]
    IncompleteRejection,
    #[error("daemon call failed: {0}")]
    Daemon(#[from] DaemonClientError),
}

#[derive(Debug, Clone, Subcommand)]
pub enum ThoughtAction {
    /// Share a note, yellow hesitation, or red alert (<= 140 chars) with evidence files.
    Share {
        #[arg(long)]
        level: String,
        #[arg(long)]
        category: String,
        #[arg(long)]
        summary: String,
        #[arg(long = "evidence", required = true)]
        evidence: Vec<String>,
        #[arg(long)]
        related_order_id: Option<String>,
        #[arg(long)]
        options_json: Option<String>,
    },
    /// Resolve an existing thought.
    Resolve {
        #[arg(long)]
        thought_id: String,
        #[arg(long)]
        resolution: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum StatusAction {
    /// Report current node status and runtime state hint.
    Set {
        #[arg(long)]
        summary: String,
        #[arg(long, default_value = "working")]
        state_hint: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum DirAction {
    /// Manager-only: create a managed subdirectory declaring its directory mode.
    Create {
        #[arg(long)]
        parent_node: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        mode: String,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        mission: String,
        #[arg(long)]
        non_goals: String,
        #[arg(long = "allowed-dep")]
        allowed_deps: Vec<String>,
        #[arg(long = "own-writable-glob")]
        own_writable_globs: Vec<String>,
        #[arg(long)]
        expires_at: Option<String>,
    },
    /// Manager-only: request deletion of a subdirectory (non-empty or managed requires BOSS).
    Delete {
        #[arg(long)]
        target_rel_path: String,
        #[arg(long)]
        reason: String,
    },
    /// Parent Manager-only: promote a Leaf node to Manager and designate child Leaf units.
    Promote {
        #[arg(long)]
        target_node: String,
        #[arg(long = "own-writable-glob")]
        own_writable_globs: Vec<String>,
        #[arg(long)]
        child_specs_json: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum OrderAction {
    /// Open a work order to a child or peer node.
    Open {
        #[arg(long)]
        to_node: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        intent: String,
        #[arg(long = "criterion", required = true)]
        acceptance_criteria: Vec<String>,
        #[arg(long)]
        group_id: Option<String>,
    },
    /// Accept, counter, or formally reject a work order.
    Respond {
        #[arg(long)]
        order_id: String,
        #[arg(long)]
        action: String,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        violated_rule: Option<String>,
        #[arg(long)]
        alternative: Option<String>,
        #[arg(long)]
        tradeoff: Option<String>,
    },
    /// Inspect assigned orders, BOSS events, and conflict rulings.
    Inbox {
        #[arg(long, default_value = "all")]
        filter: String,
    },
    /// Complete a work order (triggers Scope Gate + Sandbox isolation check).
    Complete {
        #[arg(long)]
        order_id: String,
        #[arg(long)]
        summary: String,
        #[arg(long)]
        verification_notes: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum WaiverAction {
    /// Request a time-bounded waiver (requires BOSS approval).
    Request {
        #[arg(long)]
        rule: String,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        expires_at: String,
        #[arg(long = "scope-file", required = true)]
        scope_files: Vec<String>,
    },
}

/// Pure payload builder mapping typed isomorphic CLI subcommands to `(tool_name, json_payload)`.
#[derive(Debug, Clone)]
pub struct ToolInvocation {
    pub tool_name: String,
    pub payload: Value,
}

impl ToolInvocation {
    pub fn raw_tool(name: &str, raw_json: &str) -> Result<Self, ToolCommandError> {
        let trimmed = name.trim();
        if !is_known_governance_tool(trimmed) {
            return Err(ToolCommandError::UnknownTool {
                name: trimmed.to_owned(),
            });
        }
        let payload: Value =
            serde_json::from_str(raw_json).map_err(|err| ToolCommandError::InvalidJsonArg {
                field: "--json",
                detail: err.to_string(),
            })?;
        if !payload.is_object() {
            return Err(ToolCommandError::InvalidJsonArg {
                field: "--json",
                detail: "payload must be a JSON object".to_owned(),
            });
        }
        Ok(Self {
            tool_name: trimmed.to_owned(),
            payload,
        })
    }

    pub fn from_thought(action: ThoughtAction) -> Result<Self, ToolCommandError> {
        match action {
            ThoughtAction::Share {
                level,
                category,
                summary,
                evidence,
                related_order_id,
                options_json,
            } => {
                let mut map = Map::new();
                map.insert("level".to_owned(), Value::String(level));
                map.insert("category".to_owned(), Value::String(category));
                map.insert("summary".to_owned(), Value::String(summary));
                map.insert("evidence".to_owned(), json!(evidence));
                if let Some(order_id) = related_order_id {
                    map.insert("related_order_id".to_owned(), Value::String(order_id));
                }
                if let Some(raw_opts) = options_json {
                    let parsed: Value = serde_json::from_str(&raw_opts).map_err(|err| {
                        ToolCommandError::InvalidJsonArg {
                            field: "--options-json",
                            detail: err.to_string(),
                        }
                    })?;
                    map.insert("options".to_owned(), parsed);
                }
                Ok(Self {
                    tool_name: "share_thought".to_owned(),
                    payload: Value::Object(map),
                })
            }
            ThoughtAction::Resolve {
                thought_id,
                resolution,
            } => Ok(Self {
                tool_name: "resolve_thought".to_owned(),
                payload: json!({
                    "thought_id": thought_id,
                    "resolution": resolution,
                }),
            }),
        }
    }

    pub fn from_status(action: StatusAction) -> Self {
        match action {
            StatusAction::Set {
                summary,
                state_hint,
            } => Self {
                tool_name: "report_status".to_owned(),
                payload: json!({
                    "summary": summary,
                    "state_hint": state_hint,
                }),
            },
        }
    }

    pub fn from_dir(action: DirAction) -> Result<Self, ToolCommandError> {
        match action {
            DirAction::Create {
                parent_node,
                name,
                mode,
                agent,
                mission,
                non_goals,
                allowed_deps,
                own_writable_globs,
                expires_at,
            } => {
                let mut map = Map::new();
                map.insert("parent_node".to_owned(), Value::String(parent_node));
                map.insert("name".to_owned(), Value::String(name));
                map.insert("mode".to_owned(), Value::String(mode));
                map.insert("mission".to_owned(), Value::String(mission));
                map.insert("non_goals".to_owned(), Value::String(non_goals));
                if let Some(agent) = agent {
                    map.insert("agent".to_owned(), Value::String(agent));
                }
                if !allowed_deps.is_empty() {
                    map.insert("allowed_deps".to_owned(), json!(allowed_deps));
                }
                if !own_writable_globs.is_empty() {
                    map.insert("own_writable_globs".to_owned(), json!(own_writable_globs));
                }
                if let Some(exp) = expires_at {
                    map.insert("expires_at".to_owned(), Value::String(exp));
                }
                Ok(Self {
                    tool_name: "create_directory_unit".to_owned(),
                    payload: Value::Object(map),
                })
            }
            DirAction::Delete {
                target_rel_path,
                reason,
            } => Ok(Self {
                tool_name: "request_delete_directory".to_owned(),
                payload: json!({
                    "target_rel_path": target_rel_path,
                    "reason": reason,
                }),
            }),
            DirAction::Promote {
                target_node,
                own_writable_globs,
                child_specs_json,
            } => {
                let child_specs: Value = serde_json::from_str(&child_specs_json).map_err(|err| {
                    ToolCommandError::InvalidJsonArg {
                        field: "--child-specs-json",
                        detail: err.to_string(),
                    }
                })?;
                if !child_specs.is_array() {
                    return Err(ToolCommandError::InvalidJsonArg {
                        field: "--child-specs-json",
                        detail: "must be a JSON array of child specs".to_owned(),
                    });
                }
                Ok(Self {
                    tool_name: "promote_leaf_to_manager".to_owned(),
                    payload: json!({
                        "target_node": target_node,
                        "own_writable_globs": own_writable_globs,
                        "child_specs": child_specs,
                    }),
                })
            }
        }
    }

    pub fn from_order(action: OrderAction) -> Result<Self, ToolCommandError> {
        match action {
            OrderAction::Open {
                to_node,
                title,
                intent,
                acceptance_criteria,
                group_id,
            } => {
                let mut map = Map::new();
                map.insert("to_node".to_owned(), Value::String(to_node));
                map.insert("title".to_owned(), Value::String(title));
                map.insert("intent".to_owned(), Value::String(intent));
                map.insert(
                    "acceptance_criteria".to_owned(),
                    json!(acceptance_criteria),
                );
                if let Some(gid) = group_id {
                    map.insert("group_id".to_owned(), Value::String(gid));
                }
                Ok(Self {
                    tool_name: "open_work_order".to_owned(),
                    payload: Value::Object(map),
                })
            }
            OrderAction::Respond {
                order_id,
                action,
                reason,
                violated_rule,
                alternative,
                tradeoff,
            } => {
                let mut map = Map::new();
                map.insert("order_id".to_owned(), Value::String(order_id));
                map.insert("action".to_owned(), Value::String(action.clone()));
                map.insert("reason".to_owned(), Value::String(reason));
                if action.eq_ignore_ascii_case("reject") {
                    let (Some(vr), Some(alt), Some(tf)) =
                        (violated_rule, alternative, tradeoff)
                    else {
                        return Err(ToolCommandError::IncompleteRejection);
                    };
                    if vr.trim().is_empty() || alt.trim().is_empty() || tf.trim().is_empty() {
                        return Err(ToolCommandError::IncompleteRejection);
                    }
                    map.insert("violated_rule".to_owned(), Value::String(vr));
                    map.insert("alternative".to_owned(), Value::String(alt));
                    map.insert("tradeoff".to_owned(), Value::String(tf));
                }
                Ok(Self {
                    tool_name: "respond_work_order".to_owned(),
                    payload: Value::Object(map),
                })
            }
            OrderAction::Inbox { filter } => Ok(Self {
                tool_name: "list_inbox".to_owned(),
                payload: json!({ "filter": filter }),
            }),
            OrderAction::Complete {
                order_id,
                summary,
                verification_notes,
            } => Ok(Self {
                tool_name: "complete_work_order".to_owned(),
                payload: json!({
                    "order_id": order_id,
                    "summary": summary,
                    "verification_notes": verification_notes,
                }),
            }),
        }
    }

    pub fn from_waiver(action: WaiverAction) -> Self {
        match action {
            WaiverAction::Request {
                rule,
                reason,
                expires_at,
                scope_files,
            } => Self {
                tool_name: "request_waiver".to_owned(),
                payload: json!({
                    "rule": rule,
                    "reason": reason,
                    "expires_at": expires_at,
                    "scope_files": scope_files,
                }),
            },
        }
    }

    pub fn topology(scope: &str) -> Self {
        Self {
            tool_name: "get_tree_topology".to_owned(),
            payload: json!({ "scope": scope }),
        }
    }

    pub fn build(kind: &str, wait: bool) -> Self {
        Self {
            tool_name: "run_build_test".to_owned(),
            payload: json!({
                "kind": kind,
                "wait": wait,
            }),
        }
    }
}

pub async fn execute_tool_invocation(
    client: &AgentDaemonClient,
    invocation: &ToolInvocation,
) -> Result<AgentToolResponse, ToolCommandError> {
    let response = client
        .call_tool(&invocation.tool_name, &invocation.payload)
        .await?;
    Ok(response)
}
