//! The inbox a running Claude Code session keeps for messages from outside its terminal.
//!
//! Facts of Claude Code (2.1.234 and later on Windows; its "cross-session messaging"):
//! - Each session listens on a named pipe `\\.\pipe\[LOCAL\]cc-msg-<32 hex digits>`, and gives
//!   the pipe's name and a token to the programs it starts, hooks among them, as
//!   `CLAUDE_CODE_MESSAGING_SOCKET` and `CLAUDE_CODE_MESSAGING_TOKEN`.
//! - A connection is lines of JSON. The first must be `{"type":"auth","token":..}`, or the
//!   connection is closed; `{"type":"user","message":{"role":"user","content":..}}` is then a
//!   message. A session that is idle starts a turn with it, a working one reads it between two
//!   tool calls, and the terminal shows it as one dim line.
//! - A message under the session's own token counts as coming from the session's own child,
//!   which a session that asks for no permissions takes in without asking the person.

use std::fmt;
use std::time::Duration;

use serde_json::json;
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio::net::windows::named_pipe::ClientOptions;

const PIPE_ROOT: &str = r"\\.\pipe\";
const PIPE_NAME_START: &str = "cc-msg-";
const PIPE_ID_DIGITS: usize = 32;
const POST_LIMIT: Duration = Duration::from_secs(5);

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ClaudeInboxError {
    #[error("'{given}' is not the name of a Claude Code session's inbox pipe")]
    NotAnInboxPipe { given: String },
    #[error("the inbox token is empty or holds a control character")]
    UnusableToken,
}

#[derive(Debug, Error)]
pub enum ClaudeInboxPostError {
    #[error("the session's inbox did not take the message: {0}")]
    Io(#[from] std::io::Error),
    #[error("the session's inbox did not take the message within {} s", POST_LIMIT.as_secs())]
    TimedOut,
}

/// Where one Claude Code session takes messages, as that session reported it.
#[derive(Clone, PartialEq, Eq)]
pub struct ClaudeInbox {
    pipe: String,
    token: String,
}

impl fmt::Debug for ClaudeInbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClaudeInbox")
            .field("pipe", &self.pipe)
            .finish_non_exhaustive()
    }
}

impl ClaudeInbox {
    /// Takes a pipe name only in the form Claude Code gives its inboxes, so that what an
    /// agent reports cannot make the daemon write into another program's pipe.
    pub fn parse(pipe: &str, token: &str) -> Result<Self, ClaudeInboxError> {
        let not_an_inbox = || ClaudeInboxError::NotAnInboxPipe {
            given: pipe.to_owned(),
        };
        let name = pipe.strip_prefix(PIPE_ROOT).ok_or_else(not_an_inbox)?;
        let name = name.strip_prefix(r"LOCAL\").unwrap_or(name);
        let id = name
            .strip_prefix(PIPE_NAME_START)
            .ok_or_else(not_an_inbox)?;
        let is_id = id.len() == PIPE_ID_DIGITS
            && id
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c));
        if !is_id {
            return Err(not_an_inbox());
        }
        if token.is_empty() || token.chars().any(char::is_control) {
            return Err(ClaudeInboxError::UnusableToken);
        }
        Ok(Self {
            pipe: pipe.to_owned(),
            token: token.to_owned(),
        })
    }

    /// Gives the session `text` as a message.
    pub async fn post(&self, text: &str) -> Result<(), ClaudeInboxPostError> {
        let lines = format!(
            "{}\n{}\n",
            json!({ "type": "auth", "token": self.token }),
            json!({ "type": "user", "message": { "role": "user", "content": text } }),
        );
        let write = async {
            let mut pipe = ClientOptions::new().open(&self.pipe)?;
            pipe.write_all(lines.as_bytes()).await?;
            pipe.shutdown().await
        };
        tokio::time::timeout(POST_LIMIT, write)
            .await
            .map_err(|_| ClaudeInboxPostError::TimedOut)?
            .map_err(ClaudeInboxPostError::Io)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_claude_inbox_pipe_is_taken() {
        let id = "2162c30b13d1961e9e162aa8999db49d";
        assert!(ClaudeInbox::parse(&format!(r"\\.\pipe\LOCAL\cc-msg-{id}"), "t").is_ok());
        assert!(ClaudeInbox::parse(&format!(r"\\.\pipe\cc-msg-{id}"), "t").is_ok());
        for other in [
            r"\\.\pipe\mellos-control".to_owned(),
            format!(r"\\.\pipe\cc-msg-{id}\..\other"),
            format!(r"\\server\pipe\cc-msg-{id}"),
            format!(r"C:\cc-msg-{id}"),
        ] {
            assert_eq!(
                ClaudeInbox::parse(&other, "t"),
                Err(ClaudeInboxError::NotAnInboxPipe { given: other })
            );
        }
        assert_eq!(
            ClaudeInbox::parse(&format!(r"\\.\pipe\cc-msg-{id}"), "a\nb"),
            Err(ClaudeInboxError::UnusableToken)
        );
    }
}
