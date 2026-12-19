use serde::Serialize;
use thiserror::Error;

use crate::data::identity::SenderIdentity;
use crate::data::node::NodeId;
use crate::data::paths::RelFilePath;
use crate::data::text::{NonEmptyText, TextError};
use crate::data::timestamp::TimestampMs;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct WaiverId(NonEmptyText);

impl WaiverId {
    pub fn parse(raw: &str) -> Result<Self, TextError> {
        Ok(Self(NonEmptyText::parse(raw)?))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Display for WaiverId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WaiverError {
    #[error("waiver approval requires BOSS authority; AI agents cannot self-approve")]
    BossAuthorityRequired,
    #[error("waiver must specify at least one scope file")]
    EmptyScopeFiles,
    #[error(
        "waiver expiry ({}) must be later than {}, when it is requested or approved",
        expires_at.to_rfc3339(),
        approved_at.to_rfc3339()
    )]
    ExpiryNotAfterApproval {
        approved_at: TimestampMs,
        expires_at: TimestampMs,
    },
}

/// Move-only proof that BOSS explicitly approved a waiver or high-risk exception.
///
/// Cannot be constructed directly via struct literal or from non-BOSS identities.
///
/// ```compile_fail
/// use mellos_core::data::waiver::BossApprovalProof;
/// use mellos_core::data::text::NonEmptyText;
/// use mellos_core::data::timestamp::TimestampMs;
/// let _ = BossApprovalProof {
///     approved_at: TimestampMs::from_epoch_ms(10),
///     rationale: NonEmptyText::parse("self approved").unwrap(),
/// };
/// ```
#[derive(Debug, PartialEq, Eq)]
pub struct BossApprovalProof {
    approved_at: TimestampMs,
    rationale: NonEmptyText,
}

impl BossApprovalProof {
    /// Issues a single-use approval proof if and only if `sender` is `SenderIdentity::Boss`.
    pub fn issue_by_boss(
        sender: &SenderIdentity,
        rationale: NonEmptyText,
        approved_at: TimestampMs,
    ) -> Result<Self, WaiverError> {
        if !sender.is_boss() {
            return Err(WaiverError::BossAuthorityRequired);
        }
        Ok(Self {
            approved_at,
            rationale,
        })
    }

    /// Reconstructs a previously persisted BOSS approval from verified storage (`waivers.toml` or SQLite).
    #[must_use]
    pub(crate) fn from_verified_boss_record(
        rationale: NonEmptyText,
        approved_at: TimestampMs,
    ) -> Self {
        Self {
            approved_at,
            rationale,
        }
    }

    #[must_use]
    pub const fn approved_at(&self) -> TimestampMs {
        self.approved_at
    }

    #[must_use]
    pub fn rationale(&self) -> &NonEmptyText {
        &self.rationale
    }
}

/// Pending waiver request submitted by an agent (cannot take effect until BOSS approves).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WaiverRequest {
    id: WaiverId,
    node_id: NodeId,
    rule: NonEmptyText,
    reason: NonEmptyText,
    scope_files: Vec<RelFilePath>,
    expires_at: TimestampMs,
    requested_at: TimestampMs,
}

#[derive(Debug, Clone)]
pub struct WaiverRequestParams {
    pub id: WaiverId,
    pub node_id: NodeId,
    pub rule: NonEmptyText,
    pub reason: NonEmptyText,
    pub scope_files: Vec<RelFilePath>,
    pub expires_at: TimestampMs,
    pub requested_at: TimestampMs,
}

impl WaiverRequest {
    pub fn new(params: WaiverRequestParams) -> Result<Self, WaiverError> {
        if params.scope_files.is_empty() {
            return Err(WaiverError::EmptyScopeFiles);
        }
        if !params.expires_at.is_after(params.requested_at) {
            return Err(WaiverError::ExpiryNotAfterApproval {
                approved_at: params.requested_at,
                expires_at: params.expires_at,
            });
        }
        Ok(Self {
            id: params.id,
            node_id: params.node_id,
            rule: params.rule,
            reason: params.reason,
            scope_files: params.scope_files,
            expires_at: params.expires_at,
            requested_at: params.requested_at,
        })
    }

    #[must_use]
    pub fn id(&self) -> &WaiverId {
        &self.id
    }

    #[must_use]
    pub fn node_id(&self) -> &NodeId {
        &self.node_id
    }

    #[must_use]
    pub fn rule(&self) -> &NonEmptyText {
        &self.rule
    }

    #[must_use]
    pub fn reason(&self) -> &NonEmptyText {
        &self.reason
    }

    #[must_use]
    pub fn scope_files(&self) -> &[RelFilePath] {
        &self.scope_files
    }

    #[must_use]
    pub const fn expires_at(&self) -> TimestampMs {
        self.expires_at
    }

    #[must_use]
    pub const fn requested_at(&self) -> TimestampMs {
        self.requested_at
    }
}

/// An active or historical BOSS-approved waiver, valid by construction.
///
/// Outside crate boundary parsers, can ONLY be created via [`Waiver::approve`] with a move-only
/// [`BossApprovalProof`].
///
/// ```compile_fail
/// use mellos_core::data::waiver::Waiver;
/// use mellos_core::data::node::NodeId;
/// use mellos_core::data::text::NonEmptyText;
/// use mellos_core::data::timestamp::TimestampMs;
/// use mellos_core::data::waiver::WaiverId;
/// let _ = Waiver {
///     id: WaiverId::parse("wvr_fake").unwrap(),
///     node_id: NodeId::parse("source/game-core").unwrap(),
///     rule: NonEmptyText::parse("r").unwrap(),
///     reason: NonEmptyText::parse("r").unwrap(),
///     scope_files: vec![],
///     approved_at: TimestampMs::from_epoch_ms(1),
///     approval_rationale: NonEmptyText::parse("r").unwrap(),
///     expires_at: TimestampMs::from_epoch_ms(2),
/// };
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Waiver {
    id: WaiverId,
    node_id: NodeId,
    rule: NonEmptyText,
    reason: NonEmptyText,
    scope_files: Vec<RelFilePath>,
    approved_at: TimestampMs,
    approval_rationale: NonEmptyText,
    expires_at: TimestampMs,
}

#[derive(Debug, Clone)]
pub(crate) struct PersistedWaiverParams {
    pub id: WaiverId,
    pub node_id: NodeId,
    pub rule: NonEmptyText,
    pub reason: NonEmptyText,
    pub scope_files: Vec<RelFilePath>,
    pub approved_at: TimestampMs,
    pub approval_rationale: NonEmptyText,
    pub expires_at: TimestampMs,
}

impl Waiver {
    /// Consumes a `WaiverRequest` and a move-only `BossApprovalProof` to mint an active `Waiver`.
    pub fn approve(request: WaiverRequest, proof: BossApprovalProof) -> Result<Self, WaiverError> {
        if !request.expires_at.is_after(proof.approved_at) {
            return Err(WaiverError::ExpiryNotAfterApproval {
                approved_at: proof.approved_at,
                expires_at: request.expires_at,
            });
        }
        Ok(Self {
            id: request.id,
            node_id: request.node_id,
            rule: request.rule,
            reason: request.reason,
            scope_files: request.scope_files,
            approved_at: proof.approved_at,
            approval_rationale: proof.rationale,
            expires_at: request.expires_at,
        })
    }

    /// Reconstructs a persisted BOSS-approved `Waiver` strictly inside crate boundary parsers.
    pub(crate) fn from_verified_toml_record(
        params: PersistedWaiverParams,
    ) -> Result<Self, WaiverError> {
        if params.scope_files.is_empty() {
            return Err(WaiverError::EmptyScopeFiles);
        }
        let proof = BossApprovalProof::from_verified_boss_record(
            params.approval_rationale,
            params.approved_at,
        );
        if !params.expires_at.is_after(proof.approved_at) {
            return Err(WaiverError::ExpiryNotAfterApproval {
                approved_at: proof.approved_at,
                expires_at: params.expires_at,
            });
        }
        Ok(Self {
            id: params.id,
            node_id: params.node_id,
            rule: params.rule,
            reason: params.reason,
            scope_files: params.scope_files,
            approved_at: proof.approved_at,
            approval_rationale: proof.rationale,
            expires_at: params.expires_at,
        })
    }

    #[must_use]
    pub fn id(&self) -> &WaiverId {
        &self.id
    }

    #[must_use]
    pub fn node_id(&self) -> &NodeId {
        &self.node_id
    }

    #[must_use]
    pub fn rule(&self) -> &NonEmptyText {
        &self.rule
    }

    #[must_use]
    pub fn reason(&self) -> &NonEmptyText {
        &self.reason
    }

    #[must_use]
    pub fn scope_files(&self) -> &[RelFilePath] {
        &self.scope_files
    }

    #[must_use]
    pub const fn approved_at(&self) -> TimestampMs {
        self.approved_at
    }

    #[must_use]
    pub fn approval_rationale(&self) -> &NonEmptyText {
        &self.approval_rationale
    }

    #[must_use]
    pub const fn expires_at(&self) -> TimestampMs {
        self.expires_at
    }

    #[must_use]
    pub const fn is_active_at(&self, now: TimestampMs) -> bool {
        !self.expires_at.is_expired_at(now)
    }

    #[must_use]
    pub fn covers_file(&self, actor: &NodeId, file: &RelFilePath, now: TimestampMs) -> bool {
        self.is_active_at(now) && &self.node_id == actor && self.scope_files.contains(file)
    }
}
