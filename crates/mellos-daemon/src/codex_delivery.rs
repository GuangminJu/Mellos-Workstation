//! Delivers the queue of a Codex unit by saying each message to the unit's app server, in the
//! order they came; the server takes a message into the turn the agent is in. The unit's
//! terminal only shows the conversation, so nothing waits for a screen in it.

use std::sync::{Arc, Mutex};

use mellos_adapters::codex_app_server::{ThreadActivity, TurnOutcome};
use mellos_core::data::runtime::ProgramActivity;
use mellos_pty::registry::PtyRegistry;
use mellos_pty::session::PtySession;
use mellos_store::inbox::InboxSeq;
use tokio::sync::mpsc;

use crate::codex_thread::{CodexThread, CodexThreadError};
use crate::terminal_delivery::{
    MailboxCommand, TerminalDeliveryStatus, TerminalMailboxes, sync_mailbox_status,
    sync_program_activity,
};
use crate::waiting_messages::WaitingMessages;

/// The two programs of a Codex unit: the terminal that shows its conversation and the app server
/// that holds it. They end together.
pub(crate) struct CodexPrograms {
    pub terminal: Arc<PtySession>,
    pub server: Arc<PtySession>,
    pub auxiliary_ptys: Arc<PtyRegistry>,
}

/// Maps the Codex app server's thread activity into the daemon's uniform `ProgramActivity`.
pub(crate) const fn activity_of(activity: &ThreadActivity) -> ProgramActivity {
    match activity {
        ThreadActivity::Idle {
            last_outcome: Some(TurnOutcome::Failed { .. }),
        } => ProgramActivity::Failed,
        ThreadActivity::Idle { .. } => ProgramActivity::AtInput,
        ThreadActivity::InTurn(_) => ProgramActivity::Working,
    }
}

impl TerminalMailboxes {
    /// Starts the delivery task of a Codex unit whose conversation is `thread`. The task
    /// ends when either program does and ends the other. `on_said` gets each stored message the agent has.
    pub(crate) fn open_for_codex_thread(
        self: &Arc<Self>,
        programs: CodexPrograms,
        thread: CodexThread,
        on_said: impl Fn(InboxSeq) + Send + Sync + 'static,
        on_status_change: impl Fn(TerminalDeliveryStatus) + Send + Sync + 'static,
    ) {
        let (inbox, status) = self.register(programs.terminal.id(), false);
        tokio::spawn(deliver(
            Arc::clone(self),
            programs,
            thread,
            on_said,
            status,
            Arc::new(on_status_change),
            inbox,
        ));
    }
}

async fn deliver(
    mailboxes: Arc<TerminalMailboxes>,
    CodexPrograms {
        terminal,
        server,
        auxiliary_ptys,
    }: CodexPrograms,
    mut thread: CodexThread,
    on_said: impl Fn(InboxSeq) + Send + Sync,
    status: Arc<Mutex<TerminalDeliveryStatus>>,
    on_status_change: Arc<dyn Fn(TerminalDeliveryStatus) + Send + Sync>,
    mut inbox: mpsc::UnboundedReceiver<MailboxCommand>,
) {
    let mut terminal_exit = terminal.watch_exit();
    let mut waiting = WaitingMessages::default();
    // The activity a refused message was aimed at: the message is said again once the
    // thread's activity is another.
    let mut refused_in: Option<ThreadActivity> = None;

    let ended_by = 'session: loop {
        sync_program_activity(
            &status,
            on_status_change.as_ref(),
            activity_of(thread.activity()),
        );
        while refused_in.as_ref() != Some(thread.activity()) {
            let Some((place, message)) = waiting.take_next() else {
                break;
            };
            let aimed_at = thread.activity().clone();
            match thread.say(&message.rendered).await {
                Ok(()) => {
                    refused_in = None;
                    if let Some(stored) = message.stored {
                        on_said(stored);
                    }
                    sync_mailbox_status(&status, on_status_change.as_ref(), false, waiting.len());
                }
                Err(err @ CodexThreadError::Refused { .. }) => {
                    eprintln!(
                        "mellosd: {} keeps a message queued: {err}",
                        terminal.id().as_str()
                    );
                    waiting.put_back(place, message);
                    refused_in = Some(aimed_at);
                }
                Err(err) => break 'session Some(err),
            }
        }
        tokio::select! {
            cmd = inbox.recv() => match cmd {
                Some(MailboxCommand::Enqueue(message)) => {
                    waiting.push(message);
                    sync_mailbox_status(&status, on_status_change.as_ref(), false, waiting.len());
                }
                Some(MailboxCommand::EmergencyStop(on)) => waiting.emergency_stop(on),
                // Only a Claude Code session waits for a call or reports its turns, and none runs
                // here: what this unit is doing is read from its app server.
                Some(
                    MailboxCommand::ConfirmReady
                    | MailboxCommand::Wait(..)
                    | MailboxCommand::ProgramActivity(_)
                    | MailboxCommand::TurnInterrupted,
                ) => {}
                // Every message is said to the server, so none waits to be collected.
                Some(MailboxCommand::Collect(reply)) => {
                    let _ = reply.send(Vec::new());
                }
                None => break None,
            },
            observed = thread.observe() => {
                if let Err(err) = observed {
                    break Some(err);
                }
            }
            changed = terminal_exit.changed() => {
                if changed.is_err() || terminal_exit.borrow().is_some() {
                    break None;
                }
            }
        }
    };
    if let Some(err) = ended_by {
        eprintln!(
            "mellosd: {} lost its Codex app server: {err}",
            terminal.id().as_str()
        );
    }

    mailboxes.close(terminal.id());
    if auxiliary_ptys.shutdown_session(server.id()).is_err() {
        let _ = server.shutdown();
    }
    let _ = terminal.shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellos_adapters::codex_app_server::{ServerMessage, ThreadId, UnitConversationState};

    #[test]
    fn codex_activity_maps_failed_turn_outcome_to_failed_and_other_idle_to_at_input() {
        assert_eq!(
            activity_of(&ThreadActivity::idle()),
            ProgramActivity::AtInput
        );
        assert_eq!(
            activity_of(&ThreadActivity::Idle {
                last_outcome: Some(TurnOutcome::Completed),
            }),
            ProgramActivity::AtInput
        );
        assert_eq!(
            activity_of(&ThreadActivity::Idle {
                last_outcome: Some(TurnOutcome::Interrupted { error: None }),
            }),
            ProgramActivity::AtInput
        );
        assert_eq!(
            activity_of(&ThreadActivity::Idle {
                last_outcome: Some(TurnOutcome::Failed {
                    error: Some("rate limit".to_owned()),
                }),
            }),
            ProgramActivity::Failed
        );

        let mut state =
            UnitConversationState::talking_in(ThreadId::parse_recorded("thr-1").expect("thread"));
        let started = ServerMessage::parse(
            r#"{"method":"turn/started","params":{"threadId":"thr-1","turn":{"id":"turn-1"}}}"#,
        )
        .expect("turn/started");
        state.note(&started);
        assert_eq!(activity_of(state.activity()), ProgramActivity::Working);

        let failed = ServerMessage::parse(
            r#"{"method":"turn/completed","params":{"threadId":"thr-1","turn":{"id":"turn-1","status":"failed","error":{"message":"quota"}}}}"#,
        )
        .expect("turn/completed");
        state.note(&failed);
        assert_eq!(activity_of(state.activity()), ProgramActivity::Failed);

        let restarted = ServerMessage::parse(
            r#"{"method":"turn/started","params":{"threadId":"thr-1","turn":{"id":"turn-2"}}}"#,
        )
        .expect("turn/started 2");
        state.note(&restarted);
        assert_eq!(activity_of(state.activity()), ProgramActivity::Working);

        let completed = ServerMessage::parse(
            r#"{"method":"turn/completed","params":{"threadId":"thr-1","turn":{"id":"turn-2","status":"completed"}}}"#,
        )
        .expect("turn/completed 2");
        state.note(&completed);
        assert_eq!(activity_of(state.activity()), ProgramActivity::AtInput);
    }

    async fn spawn_failing_mock_codex_server() -> (
        mellos_adapters::codex_app_server::ServerAddress,
        tokio::task::JoinHandle<()>,
    ) {
        use futures_util::{SinkExt, StreamExt};
        use mellos_adapters::codex_app_server::ServerAddress;
        use serde_json::{Value, json};
        use tokio::net::TcpListener;
        use tokio_tungstenite::accept_async;
        use tokio_tungstenite::tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock codex ws");
        let port = listener.local_addr().expect("addr").port();
        let addr_output = format!("listening on: ws://127.0.0.1:{port}\n");
        let address = ServerAddress::find_in_output(&addr_output).expect("server address");

        let task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept ws");
            let mut ws = accept_async(stream).await.expect("ws handshake");
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let req: Value = serde_json::from_str(&text).expect("json");
                let method = req["method"].as_str().unwrap_or("");
                let Some(id) = req["id"].as_u64() else {
                    continue;
                };
                match method {
                    "initialize" => {
                        let resp = json!({ "id": id, "result": {} });
                        ws.send(Message::text(resp.to_string()))
                            .await
                            .expect("init");
                    }
                    "thread/start" => {
                        let resp =
                            json!({ "id": id, "result": { "thread": { "id": "thr-mock-1" } } });
                        ws.send(Message::text(resp.to_string()))
                            .await
                            .expect("thread");
                    }
                    "turn/start" => {
                        let resp =
                            json!({ "id": id, "result": { "turn": { "id": "turn-mock-1" } } });
                        ws.send(Message::text(resp.to_string()))
                            .await
                            .expect("turn");
                        let failed = json!({
                            "method": "turn/completed",
                            "params": {
                                "threadId": "thr-mock-1",
                                "turn": {
                                    "id": "turn-mock-1",
                                    "status": "failed",
                                    "error": { "message": "quota exceeded" }
                                }
                            }
                        });
                        ws.send(Message::text(failed.to_string()))
                            .await
                            .expect("failed");
                    }
                    _ => {}
                }
            }
        });
        (address, task)
    }

    #[tokio::test]
    async fn codex_delivery_reports_failed_turn_and_reclaims_server_on_terminal_exit() {
        use std::time::Duration;

        use mellos_pty::spawn::SpawnSpec;

        use crate::unit_conversation::{ConversationRecord, ThreadToOpen, UnitConversation};
        use crate::waiting_messages::QueuedMessage;

        let (address, mock_server) = spawn_failing_mock_codex_server().await;
        let temp = tempfile::tempdir().expect("tempdir");
        let thread = CodexThread::open(
            &address,
            "test-token",
            UnitConversation {
                working_dir: temp.path().to_path_buf(),
                which: ThreadToOpen::New,
                record: ConversationRecord::of_unit(temp.path()),
            },
        )
        .await
        .expect("open thread");

        let idle_spec = if cfg!(windows) {
            SpawnSpec::new("cmd.exe").expect("cmd").with_args(vec![
                "/Q".to_owned(),
                "/C".to_owned(),
                "ping -n 30 127.0.0.1 >nul".to_owned(),
            ])
        } else {
            SpawnSpec::new("sleep")
                .expect("sleep")
                .with_args(vec!["30".to_owned()])
        };
        let pty_registry = Arc::new(PtyRegistry::new());
        let aux_registry = Arc::new(PtyRegistry::new());
        let terminal = pty_registry.spawn_session(&idle_spec).expect("terminal");
        let server = aux_registry.spawn_session(&idle_spec).expect("server");

        let mailboxes = Arc::new(TerminalMailboxes::default());
        let (status_tx, mut status_rx) = mpsc::unbounded_channel();
        mailboxes.open_for_codex_thread(
            CodexPrograms {
                terminal: Arc::clone(&terminal),
                server: Arc::clone(&server),
                auxiliary_ptys: Arc::clone(&aux_registry),
            },
            thread,
            |_| {},
            move |st| {
                let _ = status_tx.send(st);
            },
        );

        assert!(mailboxes.post(
            terminal.id(),
            QueuedMessage {
                stored: None,
                waits_out_stop: true,
                rendered: "hello codex".to_owned(),
            }
        ));

        let saw_failed = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(st) = status_rx.recv().await {
                if st.activity == Some(ProgramActivity::Failed) {
                    return true;
                }
            }
            false
        })
        .await
        .expect("failed status arrived in time");
        assert!(saw_failed);

        // Ending the terminal must also shut down and unregister the paired server.
        let _ = pty_registry.shutdown_session(terminal.id());
        tokio::time::timeout(Duration::from_secs(5), async {
            while !aux_registry.is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("server removed from auxiliary_ptys after terminal exit");
        assert!(!server.is_alive());
        mock_server.abort();
    }
}
