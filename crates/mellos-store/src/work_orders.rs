use mellos_core::data::node::NodeId;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::work_order::{
    OrderGroupId, OrderKind, OrderState, RejectionPayload, RestoredWorkOrderParams, WorkOrder,
    WorkOrderId,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::error::StoreError;
use crate::workspaces::WorkspaceId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkOrderHistoryEntry {
    pub seq: i64,
    pub workspace_id: WorkspaceId,
    pub order_id: WorkOrderId,
    pub event_kind: NonEmptyText,
    pub actor_label: NonEmptyText,
    pub detail: NonEmptyText,
    pub round_count: u8,
    pub created_at: TimestampMs,
}

#[derive(Debug, Clone)]
pub struct NewHistoryEntry {
    pub workspace_id: WorkspaceId,
    pub order_id: WorkOrderId,
    pub event_kind: NonEmptyText,
    pub actor_label: NonEmptyText,
    pub detail: NonEmptyText,
    pub round_count: u8,
    pub created_at: TimestampMs,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum StoredOrderState {
    Open,
    Accepted {
        accepted_at_ms: u64,
    },
    Countered {
        round: u8,
        last_proposal: String,
        last_by: String,
    },
    #[serde(rename = "escalated")]
    EscalatedToBoss {
        reason: String,
        escalated_at_ms: u64,
    },
    Rejected {
        violated_rule: String,
        alternative: String,
        tradeoff: String,
        rejected_at_ms: u64,
    },
    SupersededByBoss {
        ruling_summary: String,
        ruled_at_ms: u64,
    },
    Completed {
        summary: String,
        verification_notes: String,
        completed_at_ms: u64,
    },
    Withdrawn {
        reason: String,
        withdrawn_at_ms: u64,
    },
}

#[derive(Debug)]
pub struct WorkOrderRepository<'conn> {
    conn: &'conn Connection,
}

impl<'conn> WorkOrderRepository<'conn> {
    #[must_use]
    pub const fn new(conn: &'conn Connection) -> Self {
        Self { conn }
    }

    pub fn insert(
        &self,
        workspace_id: &WorkspaceId,
        branch: &NonEmptyText,
        order: &WorkOrder,
    ) -> Result<(), StoreError> {
        let criteria_raw: Vec<&str> = order
            .acceptance_criteria()
            .iter()
            .map(NonEmptyText::as_str)
            .collect();
        let criteria_json =
            serde_json::to_string(&criteria_raw).map_err(|source| StoreError::Json {
                context: "work_orders.acceptance_criteria_json",
                source,
            })?;
        let state_json = encode_order_state_json(order.state())?;

        self.conn.execute(
            "INSERT INTO work_orders (
                id, workspace_id, branch, group_id, kind, from_node, to_node,
                title, intent, acceptance_criteria_json, state_kind, state_payload_json,
                round_count, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                order.id().as_str(),
                workspace_id.as_str(),
                branch.as_str(),
                order.group_id().map(OrderGroupId::as_str),
                order.kind().as_str(),
                order.from_node().as_str(),
                order.to_node().as_str(),
                order.title().as_str(),
                order.intent().as_str(),
                criteria_json,
                order.state().kind_name(),
                state_json,
                i64::from(order.round_count()),
                StoreError::encode_timestamp(order.created_at(), "work_orders", "created_at_ms")?,
                StoreError::encode_timestamp(order.updated_at(), "work_orders", "updated_at_ms")?,
            ],
        )?;
        Ok(())
    }

    pub fn update(&self, order: &WorkOrder) -> Result<(), StoreError> {
        let state_json = encode_order_state_json(order.state())?;
        let affected = self.conn.execute(
            "UPDATE work_orders
             SET state_kind = ?1, state_payload_json = ?2, round_count = ?3, updated_at_ms = ?4
             WHERE id = ?5",
            params![
                order.state().kind_name(),
                state_json,
                i64::from(order.round_count()),
                StoreError::encode_timestamp(order.updated_at(), "work_orders", "updated_at_ms")?,
                order.id().as_str(),
            ],
        )?;
        if affected == 0 {
            return Err(StoreError::NotFound {
                table: "work_orders",
            });
        }
        Ok(())
    }

    pub fn get(&self, id: &WorkOrderId) -> Result<Option<WorkOrder>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, group_id, kind, from_node, to_node, title, intent,
                    acceptance_criteria_json, state_payload_json, round_count,
                    created_at_ms, updated_at_ms
             FROM work_orders WHERE id = ?1",
        )?;
        let raw = stmt
            .query_row([id.as_str()], parse_work_order_row)
            .optional()?;
        raw.transpose()
    }

    pub fn get_in_workspace(
        &self,
        workspace_id: &WorkspaceId,
        id: &WorkOrderId,
    ) -> Result<Option<WorkOrder>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, group_id, kind, from_node, to_node, title, intent,
                    acceptance_criteria_json, state_payload_json, round_count,
                    created_at_ms, updated_at_ms
             FROM work_orders WHERE workspace_id = ?1 AND id = ?2",
        )?;
        let raw = stmt
            .query_row(
                params![workspace_id.as_str(), id.as_str()],
                parse_work_order_row,
            )
            .optional()?;
        raw.transpose()
    }

    pub fn list_for_branch(
        &self,
        workspace_id: &WorkspaceId,
        branch: &NonEmptyText,
    ) -> Result<Vec<WorkOrder>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, group_id, kind, from_node, to_node, title, intent,
                    acceptance_criteria_json, state_payload_json, round_count,
                    created_at_ms, updated_at_ms
             FROM work_orders
             WHERE workspace_id = ?1 AND branch = ?2
             ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map(
            params![workspace_id.as_str(), branch.as_str()],
            parse_work_order_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Lists all linked work orders sharing `group_id` for coordinated contract updates.
    pub fn list_by_group(
        &self,
        workspace_id: &WorkspaceId,
        group_id: &OrderGroupId,
    ) -> Result<Vec<WorkOrder>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, group_id, kind, from_node, to_node, title, intent,
                    acceptance_criteria_json, state_payload_json, round_count,
                    created_at_ms, updated_at_ms
             FROM work_orders
             WHERE workspace_id = ?1 AND group_id = ?2
             ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map(
            params![workspace_id.as_str(), group_id.as_str()],
            parse_work_order_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn append_history(&self, entry: &NewHistoryEntry) -> Result<i64, StoreError> {
        self.conn.execute(
            "INSERT INTO work_order_history (
                workspace_id, order_id, event_kind, actor_label, detail, round_count, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                entry.workspace_id.as_str(),
                entry.order_id.as_str(),
                entry.event_kind.as_str(),
                entry.actor_label.as_str(),
                entry.detail.as_str(),
                i64::from(entry.round_count),
                StoreError::encode_timestamp(
                    entry.created_at,
                    "work_order_history",
                    "created_at_ms"
                )?,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_history(
        &self,
        order_id: &WorkOrderId,
    ) -> Result<Vec<WorkOrderHistoryEntry>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, workspace_id, order_id, event_kind, actor_label, detail, round_count, created_at_ms
             FROM work_order_history
             WHERE order_id = ?1
             ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map([order_id.as_str()], parse_history_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }
}

fn encode_order_state_json(state: &OrderState) -> Result<String, StoreError> {
    let stored = match state {
        OrderState::Open => StoredOrderState::Open,
        OrderState::Accepted { accepted_at } => StoredOrderState::Accepted {
            accepted_at_ms: accepted_at.as_epoch_ms(),
        },
        OrderState::Countered {
            round,
            last_proposal,
            last_by,
        } => StoredOrderState::Countered {
            round: *round,
            last_proposal: last_proposal.as_str().to_owned(),
            last_by: last_by.as_str().to_owned(),
        },
        OrderState::EscalatedToBoss {
            reason,
            escalated_at,
        } => StoredOrderState::EscalatedToBoss {
            reason: reason.as_str().to_owned(),
            escalated_at_ms: escalated_at.as_epoch_ms(),
        },
        OrderState::Rejected {
            payload,
            rejected_at,
        } => StoredOrderState::Rejected {
            violated_rule: payload.violated_rule().as_str().to_owned(),
            alternative: payload.alternative().as_str().to_owned(),
            tradeoff: payload.tradeoff().as_str().to_owned(),
            rejected_at_ms: rejected_at.as_epoch_ms(),
        },
        OrderState::SupersededByBoss {
            ruling_summary,
            ruled_at,
        } => StoredOrderState::SupersededByBoss {
            ruling_summary: ruling_summary.as_str().to_owned(),
            ruled_at_ms: ruled_at.as_epoch_ms(),
        },
        OrderState::Completed {
            summary,
            verification_notes,
            completed_at,
        } => StoredOrderState::Completed {
            summary: summary.as_str().to_owned(),
            verification_notes: verification_notes.as_str().to_owned(),
            completed_at_ms: completed_at.as_epoch_ms(),
        },
        OrderState::Withdrawn {
            reason,
            withdrawn_at,
        } => StoredOrderState::Withdrawn {
            reason: reason.as_str().to_owned(),
            withdrawn_at_ms: withdrawn_at.as_epoch_ms(),
        },
    };
    serde_json::to_string(&stored).map_err(|source| StoreError::Json {
        context: "work_orders.state_payload_json",
        source,
    })
}

fn decode_order_state_json(json: &str) -> Result<OrderState, StoreError> {
    let stored: StoredOrderState =
        serde_json::from_str(json).map_err(|source| StoreError::Json {
            context: "work_orders.state_payload_json",
            source,
        })?;
    let corrupt = |detail: String| StoreError::CorruptRecord {
        table: "work_orders",
        column: "state_payload_json",
        detail,
    };
    match stored {
        StoredOrderState::Open => Ok(OrderState::Open),
        StoredOrderState::Accepted { accepted_at_ms } => Ok(OrderState::Accepted {
            accepted_at: TimestampMs::from_epoch_ms(accepted_at_ms),
        }),
        StoredOrderState::Countered {
            round,
            last_proposal,
            last_by,
        } => Ok(OrderState::Countered {
            round,
            last_proposal: NonEmptyText::parse(&last_proposal)
                .map_err(|e| corrupt(e.to_string()))?,
            last_by: NodeId::parse(&last_by).map_err(|e| corrupt(e.to_string()))?,
        }),
        StoredOrderState::EscalatedToBoss {
            reason,
            escalated_at_ms,
        } => Ok(OrderState::EscalatedToBoss {
            reason: NonEmptyText::parse(&reason).map_err(|e| corrupt(e.to_string()))?,
            escalated_at: TimestampMs::from_epoch_ms(escalated_at_ms),
        }),
        StoredOrderState::Rejected {
            violated_rule,
            alternative,
            tradeoff,
            rejected_at_ms,
        } => Ok(OrderState::Rejected {
            payload: RejectionPayload::parse(&violated_rule, &alternative, &tradeoff)
                .map_err(|e| corrupt(e.to_string()))?,
            rejected_at: TimestampMs::from_epoch_ms(rejected_at_ms),
        }),
        StoredOrderState::SupersededByBoss {
            ruling_summary,
            ruled_at_ms,
        } => Ok(OrderState::SupersededByBoss {
            ruling_summary: NonEmptyText::parse(&ruling_summary)
                .map_err(|e| corrupt(e.to_string()))?,
            ruled_at: TimestampMs::from_epoch_ms(ruled_at_ms),
        }),
        StoredOrderState::Completed {
            summary,
            verification_notes,
            completed_at_ms,
        } => Ok(OrderState::Completed {
            summary: NonEmptyText::parse(&summary).map_err(|e| corrupt(e.to_string()))?,
            verification_notes: NonEmptyText::parse(&verification_notes)
                .map_err(|e| corrupt(e.to_string()))?,
            completed_at: TimestampMs::from_epoch_ms(completed_at_ms),
        }),
        StoredOrderState::Withdrawn {
            reason,
            withdrawn_at_ms,
        } => Ok(OrderState::Withdrawn {
            reason: NonEmptyText::parse(&reason).map_err(|e| corrupt(e.to_string()))?,
            withdrawn_at: TimestampMs::from_epoch_ms(withdrawn_at_ms),
        }),
    }
}

fn parse_work_order_row(row: &Row<'_>) -> rusqlite::Result<Result<WorkOrder, StoreError>> {
    let raw_id: String = row.get(0)?;
    let raw_group: Option<String> = row.get(1)?;
    let raw_kind: String = row.get(2)?;
    let raw_from: String = row.get(3)?;
    let raw_to: String = row.get(4)?;
    let raw_title: String = row.get(5)?;
    let raw_intent: String = row.get(6)?;
    let criteria_json: String = row.get(7)?;
    let state_json: String = row.get(8)?;
    let round_raw: i64 = row.get(9)?;
    let created_ms: i64 = row.get(10)?;
    let updated_ms: i64 = row.get(11)?;

    let parsed = (|| -> Result<WorkOrder, StoreError> {
        let id = WorkOrderId::parse(&raw_id).map_err(|e| StoreError::CorruptRecord {
            table: "work_orders",
            column: "id",
            detail: e.to_string(),
        })?;
        let group_id = match raw_group {
            Some(g) => Some(
                OrderGroupId::parse(&g).map_err(|e| StoreError::CorruptRecord {
                    table: "work_orders",
                    column: "group_id",
                    detail: e.to_string(),
                })?,
            ),
            None => None,
        };
        let kind = OrderKind::parse(&raw_kind).ok_or_else(|| StoreError::CorruptRecord {
            table: "work_orders",
            column: "kind",
            detail: format!("unknown kind '{raw_kind}'"),
        })?;
        let from_node = NodeId::parse(&raw_from).map_err(|e| StoreError::CorruptRecord {
            table: "work_orders",
            column: "from_node",
            detail: e.to_string(),
        })?;
        let to_node = NodeId::parse(&raw_to).map_err(|e| StoreError::CorruptRecord {
            table: "work_orders",
            column: "to_node",
            detail: e.to_string(),
        })?;
        let title = NonEmptyText::parse(&raw_title).map_err(|e| StoreError::CorruptRecord {
            table: "work_orders",
            column: "title",
            detail: e.to_string(),
        })?;
        let intent = NonEmptyText::parse(&raw_intent).map_err(|e| StoreError::CorruptRecord {
            table: "work_orders",
            column: "intent",
            detail: e.to_string(),
        })?;

        let raw_criteria: Vec<String> =
            serde_json::from_str(&criteria_json).map_err(|source| StoreError::Json {
                context: "work_orders.acceptance_criteria_json",
                source,
            })?;
        let mut acceptance_criteria = Vec::with_capacity(raw_criteria.len());
        for item in raw_criteria {
            acceptance_criteria.push(NonEmptyText::parse(&item).map_err(|e| {
                StoreError::CorruptRecord {
                    table: "work_orders",
                    column: "acceptance_criteria_json",
                    detail: e.to_string(),
                }
            })?);
        }

        let state = decode_order_state_json(&state_json)?;
        let round_count = u8::try_from(round_raw).map_err(|_| StoreError::CorruptRecord {
            table: "work_orders",
            column: "round_count",
            detail: format!("out-of-range round_count {round_raw}"),
        })?;

        WorkOrder::from_storage(RestoredWorkOrderParams {
            id,
            group_id,
            kind,
            from_node,
            to_node,
            title,
            intent,
            acceptance_criteria,
            state,
            round_count,
            created_at: StoreError::decode_timestamp(created_ms, "work_orders", "created_at_ms")?,
            updated_at: StoreError::decode_timestamp(updated_ms, "work_orders", "updated_at_ms")?,
        })
        .map_err(|e| StoreError::CorruptRecord {
            table: "work_orders",
            column: "work_order",
            detail: e.to_string(),
        })
    })();

    Ok(parsed)
}

fn parse_history_row(row: &Row<'_>) -> rusqlite::Result<Result<WorkOrderHistoryEntry, StoreError>> {
    let seq: i64 = row.get(0)?;
    let raw_ws: String = row.get(1)?;
    let raw_oid: String = row.get(2)?;
    let raw_event: String = row.get(3)?;
    let raw_actor: String = row.get(4)?;
    let raw_detail: String = row.get(5)?;
    let round_raw: i64 = row.get(6)?;
    let created_ms: i64 = row.get(7)?;

    let parsed = (|| -> Result<WorkOrderHistoryEntry, StoreError> {
        let round_count = u8::try_from(round_raw).map_err(|_| StoreError::CorruptRecord {
            table: "work_order_history",
            column: "round_count",
            detail: format!("out-of-range round_count {round_raw}"),
        })?;
        Ok(WorkOrderHistoryEntry {
            seq,
            workspace_id: WorkspaceId::parse(&raw_ws).map_err(|e| StoreError::CorruptRecord {
                table: "work_order_history",
                column: "workspace_id",
                detail: e.to_string(),
            })?,
            order_id: WorkOrderId::parse(&raw_oid).map_err(|e| StoreError::CorruptRecord {
                table: "work_order_history",
                column: "order_id",
                detail: e.to_string(),
            })?,
            event_kind: NonEmptyText::parse(&raw_event).map_err(|e| StoreError::CorruptRecord {
                table: "work_order_history",
                column: "event_kind",
                detail: e.to_string(),
            })?,
            actor_label: NonEmptyText::parse(&raw_actor).map_err(|e| {
                StoreError::CorruptRecord {
                    table: "work_order_history",
                    column: "actor_label",
                    detail: e.to_string(),
                }
            })?,
            detail: NonEmptyText::parse(&raw_detail).map_err(|e| StoreError::CorruptRecord {
                table: "work_order_history",
                column: "detail",
                detail: e.to_string(),
            })?,
            round_count,
            created_at: StoreError::decode_timestamp(
                created_ms,
                "work_order_history",
                "created_at_ms",
            )?,
        })
    })();

    Ok(parsed)
}
