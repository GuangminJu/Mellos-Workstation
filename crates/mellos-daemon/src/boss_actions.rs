use std::sync::Arc;

use mellos_core::data::boss_profile::BossFamiliarity;
use mellos_core::data::identity::{Envelope, Sender};
use mellos_core::data::language::BossLanguage;
use mellos_core::data::node::NodeId;
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::text::NonEmptyText;
use mellos_pty::protocol::PtyId;
use mellos_store::workspaces::{WorkspaceId, WorkspaceRepository};
use serde::{Deserialize, Serialize};

use crate::api_error::ApiError;
use crate::events::ServerEvent;
use crate::id_gen::{generate_prefixed_id, now_timestamp_ms};
use crate::orchestrator::{Orchestrator, StoredScreenshot, node_not_found};
use crate::session_lifecycle::attachment_path;
use crate::terminal_delivery::MessageOrigin;

#[derive(Debug, Clone, Deserialize)]
pub struct BossMessageRequest {
    pub message: String,
    pub clicked_path: Option<String>,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BossMessageResponse {
    pub delivered: bool,
    pub pty_id: Option<PtyId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenshotResponse {
    pub attachment_id: String,
    pub file_path: String,
    pub mime_type: String,
    pub size_bytes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeCharterResponse {
    pub node_id: NodeId,
    pub charter_md: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EmergencyBrakeRequest {
    pub active: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EmergencyBrakeResponse {
    pub active: bool,
    pub reason: Option<NonEmptyText>,
}

impl Orchestrator {
    /// Types what the BOSS said into the unit's terminal, starting its agent when needed.
    pub fn send_boss_message(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        req: &BossMessageRequest,
    ) -> Result<BossMessageResponse, ApiError> {
        let body = NonEmptyText::parse(&req.message)
            .map_err(|_| ApiError::invalid_request("message cannot be empty"))?;
        let clicked_path = req
            .clicked_path
            .as_deref()
            .map(|path| {
                RelDirPath::parse(path).map_err(|err| {
                    ApiError::invalid_request(format!("invalid clicked_path '{path}': {err}"))
                })
            })
            .transpose()?;
        let image_attachments = self.with_workspace(workspace_id, |ws| {
            if ws.config.topology.get(node_id).is_none() {
                return Err(node_not_found(node_id));
            }
            req.attachment_ids
                .iter()
                .map(|id| attachment_path(ws, id))
                .collect::<Result<Vec<_>, _>>()
        })?;

        self.ensure_node_awake(workspace_id, node_id)?;
        let pty_id = self.deliver_envelope_to_live_pty(
            workspace_id,
            node_id,
            &Envelope {
                sender: Sender::Boss { clicked_path },
                body,
                image_attachments,
                created_at: now_timestamp_ms(),
            },
        );
        Ok(BossMessageResponse {
            delivered: pty_id.is_some(),
            pty_id,
        })
    }

    pub fn save_screenshot(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        mime_type: &str,
        bytes: &[u8],
    ) -> Result<ScreenshotResponse, ApiError> {
        self.with_workspace(workspace_id, |ws| {
            ws.config
                .topology
                .get(node_id)
                .map(|_| ())
                .ok_or_else(|| node_not_found(node_id))
        })?;

        let attachment_id = generate_prefixed_id("att");
        let file_path = self
            .paths
            .save_screenshot_bytes(workspace_id, &attachment_id, mime_type, bytes)
            .map_err(|err| ApiError::invalid_request(err.to_string()))?;
        let response = ScreenshotResponse {
            attachment_id: attachment_id.clone(),
            file_path: file_path.to_string_lossy().replace('\\', "/"),
            mime_type: mime_type.to_owned(),
            size_bytes: bytes.len(),
        };
        self.with_workspace_mut(workspace_id, |ws| {
            ws.attachments
                .insert(attachment_id, StoredScreenshot { file_path });
            Ok(())
        })?;
        Ok(response)
    }

    pub fn get_node_charter(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
    ) -> Result<NodeCharterResponse, ApiError> {
        self.with_workspace(workspace_id, |ws| {
            if ws.config.topology.get(node_id).is_none() {
                return Err(node_not_found(node_id));
            }
            Ok(NodeCharterResponse {
                node_id: node_id.clone(),
                charter_md: ws.config.charters.get(node_id).cloned(),
            })
        })
    }

    pub fn set_boss_familiarity(
        &self,
        workspace_id: &WorkspaceId,
        familiarity: Option<BossFamiliarity>,
    ) -> Result<(), ApiError> {
        let now = now_timestamp_ms();
        self.with_workspace_mut(workspace_id, |ws| {
            let conn = self
                .store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            WorkspaceRepository::new(conn.conn()).update_boss_familiarity(
                &ws.id,
                familiarity,
                now,
            )?;
            ws.boss_familiarity = familiarity;
            Ok(())
        })
    }

    /// Turning the emergency stop on tells every running agent to stop and holds the messages
    /// between units; turning it off delivers them.
    pub fn set_emergency_brake(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        req: &EmergencyBrakeRequest,
    ) -> Result<EmergencyBrakeResponse, ApiError> {
        let active = req.active;
        let reason = req
            .reason
            .as_deref()
            .filter(|_| active)
            .and_then(|reason| NonEmptyText::parse(reason).ok());
        let now = now_timestamp_ms();

        let live_terminals = self.with_workspace_mut(workspace_id, |ws| {
            {
                let conn = self
                    .store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                WorkspaceRepository::new(conn.conn()).update_emergency_brake(
                    &ws.id,
                    active,
                    reason.as_ref(),
                    now,
                )?;
            }
            ws.emergency_brake_active = active;
            ws.emergency_brake_reason.clone_from(&reason);
            Ok(ws
                .nodes_runtime
                .values()
                .filter_map(|live| live.active_pty_id.clone())
                .collect::<Vec<PtyId>>())
        })?;

        let stop_notice = Envelope {
            sender: Sender::Mellos,
            body: emergency_stop_notice(reason.as_ref()),
            image_attachments: Vec::new(),
            created_at: now,
        }
        .format_rendered();
        for pty_id in &live_terminals {
            self.terminal_mailboxes.hold_unit_messages(pty_id, active);
            if active {
                self.terminal_mailboxes
                    .post(pty_id, stop_notice.clone(), MessageOrigin::Mellos);
            }
        }
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::EmergencyBrakeChanged {
                active,
                reason: reason.clone(),
            },
        );
        if !active {
            self.deliver_held_messages(workspace_id)?;
        }
        Ok(EmergencyBrakeResponse { active, reason })
    }

    #[must_use]
    pub fn boss_language(&self) -> Option<BossLanguage> {
        *self
            .boss_language
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Records the BOSS's language. Agents read it in the brief when they start.
    pub fn set_boss_language(&self, language: BossLanguage) -> Result<(), ApiError> {
        self.paths
            .save_boss_language(language)
            .map_err(|err| ApiError::internal(format!("cannot save the language: {err}")))?;
        *self
            .boss_language
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(language);
        Ok(())
    }
}

fn emergency_stop_notice(reason: Option<&NonEmptyText>) -> NonEmptyText {
    let because = reason.map_or_else(String::new, |reason| format!(": {reason}"));
    NonEmptyText::parse(&format!(
        "EMERGENCY STOP BY THE BOSS{because}. Stop what you are doing now and wait for the BOSS."
    ))
    .expect("the notice is not empty")
}
