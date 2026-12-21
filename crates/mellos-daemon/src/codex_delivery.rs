//! Delivers the queue of a Codex unit by saying each message to the unit's app server, in the
//! order they came; the server takes a message into the turn the agent is in. The unit's
//! terminal only shows the conversation, so nothing waits for a screen in it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use mellos_core::data::runtime::ProgramActivity;

use mellos_adapters::codex_app_server::ThreadActivity;
use mellos_pty::session::PtySession;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::codex_thread::{CodexThread, CodexThreadError};
use crate::terminal_delivery::{
    MailboxCommand, QueuedTerminalMessage, TerminalDeliveryStatus, TerminalMailboxes,
    pop_next_eligible, sync_mailbox_status, sync_program_activity,
};

impl TerminalMailboxes {
    /// Starts the delivery task of a Codex unit whose conversation `thread` is shown in
    /// `terminal` and held by the app server running in `server`. The task ends when either
    /// program does and ends the other; it returns the messages it never said, of which `first`
    /// are the oldest.
    pub(crate) fn open_for_codex_thread(
        self: &Arc<Self>,
        terminal: Arc<PtySession>,
        server: Arc<PtySession>,
        thread: CodexThread,
        emergency_stop_on: bool,
        first: Vec<QueuedTerminalMessage>,
        on_status_change: impl Fn(TerminalDeliveryStatus) + Send + Sync + 'static,
    ) -> JoinHandle<Vec<QueuedTerminalMessage>> {
        let (inbox, status) = self.register(terminal.id(), false, emergency_stop_on, first);
        tokio::spawn(deliver(
            Arc::clone(self),
            terminal,
            server,
            thread,
            status,
            Arc::new(on_status_change),
            inbox,
        ))
    }
}

async fn deliver(
    mailboxes: Arc<TerminalMailboxes>,
    terminal: Arc<PtySession>,
    server: Arc<PtySession>,
    mut thread: CodexThread,
    status: Arc<Mutex<TerminalDeliveryStatus>>,
    on_status_change: Arc<dyn Fn(TerminalDeliveryStatus) + Send + Sync>,
    mut inbox: mpsc::UnboundedReceiver<MailboxCommand>,
) -> Vec<QueuedTerminalMessage> {
    let mut terminal_exit = terminal.watch_exit();
    let mut pending: VecDeque<QueuedTerminalMessage> = VecDeque::new();
    let mut unit_messages_held = false;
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
            let Some((idx, message)) = pop_next_eligible(&mut pending, unit_messages_held) else {
                break;
            };
            let aimed_at = thread.activity().clone();
            match thread.say(&message.rendered).await {
                Ok(()) => {
                    refused_in = None;
                    sync_mailbox_status(&status, on_status_change.as_ref(), false, pending.len());
                }
                Err(err @ CodexThreadError::Refused { .. }) => {
                    eprintln!(
                        "mellosd: {} keeps a message queued: {err}",
                        terminal.id().as_str()
                    );
                    pending.insert(idx, message);
                    refused_in = Some(aimed_at);
                }
                Err(err) => {
                    pending.insert(idx, message);
                    break 'session Some(err);
                }
            }
        }
        tokio::select! {
            cmd = inbox.recv() => match cmd {
                Some(MailboxCommand::Enqueue(message)) => {
                    pending.push_back(message);
                    sync_mailbox_status(&status, on_status_change.as_ref(), false, pending.len());
                }
                Some(MailboxCommand::HoldUnitMessages(held)) => unit_messages_held = held,
                // Only a Claude Code session reports an inbox or its turns, and none runs
                // here: what this unit is doing is read from its app server.
                Some(
                    MailboxCommand::ConfirmReady
                    | MailboxCommand::ProgramInbox(_)
                    | MailboxCommand::ProgramActivity(_),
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
    while let Ok(cmd) = inbox.try_recv() {
        if let MailboxCommand::Enqueue(message) = cmd {
            pending.push_back(message);
        }
    }
    pending.into()
}
