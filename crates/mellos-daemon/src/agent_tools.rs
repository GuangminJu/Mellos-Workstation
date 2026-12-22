use std::sync::Arc;

use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::runtime::{MAX_STATUS_SUMMARY_CHARS, ProgramActivity};
use mellos_core::data::text::NonEmptyText;
use mellos_pty::protocol::PtyId;
use mellos_pty::terminal_key::TerminalKey;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api_error::{ApiError, ApiErrorCode};
use crate::claude_inbox::ClaudeInbox;
use crate::id_gen::now_timestamp_ms;
use crate::orchestrator::{Orchestrator, node_not_found};
use crate::security::AgentPrincipal;
use crate::unit_creation::NewUnitRequest;

#[derive(Debug, Clone, Serialize)]
pub struct AgentToolResponse {
    pub ok: bool,
    pub tool: String,
    pub result: Value,
}

#[derive(Deserialize)]
struct TellSuperiorInput {
    body: String,
}

#[derive(Deserialize)]
struct TellUnitInput {
    to: String,
    body: String,
}

#[derive(Deserialize)]
struct UnitInput {
    to: String,
}

#[derive(Deserialize)]
struct ClaudeInboxInput {
    socket: String,
    token: String,
}

#[derive(Deserialize)]
struct SetAgentInput {
    to: String,
    agent: String,
}

#[derive(Deserialize)]
struct PressKeysInput {
    to: String,
    keys: Vec<String>,
}

#[derive(Deserialize)]
struct ReportStatusInput {
    summary: String,
}

#[derive(Deserialize)]
struct ProgramActivityInput {
    is: ReportedActivity,
}

/// What a program can say of itself through a command it runs at a turn's start or end.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReportedActivity {
    Working,
    AtInput,
    Failed,
}

impl Orchestrator {
    /// Runs the tool `tool_name` for the unit whose agent called it.
    pub async fn dispatch_agent_tool(
        self: &Arc<Self>,
        principal: &AgentPrincipal,
        tool_name: &str,
        payload: Value,
    ) -> Result<AgentToolResponse, ApiError> {
        let workspace_id = &principal.workspace_id;
        let caller = &principal.node_id;
        let result = match tool_name {
            "tell_superior" => {
                let input: TellSuperiorInput = parse_input(payload)?;
                let message = self
                    .tell_superior(workspace_id, caller, message_body(&input.body)?)
                    .await?;
                json!({ "message": message })
            }
            "tell_subordinate" => {
                let (to, body) = addressed_message(payload)?;
                let message = self
                    .tell_subordinate(workspace_id, caller, &to, body)
                    .await?;
                json!({ "message": message })
            }
            "tell_peer" => {
                let (to, body) = addressed_message(payload)?;
                let message = self.tell_peer(workspace_id, caller, &to, body).await?;
                json!({ "message": message })
            }
            "read_screen" => {
                let input: UnitInput = parse_input(payload)?;
                let screen =
                    self.read_subordinate_screen(workspace_id, caller, &unit_id(&input.to)?)?;
                json!(screen)
            }
            "press_keys" => {
                let input: PressKeysInput = parse_input(payload)?;
                let keys = input
                    .keys
                    .iter()
                    .map(|key| TerminalKey::parse_typed(key))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|err| ApiError::invalid_request(err.to_string()))?
                    .concat();
                self.press_subordinate_keys(workspace_id, caller, &unit_id(&input.to)?, &keys)?;
                json!({ "pressed": input.keys })
            }
            "confirm_started" => {
                let input: UnitInput = parse_input(payload)?;
                let unit = unit_id(&input.to)?;
                self.confirm_subordinate_started(workspace_id, caller, &unit)?;
                json!({ "started": unit })
            }
            "report_status" => self.report_status(principal, &parse_input(payload)?)?,
            "inbox" => json!({ "messages": self.collect_inbox(principal).await? }),
            "program_activity" => {
                let input: ProgramActivityInput = parse_input(payload)?;
                json!({ "noted": self.program_activity_reported(principal, input.is)? })
            }
            "compaction" => {
                json!({ "brief_change": self.brief_change_since_launch(principal)? })
            }
            "claude_inbox" => {
                let input: ClaudeInboxInput = parse_input(payload)?;
                let inbox = ClaudeInbox::parse(&input.socket, &input.token)
                    .map_err(|err| ApiError::invalid_request(err.to_string()))?;
                json!({ "opened": self.program_inbox_opened(principal, inbox)? })
            }
            "create_unit" => {
                let input: NewUnitRequest = parse_input(payload)?;
                let node_id = self.create_unit(workspace_id, caller, &input)?;
                json!({ "node_id": node_id })
            }
            "set_agent" => {
                let input: SetAgentInput = parse_input(payload)?;
                let agent = AgentKind::parse(&input.agent).map_err(|err| {
                    ApiError::invalid_request(format!("invalid agent '{}': {err}", input.agent))
                })?;
                let unit = unit_id(&input.to)?;
                self.set_subordinate_agent(workspace_id, caller, &unit, agent)
                    .await?;
                json!({ "unit": unit, "agent": input.agent })
            }
            "get_tree" => {
                let snapshot = self.get_tree_snapshot(workspace_id)?;
                json!({ "you": caller, "nodes": snapshot.nodes })
            }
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

    /// Hands the calling agent the messages that wait for it, as they are to be read.
    fn terminal_of(&self, principal: &AgentPrincipal) -> Result<Option<PtyId>, ApiError> {
        self.with_workspace(&principal.workspace_id, |ws| {
            Ok(ws
                .nodes_runtime
                .get(&principal.node_id)
                .and_then(|live| live.active_pty_id.clone()))
        })
    }

    fn program_activity_reported(
        &self,
        principal: &AgentPrincipal,
        reported: ReportedActivity,
    ) -> Result<bool, ApiError> {
        let activity = match reported {
            ReportedActivity::Working => ProgramActivity::Working,
            ReportedActivity::AtInput => ProgramActivity::AtInput,
            ReportedActivity::Failed => ProgramActivity::Failed,
        };
        Ok(self.terminal_of(principal)?.is_some_and(|pty_id| {
            self.terminal_mailboxes
                .program_activity_reported(&pty_id, activity)
        }))
    }

    /// Records where the calling agent's program takes messages.
    fn program_inbox_opened(
        &self,
        principal: &AgentPrincipal,
        inbox: ClaudeInbox,
    ) -> Result<bool, ApiError> {
        Ok(self
            .terminal_of(principal)?
            .is_some_and(|pty_id| self.terminal_mailboxes.program_inbox_opened(&pty_id, inbox)))
    }

    async fn collect_inbox(&self, principal: &AgentPrincipal) -> Result<Vec<String>, ApiError> {
        let terminal = self.terminal_of(principal)?;
        let Some(collected) = terminal.and_then(|pty_id| self.terminal_mailboxes.collect(&pty_id))
        else {
            return Ok(Vec::new());
        };
        // The delivery task ends with its terminal, whose agent is the caller.
        let messages = collected.await.unwrap_or_default();
        Ok(messages
            .into_iter()
            .map(|message| message.rendered)
            .collect())
    }

    fn report_status(
        &self,
        principal: &AgentPrincipal,
        input: &ReportStatusInput,
    ) -> Result<Value, ApiError> {
        let summary = NonEmptyText::parse_bounded(&input.summary, MAX_STATUS_SUMMARY_CHARS)
            .map_err(|err| ApiError::invalid_request(format!("invalid summary: {err}")))?;
        let now = now_timestamp_ms();
        let node_id = &principal.node_id;
        let event = self.with_workspace_mut(&principal.workspace_id, |ws| {
            let live = ws
                .nodes_runtime
                .get_mut(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            live.status_summary = Some(summary);
            live.status_at = Some(now);
            self.persist_node_session(ws, node_id, now)?;
            Ok(self.node_runtime_changed_event(ws, node_id))
        })?;
        if let Some(event) = event {
            let _ = self.events.publish(principal.workspace_id.clone(), event);
        }
        Ok(json!({ "status_at": now }))
    }
}

fn parse_input<T: DeserializeOwned>(payload: Value) -> Result<T, ApiError> {
    serde_json::from_value(payload)
        .map_err(|err| ApiError::invalid_request(format!("invalid tool input: {err}")))
}

fn addressed_message(payload: Value) -> Result<(NodeId, NonEmptyText), ApiError> {
    let input: TellUnitInput = parse_input(payload)?;
    Ok((unit_id(&input.to)?, message_body(&input.body)?))
}

fn unit_id(raw: &str) -> Result<NodeId, ApiError> {
    NodeId::parse(raw)
        .map_err(|err| ApiError::invalid_request(format!("invalid unit '{raw}': {err}")))
}

fn message_body(raw: &str) -> Result<NonEmptyText, ApiError> {
    NonEmptyText::parse(raw).map_err(|_| ApiError::invalid_request("body cannot be empty"))
}
