//! What a unit may do with the terminal of a direct subordinate: read its screen and press
//! keys in it. An agent's program can stop on a screen that waits for a choice (trust this
//! folder, review hooks, an update offer) before the agent reads anything; its superior
//! answers that screen.

use std::sync::Arc;

use mellos_core::data::identity::{Envelope, Sender};
use mellos_core::data::node::NodeId;
use mellos_core::data::text::NonEmptyText;
use mellos_pty::screen_text::screen_text;
use mellos_pty::session::PtySession;
use mellos_pty::terminal_key::TerminalKey;
use mellos_store::workspaces::WorkspaceId;
use serde::Serialize;
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::id_gen::now_timestamp_ms;
use crate::orchestrator::Orchestrator;

#[derive(Debug, Clone, Serialize)]
pub struct SubordinateScreen {
    pub unit: NodeId,
    pub screen: String,
    /// The unit has not been told anything yet: Mellos waits for its start-up screens to be
    /// answered and for `confirm_started`.
    pub waits_for_start: bool,
}

impl Orchestrator {
    pub fn read_subordinate_screen(
        &self,
        workspace_id: &WorkspaceId,
        caller: &NodeId,
        unit: &NodeId,
    ) -> Result<SubordinateScreen, ApiError> {
        let session = self.subordinate_terminal(workspace_id, caller, unit)?;
        Ok(SubordinateScreen {
            unit: unit.clone(),
            screen: screen_text(&session.replay_snapshot().bytes, session.dimensions()),
            waits_for_start: self
                .terminal_mailboxes
                .status(session.id())
                .awaiting_boss_key,
        })
    }

    pub fn press_subordinate_keys(
        &self,
        workspace_id: &WorkspaceId,
        caller: &NodeId,
        unit: &NodeId,
        keys: &[TerminalKey],
    ) -> Result<(), ApiError> {
        let session = self.subordinate_terminal(workspace_id, caller, unit)?;
        for key in keys {
            session
                .write_keys_of_another_program(key.input_bytes())
                .map_err(|err| {
                    ApiError::unprocessable(
                        ApiErrorCode::InvalidRequest,
                        format!("the keys did not reach unit '{unit}': {err}"),
                        json!({}),
                    )
                })?;
        }
        Ok(())
    }

    /// Says that the subordinate is past its start-up screens, so what waits for it is typed.
    pub fn confirm_subordinate_started(
        &self,
        workspace_id: &WorkspaceId,
        caller: &NodeId,
        unit: &NodeId,
    ) -> Result<(), ApiError> {
        self.subordinate_terminal(workspace_id, caller, unit)?;
        self.confirm_terminal_ready(workspace_id, unit).map(|_| ())
    }

    /// Tells the unit's superior, when its agent is running, that the unit has started and may
    /// be waiting on a start-up screen. Without a running superior the BOSS answers it.
    pub(crate) fn ask_superior_to_start(&self, workspace_id: &WorkspaceId, unit: &NodeId) {
        let Ok(Some(superior)) = self.with_workspace(workspace_id, |ws| {
            Ok(ws.config.topology.parent_of(unit).cloned())
        }) else {
            return;
        };
        let notice = Envelope {
            sender: Sender::Mellos,
            body: NonEmptyText::parse(&format!(
                "Your subordinate `{unit}` has just started and has been told nothing yet: its \
                 program may be showing a start-up screen that waits for a choice. Read its \
                 screen with read-screen, answer what it asks with press-keys, read again, and \
                 when it shows the agent's own input line run confirm-started. All three take \
                 `--to {unit}`."
            ))
            .expect("the notice is not empty"),
            image_attachments: Vec::new(),
            created_at: now_timestamp_ms(),
        };
        self.deliver_envelope_to_live_pty(workspace_id, &superior, &notice);
    }

    fn subordinate_terminal(
        &self,
        workspace_id: &WorkspaceId,
        caller: &NodeId,
        unit: &NodeId,
    ) -> Result<Arc<PtySession>, ApiError> {
        let pty_id = self.with_workspace(workspace_id, |ws| {
            if !ws.config.topology.children_of(caller).contains(unit) {
                return Err(refused(format!(
                    "'{unit}' is not a direct subordinate of '{caller}'"
                )));
            }
            Ok(ws
                .nodes_runtime
                .get(unit)
                .and_then(|live| live.active_pty_id.clone()))
        })?;
        pty_id
            .and_then(|pty_id| self.pty_registry.get(&pty_id))
            .filter(|session| session.is_alive())
            .ok_or_else(|| refused(format!("unit '{unit}' has no running terminal")))
    }
}

fn refused(message: String) -> ApiError {
    ApiError::unprocessable(ApiErrorCode::InvalidRequest, message, json!({}))
}
