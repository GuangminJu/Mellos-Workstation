use std::time::Duration;

use clap::{Subcommand, ValueEnum};
use serde_json::{Map, Value, json};

use crate::daemon_client::{
    AgentDaemonClient, AgentToolResponse, DEFAULT_HTTP_TIMEOUT, DaemonClientError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ReportedActivity {
    Working,
    AtInput,
    Interrupted,
    Failed,
}

/// What the turn does at the moment the wait begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TurnNews {
    TurnRuns,
    TurnEnded,
    TurnBrokenOff,
}

/// The tools of a managed agent, as commands of its shell.
#[derive(Debug, Clone, Subcommand)]
pub enum ToolCommand {
    /// Print the messages that wait for you and take them out of your inbox.
    Inbox,
    /// Send a question or a result to your superior.
    TellSuperior {
        #[arg(long)]
        body: String,
    },
    /// Send a plan or an assignment to one of your direct subordinates.
    TellSubordinate {
        #[arg(long)]
        to: String,
        #[arg(long)]
        body: String,
    },
    /// Tell a unit under the same superior something it should know now.
    TellPeer {
        #[arg(long)]
        to: String,
        #[arg(long)]
        body: String,
    },
    /// Auditor only: send a one-way corrective message to any unit in the workspace.
    TellUnit {
        #[arg(long)]
        to: String,
        #[arg(long)]
        body: String,
        /// Wake the target unit if it is currently dormant (by default dormant units queue the message without waking).
        #[arg(long)]
        wake: bool,
    },
    /// Auditor only: read the structured conversation history, charter, and instructions of any unit.
    ReadConversation {
        #[arg(long)]
        to: String,
        /// Maximum number of recent entries to return (default: 40, max: 200).
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Auditor only: read recent inter-unit messages across the workspace (optionally filtered to one unit).
    ReadMessages {
        #[arg(long)]
        unit: Option<String>,
        /// Maximum number of recent messages to return (default: 50, max: 200).
        #[arg(long)]
        limit: Option<u32>,
    },
    /// Show the terminal screen of one of your direct subordinates (or any running unit, for the auditor).
    ReadScreen {
        #[arg(long)]
        to: String,
    },
    /// Press keys in the terminal of one of your direct subordinates.
    PressKeys {
        #[arg(long)]
        to: String,
        /// Each is enter, esc, tab, space, up, down, left, right, or text to type (letters,
        /// digits, punctuation marks and spaces), as in `--keys "/model sonnet" enter`.
        #[arg(long, num_args = 1.., required = true)]
        keys: Vec<String>,
    },
    /// Say that a direct subordinate is past its start-up screens.
    ConfirmStarted {
        #[arg(long)]
        to: String,
    },
    /// Record what you are doing now (at most 200 characters).
    ReportStatus {
        #[arg(long)]
        summary: String,
    },
    /// Make a directory inside your own unit a new unit that reports to you.
    CreateUnit {
        /// Relative to the repository root.
        #[arg(long)]
        rel_dir: String,
        #[arg(long)]
        display_name: String,
        #[arg(long)]
        agent: String,
        /// Optional per-unit model override (omit to use the agent CLI's default).
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        mission: String,
    },
    /// Change which agent (claude, codex, agy) runs a direct subordinate. One that is running
    /// is restarted with the new agent in a new conversation.
    SetAgent {
        #[arg(long)]
        to: String,
        #[arg(long)]
        agent: String,
    },
    /// Change which model runs a direct subordinate, or clear the override back to default.
    /// One that is running is restarted in the same conversation without changing global CLI settings.
    SetModel {
        #[arg(long)]
        to: String,
        #[arg(long, conflicts_with = "clear", required_unless_present = "clear")]
        model: Option<String>,
        /// Clear the per-unit model override so the unit uses its agent CLI's default model.
        #[arg(long, conflicts_with = "model")]
        clear: bool,
    },
    /// Show every unit with its superior, its subordinates and what it last reported.
    GetTree,
    /// Manage workspace tickets (list, inspect, create, split, update status, and comment).
    Ticket {
        #[command(subcommand)]
        action: TicketCommand,
    },
    /// Run by Claude Code in the background: ends when messages wait for the agent, with exit
    /// code 2 and the call to read them on the error output, which Claude passes on to the
    /// agent. Ends with 0 when a newer one waits instead.
    #[command(hide = true)]
    WaitForMessages {
        #[arg(value_enum)]
        turn: TurnNews,
    },
    /// Run by the unit's program when a turn starts or ends: tells Mellos what the program is
    /// doing. Prints nothing, since Claude adds what a hook prints to what the agent reads.
    #[command(hide = true)]
    ReportProgramActivity {
        #[arg(value_enum)]
        is: ReportedActivity,
    },
    /// Run by Claude Code when it has compacted the conversation: prints, for Claude to read,
    /// that the unit's brief has changed since the launch, and nothing when it has not.
    #[command(hide = true)]
    ReportCompaction,
}

/// Ticket subcommands for managed agents (`mellos ticket <action>`).
#[derive(Debug, Clone, Subcommand)]
pub enum TicketCommand {
    /// List tickets in this workspace (optionally filtered by assignee, status, or parent).
    List {
        /// Only show tickets assigned to this unit.
        #[arg(long)]
        mine: bool,
        #[arg(long, conflicts_with = "mine")]
        assignee: Option<String>,
        /// Filter by status: open, in_progress, in_review, done, cancelled.
        #[arg(long)]
        status: Option<String>,
        /// Filter by parent ticket id.
        #[arg(long)]
        parent: Option<String>,
    },
    /// Show one ticket with its child tickets and comments.
    Show {
        /// Ticket number (e.g. 12) or ticket id (tkt_...).
        #[arg(long)]
        id: String,
    },
    /// Create a ticket (or a child ticket under --parent) assigned to yourself, a direct
    /// subordinate, your direct superior, or a peer.
    Create {
        #[arg(long)]
        title: String,
        #[arg(long)]
        description: Option<String>,
        /// Target unit id; omit to assign to yourself.
        #[arg(long)]
        assignee: Option<String>,
        /// low, normal, high, or urgent (default: normal).
        #[arg(long)]
        priority: Option<String>,
        /// Parent ticket number or id when splitting a larger ticket.
        #[arg(long)]
        parent: Option<String>,
    },
    /// Update a ticket's status, priority, assignee, title, description, or add a note.
    Update {
        /// Ticket number (e.g. 12) or ticket id (tkt_...).
        #[arg(long)]
        id: String,
        /// open, in_progress, in_review, done, or cancelled.
        #[arg(long)]
        status: Option<String>,
        /// low, normal, high, or urgent.
        #[arg(long)]
        priority: Option<String>,
        #[arg(long)]
        assignee: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        description: Option<String>,
        /// Set parent ticket id/number, or pass "" to detach from parent.
        #[arg(long)]
        parent: Option<String>,
        /// Optional progress or review comment recorded atomically with the update.
        #[arg(long)]
        comment: Option<String>,
    },
    /// Append a progress or review comment to a ticket.
    Comment {
        /// Ticket number (e.g. 12) or ticket id (tkt_...).
        #[arg(long)]
        id: String,
        #[arg(long)]
        body: String,
    },
}

/// The one tool whose answer may take as long as the session lasts.
pub const WAIT_FOR_MESSAGES: &str = "wait_for_messages";
pub const INBOX_TOOL: &str = "inbox";
pub const INBOX_ACK_TOOL: &str = "inbox_ack";

/// Optional fields forwarded from Claude Code's hook stdin JSON (`Stop`, `SessionStart`, etc.).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaudeHookContext {
    pub session_id: Option<String>,
    pub transcript_path: Option<String>,
    pub last_assistant_message: Option<String>,
}

/// Extracts optional non-empty string fields (`session_id`, `transcript_path`,
/// `last_assistant_message`) from Claude Code hook stdin JSON.
///
/// Tolerates UTF-8 BOM, empty or malformed input, non-string field values, and unknown fields.
#[must_use]
pub fn parse_claude_hook_context(raw: &str) -> ClaudeHookContext {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return ClaudeHookContext::default();
    }
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed) else {
        return ClaudeHookContext::default();
    };
    let trimmed_non_empty = |key: &str| {
        obj.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let last_assistant_message = obj
        .get("last_assistant_message")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);

    ClaudeHookContext {
        session_id: trimmed_non_empty("session_id"),
        transcript_path: trimmed_non_empty("transcript_path"),
        last_assistant_message,
    }
}

/// Builds the `program_activity` tool invocation with optional Claude hook context fields.
#[must_use]
pub fn program_activity_invocation(
    is: ReportedActivity,
    context: &ClaudeHookContext,
) -> ToolInvocation {
    let mut payload = Map::new();
    let is_wire = match is {
        ReportedActivity::Working => "working",
        ReportedActivity::AtInput => "at_input",
        ReportedActivity::Interrupted => "interrupted",
        ReportedActivity::Failed => "failed",
    };
    payload.insert("is".to_owned(), Value::String(is_wire.to_owned()));
    if let Some(session_id) = &context.session_id {
        payload.insert("session_id".to_owned(), Value::String(session_id.clone()));
    }
    if let Some(transcript_path) = &context.transcript_path {
        payload.insert(
            "transcript_path".to_owned(),
            Value::String(transcript_path.clone()),
        );
    }
    if let Some(last_assistant_message) = &context.last_assistant_message {
        payload.insert(
            "last_assistant_message".to_owned(),
            Value::String(last_assistant_message.clone()),
        );
    }
    ToolInvocation {
        tool_name: "program_activity",
        payload: Value::Object(payload),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolInvocation {
    pub tool_name: &'static str,
    pub payload: Value,
}

/// The messages in the answer to `inbox`, as the agent is to read them.
#[must_use]
pub fn inbox_text(result: &Value) -> String {
    let messages: Vec<&str> = result["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if messages.is_empty() {
        "No messages are waiting for you.".to_owned()
    } else {
        messages.join("\n\n")
    }
}

impl From<ToolCommand> for ToolInvocation {
    fn from(command: ToolCommand) -> Self {
        match command {
            ToolCommand::Inbox => Self {
                tool_name: "inbox",
                payload: json!({}),
            },
            ToolCommand::TellSuperior { body } => Self {
                tool_name: "tell_superior",
                payload: json!({ "body": body }),
            },
            ToolCommand::TellSubordinate { to, body } => Self {
                tool_name: "tell_subordinate",
                payload: json!({ "to": to, "body": body }),
            },
            ToolCommand::TellPeer { to, body } => Self {
                tool_name: "tell_peer",
                payload: json!({ "to": to, "body": body }),
            },
            ToolCommand::TellUnit { to, body, wake } => Self {
                tool_name: "tell_unit",
                payload: json!({ "to": to, "body": body, "wake": wake }),
            },
            ToolCommand::ReadConversation { to, limit } => read_conversation_invocation(&to, limit),
            ToolCommand::ReadMessages { unit, limit } => read_messages_invocation(unit, limit),
            ToolCommand::ReadScreen { to } => Self {
                tool_name: "read_screen",
                payload: json!({ "to": to }),
            },
            ToolCommand::PressKeys { to, keys } => Self {
                tool_name: "press_keys",
                payload: json!({ "to": to, "keys": keys }),
            },
            ToolCommand::ConfirmStarted { to } => Self {
                tool_name: "confirm_started",
                payload: json!({ "to": to }),
            },
            ToolCommand::ReportStatus { summary } => Self {
                tool_name: "report_status",
                payload: json!({ "summary": summary }),
            },
            ToolCommand::ReportProgramActivity { is } => {
                program_activity_invocation(is, &ClaudeHookContext::default())
            }
            ToolCommand::CreateUnit {
                rel_dir,
                display_name,
                agent,
                model,
                mission,
            } => create_unit_invocation(&rel_dir, &display_name, &agent, model, &mission),
            ToolCommand::SetAgent { to, agent } => Self {
                tool_name: "set_agent",
                payload: json!({ "to": to, "agent": agent }),
            },
            ToolCommand::SetModel { to, model, clear } => Self {
                tool_name: "set_model",
                payload: json!({ "to": to, "model": if clear { None } else { model } }),
            },
            ToolCommand::WaitForMessages { turn } => Self {
                tool_name: WAIT_FOR_MESSAGES,
                payload: json!({
                    "turn": match turn {
                        TurnNews::TurnRuns => "runs",
                        TurnNews::TurnEnded => "ended",
                        TurnNews::TurnBrokenOff => "broken_off",
                    },
                }),
            },
            ToolCommand::ReportCompaction => Self {
                tool_name: "compaction",
                payload: json!({}),
            },
            ToolCommand::GetTree => Self {
                tool_name: "get_tree",
                payload: json!({}),
            },
            ToolCommand::Ticket { action } => Self::from(action),
        }
    }
}

fn read_conversation_invocation(to: &str, limit: Option<usize>) -> ToolInvocation {
    let mut payload = json!({ "to": to });
    if let Some(limit) = limit {
        payload["limit"] = json!(limit);
    }
    ToolInvocation {
        tool_name: "read_conversation",
        payload,
    }
}

fn read_messages_invocation(unit: Option<String>, limit: Option<u32>) -> ToolInvocation {
    let mut payload = json!({});
    if let Some(unit) = unit {
        payload["unit"] = Value::String(unit);
    }
    if let Some(limit) = limit {
        payload["limit"] = json!(limit);
    }
    ToolInvocation {
        tool_name: "read_messages",
        payload,
    }
}

fn create_unit_invocation(
    rel_dir: &str,
    display_name: &str,
    agent: &str,
    model: Option<String>,
    mission: &str,
) -> ToolInvocation {
    let mut payload = json!({
        "rel_dir": rel_dir,
        "display_name": display_name,
        "agent": agent,
        "mission": mission,
    });
    if let Some(model) = model {
        payload["model"] = Value::String(model);
    }
    ToolInvocation {
        tool_name: "create_unit",
        payload,
    }
}

impl From<TicketCommand> for ToolInvocation {
    fn from(action: TicketCommand) -> Self {
        match action {
            TicketCommand::List {
                mine,
                assignee,
                status,
                parent,
            } => {
                let mut payload = json!({ "mine": mine });
                if let Some(assignee) = assignee {
                    payload["assignee"] = Value::String(assignee);
                }
                if let Some(status) = status {
                    payload["status"] = Value::String(status);
                }
                if let Some(parent) = parent {
                    payload["parent_id"] = Value::String(parent);
                }
                Self {
                    tool_name: "ticket_list",
                    payload,
                }
            }
            TicketCommand::Show { id } => Self {
                tool_name: "ticket_show",
                payload: json!({ "id": id }),
            },
            TicketCommand::Create {
                title,
                description,
                assignee,
                priority,
                parent,
            } => {
                let mut payload = json!({ "title": title });
                if let Some(description) = description {
                    payload["description"] = Value::String(description);
                }
                if let Some(assignee) = assignee {
                    payload["assignee"] = Value::String(assignee);
                }
                if let Some(priority) = priority {
                    payload["priority"] = Value::String(priority);
                }
                if let Some(parent) = parent {
                    payload["parent_id"] = Value::String(parent);
                }
                Self {
                    tool_name: "ticket_create",
                    payload,
                }
            }
            TicketCommand::Update {
                id,
                status,
                priority,
                assignee,
                title,
                description,
                parent,
                comment,
            } => {
                let mut payload = json!({ "id": id });
                if let Some(status) = status {
                    payload["status"] = Value::String(status);
                }
                if let Some(priority) = priority {
                    payload["priority"] = Value::String(priority);
                }
                if let Some(assignee) = assignee {
                    payload["assignee"] = Value::String(assignee);
                }
                if let Some(title) = title {
                    payload["title"] = Value::String(title);
                }
                if let Some(description) = description {
                    payload["description"] = Value::String(description);
                }
                if let Some(parent) = parent {
                    payload["parent_id"] = Value::String(parent);
                }
                if let Some(comment) = comment {
                    payload["comment"] = Value::String(comment);
                }
                Self {
                    tool_name: "ticket_update",
                    payload,
                }
            }
            TicketCommand::Comment { id, body } => Self {
                tool_name: "ticket_comment",
                payload: json!({ "id": id, "body": body }),
            },
        }
    }
}

/// Extracts a non-empty `delivery_id` from an `inbox` or `agy_hook` tool result, if present.
#[must_use]
pub fn delivery_id_from_result(result: &Value) -> Option<&str> {
    result
        .get("delivery_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

/// Sends an idempotent `inbox_ack` for `delivery_id` to the daemon.
pub async fn ack_inbox_delivery(
    client: &AgentDaemonClient,
    delivery_id: &str,
    timeout: Duration,
) -> Result<AgentToolResponse, DaemonClientError> {
    client
        .call_tool(
            INBOX_ACK_TOOL,
            &json!({ "delivery_id": delivery_id }),
            Some(timeout),
        )
        .await
}

pub async fn execute_tool_invocation(
    client: &AgentDaemonClient,
    invocation: &ToolInvocation,
) -> Result<AgentToolResponse, DaemonClientError> {
    let answer_within = (invocation.tool_name != WAIT_FOR_MESSAGES).then_some(DEFAULT_HTTP_TIMEOUT);
    let resp = client
        .call_tool(invocation.tool_name, &invocation.payload, answer_within)
        .await?;
    if invocation.tool_name == INBOX_TOOL
        && resp.ok
        && let Some(delivery_id) = delivery_id_from_result(&resp.result)
    {
        let _formatted = inbox_text(&resp.result);
        let _ = ack_inbox_delivery(client, delivery_id, DEFAULT_HTTP_TIMEOUT).await;
    }
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_claude_hook_context_extracts_optional_fields_and_ignores_unknowns() {
        let raw = "\u{feff}{\
            \"hook_event_name\":\"Stop\",\
            \"stop_hook_active\":false,\
            \"session_id\":\" sess_123 \",\
            \"transcript_path\":\" C:/tmp/transcript.jsonl \",\
            \"last_assistant_message\":\"  All checks passed.\\nReady.\",\
            \"extra\":{\"nested\":true}\
        }";
        let ctx = parse_claude_hook_context(raw);
        assert_eq!(ctx.session_id.as_deref(), Some("sess_123"));
        assert_eq!(
            ctx.transcript_path.as_deref(),
            Some("C:/tmp/transcript.jsonl")
        );
        assert_eq!(
            ctx.last_assistant_message.as_deref(),
            Some("  All checks passed.\nReady.")
        );

        let inv = program_activity_invocation(ReportedActivity::AtInput, &ctx);
        assert_eq!(inv.tool_name, "program_activity");
        assert_eq!(
            inv.payload,
            json!({
                "is": "at_input",
                "session_id": "sess_123",
                "transcript_path": "C:/tmp/transcript.jsonl",
                "last_assistant_message": "  All checks passed.\nReady."
            })
        );
    }

    #[test]
    fn parse_claude_hook_context_falls_back_cleanly_on_empty_blank_or_invalid_stdin() {
        for raw in [
            "",
            "   \r\n",
            "not json",
            "[1, 2, 3]",
            r#"{"session_id":"","transcript_path":"  ","last_assistant_message":"   "}"#,
            r#"{"session_id":123,"transcript_path":null,"last_assistant_message":true}"#,
        ] {
            let ctx = parse_claude_hook_context(raw);
            assert_eq!(ctx, ClaudeHookContext::default(), "raw={raw:?}");
            let inv = program_activity_invocation(ReportedActivity::Working, &ctx);
            assert_eq!(inv.payload, json!({ "is": "working" }));
        }
    }

    #[tokio::test]
    async fn execute_tool_invocation_acknowledges_inbox_delivery_id() {
        use mellos_core::data::daemon_location::LoopbackDaemonUrl;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        use crate::credentials::RedactedSessionToken;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let responses = vec![
            json!({
                "ok": true,
                "tool": "inbox",
                "result": {
                    "delivery_id": "dlv_inbox_01",
                    "messages": ["hello from boss"]
                }
            })
            .to_string(),
            json!({
                "ok": true,
                "tool": "inbox_ack",
                "result": { "acknowledged": true }
            })
            .to_string(),
        ];
        let server = tokio::spawn(async move {
            let mut captured = Vec::new();
            for body in responses {
                let (mut stream, _) = listener.accept().await.expect("accept");
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                captured.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let raw = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(raw.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
            captured
        });

        let client = AgentDaemonClient::new(
            LoopbackDaemonUrl::parse(&format!("http://127.0.0.1:{}", addr.port())).unwrap(),
            RedactedSessionToken::parse("tok_inbox_ack_01").unwrap(),
        )
        .unwrap();
        let resp = execute_tool_invocation(&client, &ToolCommand::Inbox.into())
            .await
            .expect("inbox call");
        assert!(resp.ok);
        assert_eq!(inbox_text(&resp.result), "hello from boss");

        let requests = server.await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].contains("POST /api/v1/agent/tool/inbox"));
        assert!(requests[1].contains("POST /api/v1/agent/tool/inbox_ack"));
        let ack_body: Value =
            serde_json::from_str(requests[1].split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(ack_body, json!({ "delivery_id": "dlv_inbox_01" }));
    }
}
