//! The part of the Codex app-server protocol Mellos speaks (JSON-RPC over a WebSocket, checked
//! against the schema of `codex app-server generate-json-schema`, 0.179.0): what Mellos sends,
//! and what it reads of what the server sends.

use std::path::Path;

use mellos_core::data::node::ModelName;
use serde_json::{Value, json};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProtocolError {
    #[error("the Codex app server sent text that is not a JSON-RPC message: {text}")]
    NotAMessage { text: String },
    #[error("the Codex app server's answer to '{method}' has no {field}")]
    AnswerLacks {
        method: &'static str,
        field: &'static str,
    },
}

/// A conversation held by the app server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadId(String);

impl ThreadId {
    /// The id Mellos wrote down earlier, as `recorded` holds it; `None` when that is not an id.
    #[must_use]
    pub fn parse_recorded(recorded: &str) -> Option<Self> {
        let id = recorded.trim();
        (!id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
            .then(|| Self(id.to_owned()))
    }

    fn parse(raw: &Value) -> Option<Self> {
        raw.as_str()
            .filter(|id| !id.is_empty())
            .map(|id| Self(id.to_owned()))
    }

    /// The thread a `thread/start` or `thread/resume` answer describes.
    pub fn of_opened_thread(method: &'static str, answer: &Value) -> Result<Self, ProtocolError> {
        Self::parse(&answer["thread"]["id"]).ok_or(ProtocolError::AnswerLacks {
            method,
            field: "thread id",
        })
    }

    /// The first thread of a `thread/list` answer; `None` when the list is empty.
    #[must_use]
    pub fn first_listed(answer: &Value) -> Option<Self> {
        Self::parse(&answer["data"][0]["id"])
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One exchange in a thread: what was said to the agent and everything it does in answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnId(String);

impl TurnId {
    fn parse(raw: &Value) -> Option<Self> {
        raw.as_str()
            .filter(|id| !id.is_empty())
            .map(|id| Self(id.to_owned()))
    }

    /// The turn a `turn/start` answer describes.
    pub fn of_started_turn(answer: &Value) -> Result<Self, ProtocolError> {
        Self::parse(&answer["turn"]["id"]).ok_or(ProtocolError::AnswerLacks {
            method: "turn/start",
            field: "turn id",
        })
    }
}

/// Where a started app server listens, as it prints it when it is ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerAddress(String);

impl ServerAddress {
    /// Finds the address in what the server has printed so far.
    #[must_use]
    pub fn find_in_output(output: &str) -> Option<Self> {
        const LABEL: &str = "listening on: ";
        let rest = &output[output.find(LABEL)? + LABEL.len()..];
        let end = rest.find(char::is_whitespace)?;
        let port = rest[..end].strip_prefix("ws://127.0.0.1:")?;
        port.parse::<u16>()
            .is_ok_and(|port| port > 0)
            .then(|| Self(rest[..end].to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Classifies a completed Codex assistant message as commentary, partial answer, final answer,
/// or unspecified (when a provider omits `phase`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessagePhase {
    Commentary,
    PartialAnswer,
    FinalAnswer,
    Unspecified,
}

impl MessagePhase {
    fn parse(raw: &Value) -> Self {
        match raw.as_str() {
            Some("commentary") => Self::Commentary,
            Some("partial_answer") => Self::PartialAnswer,
            Some("final_answer") => Self::FinalAnswer,
            _ => Self::Unspecified,
        }
    }
}

/// How a completed Codex turn ended, parsed from `turn/completed` (`params.turn.status` and
/// `params.turn.error`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    Completed,
    Interrupted { error: Option<String> },
    Failed { error: Option<String> },
}

impl TurnOutcome {
    fn parse(turn: &Value) -> Option<Self> {
        let error = parse_turn_error(&turn["error"]);
        match turn.get("status") {
            None | Some(Value::Null) => Some(match error {
                Some(message) => Self::Failed {
                    error: Some(message),
                },
                None => Self::Completed,
            }),
            Some(status) => match status.as_str()? {
                "completed" => Some(Self::Completed),
                "interrupted" => Some(Self::Interrupted { error }),
                "failed" => Some(Self::Failed { error }),
                _ => None,
            },
        }
    }
}

fn parse_turn_error(raw: &Value) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    let message = raw["message"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let details = raw["additionalDetails"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (message, details) {
        (Some(msg), Some(det)) => Some(format!("{msg}: {det}")),
        (Some(msg), None) => Some(msg.to_owned()),
        (None, Some(det)) => Some(det.to_owned()),
        (None, None) => raw
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    }
}

/// Whether the agent of a thread is in a turn, or idle (with the outcome of its last completed
/// turn, if one has finished in this session).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadActivity {
    Idle { last_outcome: Option<TurnOutcome> },
    InTurn(TurnId),
}

impl ThreadActivity {
    #[must_use]
    pub const fn idle() -> Self {
        Self::Idle { last_outcome: None }
    }

    #[must_use]
    pub const fn is_idle(&self) -> bool {
        matches!(self, Self::Idle { .. })
    }

    /// Outcome of the most recently completed turn while idle; `None` before any turn completes
    /// or while a turn is running.
    #[must_use]
    pub const fn last_outcome(&self) -> Option<&TurnOutcome> {
        match self {
            Self::Idle { last_outcome } => last_outcome.as_ref(),
            Self::InTurn(_) => None,
        }
    }

    /// The activity of `thread` once `message` has been read.
    #[must_use]
    pub fn after(self, thread: &ThreadId, message: &ServerMessage) -> Self {
        match message {
            ServerMessage::TurnStarted { thread: of, turn } if of == thread => {
                Self::InTurn(turn.clone())
            }
            ServerMessage::TurnCompleted {
                thread: of,
                turn,
                outcome,
            } if of == thread && self == Self::InTurn(turn.clone()) => Self::Idle {
                last_outcome: Some(outcome.clone()),
            },
            ServerMessage::Answer { .. }
            | ServerMessage::TurnStarted { .. }
            | ServerMessage::TurnCompleted { .. }
            | ServerMessage::AgentMessageCompleted { .. }
            | ServerMessage::Other => self,
        }
    }
}

/// A unit's conversation on its server, and whether its agent is in a turn, as Mellos knows
/// it from what the server sent.
#[derive(Debug)]
pub struct UnitConversationState {
    conversation: ThreadId,
    activity: ThreadActivity,
}

impl UnitConversationState {
    #[must_use]
    pub fn talking_in(conversation: ThreadId) -> Self {
        Self {
            conversation,
            activity: ThreadActivity::idle(),
        }
    }

    #[must_use]
    pub const fn conversation(&self) -> &ThreadId {
        &self.conversation
    }

    #[must_use]
    pub const fn activity(&self) -> &ThreadActivity {
        &self.activity
    }

    #[must_use]
    pub const fn last_outcome(&self) -> Option<&TurnOutcome> {
        self.activity.last_outcome()
    }

    /// Takes in what the server sent.
    pub fn note(&mut self, message: &ServerMessage) {
        self.activity = self.activity.clone().after(&self.conversation, message);
    }

    /// The agent began `turn` in the conversation in answer to what Mellos said.
    pub fn turn_started(&mut self, turn: TurnId) {
        self.activity = ThreadActivity::InTurn(turn);
    }
}

/// What the app server sent, as far as Mellos reads it.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerMessage {
    /// The answer to the request Mellos numbered `id`: its result, or why it was refused.
    Answer {
        id: u64,
        outcome: Result<Value, String>,
    },
    TurnStarted {
        thread: ThreadId,
        turn: TurnId,
    },
    TurnCompleted {
        thread: ThreadId,
        turn: TurnId,
        outcome: TurnOutcome,
    },
    AgentMessageCompleted {
        thread: ThreadId,
        turn: TurnId,
        item_id: String,
        text: String,
        phase: MessagePhase,
    },
    Other,
}

impl ServerMessage {
    pub fn parse(text: &str) -> Result<Self, ProtocolError> {
        let not_a_message = || ProtocolError::NotAMessage {
            text: text.chars().take(200).collect(),
        };
        let message: Value = serde_json::from_str(text).map_err(|_| not_a_message())?;
        if !message.is_object() {
            return Err(not_a_message());
        }
        if message.get("method").is_none() {
            let id = message["id"].as_u64().ok_or_else(not_a_message)?;
            let outcome = match message.get("error") {
                Some(error) => Err(error["message"]
                    .as_str()
                    .map_or_else(|| error.to_string(), str::to_owned)),
                None => Ok(message["result"].clone()),
            };
            return Ok(Self::Answer { id, outcome });
        }
        let params = &message["params"];
        let of_turn = || {
            Some((
                ThreadId::parse(&params["threadId"])?,
                TurnId::parse(&params["turn"]["id"])?,
            ))
        };
        Ok(match message["method"].as_str() {
            Some("turn/started") => {
                let (thread, turn) = of_turn().ok_or_else(not_a_message)?;
                Self::TurnStarted { thread, turn }
            }
            Some("turn/completed") => {
                let (thread, turn) = of_turn().ok_or_else(not_a_message)?;
                let outcome = TurnOutcome::parse(&params["turn"]).ok_or_else(not_a_message)?;
                Self::TurnCompleted {
                    thread,
                    turn,
                    outcome,
                }
            }
            Some("item/completed") => {
                let item = &params["item"];
                if item["type"].as_str() == Some("agentMessage") {
                    let text = item["text"].as_str().unwrap_or("");
                    if text.trim().is_empty() {
                        Self::Other
                    } else {
                        let thread =
                            ThreadId::parse(&params["threadId"]).ok_or_else(not_a_message)?;
                        let turn = TurnId::parse(&params["turnId"]).ok_or_else(not_a_message)?;
                        let item_id = item["id"]
                            .as_str()
                            .filter(|id| !id.is_empty())
                            .ok_or_else(not_a_message)?
                            .to_owned();
                        Self::AgentMessageCompleted {
                            thread,
                            turn,
                            item_id,
                            text: text.to_owned(),
                            phase: MessagePhase::parse(&item["phase"]),
                        }
                    }
                } else {
                    Self::Other
                }
            }
            _ => Self::Other,
        })
    }
}

/// A request Mellos sends; the server answers it under the same `id`.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientRequest {
    pub method: &'static str,
    params: Value,
}

impl ClientRequest {
    #[must_use]
    pub fn initialize(client_version: &str) -> Self {
        Self {
            method: "initialize",
            params: json!({ "clientInfo": { "name": "mellos", "version": client_version } }),
        }
    }

    /// Opens a new thread whose agent works in `working_dir` and never asks for permission.
    #[must_use]
    pub fn thread_start(working_dir: &Path, model: Option<&ModelName>) -> Self {
        let mut params = json!({
            "cwd": working_dir.display().to_string(),
            "approvalPolicy": "never",
            "sandbox": "danger-full-access",
        });
        if let Some(model) = model {
            params["model"] = json!(model.as_str());
        }
        Self {
            method: "thread/start",
            params,
        }
    }

    /// Asks for the thread last used in `working_dir`. Threads of sub-agents are not listed:
    /// the server lists interactive sources when none are named.
    #[must_use]
    pub fn latest_thread_in(working_dir: &Path) -> Self {
        Self {
            method: "thread/list",
            params: json!({
                "cwd": working_dir.display().to_string(),
                "sortKey": "updated_at",
                "limit": 1,
            }),
        }
    }

    /// Loads a recorded thread; its agent works in `working_dir`, wherever the thread was
    /// recorded, and never asks for permission.
    #[must_use]
    pub fn thread_resume(
        thread: &ThreadId,
        working_dir: &Path,
        model: Option<&ModelName>,
    ) -> Self {
        let mut params = json!({
            "threadId": thread.as_str(),
            "cwd": working_dir.display().to_string(),
            "approvalPolicy": "never",
            "sandbox": "danger-full-access",
            "excludeTurns": true,
        });
        if let Some(model) = model {
            params["model"] = json!(model.as_str());
        }
        Self {
            method: "thread/resume",
            params,
        }
    }

    /// Says `text` to the agent of `thread`: into the turn it is in, or as a new turn.
    #[must_use]
    pub fn say(thread: &ThreadId, activity: &ThreadActivity, text: &str) -> Self {
        let input = json!([{ "type": "text", "text": text }]);
        match activity {
            ThreadActivity::Idle { .. } => Self {
                method: "turn/start",
                params: json!({ "threadId": thread.as_str(), "input": input }),
            },
            ThreadActivity::InTurn(turn) => Self {
                method: "turn/steer",
                params: json!({
                    "threadId": thread.as_str(),
                    "expectedTurnId": turn.0,
                    "input": input,
                }),
            },
        }
    }

    #[must_use]
    pub fn to_wire(&self, id: u64) -> String {
        json!({ "id": id, "method": self.method, "params": self.params }).to_string()
    }
}

/// The notice a client sends once the server has answered `initialize`.
#[must_use]
pub fn initialized_notice() -> String {
    json!({ "method": "initialized", "params": {} }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(id: &str) -> ThreadId {
        ThreadId(id.to_owned())
    }

    fn turn(id: &str) -> TurnId {
        TurnId(id.to_owned())
    }

    #[test]
    fn the_address_is_read_from_what_the_server_prints_when_ready() {
        let printed = "codex app-server (WebSockets)\n  listening on: ws://127.0.0.1:50778\n  readyz: http://127.0.0.1:50778/readyz\n";
        assert_eq!(
            ServerAddress::find_in_output(printed).map(|address| address.0),
            Some("ws://127.0.0.1:50778".to_owned())
        );
        assert_eq!(ServerAddress::find_in_output("codex app-server"), None);
        assert_eq!(
            ServerAddress::find_in_output("  listening on: ws://127.0.0.1:507"),
            None,
            "a line still being printed is not read"
        );
    }

    #[test]
    fn thread_start_and_resume_include_model_only_when_specified() {
        let dir = Path::new("C:/Projects/Test");
        let t = thread("th_42");
        let model = ModelName::parse("gpt-5.4").unwrap();

        let start_default = ClientRequest::thread_start(dir, None);
        assert!(start_default.params.get("model").is_none());
        let start_with_model = ClientRequest::thread_start(dir, Some(&model));
        assert_eq!(start_with_model.params["model"], "gpt-5.4");

        let resume_default = ClientRequest::thread_resume(&t, dir, None);
        assert!(resume_default.params.get("model").is_none());
        let resume_with_model = ClientRequest::thread_resume(&t, dir, Some(&model));
        assert_eq!(resume_with_model.params["model"], "gpt-5.4");
    }

    #[test]
    fn a_message_goes_into_the_running_turn_or_starts_one() {
        let idle = ClientRequest::say(&thread("t"), &ThreadActivity::idle(), "hello");
        assert_eq!(idle.method, "turn/start");
        let after_failure = ClientRequest::say(
            &thread("t"),
            &ThreadActivity::Idle {
                last_outcome: Some(TurnOutcome::Failed {
                    error: Some("quota".to_owned()),
                }),
            },
            "hello",
        );
        assert_eq!(after_failure.method, "turn/start");
        let after_interrupt = ClientRequest::say(
            &thread("t"),
            &ThreadActivity::Idle {
                last_outcome: Some(TurnOutcome::Interrupted { error: None }),
            },
            "hello",
        );
        assert_eq!(after_interrupt.method, "turn/start");
        let working = ClientRequest::say(&thread("t"), &ThreadActivity::InTurn(turn("u")), "hello");
        assert_eq!(working.method, "turn/steer");
        assert_eq!(working.params["expectedTurnId"], "u");
    }

    #[test]
    fn activity_follows_the_turns_of_its_own_thread_only_and_keeps_terminal_outcome() {
        let started = ServerMessage::parse(
            r#"{"method":"turn/started","params":{"threadId":"t","turn":{"id":"u"}}}"#,
        )
        .expect("parses");
        let working = ThreadActivity::idle().after(&thread("t"), &started);
        assert_eq!(working, ThreadActivity::InTurn(turn("u")));
        assert!(!working.is_idle());
        assert_eq!(working.last_outcome(), None);
        assert_eq!(
            ThreadActivity::idle().after(&thread("other"), &started),
            ThreadActivity::idle()
        );

        let earlier_turn_ended = ServerMessage::TurnCompleted {
            thread: thread("t"),
            turn: turn("earlier"),
            outcome: TurnOutcome::Failed {
                error: Some("stale".to_owned()),
            },
        };
        assert_eq!(
            working.clone().after(&thread("t"), &earlier_turn_ended),
            working
        );
        let failed = ServerMessage::parse(
            r#"{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"u","status":"failed","error":{"message":"rate limit","additionalDetails":"retry in 10s"}}}}"#,
        )
        .expect("parses failed turn");
        let after_fail = working.after(&thread("t"), &failed);
        assert!(after_fail.is_idle());
        assert_eq!(
            after_fail.last_outcome(),
            Some(&TurnOutcome::Failed {
                error: Some("rate limit: retry in 10s".to_owned()),
            })
        );

        let mut state = UnitConversationState::talking_in(thread("t"));
        state.turn_started(turn("u2"));
        let interrupted = ServerMessage::parse(
            r#"{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"u2","status":"interrupted","error":null}}}"#,
        )
        .expect("parses interrupted turn");
        state.note(&interrupted);
        assert_eq!(
            state.last_outcome(),
            Some(&TurnOutcome::Interrupted { error: None })
        );
        state.turn_started(turn("u3"));
        assert_eq!(state.last_outcome(), None);
        let ok = ServerMessage::parse(
            r#"{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"u3","status":"completed"}}}"#,
        )
        .expect("parses completed turn");
        state.note(&ok);
        assert_eq!(state.last_outcome(), Some(&TurnOutcome::Completed));
    }

    #[test]
    fn turn_completed_rejects_non_terminal_or_malformed_status() {
        assert!(
            ServerMessage::parse(
                r#"{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"u","status":"inProgress"}}}"#,
            )
            .is_err()
        );
        assert!(
            ServerMessage::parse(
                r#"{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"u","status":42}}}"#,
            )
            .is_err()
        );
    }

    #[test]
    fn item_completed_parses_agent_messages_with_phase_and_ignores_other_items() {
        let final_msg = ServerMessage::parse(
            r#"{"method":"item/completed","params":{"threadId":"t1","turnId":"u1","item":{"id":"it1","type":"agentMessage","text":"All tests pass.","phase":"final_answer"}}}"#,
        )
        .expect("parses final agent message");
        assert_eq!(
            final_msg,
            ServerMessage::AgentMessageCompleted {
                thread: thread("t1"),
                turn: turn("u1"),
                item_id: "it1".to_owned(),
                text: "All tests pass.".to_owned(),
                phase: MessagePhase::FinalAnswer,
            }
        );

        let commentary = ServerMessage::parse(
            r#"{"method":"item/completed","params":{"threadId":"t1","turnId":"u1","item":{"id":"it2","type":"agentMessage","text":"Checking files...","phase":"commentary"}}}"#,
        )
        .expect("parses commentary");
        assert_eq!(
            commentary,
            ServerMessage::AgentMessageCompleted {
                thread: thread("t1"),
                turn: turn("u1"),
                item_id: "it2".to_owned(),
                text: "Checking files...".to_owned(),
                phase: MessagePhase::Commentary,
            }
        );

        let partial = ServerMessage::parse(
            r#"{"method":"item/completed","params":{"threadId":"t1","turnId":"u1","item":{"id":"it3","type":"agentMessage","text":"Step 1 done","phase":"partial_answer"}}}"#,
        )
        .expect("parses partial");
        assert_eq!(
            partial,
            ServerMessage::AgentMessageCompleted {
                thread: thread("t1"),
                turn: turn("u1"),
                item_id: "it3".to_owned(),
                text: "Step 1 done".to_owned(),
                phase: MessagePhase::PartialAnswer,
            }
        );

        let unspecified = ServerMessage::parse(
            r#"{"method":"item/completed","params":{"threadId":"t1","turnId":"u1","item":{"id":"it4","type":"agentMessage","text":"Legacy reply","phase":null}}}"#,
        )
        .expect("parses unspecified phase");
        assert_eq!(
            unspecified,
            ServerMessage::AgentMessageCompleted {
                thread: thread("t1"),
                turn: turn("u1"),
                item_id: "it4".to_owned(),
                text: "Legacy reply".to_owned(),
                phase: MessagePhase::Unspecified,
            }
        );

        // Non-agentMessage items and empty text are ignored as `Other`.
        assert_eq!(
            ServerMessage::parse(
                r#"{"method":"item/completed","params":{"threadId":"t1","turnId":"u1","item":{"id":"it5","type":"reasoning","text":"hmm"}}}"#,
            ),
            Ok(ServerMessage::Other)
        );
        assert_eq!(
            ServerMessage::parse(
                r#"{"method":"item/completed","params":{"threadId":"t1","turnId":"u1","item":{"id":"it6","type":"agentMessage","text":"   ","phase":"final_answer"}}}"#,
            ),
            Ok(ServerMessage::Other)
        );

        // Malformed agentMessage lacking required ids is rejected.
        assert!(
            ServerMessage::parse(
                r#"{"method":"item/completed","params":{"threadId":"t1","item":{"id":"it7","type":"agentMessage","text":"missing turnId"}}}"#,
            )
            .is_err()
        );

        // Does not alter thread activity state.
        let in_turn = ThreadActivity::InTurn(turn("u1"));
        assert_eq!(in_turn.clone().after(&thread("t1"), &final_msg), in_turn);
    }

    #[test]
    fn a_recorded_id_is_read_back_or_refused() {
        assert_eq!(
            ThreadId::parse_recorded(" 01a2-9f\r\n"),
            Some(thread("01a2-9f"))
        );
        assert_eq!(ThreadId::parse_recorded("not an id"), None);
        assert_eq!(ThreadId::parse_recorded(""), None);
    }

    #[test]
    fn an_answer_carries_its_result_or_the_refusal() {
        assert_eq!(
            ServerMessage::parse(r#"{"id":3,"result":{"turn":{"id":"u"}}}"#),
            Ok(ServerMessage::Answer {
                id: 3,
                outcome: Ok(json!({ "turn": { "id": "u" } })),
            })
        );
        assert_eq!(
            ServerMessage::parse(r#"{"id":4,"error":{"code":-1,"message":"no active turn"}}"#),
            Ok(ServerMessage::Answer {
                id: 4,
                outcome: Err("no active turn".to_owned()),
            })
        );
        assert_eq!(
            ServerMessage::parse(r#"{"method":"item/started","params":{}}"#),
            Ok(ServerMessage::Other)
        );
        assert!(ServerMessage::parse("listening").is_err());
    }
}
