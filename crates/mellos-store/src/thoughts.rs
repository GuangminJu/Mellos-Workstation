use mellos_core::data::node::NodeId;
use mellos_core::data::paths::RelFilePath;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{
    Thought, ThoughtCategory, ThoughtId, ThoughtLevel, ThoughtOption, ThoughtParams, ThoughtStatus,
};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::work_order::WorkOrderId;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::error::StoreError;
use crate::workspaces::WorkspaceId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThoughtReplyRecord {
    pub id: NonEmptyText,
    pub workspace_id: WorkspaceId,
    pub thought_id: ThoughtId,
    pub sender_role: NonEmptyText,
    pub message: NonEmptyText,
    pub attachment_ids: Vec<NonEmptyText>,
    pub created_at: TimestampMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictRulingAction {
    OverrideParent,
    UpholdParent,
    ReScope,
    GrantWaiver,
}

impl ConflictRulingAction {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "override_parent" => Some(Self::OverrideParent),
            "uphold_parent" => Some(Self::UpholdParent),
            "re_scope" => Some(Self::ReScope),
            "grant_waiver" => Some(Self::GrantWaiver),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OverrideParent => "override_parent",
            Self::UpholdParent => "uphold_parent",
            Self::ReScope => "re_scope",
            Self::GrantWaiver => "grant_waiver",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConflictRulingRecord {
    pub id: NonEmptyText,
    pub workspace_id: WorkspaceId,
    pub branch: NonEmptyText,
    pub thought_id: ThoughtId,
    pub work_order_id: Option<WorkOrderId>,
    pub action: ConflictRulingAction,
    pub ruling: NonEmptyText,
    pub notified_nodes: Vec<NodeId>,
    pub created_at: TimestampMs,
}

#[derive(Serialize, Deserialize)]
struct StoredOption {
    id: String,
    label: String,
    tradeoff: String,
}

#[derive(Debug)]
pub struct ThoughtRepository<'conn> {
    conn: &'conn Connection,
}

impl<'conn> ThoughtRepository<'conn> {
    #[must_use]
    pub const fn new(conn: &'conn Connection) -> Self {
        Self { conn }
    }

    pub fn insert(
        &self,
        workspace_id: &WorkspaceId,
        branch: &NonEmptyText,
        thought: &Thought,
    ) -> Result<(), StoreError> {
        let evidence_raw: Vec<&str> = thought.evidence().iter().map(RelFilePath::as_str).collect();
        let evidence_json =
            serde_json::to_string(&evidence_raw).map_err(|source| StoreError::Json {
                context: "thoughts.evidence_json",
                source,
            })?;

        let options_raw: Vec<StoredOption> = thought
            .options()
            .iter()
            .map(|opt| StoredOption {
                id: opt.id.as_str().to_owned(),
                label: opt.label.as_str().to_owned(),
                tradeoff: opt.tradeoff.as_str().to_owned(),
            })
            .collect();
        let options_json =
            serde_json::to_string(&options_raw).map_err(|source| StoreError::Json {
                context: "thoughts.options_json",
                source,
            })?;

        let (status_kind, resolution, resolved_at_ms) = encode_thought_status(thought.status())?;
        let created =
            StoreError::encode_timestamp(thought.created_at(), "thoughts", "created_at_ms")?;

        self.conn.execute(
            "INSERT INTO thoughts (
                id, workspace_id, branch, node_id, level, category, summary,
                evidence_json, options_json, related_order_id, status_kind,
                resolution, resolved_at_ms, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                thought.id().as_str(),
                workspace_id.as_str(),
                branch.as_str(),
                thought.node_id().as_str(),
                thought.level().as_str(),
                thought.category().as_str(),
                thought.summary().as_str(),
                evidence_json,
                options_json,
                thought.related_order_id().map(WorkOrderId::as_str),
                status_kind,
                resolution,
                resolved_at_ms,
                created,
                created,
            ],
        )?;
        Ok(())
    }

    pub fn get(&self, id: &ThoughtId) -> Result<Option<Thought>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, node_id, level, category, summary, evidence_json, options_json,
                    related_order_id, status_kind, resolution, resolved_at_ms, created_at_ms
             FROM thoughts WHERE id = ?1",
        )?;
        let raw = stmt
            .query_row([id.as_str()], parse_thought_row)
            .optional()?;
        raw.transpose()
    }

    pub fn get_in_workspace(
        &self,
        workspace_id: &WorkspaceId,
        id: &ThoughtId,
    ) -> Result<Option<Thought>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, node_id, level, category, summary, evidence_json, options_json,
                    related_order_id, status_kind, resolution, resolved_at_ms, created_at_ms
             FROM thoughts WHERE workspace_id = ?1 AND id = ?2",
        )?;
        let raw = stmt
            .query_row(
                params![workspace_id.as_str(), id.as_str()],
                parse_thought_row,
            )
            .optional()?;
        raw.transpose()
    }

    /// Loads all thoughts for `(workspace_id, branch)` (including open/watchlist/resolved) for
    /// deterministic pulse reconstruction across daemon restarts.
    pub fn list_for_branch(
        &self,
        workspace_id: &WorkspaceId,
        branch: &NonEmptyText,
    ) -> Result<Vec<Thought>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, node_id, level, category, summary, evidence_json, options_json,
                    related_order_id, status_kind, resolution, resolved_at_ms, created_at_ms
             FROM thoughts
             WHERE workspace_id = ?1 AND branch = ?2
             ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map(
            params![workspace_id.as_str(), branch.as_str()],
            parse_thought_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Loads only active (`open` or `watchlist`) thoughts for immediate battlefield pulse recovery.
    pub fn list_active_for_pulse_recovery(
        &self,
        workspace_id: &WorkspaceId,
        branch: &NonEmptyText,
    ) -> Result<Vec<Thought>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, node_id, level, category, summary, evidence_json, options_json,
                    related_order_id, status_kind, resolution, resolved_at_ms, created_at_ms
             FROM thoughts
             WHERE workspace_id = ?1 AND branch = ?2 AND status_kind IN ('open', 'watchlist')
             ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map(
            params![workspace_id.as_str(), branch.as_str()],
            parse_thought_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn update_status(
        &self,
        id: &ThoughtId,
        status: &ThoughtStatus,
        updated_at: TimestampMs,
    ) -> Result<(), StoreError> {
        let (status_kind, resolution, resolved_at_ms) = encode_thought_status(status)?;
        let affected = self.conn.execute(
            "UPDATE thoughts
             SET status_kind = ?1, resolution = ?2, resolved_at_ms = ?3, updated_at_ms = ?4
             WHERE id = ?5",
            params![
                status_kind,
                resolution,
                resolved_at_ms,
                StoreError::encode_timestamp(updated_at, "thoughts", "updated_at_ms")?,
                id.as_str(),
            ],
        )?;
        if affected == 0 {
            return Err(StoreError::NotFound { table: "thoughts" });
        }
        Ok(())
    }

    pub fn add_reply(&self, reply: &ThoughtReplyRecord) -> Result<(), StoreError> {
        let att_raw: Vec<&str> = reply
            .attachment_ids
            .iter()
            .map(NonEmptyText::as_str)
            .collect();
        let att_json = serde_json::to_string(&att_raw).map_err(|source| StoreError::Json {
            context: "thought_replies.attachment_ids_json",
            source,
        })?;
        self.conn.execute(
            "INSERT INTO thought_replies (
                id, workspace_id, thought_id, sender_role, message, attachment_ids_json, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                reply.id.as_str(),
                reply.workspace_id.as_str(),
                reply.thought_id.as_str(),
                reply.sender_role.as_str(),
                reply.message.as_str(),
                att_json,
                StoreError::encode_timestamp(reply.created_at, "thought_replies", "created_at_ms")?,
            ],
        )?;
        Ok(())
    }

    pub fn list_replies(
        &self,
        thought_id: &ThoughtId,
    ) -> Result<Vec<ThoughtReplyRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, thought_id, sender_role, message, attachment_ids_json, created_at_ms
             FROM thought_replies
             WHERE thought_id = ?1
             ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map([thought_id.as_str()], parse_reply_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn record_conflict_ruling(&self, ruling: &ConflictRulingRecord) -> Result<(), StoreError> {
        let notified_raw: Vec<&str> = ruling.notified_nodes.iter().map(NodeId::as_str).collect();
        let notified_json =
            serde_json::to_string(&notified_raw).map_err(|source| StoreError::Json {
                context: "conflict_rulings.notified_nodes_json",
                source,
            })?;
        self.conn.execute(
            "INSERT INTO conflict_rulings (
                id, workspace_id, branch, thought_id, work_order_id,
                action, ruling, notified_nodes_json, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                ruling.id.as_str(),
                ruling.workspace_id.as_str(),
                ruling.branch.as_str(),
                ruling.thought_id.as_str(),
                ruling.work_order_id.as_ref().map(WorkOrderId::as_str),
                ruling.action.as_str(),
                ruling.ruling.as_str(),
                notified_json,
                StoreError::encode_timestamp(
                    ruling.created_at,
                    "conflict_rulings",
                    "created_at_ms"
                )?,
            ],
        )?;
        Ok(())
    }

    pub fn list_conflict_rulings(
        &self,
        workspace_id: &WorkspaceId,
        branch: &NonEmptyText,
    ) -> Result<Vec<ConflictRulingRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, workspace_id, branch, thought_id, work_order_id,
                    action, ruling, notified_nodes_json, created_at_ms
             FROM conflict_rulings
             WHERE workspace_id = ?1 AND branch = ?2
             ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map(
            params![workspace_id.as_str(), branch.as_str()],
            parse_ruling_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }
}

fn encode_thought_status(
    status: &ThoughtStatus,
) -> Result<(&'static str, Option<&str>, Option<i64>), StoreError> {
    match status {
        ThoughtStatus::Open => Ok(("open", None, None)),
        ThoughtStatus::Watchlist => Ok(("watchlist", None, None)),
        ThoughtStatus::Resolved {
            resolution,
            resolved_at,
        } => Ok((
            "resolved",
            Some(resolution.as_str()),
            Some(StoreError::encode_timestamp(
                *resolved_at,
                "thoughts",
                "resolved_at_ms",
            )?),
        )),
    }
}

fn parse_thought_evidence_and_options(
    evidence_json: &str,
    options_json: &str,
) -> Result<(Vec<RelFilePath>, Vec<ThoughtOption>), StoreError> {
    let raw_evidence: Vec<String> =
        serde_json::from_str(evidence_json).map_err(|source| StoreError::Json {
            context: "thoughts.evidence_json",
            source,
        })?;
    let mut evidence = Vec::with_capacity(raw_evidence.len());
    for path in raw_evidence {
        evidence.push(
            RelFilePath::parse(&path).map_err(|e| StoreError::CorruptRecord {
                table: "thoughts",
                column: "evidence_json",
                detail: e.to_string(),
            })?,
        );
    }

    let raw_options: Vec<StoredOption> =
        serde_json::from_str(options_json).map_err(|source| StoreError::Json {
            context: "thoughts.options_json",
            source,
        })?;
    let mut options = Vec::with_capacity(raw_options.len());
    for opt in raw_options {
        options.push(ThoughtOption {
            id: NonEmptyText::parse(&opt.id).map_err(|e| StoreError::CorruptRecord {
                table: "thoughts",
                column: "options_json",
                detail: e.to_string(),
            })?,
            label: NonEmptyText::parse(&opt.label).map_err(|e| StoreError::CorruptRecord {
                table: "thoughts",
                column: "options_json",
                detail: e.to_string(),
            })?,
            tradeoff: NonEmptyText::parse(&opt.tradeoff).map_err(|e| {
                StoreError::CorruptRecord {
                    table: "thoughts",
                    column: "options_json",
                    detail: e.to_string(),
                }
            })?,
        });
    }
    Ok((evidence, options))
}

fn parse_thought_status(
    raw_status: &str,
    raw_resolution: Option<String>,
    raw_resolved_ms: Option<i64>,
) -> Result<ThoughtStatus, StoreError> {
    match raw_status {
        "open" => Ok(ThoughtStatus::Open),
        "watchlist" => Ok(ThoughtStatus::Watchlist),
        "resolved" => {
            let res_raw = raw_resolution.ok_or_else(|| StoreError::CorruptRecord {
                table: "thoughts",
                column: "resolution",
                detail: "missing resolution for resolved thought".to_owned(),
            })?;
            let res_ms = raw_resolved_ms.ok_or_else(|| StoreError::CorruptRecord {
                table: "thoughts",
                column: "resolved_at_ms",
                detail: "missing resolved_at_ms for resolved thought".to_owned(),
            })?;
            Ok(ThoughtStatus::Resolved {
                resolution: NonEmptyText::parse(&res_raw).map_err(|e| {
                    StoreError::CorruptRecord {
                        table: "thoughts",
                        column: "resolution",
                        detail: e.to_string(),
                    }
                })?,
                resolved_at: StoreError::decode_timestamp(res_ms, "thoughts", "resolved_at_ms")?,
            })
        }
        other => Err(StoreError::CorruptRecord {
            table: "thoughts",
            column: "status_kind",
            detail: format!("unknown status '{other}'"),
        }),
    }
}

fn parse_thought_row(row: &Row<'_>) -> rusqlite::Result<Result<Thought, StoreError>> {
    let raw_id: String = row.get(0)?;
    let raw_node: String = row.get(1)?;
    let raw_level: String = row.get(2)?;
    let raw_category: String = row.get(3)?;
    let raw_summary: String = row.get(4)?;
    let evidence_json: String = row.get(5)?;
    let options_json: String = row.get(6)?;
    let raw_order_id: Option<String> = row.get(7)?;
    let raw_status: String = row.get(8)?;
    let raw_resolution: Option<String> = row.get(9)?;
    let raw_resolved_ms: Option<i64> = row.get(10)?;
    let created_ms: i64 = row.get(11)?;

    let parsed = (|| -> Result<Thought, StoreError> {
        let id = ThoughtId::parse(&raw_id).map_err(|e| StoreError::CorruptRecord {
            table: "thoughts",
            column: "id",
            detail: e.to_string(),
        })?;
        let node_id = NodeId::parse(&raw_node).map_err(|e| StoreError::CorruptRecord {
            table: "thoughts",
            column: "node_id",
            detail: e.to_string(),
        })?;
        let level = ThoughtLevel::parse(&raw_level).ok_or_else(|| StoreError::CorruptRecord {
            table: "thoughts",
            column: "level",
            detail: format!("unknown level '{raw_level}'"),
        })?;
        let category =
            ThoughtCategory::parse(&raw_category).ok_or_else(|| StoreError::CorruptRecord {
                table: "thoughts",
                column: "category",
                detail: format!("unknown category '{raw_category}'"),
            })?;

        let (evidence, options) =
            parse_thought_evidence_and_options(&evidence_json, &options_json)?;

        let related_order_id = match raw_order_id {
            Some(oid) => Some(
                WorkOrderId::parse(&oid).map_err(|e| StoreError::CorruptRecord {
                    table: "thoughts",
                    column: "related_order_id",
                    detail: e.to_string(),
                })?,
            ),
            None => None,
        };

        let status = parse_thought_status(&raw_status, raw_resolution, raw_resolved_ms)?;

        Thought::new(ThoughtParams {
            id,
            node_id,
            level,
            category,
            summary: raw_summary,
            evidence,
            options,
            related_order_id,
            status,
            created_at: StoreError::decode_timestamp(created_ms, "thoughts", "created_at_ms")?,
        })
        .map_err(|e| StoreError::CorruptRecord {
            table: "thoughts",
            column: "summary",
            detail: e.to_string(),
        })
    })();

    Ok(parsed)
}

fn parse_reply_row(row: &Row<'_>) -> rusqlite::Result<Result<ThoughtReplyRecord, StoreError>> {
    let reply_id_raw: String = row.get(0)?;
    let workspace_raw: String = row.get(1)?;
    let thought_ref_raw: String = row.get(2)?;
    let role_raw: String = row.get(3)?;
    let message_raw: String = row.get(4)?;
    let att_json: String = row.get(5)?;
    let created_ms: i64 = row.get(6)?;

    let parsed = (|| -> Result<ThoughtReplyRecord, StoreError> {
        let raw_atts: Vec<String> =
            serde_json::from_str(&att_json).map_err(|source| StoreError::Json {
                context: "thought_replies.attachment_ids_json",
                source,
            })?;
        let mut attachment_ids = Vec::with_capacity(raw_atts.len());
        for att in raw_atts {
            attachment_ids.push(NonEmptyText::parse(&att).map_err(|e| {
                StoreError::CorruptRecord {
                    table: "thought_replies",
                    column: "attachment_ids_json",
                    detail: e.to_string(),
                }
            })?);
        }
        Ok(ThoughtReplyRecord {
            id: NonEmptyText::parse(&reply_id_raw).map_err(|e| StoreError::CorruptRecord {
                table: "thought_replies",
                column: "id",
                detail: e.to_string(),
            })?,
            workspace_id: WorkspaceId::parse(&workspace_raw).map_err(|e| {
                StoreError::CorruptRecord {
                    table: "thought_replies",
                    column: "workspace_id",
                    detail: e.to_string(),
                }
            })?,
            thought_id: ThoughtId::parse(&thought_ref_raw).map_err(|e| {
                StoreError::CorruptRecord {
                    table: "thought_replies",
                    column: "thought_id",
                    detail: e.to_string(),
                }
            })?,
            sender_role: NonEmptyText::parse(&role_raw).map_err(|e| StoreError::CorruptRecord {
                table: "thought_replies",
                column: "sender_role",
                detail: e.to_string(),
            })?,
            message: NonEmptyText::parse(&message_raw).map_err(|e| StoreError::CorruptRecord {
                table: "thought_replies",
                column: "message",
                detail: e.to_string(),
            })?,
            attachment_ids,
            created_at: StoreError::decode_timestamp(
                created_ms,
                "thought_replies",
                "created_at_ms",
            )?,
        })
    })();

    Ok(parsed)
}

fn parse_ruling_row(row: &Row<'_>) -> rusqlite::Result<Result<ConflictRulingRecord, StoreError>> {
    let ruling_id_raw: String = row.get(0)?;
    let workspace_raw: String = row.get(1)?;
    let branch_raw: String = row.get(2)?;
    let thought_ref_raw: String = row.get(3)?;
    let order_ref_raw: Option<String> = row.get(4)?;
    let action_raw: String = row.get(5)?;
    let summary_raw: String = row.get(6)?;
    let notified_json: String = row.get(7)?;
    let created_ms: i64 = row.get(8)?;

    let parsed = (|| -> Result<ConflictRulingRecord, StoreError> {
        let raw_nodes: Vec<String> =
            serde_json::from_str(&notified_json).map_err(|source| StoreError::Json {
                context: "conflict_rulings.notified_nodes_json",
                source,
            })?;
        let mut notified_nodes = Vec::with_capacity(raw_nodes.len());
        for node in raw_nodes {
            notified_nodes.push(NodeId::parse(&node).map_err(|e| StoreError::CorruptRecord {
                table: "conflict_rulings",
                column: "notified_nodes_json",
                detail: e.to_string(),
            })?);
        }
        let work_order_id = match order_ref_raw {
            Some(oid) => Some(
                WorkOrderId::parse(&oid).map_err(|e| StoreError::CorruptRecord {
                    table: "conflict_rulings",
                    column: "work_order_id",
                    detail: e.to_string(),
                })?,
            ),
            None => None,
        };
        let action =
            ConflictRulingAction::parse(&action_raw).ok_or_else(|| StoreError::CorruptRecord {
                table: "conflict_rulings",
                column: "action",
                detail: format!("unknown action '{action_raw}'"),
            })?;
        Ok(ConflictRulingRecord {
            id: NonEmptyText::parse(&ruling_id_raw).map_err(|e| StoreError::CorruptRecord {
                table: "conflict_rulings",
                column: "id",
                detail: e.to_string(),
            })?,
            workspace_id: WorkspaceId::parse(&workspace_raw).map_err(|e| {
                StoreError::CorruptRecord {
                    table: "conflict_rulings",
                    column: "workspace_id",
                    detail: e.to_string(),
                }
            })?,
            branch: NonEmptyText::parse(&branch_raw).map_err(|e| StoreError::CorruptRecord {
                table: "conflict_rulings",
                column: "branch",
                detail: e.to_string(),
            })?,
            thought_id: ThoughtId::parse(&thought_ref_raw).map_err(|e| {
                StoreError::CorruptRecord {
                    table: "conflict_rulings",
                    column: "thought_id",
                    detail: e.to_string(),
                }
            })?,
            work_order_id,
            action,
            ruling: NonEmptyText::parse(&summary_raw).map_err(|e| StoreError::CorruptRecord {
                table: "conflict_rulings",
                column: "ruling",
                detail: e.to_string(),
            })?,
            notified_nodes,
            created_at: StoreError::decode_timestamp(
                created_ms,
                "conflict_rulings",
                "created_at_ms",
            )?,
        })
    })();

    Ok(parsed)
}
