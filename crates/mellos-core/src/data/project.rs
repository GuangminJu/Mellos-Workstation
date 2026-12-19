use std::num::NonZeroU16;

use serde::Serialize;

use crate::data::text::NonEmptyText;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum SchemaVersion {
    V1,
}

impl SchemaVersion {
    #[must_use]
    pub const fn parse(raw: u32) -> Option<Self> {
        match raw {
            1 => Some(Self::V1),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_u32(self) -> u32 {
        match self {
            Self::V1 => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WakePolicy {
    OnDemand,
    LruEvict,
    Queue,
    RejectWhenFull,
}

impl WakePolicy {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "on_demand" => Some(Self::OnDemand),
            "lru_evict" => Some(Self::LruEvict),
            "queue" => Some(Self::Queue),
            "reject_when_full" => Some(Self::RejectWhenFull),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OnDemand => "on_demand",
            Self::LruEvict => "lru_evict",
            Self::Queue => "queue",
            Self::RejectWhenFull => "reject_when_full",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ConcurrencyPolicy {
    pub max_active_agents: NonZeroU16,
    pub wake_policy: WakePolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectConfig {
    pub schema_version: SchemaVersion,
    pub name: NonEmptyText,
    pub concurrency: ConcurrencyPolicy,
}
