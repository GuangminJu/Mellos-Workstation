use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};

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
    /// Show the terminal screen of one of your direct subordinates.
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
    /// Show every unit with its superior, its subordinates and what it last reported.
    GetTree,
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

/// The one tool whose answer may take as long as the session lasts.
pub const WAIT_FOR_MESSAGES: &str = "wait_for_messages";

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
            ToolCommand::ReportProgramActivity { is } => Self {
                tool_name: "program_activity",
                payload: json!({
                    "is": match is {
                        ReportedActivity::Working => "working",
                        ReportedActivity::AtInput => "at_input",
                        ReportedActivity::Interrupted => "interrupted",
                        ReportedActivity::Failed => "failed",
                    },
                }),
            },
            ToolCommand::CreateUnit {
                rel_dir,
                display_name,
                agent,
                mission,
            } => Self {
                tool_name: "create_unit",
                payload: json!({
                    "rel_dir": rel_dir,
                    "display_name": display_name,
                    "agent": agent,
                    "mission": mission,
                }),
            },
            ToolCommand::SetAgent { to, agent } => Self {
                tool_name: "set_agent",
                payload: json!({ "to": to, "agent": agent }),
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
        }
    }
}

pub async fn execute_tool_invocation(
    client: &AgentDaemonClient,
    invocation: &ToolInvocation,
) -> Result<AgentToolResponse, DaemonClientError> {
    let answer_within = (invocation.tool_name != WAIT_FOR_MESSAGES).then_some(DEFAULT_HTTP_TIMEOUT);
    client
        .call_tool(invocation.tool_name, &invocation.payload, answer_within)
        .await
}
