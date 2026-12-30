//! Units come back by themselves. No agent outlives Mellos, so a unit stored as running when a
//! project is opened is one that Mellos left running when it ended without being asked to: an
//! update, a crash. A unit is stored as running from the moment its start begins, so one that
//! was still starting comes back too. A stop that was asked for is stored as such.

use std::collections::VecDeque;
use std::sync::Arc;

use mellos_core::data::identity::{Envelope, Sender};
use mellos_core::data::node::NodeId;
use mellos_core::data::runtime::NodeRuntimeState;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use mellos_core::data::workspace::WorkspaceId;
use mellos_store::db::StoreConnection;
use mellos_store::error::StoreError;
use mellos_store::inbox::InboxRepository;
use mellos_store::sessions::{SessionRecord, SessionRepository};

use crate::api_error::ApiError;
use crate::id_gen::now_timestamp_ms;
use crate::orchestrator::Orchestrator;
use crate::unit_inbox::inbox_message;

const CUT_OFF: &str = "Mellos ended while you were working and has started you again in the same \
     conversation. A command you were running was cut off: check what it left, then go on with \
     what you were doing. If you had finished, there is nothing to do.";

/// Leaves a message for each unit that was cut off in a turn. The unit is then stored as
/// waiting, so ending again before it has started does not leave a second one.
pub(crate) fn note_units_cut_off(
    store: &StoreConnection,
    sessions: &[SessionRecord],
    now: TimestampMs,
) -> Result<(), StoreError> {
    let message = inbox_message(&Envelope {
        sender: Sender::Mellos,
        body: NonEmptyText::parse(CUT_OFF).expect("the message is not empty"),
        image_attachments: Vec::new(),
        created_at: now,
    });
    for session in sessions {
        if matches!(
            session.runtime_state,
            NodeRuntimeState::Working | NodeRuntimeState::Blocked
        ) {
            InboxRepository::new(store.conn()).add(
                &session.workspace_id,
                &session.node_id,
                &message,
            )?;
            SessionRepository::new(store.conn()).upsert(&SessionRecord {
                runtime_state: NodeRuntimeState::Waiting,
                updated_at: now,
                ..session.clone()
            })?;
        }
    }
    Ok(())
}

/// The units that were running, superiors before their subordinates.
pub(crate) fn units_to_start(
    topology: &TreeTopology,
    sessions: &[SessionRecord],
) -> VecDeque<NodeId> {
    let depth = |unit: &NodeId| {
        std::iter::successors(topology.parent_of(unit), |above| topology.parent_of(above)).count()
    };
    let mut units: Vec<NodeId> = sessions
        .iter()
        .filter(|session| session.runtime_state.is_running())
        .map(|session| session.node_id.clone())
        .filter(|unit| topology.get(unit).is_some())
        .collect();
    units.sort_by_key(depth);
    units.into()
}

impl Orchestrator {
    /// Starts, in the background, the units that are to run; none while the emergency stop is
    /// on, whose release calls this again.
    pub(crate) fn start_units_that_should_run(self: &Arc<Self>, workspace_id: &WorkspaceId) {
        let orchestrator = Arc::clone(self);
        let workspace_id = workspace_id.clone();
        tokio::spawn(async move {
            while let Some(unit) = orchestrator.next_to_start(&workspace_id) {
                match orchestrator
                    .ensure_node_awake_automatically(&workspace_id, &unit)
                    .await
                {
                    Ok(crate::session_lifecycle::AutoWakeOutcome::Awake) => {}
                    Ok(crate::session_lifecycle::AutoWakeOutcome::SkippedForEmergencyBrake) => {
                        let _ = orchestrator.with_workspace_mut(&workspace_id, |ws| {
                            if !ws.to_start.contains(&unit) {
                                ws.to_start.push_front(unit.clone());
                            }
                            Ok(())
                        });
                        break;
                    }
                    Err(err) => {
                        eprintln!("mellosd: '{unit}' did not start again: {}", err.message);
                    }
                }
            }
        });
    }

    fn next_to_start(&self, workspace_id: &WorkspaceId) -> Option<NodeId> {
        self.with_workspace_mut(workspace_id, |ws| {
            Ok(if ws.emergency_brake_active || self.is_stopping() {
                None
            } else {
                ws.to_start.pop_front()
            })
        })
        .ok()
        .flatten()
    }

    /// Adds the units that messages wait for and whose agents do not run.
    pub(crate) fn want_units_with_messages_running(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<(), ApiError> {
        self.with_workspace_mut(workspace_id, |ws| {
            let recipients =
                InboxRepository::new(self.lock_store().conn()).recipients(workspace_id)?;
            for unit in recipients {
                let asleep = ws
                    .nodes_runtime
                    .get(&unit)
                    .is_some_and(|live| live.active_pty_id.is_none());
                if asleep && !ws.to_start.contains(&unit) {
                    ws.to_start.push_back(unit);
                }
            }
            Ok(())
        })
    }

    /// Marks the daemon as stopping so no new units start and PTY exit handlers do not overwrite
    /// persisted session states. Unless a restart was requested (`preserve_sessions`), marks every
    /// running unit dormant so it stays stopped on next launch.
    pub(crate) fn record_requested_stop(&self) {
        let store = self.lock_store();
        self.stopping
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.notify_shutdown();
        if self.should_preserve_sessions_on_stop() {
            return;
        }
        if let Err(err) =
            SessionRepository::new(store.conn()).mark_running_dormant(now_timestamp_ms())
        {
            eprintln!("mellosd: the units will start again with Mellos: {err}");
        }
    }

    pub(crate) fn is_stopping(&self) -> bool {
        self.stopping.load(std::sync::atomic::Ordering::SeqCst)
    }
}
