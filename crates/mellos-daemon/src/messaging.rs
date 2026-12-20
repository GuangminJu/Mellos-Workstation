use std::sync::Arc;

use mellos_core::data::identity::Envelope;
use mellos_core::data::message::{Message, MessageContent, MessageError, MessageId};
use mellos_core::data::node::NodeId;
use mellos_core::data::text::NonEmptyText;
use mellos_store::messages::{MessageDelivery, MessageRepository};
use mellos_store::workspaces::WorkspaceId;
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::events::ServerEvent;
use crate::id_gen::{generate_prefixed_id, now_timestamp_ms};
use crate::orchestrator::Orchestrator;

impl Orchestrator {
    pub async fn tell_superior(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        from: &NodeId,
        body: NonEmptyText,
    ) -> Result<Message, ApiError> {
        let content = new_message_content(body);
        let message = self.with_workspace(workspace_id, |ws| {
            Message::to_superior(&ws.config.topology, from, content).map_err(|err| refused(&err))
        })?;
        self.send_message(workspace_id, message).await
    }

    pub async fn tell_subordinate(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        from: &NodeId,
        to: &NodeId,
        body: NonEmptyText,
    ) -> Result<Message, ApiError> {
        let content = new_message_content(body);
        let message = self.with_workspace(workspace_id, |ws| {
            Message::to_subordinate(&ws.config.topology, from, to, content)
                .map_err(|err| refused(&err))
        })?;
        self.send_message(workspace_id, message).await
    }

    pub async fn tell_peer(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        from: &NodeId,
        to: &NodeId,
        body: NonEmptyText,
    ) -> Result<Message, ApiError> {
        let content = new_message_content(body);
        let message = self.with_workspace(workspace_id, |ws| {
            Message::to_peer(&ws.config.topology, from, to, content).map_err(|err| refused(&err))
        })?;
        self.send_message(workspace_id, message).await
    }

    /// Records the message and types it into the recipient's terminal, starting the recipient's
    /// agent first when it is not running. While the emergency stop is on the message is only
    /// recorded, and [`Self::deliver_held_messages`] types it when the stop is released.
    async fn send_message(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        message: Message,
    ) -> Result<Message, ApiError> {
        let held = self.with_workspace(workspace_id, |ws| Ok(ws.emergency_brake_active))?;
        if !held {
            self.ensure_node_awake(workspace_id, message.to_node())
                .await?;
        }
        {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let delivery = if held {
                MessageDelivery::Held
            } else {
                MessageDelivery::Delivered
            };
            MessageRepository::new(conn.conn()).insert(workspace_id, &message, delivery)?;
        }
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::MessageSent {
                message: message.clone(),
            },
        );
        if !held {
            self.deliver_envelope_to_live_pty(
                workspace_id,
                message.to_node(),
                &Envelope::from_message(&message),
            );
        }
        Ok(message)
    }

    /// Types every message that was recorded while the emergency stop was on, oldest first.
    pub(crate) async fn deliver_held_messages(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
    ) -> Result<(), ApiError> {
        let released = {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            MessageRepository::new(conn.conn()).release_held(workspace_id)?
        };
        for message in released {
            match self
                .ensure_node_awake(workspace_id, message.to_node())
                .await
            {
                Ok(()) => {
                    self.deliver_envelope_to_live_pty(
                        workspace_id,
                        message.to_node(),
                        &Envelope::from_message(&message),
                    );
                }
                Err(err) => eprintln!(
                    "mellosd: message {} to '{}' stays undelivered: {}",
                    message.id().as_str(),
                    message.to_node(),
                    err.message
                ),
            }
        }
        Ok(())
    }

    /// The newest messages first; with `node`, only those it sent or received.
    pub fn list_messages(
        &self,
        workspace_id: &WorkspaceId,
        node: Option<&NodeId>,
        limit: u32,
    ) -> Result<Vec<Message>, ApiError> {
        self.with_workspace(workspace_id, |_| Ok(()))?;
        let conn = self
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(MessageRepository::new(conn.conn()).list_recent(workspace_id, node, limit)?)
    }
}

fn new_message_content(body: NonEmptyText) -> MessageContent {
    MessageContent {
        id: MessageId::parse(&generate_prefixed_id("msg")).expect("generated id is not empty"),
        body,
        created_at: now_timestamp_ms(),
    }
}

fn refused(err: &MessageError) -> ApiError {
    ApiError::unprocessable(ApiErrorCode::InvalidRequest, err.to_string(), json!({}))
}
