use std::sync::Arc;

use mellos_core::data::identity::Envelope;
use mellos_core::data::message::{Message, MessageContent, MessageError, MessageId};
use mellos_core::data::node::NodeId;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::workspace::WorkspaceId;
use mellos_store::messages::MessageRepository;
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::events::ServerEvent;
use crate::id_gen::{generate_prefixed_id, now_timestamp_ms};
use crate::orchestrator::Orchestrator;

impl Orchestrator {
    pub fn tell_superior(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        from: &NodeId,
        body: NonEmptyText,
    ) -> Result<Message, ApiError> {
        let content = new_message_content(body);
        let message = self.with_workspace(workspace_id, |ws| {
            Message::to_superior(&ws.config.topology, from, content)
                .map_err(|err| refused_message_error(&err))
        })?;
        self.send_message_with_wake(workspace_id, message, true)
    }

    pub fn tell_subordinate(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        from: &NodeId,
        to: &NodeId,
        body: NonEmptyText,
    ) -> Result<Message, ApiError> {
        let content = new_message_content(body);
        let message = self.with_workspace(workspace_id, |ws| {
            Message::to_subordinate(&ws.config.topology, from, to, content)
                .map_err(|err| refused_message_error(&err))
        })?;
        self.send_message_with_wake(workspace_id, message, true)
    }

    pub fn tell_peer(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        from: &NodeId,
        to: &NodeId,
        body: NonEmptyText,
    ) -> Result<Message, ApiError> {
        let content = new_message_content(body);
        let message = self.with_workspace(workspace_id, |ws| {
            Message::to_peer(&ws.config.topology, from, to, content)
                .map_err(|err| refused_message_error(&err))
        })?;
        self.send_message_with_wake(workspace_id, message, true)
    }

    /// Puts the message into the recipient's inbox and, when `wake_if_dormant` is true and the
    /// emergency stop is off, starts a dormant recipient's agent in the background.
    pub(crate) fn send_message_with_wake(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        message: Message,
        wake_if_dormant: bool,
    ) -> Result<Message, ApiError> {
        let terminal = self.queue_for(
            workspace_id,
            message.to_node(),
            &Envelope::from_message(&message),
            Some(&message),
        )?;
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::MessageSent {
                message: message.clone(),
            },
        );
        let stopped = self.with_workspace(workspace_id, |ws| Ok(ws.emergency_brake_active))?;
        if terminal.is_none() {
            self.publish_node_runtime_changed(workspace_id, message.to_node());
        }
        if terminal.is_none() && wake_if_dormant && !stopped {
            let orchestrator = Arc::clone(self);
            let workspace_id = workspace_id.clone();
            let (sender, recipient) = (message.from_node().clone(), message.to_node().clone());
            tokio::spawn(async move {
                if let Err(err) = orchestrator
                    .ensure_node_awake_automatically(&workspace_id, &recipient)
                    .await
                {
                    orchestrator.tell_running_agent(
                        &workspace_id,
                        &sender,
                        &format!(
                            "Unit `{recipient}` could not be started to read your message: {}. \
                             The message waits and is read when the unit runs; your next message \
                             to it tries again.",
                            err.message
                        ),
                    );
                }
            });
        }
        Ok(message)
    }

    /// The newest messages first; with `node`, only those it sent or received.
    pub fn list_messages(
        &self,
        workspace_id: &WorkspaceId,
        node: Option<&NodeId>,
        limit: u32,
    ) -> Result<Vec<Message>, ApiError> {
        self.with_workspace(workspace_id, |_| Ok(()))?;
        Ok(
            MessageRepository::new(self.lock_store().conn()).list_recent(
                workspace_id,
                node,
                limit,
            )?,
        )
    }
}

pub(crate) fn new_message_content(body: NonEmptyText) -> MessageContent {
    MessageContent {
        id: MessageId::parse(&generate_prefixed_id("msg")).expect("generated id is not empty"),
        body,
        created_at: now_timestamp_ms(),
    }
}

pub(crate) fn refused_message_error(err: &MessageError) -> ApiError {
    ApiError::unprocessable(ApiErrorCode::InvalidRequest, err.to_string(), json!({}))
}
