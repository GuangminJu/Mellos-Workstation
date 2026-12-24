use std::fmt;
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use mellos_core::data::workspace::WorkspaceId;
use mellos_pty::protocol::{PtyClientControlFrame, PtyDimensions, PtyId, PtyServerControlFrame};
use mellos_pty::session::PtySession;
use serde::Deserialize;
use tokio::sync::broadcast::error::RecvError;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::events::{EventsWsClientFrame, EventsWsServerFrame, ServerEvent};
use crate::orchestrator::Orchestrator;

const REPLAY_CHUNK_SIZE: usize = 64 * 1024;

#[derive(Default, Deserialize)]
pub struct EventsWsQuery {
    pub ticket: Option<String>,
    pub workspace_id: Option<String>,
}

impl fmt::Debug for EventsWsQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventsWsQuery")
            .field("ticket", &self.ticket.as_ref().map(|_| "[REDACTED]"))
            .field("workspace_id", &self.workspace_id)
            .finish()
    }
}

#[derive(Default, Deserialize)]
pub struct PtyWsQuery {
    pub ticket: Option<String>,
}

impl fmt::Debug for PtyWsQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PtyWsQuery")
            .field("ticket", &self.ticket.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// `GET /ws/events` — Real-time domain event stream.
pub async fn ws_events_handler(
    ws: WebSocketUpgrade,
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Query(query): Query<EventsWsQuery>,
) -> Result<Response, ApiError> {
    orch.auth()
        .authenticate_ws(&headers, query.ticket.as_deref())?;

    let filter_ws = match query.workspace_id {
        Some(raw) if !raw.trim().is_empty() => Some(
            WorkspaceId::parse(&raw)
                .map_err(|err| ApiError::invalid_request(format!("invalid workspace_id: {err}")))?,
        ),
        _ => None,
    };

    Ok(ws.on_upgrade(move |socket| drive_events_socket(socket, orch, filter_ws)))
}

async fn drive_events_socket(
    socket: WebSocket,
    orch: Arc<Orchestrator>,
    filter_ws: Option<WorkspaceId>,
) {
    let (mut sink, mut stream) = socket.split();
    let mut rx = orch.events().subscribe();

    loop {
        tokio::select! {
            recv_res = rx.recv() => {
                match recv_res {
                    Ok(envelope) => {
                        if let Some(target_ws) = &filter_ws
                            && envelope.workspace_id != *target_ws
                        {
                            continue;
                        }
                        let frame = EventsWsServerFrame::Envelope(Box::new(envelope));
                        if let Ok(text) = serde_json::to_string(&frame)
                            && sink.send(Message::Text(text.into())).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        if send_tree_resync(&mut sink, &orch, filter_ws.as_ref())
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(RecvError::Closed) => break,
                }
            }
            inbound = stream.next() => {
                match inbound {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(EventsWsClientFrame::Ping { ts }) =
                            serde_json::from_str::<EventsWsClientFrame>(&text)
                        {
                            let pong = EventsWsServerFrame::pong(ts);
                            if let Ok(json) = serde_json::to_string(&pong)
                                && sink.send(Message::Text(json.into())).await.is_err()
                            {
                                break;
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if sink.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

async fn send_tree_resync(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    orch: &Orchestrator,
    filter_ws: Option<&WorkspaceId>,
) -> Result<(), axum::Error> {
    let workspace_ids: Vec<WorkspaceId> = match filter_ws {
        Some(ws_id) => vec![ws_id.clone()],
        None => orch
            .list_workspaces()
            .into_iter()
            .map(|summary| summary.id)
            .collect(),
    };
    for ws_id in workspace_ids {
        let Ok(snapshot) = orch.get_tree_snapshot(&ws_id) else {
            continue;
        };
        let envelope = orch.events().make_envelope(
            ws_id,
            ServerEvent::TreeUpdated {
                nodes: snapshot.nodes,
                unmanaged_dirs: snapshot.unmanaged_dirs,
                topology_error: snapshot.topology_error,
            },
        );
        let frame = EventsWsServerFrame::Envelope(Box::new(envelope));
        if let Ok(text) = serde_json::to_string(&frame) {
            sink.send(Message::Text(text.into())).await?;
        }
    }
    Ok(())
}

/// `GET /ws/pty/{pty_id}` — Direct binary PTY stream.
pub async fn ws_pty_handler(
    ws: WebSocketUpgrade,
    State(orch): State<Arc<Orchestrator>>,
    Path(raw_pty_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<PtyWsQuery>,
) -> Result<Response, ApiError> {
    orch.auth()
        .authenticate_ws(&headers, query.ticket.as_deref())?;

    let pty_id = PtyId::parse(&raw_pty_id)
        .map_err(|err| ApiError::invalid_request(format!("invalid pty_id: {err}")))?;
    let session = orch.pty_registry().get(&pty_id).ok_or_else(|| {
        ApiError::not_found(
            ApiErrorCode::PtyNotFound,
            format!("PTY session '{pty_id}' not found"),
        )
    })?;

    Ok(ws.on_upgrade(move |socket| drive_pty_socket(socket, session)))
}

async fn drive_pty_socket(socket: WebSocket, session: Arc<PtySession>) {
    let (mut sink, mut stream) = socket.split();
    let mut sub = session.subscribe();
    let mut exit_rx = session.watch_exit();

    if send_replay_sequence(&mut sink, &sub).await.is_err() {
        return;
    }

    let mut exit_sent = false;
    let initial_exit = exit_rx.borrow().clone();
    if let Some(status) = initial_exit {
        let _ = send_pty_control(&mut sink, &status.to_control_frame()).await;
        exit_sent = true;
    }

    loop {
        tokio::select! {
            chunk_res = sub.live.recv() => {
                match chunk_res {
                    Ok(chunk) => {
                        if sink.send(Message::Binary(chunk.bytes.as_ref().to_vec().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => break,
                }
            }
            changed = exit_rx.changed(), if !exit_sent => {
                if changed.is_ok() {
                    let latest_exit = exit_rx.borrow().clone();
                    if let Some(status) = latest_exit {
                        let _ = send_pty_control(&mut sink, &status.to_control_frame()).await;
                        exit_sent = true;
                    }
                }
            }
            inbound = stream.next() => {
                match inbound {
                    Some(Ok(Message::Binary(data))) => {
                        if let Err(err) = session.write_user_input(data.to_vec()) {
                            let _ = send_pty_control(
                                &mut sink,
                                &PtyServerControlFrame::PtyError {
                                    code: "PTY_WRITE_FAILED".to_owned(),
                                    message: err.to_string(),
                                },
                            )
                            .await;
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        if handle_pty_client_control(&mut sink, &session, &text).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if sink.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(Message::Pong(_))) => {}
                }
            }
        }
    }
}

async fn send_replay_sequence(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    sub: &mellos_pty::session::PtySubscription,
) -> Result<(), axum::Error> {
    send_pty_control(sink, &sub.replay_begin_frame()).await?;
    for slice in sub.replay_bytes().chunks(REPLAY_CHUNK_SIZE) {
        sink.send(Message::Binary(slice.to_vec().into())).await?;
    }
    send_pty_control(sink, &sub.replay_end_frame()).await
}

async fn handle_pty_client_control(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    session: &Arc<PtySession>,
    text: &str,
) -> Result<(), axum::Error> {
    let Ok(frame) = serde_json::from_str::<PtyClientControlFrame>(text) else {
        return send_pty_control(
            sink,
            &PtyServerControlFrame::PtyError {
                code: "INVALID_CONTROL_FRAME".to_owned(),
                message: "unrecognized PTY JSON control frame".to_owned(),
            },
        )
        .await;
    };

    match frame {
        PtyClientControlFrame::Resize { cols, rows } => {
            if let Err(err) = session.resize(PtyDimensions::clamped(cols, rows)) {
                send_pty_control(
                    sink,
                    &PtyServerControlFrame::PtyError {
                        code: "PTY_RESIZE_FAILED".to_owned(),
                        message: err.to_string(),
                    },
                )
                .await?;
            }
        }
        PtyClientControlFrame::RequestReplay => {
            let fresh = session.subscribe();
            send_replay_sequence(sink, &fresh).await?;
        }
        PtyClientControlFrame::Ping { ts } => {
            send_pty_control(sink, &PtyServerControlFrame::Pong { ts }).await?;
        }
    }
    Ok(())
}

async fn send_pty_control(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    frame: &PtyServerControlFrame,
) -> Result<(), axum::Error> {
    let json = serde_json::to_string(frame).unwrap_or_else(|_| "{}".to_owned());
    sink.send(Message::Text(json.into())).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ws_query_debug_redacts_ticket_plaintext() {
        let ev_q = EventsWsQuery {
            ticket: Some("wst_super_secret_ticket_123456".to_owned()),
            workspace_id: Some("ws_demo".to_owned()),
        };
        let ev_dbg = format!("{ev_q:?}");
        assert!(!ev_dbg.contains("wst_super_secret_ticket_123456"));
        assert!(ev_dbg.contains("[REDACTED]"));

        let pty_q = PtyWsQuery {
            ticket: Some("wst_another_secret_987654".to_owned()),
        };
        let pty_dbg = format!("{pty_q:?}");
        assert!(!pty_dbg.contains("wst_another_secret_987654"));
        assert!(pty_dbg.contains("[REDACTED]"));
    }
}
