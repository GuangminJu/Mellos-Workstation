use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{self, disable_raw_mode, enable_raw_mode};
use futures_util::{SinkExt, StreamExt};
use mellos_pty::protocol::{
    PtyClientControlFrame, PtyDimensions, PtyId, PtyServerControlFrame,
};
use serde::Serialize;
use thiserror::Error;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::daemon_client::{BossDaemonClient, DaemonClientError};

const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug, Error)]
pub enum AttachError {
    #[error("daemon request failed: {0}")]
    Daemon(#[from] DaemonClientError),
    #[error("failed to connect to PTY WebSocket '{url}': {detail}")]
    WebSocketConnect { url: String, detail: String },
    #[error("PTY WebSocket error: {detail}")]
    WebSocketIo { detail: String },
    #[error("failed to switch console into raw mode: {source}")]
    TerminalMode {
        #[source]
        source: io::Error,
    },
    #[error("console output write error: {source}")]
    ConsoleIo {
        #[source]
        source: io::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AttachOutcome {
    pub pty_id: PtyId,
    pub detached_by_user: bool,
    pub exit_code: Option<i32>,
    pub exit_reason: Option<String>,
}

/// Explicit pure mapping of terminal key events (`Ctrl+]` detaches without terminating the PTY).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyAction {
    Detach,
    SendBytes(Vec<u8>),
    Ignore,
}

/// Pure functional encoder translating a `crossterm::event::KeyEvent` into raw UTF-8/VT bytes.
pub fn encode_key_event(event: KeyEvent) -> KeyAction {
    if matches!(event.kind, KeyEventKind::Release) {
        return KeyAction::Ignore;
    }

    if event.modifiers.contains(KeyModifiers::CONTROL) {
        match event.code {
            KeyCode::Char(']') => return KeyAction::Detach,
            KeyCode::Char(ch) if ch.is_ascii_alphabetic() => {
                let ctrl_byte = (ch.to_ascii_lowercase() as u8) - b'a' + 1;
                return KeyAction::SendBytes(vec![ctrl_byte]);
            }
            KeyCode::Char('@' | ' ') => return KeyAction::SendBytes(vec![0x00]),
            KeyCode::Char('[') => return KeyAction::SendBytes(vec![0x1b]),
            KeyCode::Char('\\') => return KeyAction::SendBytes(vec![0x1c]),
            KeyCode::Char('^') => return KeyAction::SendBytes(vec![0x1e]),
            KeyCode::Char('_') => return KeyAction::SendBytes(vec![0x1f]),
            _ => {}
        }
    }

    match event.code {
        KeyCode::Char(ch) => {
            let mut buf = [0u8; 4];
            let encoded = ch.encode_utf8(&mut buf);
            if event.modifiers.contains(KeyModifiers::ALT) {
                let mut out = Vec::with_capacity(1 + encoded.len());
                out.push(0x1b);
                out.extend_from_slice(encoded.as_bytes());
                KeyAction::SendBytes(out)
            } else {
                KeyAction::SendBytes(encoded.as_bytes().to_vec())
            }
        }
        KeyCode::Enter => KeyAction::SendBytes(vec![b'\r']),
        KeyCode::Backspace => KeyAction::SendBytes(vec![0x7f]),
        KeyCode::Tab => KeyAction::SendBytes(vec![b'\t']),
        KeyCode::BackTab => KeyAction::SendBytes(b"\x1b[Z".to_vec()),
        KeyCode::Esc => KeyAction::SendBytes(vec![0x1b]),
        KeyCode::Up => KeyAction::SendBytes(b"\x1b[A".to_vec()),
        KeyCode::Down => KeyAction::SendBytes(b"\x1b[B".to_vec()),
        KeyCode::Right => KeyAction::SendBytes(b"\x1b[C".to_vec()),
        KeyCode::Left => KeyAction::SendBytes(b"\x1b[D".to_vec()),
        KeyCode::Home => KeyAction::SendBytes(b"\x1b[H".to_vec()),
        KeyCode::End => KeyAction::SendBytes(b"\x1b[F".to_vec()),
        KeyCode::PageUp => KeyAction::SendBytes(b"\x1b[5~".to_vec()),
        KeyCode::PageDown => KeyAction::SendBytes(b"\x1b[6~".to_vec()),
        KeyCode::Insert => KeyAction::SendBytes(b"\x1b[2~".to_vec()),
        KeyCode::Delete => KeyAction::SendBytes(b"\x1b[3~".to_vec()),
        _ => KeyAction::Ignore,
    }
}

/// RAII guard restoring terminal raw mode unconditionally on exit, detach, or error.
struct RawModeGuard;

impl RawModeGuard {
    fn enter() -> Result<Self, AttachError> {
        enable_raw_mode().map_err(|source| AttachError::TerminalMode { source })?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
    }
}

/// Input event transferred from the local console reader into the PTY WebSocket driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalInputEvent {
    Bytes(Vec<u8>),
    Resize(PtyDimensions),
    Detach,
}

/// Drives an established `/ws/pty/:pty_id` WebSocket against injectable input and output streams.
///
/// Separated from OS console raw mode so integration tests can verify real WebSocket binary replay,
/// live I/O, JSON `Resize` frames, `Ctrl+]` detach, and `PtyExited` handling deterministically.
pub async fn drive_pty_ws_stream<S, W>(
    pty_id: &PtyId,
    ws_stream: S,
    mut input_rx: mpsc::Receiver<LocalInputEvent>,
    mut output: W,
    initial_size: Option<PtyDimensions>,
) -> Result<AttachOutcome, AttachError>
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + Unpin,
    W: Write,
{
    let (mut ws_sink, mut ws_read) = ws_stream.split();

    if let Some(dims) = initial_size {
        let resize = PtyClientControlFrame::Resize {
            cols: dims.cols(),
            rows: dims.rows(),
        };
        if let Ok(json) = serde_json::to_string(&resize) {
            let _ = ws_sink.send(Message::Text(json.into())).await;
        }
    }

    let mut detached_by_user = false;
    let mut exit_code = None;
    let mut exit_reason = None;

    loop {
        tokio::select! {
            maybe_input = input_rx.recv() => {
                match maybe_input {
                    Some(LocalInputEvent::Detach) | None => {
                        detached_by_user = true;
                        let _ = ws_sink.send(Message::Close(None)).await;
                        break;
                    }
                    Some(LocalInputEvent::Bytes(bytes)) => {
                        ws_sink
                            .send(Message::Binary(bytes.into()))
                            .await
                            .map_err(|err| AttachError::WebSocketIo {
                                detail: err.to_string(),
                            })?;
                    }
                    Some(LocalInputEvent::Resize(dims)) => {
                        let frame = PtyClientControlFrame::Resize {
                            cols: dims.cols(),
                            rows: dims.rows(),
                        };
                        if let Ok(json) = serde_json::to_string(&frame) {
                            ws_sink
                                .send(Message::Text(json.into()))
                                .await
                                .map_err(|err| AttachError::WebSocketIo {
                                    detail: err.to_string(),
                                })?;
                        }
                    }
                }
            }
            maybe_msg = ws_read.next() => {
                match maybe_msg {
                    Some(Ok(Message::Binary(data))) => {
                        output.write_all(&data).map_err(|source| AttachError::ConsoleIo { source })?;
                        output.flush().map_err(|source| AttachError::ConsoleIo { source })?;
                    }
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(frame) = serde_json::from_str::<PtyServerControlFrame>(text.as_str()) {
                            match frame {
                                PtyServerControlFrame::PtyExited { exit_code: code, reason } => {
                                    exit_code = code;
                                    exit_reason = Some(reason);
                                    break;
                                }
                                PtyServerControlFrame::PtyError { code, message } => {
                                    let _ = write!(output, "\r\n[mellos-pty error {code}]: {message}\r\n");
                                    let _ = output.flush();
                                }
                                PtyServerControlFrame::ReplayBegin { .. }
                                | PtyServerControlFrame::ReplayEnd { .. }
                                | PtyServerControlFrame::Pong { .. } => {}
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = ws_sink.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => {}
                    Some(Err(err)) => {
                        return Err(AttachError::WebSocketIo {
                            detail: err.to_string(),
                        });
                    }
                }
            }
        }
    }

    Ok(AttachOutcome {
        pty_id: pty_id.clone(),
        detached_by_user,
        exit_code,
        exit_reason,
    })
}

/// Exchanges a single-use WS ticket and attaches the local terminal directly to `/ws/pty/:pty_id`.
pub async fn attach_pty(
    client: &BossDaemonClient,
    pty_id: &PtyId,
) -> Result<AttachOutcome, AttachError> {
    let ticket_resp = client.request_ws_ticket().await?;
    let ws_url = client.ws_pty_connect_url(pty_id, &ticket_resp.ticket);
    let redacted_url = client.ws_pty_redacted_url(pty_id);

    let (ws_stream, _response) =
        tokio_tungstenite::connect_async(&ws_url)
            .await
            .map_err(|err| AttachError::WebSocketConnect {
                url: redacted_url,
                detail: ticket_resp.ticket.redact_in_text(&err.to_string()),
            })?;

    let _raw_guard = RawModeGuard::enter()?;
    let initial_size = terminal::size()
        .ok()
        .map(|(cols, rows)| PtyDimensions::clamped(cols, rows));

    let stop_flag = Arc::new(AtomicBool::new(false));
    let (input_tx, input_rx) = mpsc::channel::<LocalInputEvent>(64);
    let reader_stop = Arc::clone(&stop_flag);
    let input_thread = thread::Builder::new()
        .name("mellos-cli-tty-input".to_owned())
        .spawn(move || {
            while !reader_stop.load(Ordering::Relaxed) {
                match event::poll(EVENT_POLL_INTERVAL) {
                    Ok(true) => match event::read() {
                        Ok(Event::Key(key)) => match encode_key_event(key) {
                            KeyAction::Detach => {
                                let _ = input_tx.blocking_send(LocalInputEvent::Detach);
                                break;
                            }
                            KeyAction::SendBytes(bytes) => {
                                if input_tx
                                    .blocking_send(LocalInputEvent::Bytes(bytes))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            KeyAction::Ignore => {}
                        },
                        Ok(Event::Paste(text)) => {
                            if !text.is_empty()
                                && input_tx
                                    .blocking_send(LocalInputEvent::Bytes(text.into_bytes()))
                                    .is_err()
                            {
                                break;
                            }
                        }
                        Ok(Event::Resize(cols, rows)) => {
                            let dims = PtyDimensions::clamped(cols, rows);
                            if input_tx
                                .blocking_send(LocalInputEvent::Resize(dims))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    },
                    Ok(false) => {}
                    Err(_) => break,
                }
            }
        })
        .map_err(|source| AttachError::ConsoleIo { source })?;

    let result = drive_pty_ws_stream(pty_id, ws_stream, input_rx, io::stdout(), initial_size).await;

    stop_flag.store(true, Ordering::Relaxed);
    let _ = input_thread.join();

    result
}
