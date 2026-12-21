//! The part of the Codex app-server protocol Mellos speaks (JSON-RPC over a WebSocket, checked
//! against the schema of `codex app-server generate-json-schema`, 0.179.0): what Mellos sends,
//! and what it reads of what the server sends.

use std::collections::{HashSet, VecDeque};
use std::path::Path;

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
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

/// Whose thread a thread on a unit's server is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadKind {
    /// One the unit's window opened: the unit's agent is talked to in it.
    Conversation,
    /// One the unit's agent opened for a sub-agent of its own.
    SubAgent,
}

impl ThreadKind {
    /// The kind of the thread a `thread/read` answer describes.
    pub fn of_read_thread(method: &'static str, answer: &Value) -> Result<Self, ProtocolError> {
        match &answer["thread"]["source"] {
            Value::Object(source) if source.contains_key("subAgent") => Ok(Self::SubAgent),
            Value::Object(_) | Value::String(_) => Ok(Self::Conversation),
            _ => Err(ProtocolError::AnswerLacks {
                method,
                field: "thread source",
            }),
        }
    }
}

/// Whether the agent of a thread is in a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadActivity {
    Idle,
    InTurn(TurnId),
}

impl ThreadActivity {
    /// The activity of `thread` once `message` has been read.
    #[must_use]
    pub fn after(self, thread: &ThreadId, message: &ServerMessage) -> Self {
        match message {
            ServerMessage::TurnStarted { thread: of, turn } if of == thread => {
                Self::InTurn(turn.clone())
            }
            ServerMessage::TurnCompleted { thread: of, turn }
                if of == thread && self == Self::InTurn(turn.clone()) =>
            {
                Self::Idle
            }
            ServerMessage::Answer { .. }
            | ServerMessage::TurnStarted { .. }
            | ServerMessage::TurnCompleted { .. }
            | ServerMessage::ThreadLoaded { .. }
            | ServerMessage::Other => self,
        }
    }
}

/// The threads on one unit's server, as Mellos knows them from what the server sent: the
/// unit's conversation and whether its agent is in a turn, and the threads that are not it.
/// Only the unit's window and the unit's agent open threads there, so a thread that is not a
/// sub-agent's was opened in the window, and the window shows what it opened last.
#[derive(Debug)]
pub struct UnitThreads {
    conversation: ThreadId,
    activity: ThreadActivity,
    /// Threads of sub-agents, and conversations the window left.
    others: HashSet<ThreadId>,
    /// Loaded threads Mellos has not asked the server about yet, oldest first.
    unplaced: VecDeque<ThreadId>,
}

impl UnitThreads {
    #[must_use]
    pub fn talking_in(conversation: ThreadId) -> Self {
        Self {
            conversation,
            activity: ThreadActivity::Idle,
            others: HashSet::new(),
            unplaced: VecDeque::new(),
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

    /// Takes in what the server sent.
    pub fn note(&mut self, message: &ServerMessage) {
        self.activity = self.activity.clone().after(&self.conversation, message);
        if let ServerMessage::ThreadLoaded { thread } = message
            && *thread != self.conversation
            && !self.others.contains(thread)
            && !self.unplaced.contains(thread)
        {
            self.unplaced.push_back(thread.clone());
        }
    }

    /// The agent began `turn` in the conversation in answer to what Mellos said.
    pub fn turn_started(&mut self, turn: TurnId) {
        self.activity = ThreadActivity::InTurn(turn);
    }

    /// The loaded thread to ask the server about next.
    #[must_use]
    pub fn first_unplaced(&self) -> Option<&ThreadId> {
        self.unplaced.front()
    }

    /// Takes in what the first unplaced thread is. A conversation becomes the unit's
    /// conversation, idle as far as Mellos has seen; the one before it is left.
    pub fn place_first(&mut self, kind: ThreadKind) {
        let Some(thread) = self.unplaced.pop_front() else {
            return;
        };
        match kind {
            ThreadKind::SubAgent => {
                self.others.insert(thread);
            }
            ThreadKind::Conversation => {
                let left = std::mem::replace(&mut self.conversation, thread);
                self.others.insert(left);
                self.activity = ThreadActivity::Idle;
            }
        }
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
    },
    /// `thread` is held open on the server: it was opened, or its agent began or ended work.
    /// Every connection is sent this, whichever connection the thread belongs to.
    ThreadLoaded {
        thread: ThreadId,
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
                Self::TurnCompleted { thread, turn }
            }
            Some("thread/started") => Self::ThreadLoaded {
                thread: ThreadId::parse(&params["thread"]["id"]).ok_or_else(not_a_message)?,
            },
            Some("thread/status/changed") if params["status"]["type"] != "notLoaded" => {
                Self::ThreadLoaded {
                    thread: ThreadId::parse(&params["threadId"]).ok_or_else(not_a_message)?,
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
    pub fn thread_start(working_dir: &Path) -> Self {
        Self {
            method: "thread/start",
            params: json!({
                "cwd": working_dir.display().to_string(),
                "approvalPolicy": "never",
                "sandbox": "danger-full-access",
            }),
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

    /// Asks what `thread`, held open on the server, is.
    #[must_use]
    pub fn thread_read(thread: &ThreadId) -> Self {
        Self {
            method: "thread/read",
            params: json!({ "threadId": thread.as_str() }),
        }
    }

    /// Loads a recorded thread; its agent works in `working_dir`, wherever the thread was
    /// recorded, and never asks for permission.
    #[must_use]
    pub fn thread_resume(thread: &ThreadId, working_dir: &Path) -> Self {
        Self {
            method: "thread/resume",
            params: json!({
                "threadId": thread.as_str(),
                "cwd": working_dir.display().to_string(),
                "approvalPolicy": "never",
                "sandbox": "danger-full-access",
                "excludeTurns": true,
            }),
        }
    }

    /// Says `text` to the agent of `thread`: into the turn it is in, or as a new turn.
    #[must_use]
    pub fn say(thread: &ThreadId, activity: &ThreadActivity, text: &str) -> Self {
        let input = json!([{ "type": "text", "text": text }]);
        match activity {
            ThreadActivity::Idle => Self {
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
    fn a_message_goes_into_the_running_turn_or_starts_one() {
        let idle = ClientRequest::say(&thread("t"), &ThreadActivity::Idle, "hello");
        assert_eq!(idle.method, "turn/start");
        let working = ClientRequest::say(&thread("t"), &ThreadActivity::InTurn(turn("u")), "hello");
        assert_eq!(working.method, "turn/steer");
        assert_eq!(working.params["expectedTurnId"], "u");
    }

    #[test]
    fn activity_follows_the_turns_of_its_own_thread_only() {
        let started = ServerMessage::parse(
            r#"{"method":"turn/started","params":{"threadId":"t","turn":{"id":"u"}}}"#,
        )
        .expect("parses");
        let working = ThreadActivity::Idle.after(&thread("t"), &started);
        assert_eq!(working, ThreadActivity::InTurn(turn("u")));
        assert_eq!(
            ThreadActivity::Idle.after(&thread("other"), &started),
            ThreadActivity::Idle
        );

        let earlier_turn_ended = ServerMessage::TurnCompleted {
            thread: thread("t"),
            turn: turn("earlier"),
        };
        assert_eq!(
            working.clone().after(&thread("t"), &earlier_turn_ended),
            working
        );
        let ended = ServerMessage::TurnCompleted {
            thread: thread("t"),
            turn: turn("u"),
        };
        assert_eq!(working.after(&thread("t"), &ended), ThreadActivity::Idle);
    }

    #[test]
    fn the_conversation_is_the_thread_the_window_opened_last() {
        let loaded = |id: &str| ServerMessage::ThreadLoaded { thread: thread(id) };
        let mut threads = UnitThreads::talking_in(thread("first"));
        threads.turn_started(turn("u"));

        threads.note(&loaded("first"));
        assert_eq!(threads.first_unplaced(), None, "its own thread is known");

        threads.note(&loaded("helper"));
        threads.note(&loaded("helper"));
        assert_eq!(threads.first_unplaced(), Some(&thread("helper")));
        threads.place_first(ThreadKind::SubAgent);
        assert_eq!(threads.conversation(), &thread("first"));
        assert_eq!(threads.activity(), &ThreadActivity::InTurn(turn("u")));

        threads.note(&loaded("resumed"));
        threads.place_first(ThreadKind::Conversation);
        assert_eq!(threads.conversation(), &thread("resumed"));
        assert_eq!(threads.activity(), &ThreadActivity::Idle);

        threads.note(&loaded("first"));
        threads.note(&loaded("helper"));
        assert_eq!(
            threads.first_unplaced(),
            None,
            "a thread that was left or is a sub-agent's does not become the conversation by working on"
        );
    }

    #[test]
    fn a_thread_is_a_sub_agents_only_when_its_source_says_so() {
        let kind = |source: Value| {
            ThreadKind::of_read_thread("thread/read", &json!({ "thread": { "source": source } }))
        };
        assert_eq!(kind(json!("vscode")), Ok(ThreadKind::Conversation));
        assert_eq!(kind(json!({ "custom": "x" })), Ok(ThreadKind::Conversation));
        assert_eq!(
            kind(json!({ "subAgent": { "threadSpawn": {} } })),
            Ok(ThreadKind::SubAgent)
        );
        assert!(kind(Value::Null).is_err());
    }

    #[test]
    fn a_loaded_thread_is_told_apart_from_a_closed_one() {
        let parse = |text: &str| ServerMessage::parse(text).expect("parses");
        assert_eq!(
            parse(r#"{"method":"thread/started","params":{"thread":{"id":"n"}}}"#),
            ServerMessage::ThreadLoaded {
                thread: thread("n")
            }
        );
        assert_eq!(
            parse(
                r#"{"method":"thread/status/changed","params":{"threadId":"n","status":{"type":"idle"}}}"#
            ),
            ServerMessage::ThreadLoaded {
                thread: thread("n")
            }
        );
        assert_eq!(
            parse(
                r#"{"method":"thread/status/changed","params":{"threadId":"n","status":{"type":"notLoaded"}}}"#
            ),
            ServerMessage::Other
        );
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
