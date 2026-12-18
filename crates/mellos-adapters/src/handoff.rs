use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::text::NonEmptyText;
use mellos_core::rules::charter_compiler::MAX_HANDOFF_LINES;
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HandoffError {
    #[error("handoff summary must contain at least 1 non-empty line")]
    EmptySummary,
    #[error("handoff summary has {actual} lines, exceeding the strict <= {max} line limit")]
    TooManyLines { actual: usize, max: usize },
    #[error("failover requires a target agent different from active agent '{active}'")]
    SameAgentFailover { active: AgentKind },
    #[error("no backup agent available for node '{node_id}' after active agent '{active}' failed")]
    NoFallbackAgentAvailable { node_id: NodeId, active: AgentKind },
}

/// Valid-by-construction `<= 10`-line handoff document written to `<dir>/.mellos/HANDOFF.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HandoffDocument {
    lines: Vec<String>,
}

impl HandoffDocument {
    /// Parses user-supplied handoff lines strictly enforcing `1..=10` non-empty lines.
    pub fn from_strict_lines(raw_lines: &[String]) -> Result<Self, HandoffError> {
        let cleaned: Vec<String> = raw_lines
            .iter()
            .flat_map(|entry| entry.lines())
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(ToOwned::to_owned)
            .collect();

        if cleaned.is_empty() {
            return Err(HandoffError::EmptySummary);
        }
        if cleaned.len() > MAX_HANDOFF_LINES {
            return Err(HandoffError::TooManyLines {
                actual: cleaned.len(),
                max: MAX_HANDOFF_LINES,
            });
        }
        Ok(Self { lines: cleaned })
    }

    /// Synthesizes a guaranteed `<= 10`-line handoff from structured daemon context
    /// (for automated graceful handoff or 429/crash failover hot-swap).
    #[must_use]
    pub fn synthesize(input: &HandoffContext) -> Self {
        let mut lines = Vec::with_capacity(MAX_HANDOFF_LINES);
        lines.push(format!(
            "Node: {} | Reason: {}",
            input.node_id,
            input.reason.as_str()
        ));

        if let Some(objective) = &input.current_objective {
            lines.push(format!("Objective: {}", collapse_single_line(objective)));
        }

        for order in input.open_orders.iter().take(2) {
            lines.push(format!("Order: {}", collapse_single_line(order)));
        }

        for thought in input.active_thoughts.iter().take(2) {
            lines.push(format!("Alert: {}", collapse_single_line(thought)));
        }

        if !input.changed_files.is_empty() {
            let preview = input
                .changed_files
                .iter()
                .take(4)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let suffix = if input.changed_files.len() > 4 {
                format!(" (+{} more)", input.changed_files.len() - 4)
            } else {
                String::new()
            };
            lines.push(format!("Changed: {preview}{suffix}"));
        }

        for note in &input.extra_notes {
            if lines.len() >= MAX_HANDOFF_LINES {
                break;
            }
            let collapsed = collapse_single_line(note);
            if !collapsed.is_empty() {
                lines.push(format!("Note: {collapsed}"));
            }
        }

        lines.truncate(MAX_HANDOFF_LINES);
        Self { lines }
    }

    #[must_use]
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    #[must_use]
    pub fn to_markdown(&self) -> String {
        let mut out = self.lines.join("\n");
        out.push('\n');
        out
    }
}

fn collapse_single_line(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone)]
pub struct HandoffContext {
    pub node_id: NodeId,
    pub reason: NonEmptyText,
    pub current_objective: Option<String>,
    pub open_orders: Vec<String>,
    pub active_thoughts: Vec<String>,
    pub changed_files: Vec<String>,
    pub extra_notes: Vec<String>,
}

/// Reason triggering a failover hot-swap to a backup agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailoverTrigger {
    RateLimit429,
    QuotaExhausted,
    ProcessCrash,
    ManualBossSwitch,
}

impl FailoverTrigger {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RateLimit429 => "rate_limit_429",
            Self::QuotaExhausted => "quota_exhausted",
            Self::ProcessCrash => "process_crash",
            Self::ManualBossSwitch => "manual_boss_switch",
        }
    }
}

/// Deterministic plan for one-click failover hot-swap carrying a `<= 10`-line handoff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailoverPlan {
    pub node_id: NodeId,
    pub previous_agent: AgentKind,
    pub target_agent: AgentKind,
    pub trigger: FailoverTrigger,
    pub handoff: HandoffDocument,
}

/// Selects the next viable backup agent from `fallback_agents` (or an explicit BOSS override)
/// and produces an atomic `FailoverPlan`.
pub fn plan_failover_hotswap(
    active_agent: &AgentKind,
    fallback_agents: &[AgentKind],
    explicit_target: Option<&AgentKind>,
    trigger: FailoverTrigger,
    context: &HandoffContext,
) -> Result<FailoverPlan, HandoffError> {
    let target_agent = if let Some(chosen) = explicit_target {
        if chosen == active_agent {
            return Err(HandoffError::SameAgentFailover {
                active: active_agent.clone(),
            });
        }
        chosen.clone()
    } else {
        fallback_agents
            .iter()
            .find(|candidate| *candidate != active_agent)
            .cloned()
            .ok_or_else(|| HandoffError::NoFallbackAgentAvailable {
                node_id: context.node_id.clone(),
                active: active_agent.clone(),
            })?
    };

    Ok(FailoverPlan {
        node_id: context.node_id.clone(),
        previous_agent: active_agent.clone(),
        target_agent,
        trigger,
        handoff: HandoffDocument::synthesize(context),
    })
}
