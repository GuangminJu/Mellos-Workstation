use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use mellos_core::data::workspace::WorkspaceId;
use mellos_pty::protocol::{
    PtyClientControlFrame, PtyDimensions, PtyExitInfo, PtyId, PtyServerControlFrame,
};
use mellos_pty::session::{PtySession, PtySessionError, PtySubscription};
use serde::Deserialize;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::events::{EventsWsClientFrame, EventsWsServerFrame, ServerEvent};
use crate::orchestrator::Orchestrator;

const REPLAY_CHUNK_SIZE: usize = 64 * 1024;
const LAG_RESYNC_COOLDOWN: Duration = Duration::from_millis(250);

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

trait PtySocketBackend {
    fn subscribe(&self) -> PtySubscription;
    fn watch_exit(&self) -> watch::Receiver<Option<PtyExitInfo>>;
    fn write_user_input(&self, bytes: Vec<u8>) -> Result<(), PtySessionError>;
    fn resize(&self, dims: PtyDimensions) -> Result<(), PtySessionError>;
}

impl PtySocketBackend for Arc<PtySession> {
    fn subscribe(&self) -> PtySubscription {
        PtySession::subscribe(self)
    }

    fn watch_exit(&self) -> watch::Receiver<Option<PtyExitInfo>> {
        PtySession::watch_exit(self)
    }

    fn write_user_input(&self, bytes: Vec<u8>) -> Result<(), PtySessionError> {
        PtySession::write_user_input(self, bytes)
    }

    fn resize(&self, dims: PtyDimensions) -> Result<(), PtySessionError> {
        PtySession::resize(self, dims)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExitWatchState {
    Watching,
    Sent,
    Closed,
}

struct PtySocketState<B> {
    backend: B,
    sub: PtySubscription,
    exit_rx: watch::Receiver<Option<PtyExitInfo>>,
    exit_state: ExitWatchState,
    lag_resync_cooldown: Duration,
    last_lag_resync: Option<Instant>,
    pending_lag_resync: Option<Instant>,
}

impl<B: PtySocketBackend> PtySocketState<B> {
    async fn connect<S, E>(
        backend: B,
        sink: &mut S,
        lag_resync_cooldown: Duration,
    ) -> Result<Self, E>
    where
        S: Sink<Message, Error = E> + Unpin,
    {
        let exit_rx = backend.watch_exit();
        let sub = subscribe_and_send_replay(&backend, sink).await?;
        let mut state = Self {
            backend,
            sub,
            exit_rx,
            exit_state: ExitWatchState::Watching,
            lag_resync_cooldown,
            last_lag_resync: None,
            pending_lag_resync: None,
        };
        state.send_initial_exit_if_present(sink).await?;
        Ok(state)
    }

    async fn send_initial_exit_if_present<S, E>(&mut self, sink: &mut S) -> Result<(), E>
    where
        S: Sink<Message, Error = E> + Unpin,
    {
        let initial_exit = self.exit_rx.borrow().clone();
        if let Some(status) = initial_exit {
            send_pty_control(sink, &status.to_control_frame()).await?;
            self.exit_state = ExitWatchState::Sent;
        }
        Ok(())
    }

    async fn resync_subscription<S, E>(&mut self, sink: &mut S) -> Result<(), E>
    where
        S: Sink<Message, Error = E> + Unpin,
    {
        let fresh = subscribe_and_send_replay(&self.backend, sink).await?;
        self.sub = fresh;
        self.pending_lag_resync = None;
        Ok(())
    }

    async fn handle_lag<S, E>(&mut self, sink: &mut S) -> Result<(), E>
    where
        S: Sink<Message, Error = E> + Unpin,
    {
        let now = Instant::now();
        if let Some(last) = self.last_lag_resync {
            let next_allowed = last + self.lag_resync_cooldown;
            if now < next_allowed {
                self.pending_lag_resync.get_or_insert(next_allowed);
                return Ok(());
            }
        }
        self.resync_on_lag(sink).await
    }

    async fn resync_on_lag<S, E>(&mut self, sink: &mut S) -> Result<(), E>
    where
        S: Sink<Message, Error = E> + Unpin,
    {
        self.resync_subscription(sink).await?;
        self.last_lag_resync = Some(Instant::now());
        Ok(())
    }

    async fn handle_exit_change<S, E>(
        &mut self,
        sink: &mut S,
        changed: Result<(), watch::error::RecvError>,
    ) -> Result<(), E>
    where
        S: Sink<Message, Error = E> + Unpin,
    {
        match changed {
            Ok(()) => {
                let latest_exit = self.exit_rx.borrow().clone();
                if let Some(status) = latest_exit {
                    send_pty_control(sink, &status.to_control_frame()).await?;
                    self.exit_state = ExitWatchState::Sent;
                }
            }
            Err(_) => {
                self.exit_state = ExitWatchState::Closed;
            }
        }
        Ok(())
    }

    async fn handle_client_control<S, E>(&mut self, sink: &mut S, text: &str) -> Result<(), E>
    where
        S: Sink<Message, Error = E> + Unpin,
    {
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
                if let Err(err) = self.backend.resize(PtyDimensions::clamped(cols, rows)) {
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
                self.resync_subscription(sink).await?;
            }
            PtyClientControlFrame::Ping { ts } => {
                send_pty_control(sink, &PtyServerControlFrame::Pong { ts }).await?;
            }
        }
        Ok(())
    }
}

async fn drive_pty_socket(socket: WebSocket, session: Arc<PtySession>) {
    let (sink, stream) = socket.split();
    let _ = drive_pty_socket_with(sink, stream, session, LAG_RESYNC_COOLDOWN).await;
}

async fn drive_pty_socket_with<S, T, E, B>(
    mut sink: S,
    mut stream: T,
    backend: B,
    lag_resync_cooldown: Duration,
) -> Option<ExitWatchState>
where
    S: Sink<Message, Error = E> + Unpin,
    T: Stream<Item = Result<Message, E>> + Unpin,
    B: PtySocketBackend,
{
    let Ok(mut state) = PtySocketState::connect(backend, &mut sink, lag_resync_cooldown).await
    else {
        return None;
    };

    loop {
        tokio::select! {
            chunk_res = state.sub.live.recv(), if state.pending_lag_resync.is_none() => {
                match chunk_res {
                    Ok(chunk) => {
                        if sink.send(Message::Binary(chunk.bytes.as_ref().to_vec().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        if state.handle_lag(&mut sink).await.is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Closed) => break,
                }
            }
            () = async {
                if let Some(deadline) = state.pending_lag_resync {
                    tokio::time::sleep_until(deadline).await;
                }
            }, if state.pending_lag_resync.is_some() => {
                if state.resync_on_lag(&mut sink).await.is_err() {
                    break;
                }
            }
            changed = state.exit_rx.changed(), if state.exit_state == ExitWatchState::Watching => {
                if state.handle_exit_change(&mut sink, changed).await.is_err() {
                    break;
                }
            }
            inbound = stream.next() => {
                match inbound {
                    Some(Ok(Message::Binary(data))) => {
                        if let Err(err) = state.backend.write_user_input(data.to_vec()) {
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
                        if state.handle_client_control(&mut sink, &text).await.is_err() {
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

    Some(state.exit_state)
}

async fn subscribe_and_send_replay<B, S, E>(backend: &B, sink: &mut S) -> Result<PtySubscription, E>
where
    B: PtySocketBackend,
    S: Sink<Message, Error = E> + Unpin,
{
    let fresh = backend.subscribe();
    send_replay_sequence(sink, &fresh).await?;
    Ok(fresh)
}

async fn send_replay_sequence<S, E>(sink: &mut S, sub: &PtySubscription) -> Result<(), E>
where
    S: Sink<Message, Error = E> + Unpin,
{
    send_pty_control(sink, &sub.replay_begin_frame()).await?;
    for slice in sub.replay_bytes().chunks(REPLAY_CHUNK_SIZE) {
        sink.send(Message::Binary(slice.to_vec().into())).await?;
    }
    send_pty_control(sink, &sub.replay_end_frame()).await
}

async fn send_pty_control<S, E>(sink: &mut S, frame: &PtyServerControlFrame) -> Result<(), E>
where
    S: Sink<Message, Error = E> + Unpin,
{
    let json = serde_json::to_string(frame).unwrap_or_else(|_| "{}".to_owned());
    sink.send(Message::Text(json.into())).await
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};

    use mellos_pty::protocol::PtyChunk;
    use mellos_pty::ring_buffer::ReplaySnapshot;
    use tokio::sync::broadcast;
    use tokio::sync::mpsc;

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

    struct FakeHub {
        ring: Vec<u8>,
        broadcaster: broadcast::Sender<PtyChunk>,
        next_seq: u64,
    }

    #[derive(Clone)]
    struct FakePtyBackend {
        hub: Arc<Mutex<FakeHub>>,
        exit_rx: watch::Receiver<Option<PtyExitInfo>>,
    }

    impl FakePtyBackend {
        fn new(broadcast_capacity: usize) -> (Self, watch::Sender<Option<PtyExitInfo>>) {
            let (broadcaster, _) = broadcast::channel(broadcast_capacity);
            let (exit_tx, exit_rx) = watch::channel(None);
            let backend = Self {
                hub: Arc::new(Mutex::new(FakeHub {
                    ring: Vec::new(),
                    broadcaster,
                    next_seq: 1,
                })),
                exit_rx,
            };
            (backend, exit_tx)
        }

        fn publish(&self, bytes: &[u8]) {
            let mut hub = self.hub.lock().expect("lock fake hub");
            hub.ring.extend_from_slice(bytes);
            let seq = hub.next_seq;
            hub.next_seq += 1;
            let _ = hub.broadcaster.send(PtyChunk {
                seq,
                bytes: Arc::<[u8]>::from(bytes),
            });
        }
    }

    impl PtySocketBackend for FakePtyBackend {
        fn subscribe(&self) -> PtySubscription {
            let hub = self.hub.lock().expect("lock fake hub");
            let snapshot = ReplaySnapshot {
                bytes: hub.ring.clone(),
                truncated: false,
                total_bytes_written: hub.ring.len() as u64,
            };
            let live = hub.broadcaster.subscribe();
            PtySubscription {
                snapshot,
                live,
                exit: self.exit_rx.clone(),
                dimensions: PtyDimensions::default(),
                live_at_subscribe: true,
            }
        }

        fn watch_exit(&self) -> watch::Receiver<Option<PtyExitInfo>> {
            self.exit_rx.clone()
        }

        fn write_user_input(&self, _bytes: Vec<u8>) -> Result<(), PtySessionError> {
            Ok(())
        }

        fn resize(&self, _dims: PtyDimensions) -> Result<(), PtySessionError> {
            Ok(())
        }
    }

    struct VecSink {
        messages: Vec<Message>,
    }

    impl VecSink {
        fn new() -> Self {
            Self {
                messages: Vec::new(),
            }
        }
    }

    impl Sink<Message> for VecSink {
        type Error = ();

        fn poll_ready(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn start_send(mut self: Pin<&mut Self>, item: Message) -> Result<(), Self::Error> {
            self.messages.push(item);
            Ok(())
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    struct ChannelSink {
        tx: mpsc::UnboundedSender<Message>,
    }

    impl Sink<Message> for ChannelSink {
        type Error = ();

        fn poll_ready(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            if self.tx.is_closed() {
                Poll::Ready(Err(()))
            } else {
                Poll::Ready(Ok(()))
            }
        }

        fn start_send(self: Pin<&mut Self>, item: Message) -> Result<(), Self::Error> {
            self.tx.send(item).map_err(|_| ())
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    struct CountingStream {
        rx: mpsc::UnboundedReceiver<Result<Message, ()>>,
        polls: Arc<AtomicUsize>,
    }

    impl Stream for CountingStream {
        type Item = Result<Message, ()>;

        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            self.polls.fetch_add(1, Ordering::Relaxed);
            self.rx.poll_recv(cx)
        }
    }

    fn parse_control(msg: &Message) -> Option<PtyServerControlFrame> {
        match msg {
            Message::Text(text) => serde_json::from_str(text).ok(),
            _ => None,
        }
    }

    async fn read_replay_sequence(rx: &mut mpsc::UnboundedReceiver<Message>) -> Vec<u8> {
        let mut replay = Vec::new();
        let mut saw_begin = false;
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .expect("timed out waiting for replay frame")
                .expect("sink closed before ReplayEnd");
            match msg {
                Message::Text(text) => {
                    let frame: PtyServerControlFrame =
                        serde_json::from_str(&text).expect("valid control frame");
                    match frame {
                        PtyServerControlFrame::ReplayBegin { .. } => {
                            saw_begin = true;
                            replay.clear();
                        }
                        PtyServerControlFrame::ReplayEnd { .. } if saw_begin => return replay,
                        _ => {}
                    }
                }
                Message::Binary(bytes) if saw_begin => replay.extend_from_slice(&bytes),
                _ => {}
            }
        }
    }

    #[tokio::test]
    async fn closed_exit_watcher_transitions_to_closed_without_spinning() {
        let (backend, exit_tx) = FakePtyBackend::new(16);
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let polls = Arc::new(AtomicUsize::new(0));

        // Drop exit_tx while value is still None so exit_rx.changed() returns Err immediately.
        drop(exit_tx);

        let task = tokio::spawn(drive_pty_socket_with(
            ChannelSink { tx: out_tx },
            CountingStream {
                rx: in_rx,
                polls: Arc::clone(&polls),
            },
            backend,
            LAG_RESYNC_COOLDOWN,
        ));

        let initial_replay = read_replay_sequence(&mut out_rx).await;
        assert_eq!(initial_replay, b"");

        // Allow the loop to observe exit_rx.changed() -> Err and park cleanly.
        tokio::time::sleep(Duration::from_millis(20)).await;
        let polls_after_close = polls.load(Ordering::Relaxed);
        tokio::time::sleep(Duration::from_millis(60)).await;
        let polls_after_idle = polls.load(Ordering::Relaxed);

        assert_eq!(
            polls_after_idle, polls_after_close,
            "closed exit watcher must not re-poll or spin the select loop"
        );

        // Verify the socket remains responsive to client control frames.
        in_tx
            .send(Ok(Message::Text(r#"{"type":"Ping","ts":123}"#.into())))
            .expect("send ping");
        let pong = tokio::time::timeout(Duration::from_secs(2), out_rx.recv())
            .await
            .expect("pong timeout")
            .expect("pong msg");
        assert_eq!(
            parse_control(&pong),
            Some(PtyServerControlFrame::Pong { ts: 123 })
        );

        in_tx.send(Ok(Message::Close(None))).expect("send close");
        let final_exit_state = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("driver exit timeout")
            .expect("driver task ok");
        assert_eq!(final_exit_state, Some(ExitWatchState::Closed));
    }

    #[tokio::test]
    async fn request_replay_replaces_live_receiver_without_duplicating_snapshot_bytes() {
        let (backend, _exit_tx) = FakePtyBackend::new(16);
        let mut sink = VecSink::new();
        let mut state = PtySocketState::connect(backend.clone(), &mut sink, LAG_RESYNC_COOLDOWN)
            .await
            .expect("connect");

        // Publish chunks that queue into the old `state.sub.live` receiver before RequestReplay.
        backend.publish(b"line-1\n");
        backend.publish(b"line-2\n");
        sink.messages.clear();

        state
            .handle_client_control(&mut sink, r#"{"type":"RequestReplay"}"#)
            .await
            .expect("request replay");

        // Verify ReplayBegin -> replay bytes -> ReplayEnd were emitted.
        assert!(matches!(
            parse_control(&sink.messages[0]),
            Some(PtyServerControlFrame::ReplayBegin { bytes: 14, .. })
        ));
        let replay_bytes: Vec<u8> = sink
            .messages
            .iter()
            .filter_map(|m| match m {
                Message::Binary(b) => Some(b.as_ref()),
                _ => None,
            })
            .flatten()
            .copied()
            .collect();
        assert_eq!(replay_bytes, b"line-1\nline-2\n");
        assert!(matches!(
            parse_control(sink.messages.last().expect("replay end")),
            Some(PtyServerControlFrame::ReplayEnd { .. })
        ));

        // The active live receiver must NOT contain the already-replayed chunks.
        assert!(matches!(
            state.sub.live.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));

        // Subsequent output arrives cleanly from the exact snapshot boundary.
        backend.publish(b"line-3\n");
        let next = state
            .sub
            .live
            .recv()
            .await
            .expect("live chunk after replay");
        assert_eq!(next.bytes.as_ref(), b"line-3\n");
    }

    #[tokio::test]
    async fn broadcast_lag_triggers_resync_and_resumes_synchronized_live_output() {
        let (backend, _exit_tx) = FakePtyBackend::new(2);
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let polls = Arc::new(AtomicUsize::new(0));

        // Connect state directly so we can overflow `sub.live` deterministically before
        // handing off to `drive_pty_socket_with`—or overflow right after initial connect.
        let task = tokio::spawn(drive_pty_socket_with(
            ChannelSink { tx: out_tx },
            CountingStream { rx: in_rx, polls },
            backend.clone(),
            Duration::from_millis(50),
        ));

        let initial = read_replay_sequence(&mut out_rx).await;
        assert_eq!(initial, b"");

        // Synchronously publish more chunks than the broadcast capacity (2) before yielding so
        // the receiver is guaranteed to observe `RecvError::Lagged(_)`.
        for idx in 0..10 {
            backend.publish(format!("burst-{idx}\n").as_bytes());
        }

        let resynced = read_replay_sequence(&mut out_rx).await;
        let resynced_str = String::from_utf8(resynced).expect("utf8 replay");
        assert!(
            resynced_str.contains("burst-9\n"),
            "lag resync must include latest retained output: {resynced_str}"
        );

        // Live streaming must resume cleanly after the lag resync without duplicates.
        backend.publish(b"after-lag\n");
        let next = tokio::time::timeout(Duration::from_secs(2), out_rx.recv())
            .await
            .expect("live chunk timeout")
            .expect("live chunk msg");
        match next {
            Message::Binary(bytes) => assert_eq!(bytes.as_ref(), b"after-lag\n"),
            other => panic!("expected binary live chunk after lag resync, got {other:?}"),
        }

        in_tx.send(Ok(Message::Close(None))).expect("close");
        let _ = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("driver exit timeout")
            .expect("driver task ok");
    }

    #[tokio::test]
    async fn repeated_lag_bursts_coalesce_within_cooldown() {
        let (backend, _exit_tx) = FakePtyBackend::new(2);
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let polls = Arc::new(AtomicUsize::new(0));

        let cooldown = Duration::from_millis(120);
        let task = tokio::spawn(drive_pty_socket_with(
            ChannelSink { tx: out_tx },
            CountingStream { rx: in_rx, polls },
            backend.clone(),
            cooldown,
        ));

        let _ = read_replay_sequence(&mut out_rx).await;

        // First lag burst resyncs immediately.
        for idx in 0..8 {
            backend.publish(format!("first-{idx}\n").as_bytes());
        }
        let first_resync = read_replay_sequence(&mut out_rx).await;
        assert!(String::from_utf8_lossy(&first_resync).contains("first-7\n"));

        // Second lag burst immediately after must be delayed until cooldown elapses.
        let burst_started = Instant::now();
        for idx in 0..8 {
            backend.publish(format!("second-{idx}\n").as_bytes());
        }
        let second_resync = read_replay_sequence(&mut out_rx).await;
        let elapsed = burst_started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(80),
            "second lag resync should respect cooldown, elapsed={elapsed:?}"
        );
        assert!(String::from_utf8_lossy(&second_resync).contains("second-7\n"));

        in_tx.send(Ok(Message::Close(None))).expect("close");
        let _ = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("driver exit timeout")
            .expect("driver task ok");
    }
}
