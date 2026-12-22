//! Delivers the queue of a Codex unit by saying each message to the unit's app server, in the
//! order they came; the server takes a message into the turn the agent is in. The unit's
//! terminal only shows the conversation, so nothing waits for a screen in it.

use std::sync::{Arc, Mutex};

use mellos_core::data::runtime::ProgramActivity;

use mellos_adapters::codex_app_server::ThreadActivity;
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
    CodexPrograms { terminal, server }: CodexPrograms,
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
        let activity = match thread.activity() {
            ThreadActivity::Idle => ProgramActivity::AtInput,
            ThreadActivity::InTurn(_) => ProgramActivity::Working,
        };
        sync_program_activity(&status, on_status_change.as_ref(), activity);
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
    let _ = server.shutdown();
    let _ = terminal.shutdown();
}
