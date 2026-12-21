use serde::Serialize;

pub const MAX_STATUS_SUMMARY_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum NodeRuntimeState {
    Dormant,
    Working,
    Waiting,
    /// Stopped on a question only a person at its terminal can answer.
    Blocked,
    /// Its turn ended in an error; the program still runs.
    Failed,
    Crashed,
}

/// What the program of a running unit is seen to be doing. The program says so itself, each
/// in its own way: a status report in its terminal output, an event of its app server, a
/// command it runs when a turn starts or ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProgramActivity {
    /// In a turn.
    Working,
    /// At its input line with no turn running.
    AtInput,
    Blocked,
    Failed,
}

impl ProgramActivity {
    #[must_use]
    pub const fn runtime_state(self) -> NodeRuntimeState {
        match self {
            Self::Working => NodeRuntimeState::Working,
            Self::AtInput => NodeRuntimeState::Waiting,
            Self::Blocked => NodeRuntimeState::Blocked,
            Self::Failed => NodeRuntimeState::Failed,
        }
    }
}

impl NodeRuntimeState {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "Dormant" => Some(Self::Dormant),
            "Working" => Some(Self::Working),
            "Waiting" => Some(Self::Waiting),
            "Blocked" => Some(Self::Blocked),
            "Failed" => Some(Self::Failed),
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
            Self::Blocked => "Blocked",
            Self::Failed => "Failed",
            Self::Crashed => "Crashed",
        }
    }

    /// Whether an agent process is running for the unit.
    #[must_use]
    pub const fn is_running(self) -> bool {
        matches!(
            self,
            Self::Working | Self::Waiting | Self::Blocked | Self::Failed
        )
    }
}
