use serde::Serialize;

pub const MAX_STATUS_SUMMARY_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum NodeRuntimeState {
    Dormant,
    Working,
    Waiting,
    Crashed,
}

impl NodeRuntimeState {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "Dormant" => Some(Self::Dormant),
            "Working" => Some(Self::Working),
            "Waiting" => Some(Self::Waiting),
            "Crashed" => Some(Self::Crashed),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dormant => "Dormant",
            Self::Working => "Working",
            Self::Waiting => "Waiting",
            Self::Crashed => "Crashed",
        }
    }

    /// Whether an agent process is running for the unit.
    #[must_use]
    pub const fn is_running(self) -> bool {
        matches!(self, Self::Working | Self::Waiting)
    }
}
