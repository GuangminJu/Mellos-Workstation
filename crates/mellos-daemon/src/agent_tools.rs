use std::sync::Arc;

use mellos_core::data::node::{AgentKind, ModelName, NodeId};
use mellos_core::data::runtime::{MAX_STATUS_SUMMARY_CHARS, ProgramActivity};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::ticket::{TicketActor, TicketId};
use mellos_pty::protocol::PtyId;
use mellos_pty::terminal_key::TerminalKey;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api_error::{ApiError, ApiErrorCode};
use crate::auditor::{DEFAULT_AUDIT_MESSAGES_LIMIT, DEFAULT_CONVERSATION_LIMIT};
use crate::collect_call::COLLECT_CALL;
use crate::id_gen::now_timestamp_ms;
use crate::orchestrator::{Orchestrator, node_not_found};
use crate::program_activity_fusion::OutOfBandSource;
use crate::security::AgentPrincipal;
use crate::terminal_delivery::AgyHookKind;
use crate::tickets::{
    CreateTicketRequest, ListTicketsOptions, UpdateTicketRequest, parse_optional_status,
};
use crate::unit_conversation::write_agy_conversation_if_changed;
use crate::unit_creation::NewUnitRequest;
use crate::waiting_messages::TurnNews;
use crate::workspace_loader::node_mellos_dir;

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
struct AuditorTellUnitInput {
    to: String,
    body: String,
    #[serde(default)]
    wake: bool,
}

#[derive(Deserialize)]
struct ReadConversationInput {
    to: String,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct ReadMessagesInput {
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

#[derive(Deserialize)]
struct UnitInput {
    to: String,
}

#[derive(Deserialize)]
struct WaitInput {
    turn: TurnNews,
}

#[derive(Deserialize)]
struct SetAgentInput {
    to: String,
    agent: String,
}

#[derive(Deserialize)]
struct SetModelInput {
    to: String,
    #[serde(default)]
    model: Option<String>,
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
struct TicketListInput {
    #[serde(default)]
    assignee: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    parent_id: Option<String>,
    #[serde(default)]
    mine: bool,
}

#[derive(Deserialize)]
struct TicketShowInput {
    id: String,
}

#[derive(Deserialize)]
struct TicketCreateInput {
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    assignee: Option<String>,
    #[serde(default)]
    priority: Option<String>,
    #[serde(default)]
    parent_id: Option<String>,
}

#[derive(Deserialize)]
struct TicketUpdateInput {
    id: String,
    #[serde(flatten)]
    patch: UpdateTicketRequest,
}

#[derive(Deserialize)]
struct TicketCommentInput {
    id: String,
    body: String,
}

#[derive(Deserialize)]
struct ProgramActivityInput {
    #[serde(alias = "activity")]
    is: ReportedActivity,
    source: Option<String>,
    conversation_id: Option<String>,
    session_id: Option<String>,
    transcript_path: Option<String>,
    last_assistant_message: Option<String>,
}

/// What a program can say of itself through a command it runs at a turn's start or end, or via
/// `agy`'s `--settings` `title` command.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReportedActivity {
    Working,
    AtInput,
    Blocked,
    /// At its input line, because a person broke the turn off.
    Interrupted,
    Failed,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AgyHookEventInput {
    PreInvocation,
    Stop,
}

#[derive(Deserialize)]
struct AgyHookInput {
    event: AgyHookEventInput,
    conversation_id: Option<String>,
    transcript_path: Option<String>,
    termination_reason: Option<String>,
    continuation_active: Option<bool>,
    #[allow(dead_code)]
    fully_idle: Option<bool>,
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
            "tell_superior" | "tell_subordinate" | "tell_peer" | "tell_unit"
            | "read_conversation" | "read_messages" => {
                self.dispatch_messaging_or_auditor_tool(workspace_id, caller, tool_name, payload)?
            }
            "read_screen" => {
                let input: UnitInput = parse_input(payload)?;
                let screen =
                    self.read_subordinate_screen(workspace_id, caller, &unit_id(&input.to)?)?;
                json!(screen)
            }
            "press_keys" => {
                let input: PressKeysInput = parse_input(payload)?;
                let keys = parse_terminal_keys(&input.keys)?;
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
                json!({ "noted": self.program_activity_reported(principal, &input)? })
            }
            "agy_hook" => {
                let input: AgyHookInput = parse_input(payload)?;
                json!({ "messages": self.handle_agy_hook(principal, input).await? })
            }
            "compaction" => {
                json!({ "brief_change": self.brief_change_since_launch(principal)? })
            }
            "wait_for_messages" => {
                let input: WaitInput = parse_input(payload)?;
                json!({ "call": self.wait_for_call(principal, input.turn).await? })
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
            "set_model" => {
                let input: SetModelInput = parse_input(payload)?;
                let model = parse_optional_model(input.model.as_deref())?;
                let unit = unit_id(&input.to)?;
                self.set_subordinate_model(workspace_id, caller, &unit, model.clone())
                    .await?;
                json!({ "unit": unit, "model": model })
            }
            "get_tree" => {
                let snapshot = self.get_tree_snapshot(workspace_id)?;
                json!({ "you": caller, "nodes": snapshot.nodes })
            }
            "ticket_list" | "ticket_show" | "ticket_create" | "ticket_update"
            | "ticket_comment" => {
                self.dispatch_ticket_tool(workspace_id, caller, tool_name, payload)?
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

    fn dispatch_messaging_or_auditor_tool(
        self: &Arc<Self>,
        workspace_id: &mellos_core::data::workspace::WorkspaceId,
        caller: &NodeId,
        tool_name: &str,
        payload: Value,
    ) -> Result<Value, ApiError> {
        match tool_name {
            "tell_superior" => {
                let input: TellSuperiorInput = parse_input(payload)?;
                let message =
                    self.tell_superior(workspace_id, caller, message_body(&input.body)?)?;
                Ok(json!({ "message": message }))
            }
            "tell_subordinate" => {
                let (to, body) = addressed_message(payload)?;
                let message = self.tell_subordinate(workspace_id, caller, &to, body)?;
                Ok(json!({ "message": message }))
            }
            "tell_peer" => {
                let (to, body) = addressed_message(payload)?;
                let message = self.tell_peer(workspace_id, caller, &to, body)?;
                Ok(json!({ "message": message }))
            }
            "tell_unit" => {
                let input: AuditorTellUnitInput = parse_input(payload)?;
                let message = self.tell_unit_as_auditor(
                    workspace_id,
                    caller,
                    &unit_id(&input.to)?,
                    message_body(&input.body)?,
                    input.wake,
                )?;
                Ok(json!({ "message": message }))
            }
            "read_conversation" => {
                let input: ReadConversationInput = parse_input(payload)?;
                let view = self.read_unit_conversation(
                    workspace_id,
                    caller,
                    &unit_id(&input.to)?,
                    input.limit.unwrap_or(DEFAULT_CONVERSATION_LIMIT),
                )?;
                Ok(json!(view))
            }
            "read_messages" => {
                let input: ReadMessagesInput = parse_input(payload)?;
                let filter = input
                    .unit
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(unit_id)
                    .transpose()?;
                let messages = self.read_workspace_messages_as_auditor(
                    workspace_id,
                    caller,
                    filter.as_ref(),
                    input.limit.unwrap_or(DEFAULT_AUDIT_MESSAGES_LIMIT),
                )?;
                Ok(json!({ "messages": messages }))
            }
            _ => unreachable!("routed only for auditor tools"),
        }
    }

    fn dispatch_ticket_tool(
        self: &Arc<Self>,
        workspace_id: &mellos_core::data::workspace::WorkspaceId,
        caller: &NodeId,
        tool_name: &str,
        payload: Value,
    ) -> Result<Value, ApiError> {
        let actor = TicketActor::Unit {
            node_id: caller.clone(),
        };
        match tool_name {
            "ticket_list" => {
                let input: TicketListInput = parse_input(payload)?;
                let assignee = if input.mine {
                    Some(caller.clone())
                } else {
                    input
                        .assignee
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(unit_id)
                        .transpose()?
                };
                let status = parse_optional_status(input.status.as_deref())?;
                let parent_id = input
                    .parent_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|raw| {
                        TicketId::parse(raw).map_err(|err| {
                            ApiError::invalid_request(format!("invalid parent_id '{raw}': {err}"))
                        })
                    })
                    .transpose()?;
                let tickets = self.list_tickets(
                    workspace_id,
                    &ListTicketsOptions {
                        assignee,
                        status,
                        parent_id,
                    },
                )?;
                Ok(json!({ "tickets": tickets }))
            }
            "ticket_show" => {
                let input: TicketShowInput = parse_input(payload)?;
                let detail = self.get_ticket_detail(workspace_id, &input.id)?;
                Ok(json!(detail))
            }
            "ticket_create" => {
                let input: TicketCreateInput = parse_input(payload)?;
                let ticket = self.create_ticket(
                    workspace_id,
                    &actor,
                    &CreateTicketRequest {
                        title: input.title,
                        description: input.description,
                        assignee: input
                            .assignee
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| caller.as_str().to_owned()),
                        priority: input.priority,
                        parent_id: input.parent_id,
                    },
                )?;
                Ok(json!({ "ticket": ticket }))
            }
            "ticket_update" => {
                let input: TicketUpdateInput = parse_input(payload)?;
                let ticket = self.update_ticket(workspace_id, &actor, &input.id, &input.patch)?;
                Ok(json!({ "ticket": ticket }))
            }
            "ticket_comment" => {
                let input: TicketCommentInput = parse_input(payload)?;
                let (comment, ticket) =
                    self.add_ticket_comment(workspace_id, &actor, &input.id, &input.body)?;
                Ok(json!({ "comment": comment, "ticket": ticket }))
            }
            _ => unreachable!("routed only for ticket tools"),
        }
    }

    fn terminal_of(&self, principal: &AgentPrincipal) -> Result<Option<PtyId>, ApiError> {
        self.with_workspace(&principal.workspace_id, |ws| {
            Ok(ws
                .nodes_runtime
                .get(&principal.node_id)
                .and_then(|live| live.active_pty_id.clone()))
        })
    }

    fn persist_agy_conversation_if_present(
        &self,
        principal: &AgentPrincipal,
        conversation_id: Option<&str>,
    ) -> Result<(), ApiError> {
        let Some(conversation_id) = conversation_id.map(str::trim).filter(|id| !id.is_empty())
        else {
            return Ok(());
        };
        let mellos_dir = self.with_workspace(&principal.workspace_id, |ws| {
            let node = ws
                .config
                .topology
                .get(&principal.node_id)
                .ok_or_else(|| node_not_found(&principal.node_id))?;
            Ok(node_mellos_dir(&ws.repo_root, node.dir()))
        })?;
        write_agy_conversation_if_changed(&mellos_dir, conversation_id)
            .map(|_| ())
            .map_err(ApiError::internal)
    }

    fn program_activity_reported(
        self: &Arc<Self>,
        principal: &AgentPrincipal,
        input: &ProgramActivityInput,
    ) -> Result<bool, ApiError> {
        self.persist_agy_conversation_if_present(principal, input.conversation_id.as_deref())?;
        self.record_agent_transcript_hint(
            &principal.workspace_id,
            &principal.node_id,
            input.session_id.as_deref(),
            input.transcript_path.as_deref(),
        );
        if let Some(last_msg) = input.last_assistant_message.as_deref() {
            self.record_claude_assistant_message(
                &principal.workspace_id,
                &principal.node_id,
                last_msg,
            );
        }
        let source = OutOfBandSource::parse(input.source.as_deref());
        let activity = match input.is {
            ReportedActivity::Working => ProgramActivity::Working,
            ReportedActivity::AtInput | ReportedActivity::Interrupted => ProgramActivity::AtInput,
            ReportedActivity::Blocked => ProgramActivity::Blocked,
            ReportedActivity::Failed => ProgramActivity::Failed,
        };
        let interrupted = matches!(input.is, ReportedActivity::Interrupted);
        Ok(self.terminal_of(principal)?.is_some_and(|pty_id| {
            self.terminal_mailboxes.program_activity_reported(
                &pty_id,
                source,
                activity,
                interrupted,
            )
        }))
    }

    /// Handles `agy`'s `PreInvocation` and `Stop` hooks: records conversation id and transcript
    /// path, updates out-of-band state, refreshes structured replies on `Stop`, and atomically
    /// collects deliverable inbox messages when appropriate.
    async fn handle_agy_hook(
        self: &Arc<Self>,
        principal: &AgentPrincipal,
        input: AgyHookInput,
    ) -> Result<Vec<String>, ApiError> {
        self.persist_agy_conversation_if_present(principal, input.conversation_id.as_deref())?;
        self.record_agent_transcript_hint(
            &principal.workspace_id,
            &principal.node_id,
            None,
            input.transcript_path.as_deref(),
        );
        let kind = match input.event {
            AgyHookEventInput::PreInvocation => AgyHookKind::PreInvocation,
            AgyHookEventInput::Stop => AgyHookKind::Stop,
        };
        if kind == AgyHookKind::Stop {
            self.refresh_agy_replies_after_stop(&principal.workspace_id, &principal.node_id);
        }
        let terminal = self.terminal_of(principal)?;
        let Some(collected) = terminal.and_then(|pty_id| {
            self.terminal_mailboxes.agy_hook(
                &pty_id,
                kind,
                input.termination_reason,
                input.continuation_active,
            )
        }) else {
            return Ok(Vec::new());
        };
        let messages = collected.await.unwrap_or_default();
        let stored: Vec<_> = messages
            .iter()
            .filter_map(|message| message.stored)
            .collect();
        self.messages_were_read(&stored)?;
        Ok(messages
            .into_iter()
            .map(|message| message.rendered)
            .collect())
    }

    /// Answers when messages wait for the calling agent, with what to tell it; `None` when a
    /// newer command waits instead or the agent has ended.
    async fn wait_for_call(
        &self,
        principal: &AgentPrincipal,
        turn: TurnNews,
    ) -> Result<Option<&'static str>, ApiError> {
        let called = self
            .terminal_of(principal)?
            .and_then(|pty_id| self.terminal_mailboxes.wait_for_call(&pty_id, turn));
        Ok(match called {
            Some(called) => called.await.ok().map(|()| COLLECT_CALL),
            None => None,
        })
    }

    /// Hands the calling agent the messages that wait for it, as they are to be read.
    async fn collect_inbox(&self, principal: &AgentPrincipal) -> Result<Vec<String>, ApiError> {
        let terminal = self.terminal_of(principal)?;
        let Some(collected) = terminal.and_then(|pty_id| self.terminal_mailboxes.collect(&pty_id))
        else {
            return Ok(Vec::new());
        };
        // The delivery task ends with its terminal, whose agent is the caller.
        let messages = collected.await.unwrap_or_default();
        let stored: Vec<_> = messages
            .iter()
            .filter_map(|message| message.stored)
            .collect();
        self.messages_were_read(&stored)?;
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

fn parse_optional_model(raw: Option<&str>) -> Result<Option<ModelName>, ApiError> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            ModelName::parse(value)
                .map_err(|err| ApiError::invalid_request(format!("invalid model '{value}': {err}")))
        })
        .transpose()
}

fn parse_terminal_keys(raw_keys: &[String]) -> Result<Vec<TerminalKey>, ApiError> {
    raw_keys
        .iter()
        .map(|key| TerminalKey::parse_typed(key))
        .collect::<Result<Vec<_>, _>>()
        .map(|parts| parts.concat())
        .map_err(|err| ApiError::invalid_request(err.to_string()))
}
