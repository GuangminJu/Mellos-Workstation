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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectConfig {
    pub schema_version: SchemaVersion,
    pub name: NonEmptyText,
}
