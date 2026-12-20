//! Mellos's own connection to the Codex app server of one unit: it opens the unit's thread
//! and says messages to its agent.

use std::path::Path;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use mellos_adapters::adapter::SessionStartMode;
use mellos_adapters::codex_app_server::{
    ClientRequest, ProtocolError, ServerAddress, ServerMessage, ThreadActivity, ThreadId, TurnId,
    initialized_notice,
};
use mellos_pty::screen_text::screen_text;
use mellos_pty::session::PtySession;
use serde_json::Value;
use thiserror::Error;
use tokio::net::TcpStream;
use tokio::sync::broadcast::error::RecvError;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use crate::runtime_files::DAEMON_VERSION;

/// Measured: the server prints its address 0.2 s after it starts.
pub(crate) const SERVER_READY_LATEST: Duration = Duration::from_secs(30);

#[derive(Debug, Error)]
pub(crate) enum CodexThreadError {
    #[error("the Codex app server ended before it listened; it printed:\n{printed}")]
    ServerEnded { printed: String },
    #[error("the Codex app server did not say where it listens within {latest:?}")]
    ServerNotReady { latest: Duration },
    #[error("the connection to the Codex app server failed: {0}")]
    Connection(String),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error("the Codex app server refused '{method}': {reason}")]
    Refused {
        method: &'static str,
        reason: String,
    },
}

/// Waits, `latest` at most, until the app server running in `server` has printed where it
/// listens.
pub(crate) async fn server_address(
    server: &PtySession,
    latest: Duration,
) -> Result<ServerAddress, CodexThreadError> {
    let printed = || screen_text(&server.replay_snapshot().bytes, server.dimensions());
    let mut subscription = server.subscribe();
    let listening = async {
        loop {
            if let Some(address) = ServerAddress::find_in_output(&printed()) {
                return Ok(address);
            }
            tokio::select! {
                chunk = subscription.live.recv() => {
                    if matches!(chunk, Err(RecvError::Closed)) {
                        return Err(CodexThreadError::ServerEnded { printed: printed() });
                    }
                }
                changed = subscription.exit.changed() => {
                    if changed.is_err() || subscription.exit.borrow().is_some() {
                        return Err(CodexThreadError::ServerEnded { printed: printed() });
                    }
                }
            }
        }
    };
    tokio::time::timeout(latest, listening)
        .await
        .unwrap_or(Err(CodexThreadError::ServerNotReady { latest }))
}

struct Connection {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    requests_sent: u64,
}

impl Connection {
    async fn open(address: &ServerAddress, token: &str) -> Result<Self, CodexThreadError> {
        let connection_failed =
            |err: &dyn std::fmt::Display| CodexThreadError::Connection(err.to_string());
        let mut request = address
            .as_str()
            .into_client_request()
            .map_err(|err| connection_failed(&err))?;
        request.headers_mut().insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|err| connection_failed(&err))?,
        );
        let (socket, _) = connect_async(request)
            .await
            .map_err(|err| connection_failed(&err))?;
        Ok(Self {
            socket,
            requests_sent: 0,
        })
    }

    async fn write(&mut self, text: String) -> Result<(), CodexThreadError> {
        self.socket
            .send(Message::text(text))
            .await
            .map_err(|err| CodexThreadError::Connection(err.to_string()))
    }

    async fn read(&mut self) -> Result<ServerMessage, CodexThreadError> {
        loop {
            match self.socket.next().await {
                Some(Ok(Message::Text(text))) => return Ok(ServerMessage::parse(text.as_str())?),
                Some(Ok(Message::Close(_))) | None => {
                    return Err(CodexThreadError::Connection(
                        "the server closed it".to_owned(),
                    ));
                }
                Some(Ok(_)) => {}
                Some(Err(err)) => return Err(CodexThreadError::Connection(err.to_string())),
            }
        }
    }

    /// Sends `request` and reads until its answer, showing `seen` every message read on the way.
    async fn ask(
        &mut self,
        request: &ClientRequest,
        seen: &mut (dyn FnMut(&ServerMessage) + Send),
    ) -> Result<Value, CodexThreadError> {
        self.requests_sent += 1;
        let id = self.requests_sent;
        self.write(request.to_wire(id)).await?;
        loop {
            let message = self.read().await?;
            seen(&message);
            if let ServerMessage::Answer {
                id: answered,
                outcome,
            } = message
                && answered == id
            {
                return outcome.map_err(|reason| CodexThreadError::Refused {
                    method: request.method,
                    reason,
                });
            }
        }
    }
}

/// The thread of one unit on its app server, with Mellos subscribed to what happens in it.
pub(crate) struct CodexThread {
    connection: Connection,
    thread: ThreadId,
    activity: ThreadActivity,
}

impl CodexThread {
    /// Connects to the server at `address` and opens the unit's thread there: the one last
    /// used in `working_dir` when the session continues and there is one, a new one otherwise.
    pub(crate) async fn open(
        address: &ServerAddress,
        token: &str,
        working_dir: &Path,
        start_mode: SessionStartMode,
    ) -> Result<Self, CodexThreadError> {
        let mut connection = Connection::open(address, token).await?;
        let unseen = &mut |_: &ServerMessage| {};
        connection
            .ask(&ClientRequest::initialize(DAEMON_VERSION), unseen)
            .await?;
        connection.write(initialized_notice()).await?;

        let last_used = match start_mode {
            SessionStartMode::Fresh => None,
            SessionStartMode::ContinueLastInDir => ThreadId::first_listed(
                &connection
                    .ask(&ClientRequest::latest_thread_in(working_dir), unseen)
                    .await?,
            ),
        };
        let thread = if let Some(thread) = last_used {
            connection
                .ask(&ClientRequest::thread_resume(&thread), unseen)
                .await?;
            thread
        } else {
            let request = ClientRequest::thread_start(working_dir);
            ThreadId::of_opened_thread(request.method, &connection.ask(&request, unseen).await?)?
        };
        Ok(Self {
            connection,
            thread,
            activity: ThreadActivity::Idle,
        })
    }

    pub(crate) const fn id(&self) -> &ThreadId {
        &self.thread
    }

    pub(crate) const fn activity(&self) -> &ThreadActivity {
        &self.activity
    }

    /// Says `text` to the agent: into the turn it is in, or as a new turn. The server refuses
    /// what was aimed at a turn that has ended since.
    pub(crate) async fn say(&mut self, text: &str) -> Result<(), CodexThreadError> {
        let Self {
            connection,
            thread,
            activity,
        } = self;
        let aimed_at = activity.clone();
        let answer = connection
            .ask(
                &ClientRequest::say(thread, &aimed_at, text),
                &mut |message| {
                    *activity = activity.clone().after(thread, message);
                },
            )
            .await?;
        if aimed_at == ThreadActivity::Idle {
            *activity = ThreadActivity::InTurn(TurnId::of_started_turn(&answer)?);
        }
        Ok(())
    }

    /// Reads the next thing the server sends, so that `activity` stays true.
    pub(crate) async fn observe(&mut self) -> Result<(), CodexThreadError> {
        let message = self.connection.read().await?;
        self.activity = self.activity.clone().after(&self.thread, &message);
        Ok(())
    }
}
