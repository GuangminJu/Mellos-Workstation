use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mellos_core::data::identity::{Envelope, Sender};
use mellos_core::data::node::NodeId;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::ticket::{
    MAX_TICKET_TITLE_CHARS, Ticket, TicketActor, TicketChildProgress, TicketComment,
    TicketCommentId, TicketId, TicketPriority, TicketStatus, compute_child_progress,
};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::workspace::WorkspaceId;
use mellos_core::rules::tickets::{
    TicketRuleError, validate_parent_link, validate_ticket_assignment, validate_ticket_update,
};
use mellos_store::tickets::{TicketFilter, TicketRepository};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::events::ServerEvent;
use crate::id_gen::{generate_prefixed_id, now_timestamp_ms};
use crate::orchestrator::Orchestrator;

#[derive(Debug, Clone, Serialize)]
pub struct TicketDto {
    pub id: TicketId,
    pub workspace_id: WorkspaceId,
    pub number: u64,
    pub parent_id: Option<TicketId>,
    pub title: NonEmptyText,
    pub description: String,
    pub status: TicketStatus,
    pub priority: TicketPriority,
    pub assignee: NodeId,
    pub created_by: TicketActor,
    pub created_at: TimestampMs,
    pub updated_at: TimestampMs,
    pub closed_at: Option<TimestampMs>,
    pub child_progress: TicketChildProgress,
    pub comment_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TicketDetailResponse {
    pub ticket: TicketDto,
    pub comments: Vec<TicketComment>,
    pub children: Vec<TicketDto>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateTicketRequest {
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub assignee: String,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateTicketRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub assignee: Option<String>,
    /// `Some("")` clears parent_id; `Some(ref)` sets parent_id; `None` leaves unchanged.
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AddTicketCommentRequest {
    pub body: String,
}

#[derive(Debug, Clone, Default)]
pub struct ListTicketsOptions {
    pub assignee: Option<NodeId>,
    pub status: Option<TicketStatus>,
    pub parent_id: Option<TicketId>,
}

struct PendingNotice {
    recipient: NodeId,
    body: String,
    wake_if_dormant: bool,
}

struct CommittedTicketUpdate {
    updated_dto: TicketDto,
    affected_parents: Vec<TicketDto>,
    added_comment: Option<TicketComment>,
    notices: Vec<PendingNotice>,
}

impl Orchestrator {
    pub fn list_tickets(
        &self,
        workspace_id: &WorkspaceId,
        options: &ListTicketsOptions,
    ) -> Result<Vec<TicketDto>, ApiError> {
        self.with_workspace(workspace_id, |_| Ok(()))?;
        let store = self.lock_store();
        let repo = TicketRepository::new(store.conn());
        let all = repo.list_all(workspace_id)?;
        let progress_map = compute_child_progress(&all);
        let comment_counts = repo.comment_counts(workspace_id)?;
        let filtered = repo.list(
            workspace_id,
            &TicketFilter {
                assignee: options.assignee.as_ref(),
                status: options.status,
                parent_id: options.parent_id.as_ref(),
            },
        )?;
        Ok(filtered
            .into_iter()
            .map(|ticket| build_ticket_dto(ticket, &progress_map, &comment_counts))
            .collect())
    }

    pub fn get_ticket_detail(
        &self,
        workspace_id: &WorkspaceId,
        ticket_ref: &str,
    ) -> Result<TicketDetailResponse, ApiError> {
        self.with_workspace(workspace_id, |_| Ok(()))?;
        let store = self.lock_store();
        let repo = TicketRepository::new(store.conn());
        let ticket = repo
            .resolve(workspace_id, ticket_ref)?
            .ok_or_else(|| ticket_not_found(ticket_ref))?;
        let all = repo.list_all(workspace_id)?;
        let progress_map = compute_child_progress(&all);
        let comment_counts = repo.comment_counts(workspace_id)?;
        let comments = repo.list_comments(workspace_id, &ticket.id)?;
        let children: Vec<TicketDto> = all
            .into_iter()
            .filter(|candidate| candidate.parent_id.as_ref() == Some(&ticket.id))
            .map(|child| build_ticket_dto(child, &progress_map, &comment_counts))
            .collect();
        let dto = build_ticket_dto(ticket, &progress_map, &comment_counts);
        Ok(TicketDetailResponse {
            ticket: dto,
            comments,
            children,
        })
    }

    pub fn create_ticket(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        actor: &TicketActor,
        req: &CreateTicketRequest,
    ) -> Result<TicketDto, ApiError> {
        let title = NonEmptyText::parse_bounded(&req.title, MAX_TICKET_TITLE_CHARS)
            .map_err(|err| ApiError::invalid_request(format!("invalid ticket title: {err}")))?;
        let description = req
            .description
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
        let priority = parse_optional_priority(req.priority.as_deref())?.unwrap_or_default();
        let assignee = self.resolve_ticket_assignee(workspace_id, &req.assignee)?;

        self.with_workspace(workspace_id, |ws| {
            validate_ticket_assignment(&ws.config.topology, actor, &assignee)
                .map_err(|err| rule_error(&err))
        })?;

        let now = now_timestamp_ms();
        let (created_dto, parent_dto, notice) = self.lock_store().atomically(|store| {
            let repo = TicketRepository::new(store.conn());
            let all_before = repo.list_all(workspace_id)?;
            let all_map = index_tickets(&all_before);
            let parent_ticket = match resolve_optional_parent(
                &repo,
                workspace_id,
                req.parent_id.as_deref(),
                None,
                &all_map,
            )? {
                Ok(found) => found,
                Err(err) => return Ok(Err(err)),
            };

            let number = repo.next_number(workspace_id)?;
            let ticket = Ticket {
                id: TicketId::parse(&generate_prefixed_id("tkt"))
                    .expect("generated ticket id is valid"),
                workspace_id: workspace_id.clone(),
                number,
                parent_id: parent_ticket.as_ref().map(|p| p.id.clone()),
                title,
                description,
                status: TicketStatus::Open,
                priority,
                assignee: assignee.clone(),
                created_by: actor.clone(),
                created_at: now,
                updated_at: now,
                closed_at: None,
            };
            repo.insert(&ticket)?;

            let all_after = repo.list_all(workspace_id)?;
            let progress_map = compute_child_progress(&all_after);
            let comment_counts = repo.comment_counts(workspace_id)?;
            let created_dto = build_ticket_dto(ticket, &progress_map, &comment_counts);
            let parent_dto = parent_ticket
                .and_then(|parent| all_after.into_iter().find(|t| t.id == parent.id))
                .map(|parent| build_ticket_dto(parent, &progress_map, &comment_counts));
            let notice = build_create_notice(actor, &created_dto);

            Ok(Ok((created_dto, parent_dto, notice)))
        })??;

        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::TicketUpdated {
                ticket: created_dto.clone(),
            },
        );
        if let Some(parent_dto) = parent_dto {
            let _ = self.events.publish(
                workspace_id.clone(),
                ServerEvent::TicketUpdated { ticket: parent_dto },
            );
        }
        if let Some(notice) = notice {
            self.deliver_ticket_notice(workspace_id, actor, notice);
        }
        Ok(created_dto)
    }

    pub fn update_ticket(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        actor: &TicketActor,
        ticket_ref: &str,
        req: &UpdateTicketRequest,
    ) -> Result<TicketDto, ApiError> {
        let parsed = self.parse_ticket_update(workspace_id, req)?;
        let existing = {
            let store = self.lock_store();
            TicketRepository::new(store.conn())
                .resolve(workspace_id, ticket_ref)?
                .ok_or_else(|| ticket_not_found(ticket_ref))?
        };
        self.with_workspace(workspace_id, |ws| {
            validate_ticket_update(
                &ws.config.topology,
                actor,
                &existing,
                parsed.assignee.as_ref(),
            )
            .map_err(|err| rule_error(&err))
        })?;

        let now = now_timestamp_ms();
        let committed =
            self.commit_ticket_update(workspace_id, actor, &existing.id, ticket_ref, parsed, now)?;

        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::TicketUpdated {
                ticket: committed.updated_dto.clone(),
            },
        );
        for parent_dto in committed.affected_parents {
            let _ = self.events.publish(
                workspace_id.clone(),
                ServerEvent::TicketUpdated { ticket: parent_dto },
            );
        }
        if let Some(comment) = committed.added_comment {
            let _ = self.events.publish(
                workspace_id.clone(),
                ServerEvent::TicketCommentAdded {
                    ticket_id: committed.updated_dto.id.clone(),
                    comment,
                },
            );
        }
        for notice in committed.notices {
            self.deliver_ticket_notice(workspace_id, actor, notice);
        }
        Ok(committed.updated_dto)
    }

    fn parse_ticket_update(
        &self,
        workspace_id: &WorkspaceId,
        req: &UpdateTicketRequest,
    ) -> Result<ParsedTicketUpdate, ApiError> {
        let title = req
            .title
            .as_deref()
            .map(|raw| {
                NonEmptyText::parse_bounded(raw, MAX_TICKET_TITLE_CHARS).map_err(|err| {
                    ApiError::invalid_request(format!("invalid ticket title: {err}"))
                })
            })
            .transpose()?;
        let status = parse_optional_status(req.status.as_deref())?;
        let priority = parse_optional_priority(req.priority.as_deref())?;
        let assignee = req
            .assignee
            .as_deref()
            .map(|raw| self.resolve_ticket_assignee(workspace_id, raw))
            .transpose()?;
        let comment = req
            .comment
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|raw| {
                NonEmptyText::parse(raw)
                    .map_err(|_| ApiError::invalid_request("comment cannot be empty"))
            })
            .transpose()?;
        Ok(ParsedTicketUpdate {
            title,
            description: req.description.clone(),
            status,
            priority,
            assignee,
            raw_parent_id: req.parent_id.clone(),
            comment,
        })
    }

    fn commit_ticket_update(
        &self,
        workspace_id: &WorkspaceId,
        actor: &TicketActor,
        ticket_id: &TicketId,
        ticket_ref: &str,
        parsed: ParsedTicketUpdate,
        now: TimestampMs,
    ) -> Result<CommittedTicketUpdate, ApiError> {
        self.lock_store().atomically(|store| {
            let repo = TicketRepository::new(store.conn());
            let Some(current) = repo.get(workspace_id, ticket_id)? else {
                return Ok(Err(ticket_not_found(ticket_ref)));
            };
            let all_before = repo.list_all(workspace_id)?;
            let all_map = index_tickets(&all_before);
            let parent_update = match &parsed.raw_parent_id {
                Some(raw_parent) if raw_parent.trim().is_empty() => ParentUpdate::Clear,
                Some(raw_parent) => match resolve_optional_parent(
                    &repo,
                    workspace_id,
                    Some(raw_parent.as_str()),
                    Some(&current.id),
                    &all_map,
                )? {
                    Ok(Some(parent)) => ParentUpdate::Set(parent.id),
                    Ok(None) => ParentUpdate::Clear,
                    Err(err) => return Ok(Err(err)),
                },
                None => ParentUpdate::Unchanged,
            };

            let mut next = current.clone();
            apply_ticket_patch(&mut next, &parsed, parent_update, now);
            repo.update(&next)?;

            let added_comment =
                insert_optional_comment(&repo, workspace_id, &next.id, actor, parsed.comment, now)?;

            let all_after = repo.list_all(workspace_id)?;
            let progress_map = compute_child_progress(&all_after);
            let comment_counts = repo.comment_counts(workspace_id)?;
            let affected_parents = collect_affected_parents(
                &all_after,
                current.parent_id.as_ref(),
                next.parent_id.as_ref(),
                &progress_map,
                &comment_counts,
            );
            let updated_dto = build_ticket_dto(next.clone(), &progress_map, &comment_counts);
            let notices = build_update_notices(
                actor,
                &current,
                &next,
                added_comment.as_ref().map(|c| c.body.as_str()),
            );

            Ok(Ok(CommittedTicketUpdate {
                updated_dto,
                affected_parents,
                added_comment,
                notices,
            }))
        })?
    }

    pub fn add_ticket_comment(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        actor: &TicketActor,
        ticket_ref: &str,
        raw_body: &str,
    ) -> Result<(TicketComment, TicketDto), ApiError> {
        self.with_workspace(workspace_id, |_| Ok(()))?;
        let body = NonEmptyText::parse(raw_body)
            .map_err(|_| ApiError::invalid_request("comment body cannot be empty"))?;
        let now = now_timestamp_ms();

        let (comment, ticket_dto, notice) = self.lock_store().atomically(|store| {
            let repo = TicketRepository::new(store.conn());
            let Some(mut ticket) = repo.resolve(workspace_id, ticket_ref)? else {
                return Ok(Err(ticket_not_found(ticket_ref)));
            };
            let comment = TicketComment {
                id: TicketCommentId::parse(&generate_prefixed_id("tcmt"))
                    .expect("generated comment id is valid"),
                ticket_id: ticket.id.clone(),
                author: actor.clone(),
                body,
                created_at: now,
            };
            repo.insert_comment(workspace_id, &comment)?;
            ticket.updated_at = now;
            repo.update(&ticket)?;

            let all_after = repo.list_all(workspace_id)?;
            let progress_map = compute_child_progress(&all_after);
            let comment_counts = repo.comment_counts(workspace_id)?;
            let dto = build_ticket_dto(ticket.clone(), &progress_map, &comment_counts);

            let notice = if actor.unit_id() != Some(&ticket.assignee) && ticket.status.is_active() {
                Some(PendingNotice {
                    recipient: ticket.assignee.clone(),
                    body: format!(
                        "New comment on ticket #{} ({}) from {}:\n{}",
                        ticket.number,
                        ticket.title,
                        actor.display_label(),
                        comment.body
                    ),
                    wake_if_dormant: matches!(actor, TicketActor::Boss),
                })
            } else if actor.unit_id() == Some(&ticket.assignee)
                && let Some(creator) = ticket.created_by.unit_id()
                && creator != &ticket.assignee
            {
                Some(PendingNotice {
                    recipient: creator.clone(),
                    body: format!(
                        "Update on ticket #{} ({}) from assignee `{}`:\n{}",
                        ticket.number, ticket.title, ticket.assignee, comment.body
                    ),
                    wake_if_dormant: false,
                })
            } else {
                None
            };

            Ok(Ok((comment, dto, notice)))
        })??;

        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::TicketCommentAdded {
                ticket_id: ticket_dto.id.clone(),
                comment: comment.clone(),
            },
        );
        let _ = self.events.publish(
            workspace_id.clone(),
            ServerEvent::TicketUpdated {
                ticket: ticket_dto.clone(),
            },
        );
        if let Some(notice) = notice {
            self.deliver_ticket_notice(workspace_id, actor, notice);
        }
        Ok((comment, ticket_dto))
    }

    fn resolve_ticket_assignee(
        &self,
        workspace_id: &WorkspaceId,
        raw: &str,
    ) -> Result<NodeId, ApiError> {
        let trimmed = raw.trim();
        if trimmed == "~root" {
            return self
                .with_workspace(workspace_id, |ws| Ok(ws.config.topology.root_id().clone()));
        }
        NodeId::parse(trimmed).map_err(|err| {
            ApiError::invalid_request(format!("invalid assignee unit '{raw}': {err}"))
        })
    }

    fn deliver_ticket_notice(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        actor: &TicketActor,
        notice: PendingNotice,
    ) {
        if matches!(actor, TicketActor::Unit { .. })
            && self
                .with_workspace(workspace_id, |ws| {
                    Ok(ws.config.topology.is_auditor(&notice.recipient))
                })
                .unwrap_or(false)
        {
            return;
        }
        let Ok(body) = NonEmptyText::parse(&notice.body) else {
            return;
        };
        let sender = match actor {
            TicketActor::Boss => Sender::Boss { clicked_path: None },
            TicketActor::Unit { .. } => Sender::Mellos,
        };
        let envelope = Envelope {
            sender,
            body,
            image_attachments: Vec::new(),
            created_at: now_timestamp_ms(),
        };
        let Ok(terminal) = self.queue_for(workspace_id, &notice.recipient, &envelope, None) else {
            return;
        };
        let stopped = self
            .with_workspace(workspace_id, |ws| Ok(ws.emergency_brake_active))
            .unwrap_or(true);
        if terminal.is_none() {
            self.publish_node_runtime_changed(workspace_id, &notice.recipient);
        }
        if terminal.is_none() && notice.wake_if_dormant && !stopped {
            let orchestrator = Arc::clone(self);
            let workspace_id = workspace_id.clone();
            let recipient = notice.recipient;
            tokio::spawn(async move {
                let _ = orchestrator
                    .ensure_node_awake_automatically(&workspace_id, &recipient)
                    .await;
            });
        }
    }
}

fn build_ticket_dto(
    ticket: Ticket,
    progress_map: &BTreeMap<TicketId, TicketChildProgress>,
    comment_counts: &BTreeMap<TicketId, usize>,
) -> TicketDto {
    let child_progress = progress_map.get(&ticket.id).copied().unwrap_or_default();
    let comment_count = comment_counts.get(&ticket.id).copied().unwrap_or(0);
    TicketDto {
        id: ticket.id,
        workspace_id: ticket.workspace_id,
        number: ticket.number,
        parent_id: ticket.parent_id,
        title: ticket.title,
        description: ticket.description,
        status: ticket.status,
        priority: ticket.priority,
        assignee: ticket.assignee,
        created_by: ticket.created_by,
        created_at: ticket.created_at,
        updated_at: ticket.updated_at,
        closed_at: ticket.closed_at,
        child_progress,
        comment_count,
    }
}

fn build_update_notices(
    actor: &TicketActor,
    before: &Ticket,
    after: &Ticket,
    comment: Option<&str>,
) -> Vec<PendingNotice> {
    let mut notices = Vec::new();
    let comment_suffix = comment
        .map(|text| format!("\nNote: {text}"))
        .unwrap_or_default();

    if before.assignee != after.assignee && actor.unit_id() != Some(&after.assignee) {
        notices.push(PendingNotice {
            recipient: after.assignee.clone(),
            body: format!(
                "Ticket #{} [{}] was reassigned to you by {}: {} (status: {}).{comment_suffix}\n\
                 Run `mellos ticket show --id {}` for details.",
                after.number,
                after.priority,
                actor.display_label(),
                after.title,
                after.status,
                after.number,
            ),
            wake_if_dormant: after.status.is_active(),
        });
        return notices;
    }

    if before.status != after.status {
        match after.status {
            TicketStatus::InReview => {
                if let Some(creator) = after.created_by.unit_id()
                    && actor.unit_id() != Some(creator)
                {
                    notices.push(PendingNotice {
                        recipient: creator.clone(),
                        body: format!(
                            "Ticket #{} ({}) was submitted for review by `{}`.{comment_suffix}\n\
                             Run `mellos ticket show --id {}` and mark `done` or reopen with feedback.",
                            after.number, after.title, after.assignee, after.number,
                        ),
                        wake_if_dormant: true,
                    });
                }
            }
            TicketStatus::Open | TicketStatus::InProgress => {
                if actor.unit_id() != Some(&after.assignee) {
                    notices.push(PendingNotice {
                        recipient: after.assignee.clone(),
                        body: format!(
                            "Ticket #{} ({}) status was changed to `{}` by {}.{comment_suffix}",
                            after.number,
                            after.title,
                            after.status,
                            actor.display_label(),
                        ),
                        wake_if_dormant: before.status == TicketStatus::InReview
                            || before.status.is_terminal(),
                    });
                }
            }
            TicketStatus::Cancelled => {
                if actor.unit_id() != Some(&after.assignee) {
                    notices.push(PendingNotice {
                        recipient: after.assignee.clone(),
                        body: format!(
                            "Ticket #{} ({}) was cancelled by {}. Stop work on it.{comment_suffix}",
                            after.number,
                            after.title,
                            actor.display_label(),
                        ),
                        wake_if_dormant: false,
                    });
                }
            }
            TicketStatus::Done => {
                if let Some(creator) = after.created_by.unit_id()
                    && actor.unit_id() != Some(creator)
                {
                    notices.push(PendingNotice {
                        recipient: creator.clone(),
                        body: format!(
                            "Ticket #{} ({}) was marked done by {}.{comment_suffix}",
                            after.number,
                            after.title,
                            actor.display_label(),
                        ),
                        wake_if_dormant: false,
                    });
                }
            }
        }
    }

    notices
}

pub(crate) fn parse_optional_status(raw: Option<&str>) -> Result<Option<TicketStatus>, ApiError> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|value| {
            TicketStatus::parse(value).ok_or_else(|| {
                ApiError::invalid_request(format!(
                    "invalid ticket status '{value}' (expected open, in_progress, in_review, done, or cancelled)"
                ))
            })
        })
        .transpose()
}

pub(crate) fn parse_optional_priority(
    raw: Option<&str>,
) -> Result<Option<TicketPriority>, ApiError> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|value| {
            TicketPriority::parse(value).ok_or_else(|| {
                ApiError::invalid_request(format!(
                    "invalid ticket priority '{value}' (expected low, normal, high, or urgent)"
                ))
            })
        })
        .transpose()
}

fn ticket_not_found(ticket_ref: &str) -> ApiError {
    ApiError::not_found(
        ApiErrorCode::InvalidRequest,
        format!("ticket '{ticket_ref}' was not found in this workspace"),
    )
}

fn index_tickets(tickets: &[Ticket]) -> BTreeMap<TicketId, Ticket> {
    tickets.iter().map(|t| (t.id.clone(), t.clone())).collect()
}

fn resolve_optional_parent(
    repo: &TicketRepository<'_>,
    workspace_id: &WorkspaceId,
    raw_parent: Option<&str>,
    child_id: Option<&TicketId>,
    all_map: &BTreeMap<TicketId, Ticket>,
) -> Result<Result<Option<Ticket>, ApiError>, mellos_store::error::StoreError> {
    let Some(trimmed) = raw_parent.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Ok(None));
    };
    let Some(found) = repo.resolve(workspace_id, trimmed)? else {
        return Ok(Err(ticket_not_found(trimmed)));
    };
    if let Err(err) = validate_parent_link(child_id, &found, all_map) {
        return Ok(Err(rule_error(&err)));
    }
    Ok(Ok(Some(found)))
}

struct ParsedTicketUpdate {
    title: Option<NonEmptyText>,
    description: Option<String>,
    status: Option<TicketStatus>,
    priority: Option<TicketPriority>,
    assignee: Option<NodeId>,
    raw_parent_id: Option<String>,
    comment: Option<NonEmptyText>,
}

enum ParentUpdate {
    Unchanged,
    Clear,
    Set(TicketId),
}

fn apply_ticket_patch(
    next: &mut Ticket,
    parsed: &ParsedTicketUpdate,
    parent_update: ParentUpdate,
    now: TimestampMs,
) {
    if let Some(title) = &parsed.title {
        next.title = title.clone();
    }
    if let Some(desc) = &parsed.description {
        desc.trim().clone_into(&mut next.description);
    }
    if let Some(priority) = parsed.priority {
        next.priority = priority;
    }
    if let Some(assignee) = &parsed.assignee {
        next.assignee = assignee.clone();
    }
    if let Some(status) = parsed.status {
        next.status = status;
        next.closed_at = if status.is_terminal() {
            Some(next.closed_at.unwrap_or(now))
        } else {
            None
        };
    }
    match parent_update {
        ParentUpdate::Unchanged => {}
        ParentUpdate::Clear => next.parent_id = None,
        ParentUpdate::Set(parent_id) => next.parent_id = Some(parent_id),
    }
    next.updated_at = now;
}

fn insert_optional_comment(
    repo: &TicketRepository<'_>,
    workspace_id: &WorkspaceId,
    ticket_id: &TicketId,
    actor: &TicketActor,
    body: Option<NonEmptyText>,
    now: TimestampMs,
) -> Result<Option<TicketComment>, mellos_store::error::StoreError> {
    let Some(body) = body else {
        return Ok(None);
    };
    let comment = TicketComment {
        id: TicketCommentId::parse(&generate_prefixed_id("tcmt"))
            .expect("generated comment id is valid"),
        ticket_id: ticket_id.clone(),
        author: actor.clone(),
        body,
        created_at: now,
    };
    repo.insert_comment(workspace_id, &comment)?;
    Ok(Some(comment))
}

fn collect_affected_parents(
    all_after: &[Ticket],
    old_parent: Option<&TicketId>,
    new_parent: Option<&TicketId>,
    progress_map: &BTreeMap<TicketId, TicketChildProgress>,
    comment_counts: &BTreeMap<TicketId, usize>,
) -> Vec<TicketDto> {
    let mut parent_ids = BTreeSet::new();
    if let Some(parent) = old_parent {
        parent_ids.insert(parent.clone());
    }
    if let Some(parent) = new_parent {
        parent_ids.insert(parent.clone());
    }
    all_after
        .iter()
        .filter(|t| parent_ids.contains(&t.id))
        .cloned()
        .map(|t| build_ticket_dto(t, progress_map, comment_counts))
        .collect()
}

fn build_create_notice(actor: &TicketActor, created_dto: &TicketDto) -> Option<PendingNotice> {
    (actor.unit_id() != Some(&created_dto.assignee)).then(|| {
        let parent_clause = created_dto
            .parent_id
            .as_ref()
            .map_or("", |_| " (child ticket)");
        let desc_snippet = if created_dto.description.is_empty() {
            String::new()
        } else {
            format!("\n{}", created_dto.description)
        };
        PendingNotice {
            recipient: created_dto.assignee.clone(),
            body: format!(
                "New ticket #{} [{}]{parent_clause} assigned to you by {}: {}{desc_snippet}\n\
                 Run `mellos ticket show --id {}` to view details and `mellos ticket update --id {} --status in_progress` when starting.",
                created_dto.number,
                created_dto.priority,
                actor.display_label(),
                created_dto.title,
                created_dto.number,
                created_dto.number,
            ),
            wake_if_dormant: true,
        }
    })
}

fn rule_error(err: &TicketRuleError) -> ApiError {
    ApiError::unprocessable(ApiErrorCode::InvalidRequest, err.to_string(), json!({}))
}
