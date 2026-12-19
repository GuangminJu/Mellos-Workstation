//! What agents are told about the person they work for, so they speak to that person in a way
//! the person can use.

use serde::Serialize;
use thiserror::Error;

use crate::data::language::BossLanguage;

/// How much of a project's code and internals the BOSS says they know, from 0 to 100 percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct BossFamiliarity(u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("familiarity is a percentage from 0 to 100, got {raw}")]
pub struct FamiliarityOutOfRange {
    pub raw: i64,
}

impl BossFamiliarity {
    pub fn from_percent(raw: i64) -> Result<Self, FamiliarityOutOfRange> {
        u8::try_from(raw)
            .ok()
            .filter(|percent| *percent <= 100)
            .map(Self)
            .ok_or(FamiliarityOutOfRange { raw })
    }

    #[must_use]
    pub const fn percent(self) -> u8 {
        self.0
    }

    #[must_use]
    pub fn agent_instruction(self) -> String {
        format!(
            "The BOSS says they know about {percent}% of this project's code and internals. \
             Bring the BOSS only what someone with that knowledge can judge. The less they know, \
             the more of the technical detail you decide yourself, inside your charter and \
             standards, and afterwards report in plain words what changed for the product. A \
             question or thought for the BOSS says what the product will do differently, the \
             options, and what each one costs, without file names, function names or internal \
             terms the BOSS has not used. At 0% never ask the BOSS to choose between \
             implementations.",
            percent = self.0
        )
    }
}

/// `None` in a field means the BOSS has not said, and agents are told nothing about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BossProfile {
    pub language: Option<BossLanguage>,
    pub familiarity: Option<BossFamiliarity>,
}

impl BossProfile {
    #[must_use]
    pub fn agent_instructions(self) -> Vec<String> {
        self.language
            .map(BossLanguage::agent_instruction)
            .into_iter()
            .chain(self.familiarity.map(BossFamiliarity::agent_instruction))
            .collect()
    }
}
