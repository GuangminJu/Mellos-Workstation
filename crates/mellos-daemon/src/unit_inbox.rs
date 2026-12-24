//! The stored inbox of a unit. A message goes in here first and leaves when the unit's agent has
//! read it, so it outlives the agent and Mellos itself; a live agent's mailbox holds a copy.

use std::sync::Arc;

use mellos_core::data::identity::{Envelope, Sender};
use mellos_core::data::message::Message;
use mellos_core::data::node::NodeId;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::workspace::WorkspaceId;
use mellos_pty::protocol::PtyId;
use mellos_store::error::StoreError;
use mellos_store::inbox::{InboxEntry, InboxMessage, InboxRepository, InboxSeq};
use mellos_store::messages::MessageRepository;

use crate::api_error::ApiError;
use crate::boss_actions::emergency_stop_notice;
use crate::id_gen::now_timestamp_ms;
use crate::orchestrator::{Orchestrator, WorkspaceContext};
use crate::waiting_messages::QueuedMessage;

impl From<InboxEntry> for QueuedMessage {
    fn from(entry: InboxEntry) -> Self {
        Self {
            stored: Some(entry.seq),
            waits_out_stop: entry.message.waits_out_stop,
            rendered: entry.message.rendered,
        }
    }
}

impl QueuedMessage {
    /// What Mellos tells an agent that holds only for its present run.
    pub(crate) fn for_this_run(envelope: &Envelope) -> Self {
        Self {
            stored: None,
            waits_out_stop: false,
            rendered: envelope.format_rendered(),
        }
    }
}

/// `envelope` as it is stored for a unit.
pub(crate) fn inbox_message(envelope: &Envelope) -> InboxMessage {
    InboxMessage {
        from_unit: envelope.sender.unit().cloned(),
        waits_out_stop: !matches!(envelope.sender, Sender::Boss { .. }),
        rendered: envelope.format_rendered(),
    }
}

impl Orchestrator {
    /// Puts a message into the unit's inbox, and `history` into the record of messages between
    /// units with it. Returns the unit's terminal, or `None` when its agent does not run.
    pub(crate) fn queue_for(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        envelope: &Envelope,
        history: Option<&Message>,
    ) -> Result<Option<PtyId>, ApiError> {
        // The workspace stays locked, so a starting agent's mailbox either is filled with this
        // message from the store or is there to be given it.
        self.with_workspace(workspace_id, |ws| {
            let message = inbox_message(envelope);
            let seq = self.lock_store().atomically(|store| {
                if let Some(message) = history {
                    MessageRepository::new(store.conn()).insert(workspace_id, message)?;
                }
                InboxRepository::new(store.conn()).add(workspace_id, node_id, &message)
            })?;
            let message = InboxEntry { seq, message }.into();
            Ok(live_terminal(ws, node_id)
                .filter(|pty_id| self.terminal_mailboxes.post(pty_id, message)))
        })
    }

    /// Gives the mailbox of an agent that has just started what waits for the unit, and the
    /// word of an emergency stop that came before it.
    pub(crate) fn fill_mailbox(
        &self,
        ws: &WorkspaceContext,
        node_id: &NodeId,
        pty_id: &PtyId,
    ) -> Result<(), ApiError> {
        if ws.emergency_brake_active {
            self.terminal_mailboxes.emergency_stop(pty_id, true);
            self.terminal_mailboxes.post(
                pty_id,
                emergency_stop_notice(ws.emergency_brake_reason.as_ref()),
            );
        }
        for entry in self.stored_inbox(&ws.id, node_id)? {
            self.terminal_mailboxes.post(pty_id, entry.into());
        }
        Ok(())
    }

    /// Puts what the BOSS said when starting the unit into its inbox.
    pub(crate) fn queue_opening(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        from_boss: Option<&Envelope>,
    ) -> Result<(), ApiError> {
        from_boss.map_or(Ok(()), |said| {
            self.queue_for(workspace_id, node_id, said, None)
                .map(|_| ())
        })
    }

    fn stored_inbox(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<Vec<InboxEntry>, ApiError> {
        Ok(InboxRepository::new(self.lock_store().conn()).list(workspace_id, node_id)?)
    }

    pub(crate) fn stored_inbox_count(&self, workspace_id: &WorkspaceId, node_id: &NodeId) -> usize {
        InboxRepository::new(self.lock_store().conn())
            .list(workspace_id, node_id)
            .map_or(0, |entries| entries.len())
    }

    pub(crate) fn messages_were_read(&self, read: &[InboxSeq]) -> Result<(), StoreError> {
        InboxRepository::new(self.lock_store().conn()).remove(read)
    }

    /// Takes each message out of the stored inbox once a program that is told them one by one
    /// has it.
    pub(crate) fn taking_read_messages_out(
        self: &Arc<Self>,
    ) -> impl Fn(InboxSeq) + Send + Sync + use<> {
        let orchestrator = Arc::clone(self);
        move |read| {
            if let Err(err) = orchestrator.messages_were_read(&[read]) {
                eprintln!("mellosd: a message will be told again at the next start: {err}");
            }
        }
    }

    /// Gives the unit's agent a message that only matters while it runs; one that does not run
    /// never gets it.
    pub(crate) fn tell_running_agent(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        body: &str,
    ) {
        let notice = QueuedMessage::for_this_run(&Envelope {
            sender: Sender::Mellos,
            body: NonEmptyText::parse(body).expect("a notice is not empty"),
            image_attachments: Vec::new(),
            created_at: now_timestamp_ms(),
        });
        let terminal = self
            .with_workspace(workspace_id, |ws| Ok(live_terminal(ws, node_id)))
            .ok()
            .flatten();
        if let Some(pty_id) = terminal {
            self.terminal_mailboxes.post(&pty_id, notice);
        }
    }

    /// Tells the units whose messages `node_id` has not read that its agent ended.
    pub(crate) fn tell_senders_agent_ended(&self, workspace_id: &WorkspaceId, node_id: &NodeId) {
        let unread = match self.stored_inbox(workspace_id, node_id) {
            Ok(unread) => unread,
            Err(err) => {
                eprintln!(
                    "mellosd: the inbox of '{node_id}' cannot be read: {}",
                    err.message
                );
                return;
            }
        };
        for entry in unread {
            if let Some(sender) = &entry.message.from_unit {
                self.tell_running_agent(
                    workspace_id,
                    sender,
                    &format!(
                        "The agent of unit `{node_id}` ended before it read your message. The \
                         message waits and is read when the unit runs again; your next message \
                         to it starts it. The message was:\n\n{}",
                        entry.message.rendered
                    ),
                );
            }
        }
    }
}

fn live_terminal(ws: &WorkspaceContext, node_id: &NodeId) -> Option<PtyId> {
    ws.nodes_runtime
        .get(node_id)
        .and_then(|live| live.active_pty_id.clone())
}
