use std::fmt::Write;

use serde::Serialize;
use thiserror::Error;

use crate::data::boss_profile::BossProfile;
use crate::data::node::{DirectoryMode, NodeId};
use crate::data::text::NonEmptyText;
use crate::data::tree::TreeTopology;

pub const MAX_HANDOFF_LINES: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CharterCompileError {
    #[error("target node '{node_id}' does not exist in topology")]
    NodeNotFound { node_id: NodeId },
}

#[derive(Debug, Clone)]
pub struct CharterInput {
    pub project_name: NonEmptyText,
    pub node_id: NodeId,
    pub global_standards: String,
    pub ancestor_charters: Vec<(NodeId, String)>,
    pub node_charter: String,
    pub recent_decisions: Vec<String>,
    pub handoff_summary: Option<String>,
    pub external_git_diff_summary: Option<String>,
    /// How the agent invokes the `mellos` command, e.g. its absolute path in quotes.
    pub mellos_command: String,
    pub boss: BossProfile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompiledBrief {
    pub node_id: NodeId,
    pub markdown: String,
}

fn format_mode_boundaries(mode: &DirectoryMode, has_child_units: bool) -> String {
    match mode {
        DirectoryMode::Unit {
            allowed_deps,
            public_api_globs,
        } => {
            let deps = if allowed_deps.is_empty() {
                "(none)".to_owned()
            } else {
                allowed_deps
                    .iter()
                    .map(NodeId::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let apis = if public_api_globs.is_empty() {
                "(none declared)".to_owned()
            } else {
                public_api_globs
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let standing = if has_child_units {
                "You lead child units (a manager). You own and edit the files in your \
                 directory that are not inside a child unit's directory; files inside a child \
                 unit's directory belong to that unit, so change them by giving it a work \
                 order, never by editing them yourself. You plan boundaries for your child \
                 units, delegate to them, and accept their work."
            } else {
                "You have no child units (a leaf), so you own and edit every file in your \
                 directory."
            };
            format!(
                "Mode: `unit` — {standing} Paths outside your directory are read-only. \
                 You may add child units under your own directory, and so may your direct \
                 manager. Allowed deps: {deps}. Public API globs: {apis}. \
                 NEVER import or reference any `sandbox` path."
            )
        }
        DirectoryMode::Contract {
            allowed_readers,
            approver,
            public_api_globs,
        } => {
            let readers = if allowed_readers.is_empty() {
                "(all formal nodes)".to_owned()
            } else {
                allowed_readers
                    .iter()
                    .map(NodeId::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let apis = if public_api_globs.is_empty() {
                "(entire contract directory)".to_owned()
            } else {
                public_api_globs
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!(
                "Mode: `contract` — Shared interface boundary (approver: `{}`). \
                 Allowed readers: {readers}. Public API globs: {apis}. Changes require approval and downstream sync.",
                approver.as_str()
            )
        }
        DirectoryMode::Frozen => {
            "Mode: `frozen` — Globally read-only. No agent writes permitted.".to_owned()
        }
        DirectoryMode::Sandbox { expires_at } => {
            let expiry = match expires_at {
                Some(ts) => ts.to_rfc3339(),
                None => "none".to_owned(),
            };
            format!(
                "Mode: `sandbox` — Isolated experimental workspace (expires_at: {expiry}). \
                 R/W strictly inside this sandbox only; formal nodes are forbidden from referencing this directory."
            )
        }
    }
}

fn clamp_handoff(raw: &str) -> String {
    raw.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .take(MAX_HANDOFF_LINES)
        .collect::<Vec<_>>()
        .join("\n")
}

fn append_identity_and_quality_directives(md: &mut String) {
    let _ = writeln!(md, "\n## 2. Four-Level Identity Discipline");
    let _ = writeln!(
        md,
        "- `BOSS` (L0): Direct human authority. Be 100% candid about risks, tradeoffs, and design smells. Once BOSS hears the risk and rules, execute and record the decision."
    );
    let _ = writeln!(
        md,
        "- `MANAGER:<node>` (L1): Control-plane work orders from your parent. You have the right and duty to submit a structured rejection (`violated_rule`, `alternative`, `tradeoff`) and raise a Yellow/Red thought if an order erodes generality or violates your charter."
    );
    let _ = writeln!(
        md,
        "- `PEER:<node>` (L2): Equal collaborator via work orders (CC common ancestor). No command authority."
    );
    let _ = writeln!(
        md,
        "- `SYSTEM` (L3): Objective daemon facts (cold-start git diff, boundary blocks, build attribution, Scope Gate, BOSS ruling sync)."
    );

    let _ = writeln!(
        md,
        "\n## 3. Anti-Demo, Anti-Hardcode & Anti-Generality-Erosion Directives"
    );
    let _ = writeln!(
        md,
        "- ZERO demo placeholders, fake stubs, magic-number hardcodes, or silent fallback hacks."
    );
    let _ = writeln!(
        md,
        "- If you encounter >= 2 repeated special-case patches eroding generality, ambiguous specs, or boundary pressure, IMMEDIATELY call `share_thought(level=\"yellow\"|\"red\")` with <= 140-char human prose and concrete file evidence. Never swallow rot silently."
    );
}

fn append_context_sections(md: &mut String, input: &CharterInput) {
    let standards = input.global_standards.trim();
    if !standards.is_empty() {
        let _ = writeln!(md, "\n## 4. Inherited Global Standards (`STANDARDS.md`)");
        let _ = writeln!(md, "{standards}");
    }

    if !input.ancestor_charters.is_empty() {
        let _ = writeln!(md, "\n## 5. Ancestor Charter Chain");
        for (anc_id, text) in &input.ancestor_charters {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let _ = writeln!(md, "\n### Ancestor `{anc_id}`");
                let _ = writeln!(md, "{trimmed}");
            }
        }
    }

    let own_charter = input.node_charter.trim();
    if !own_charter.is_empty() {
        let _ = writeln!(md, "\n## 6. Node Charter (`CHARTER.md`)");
        let _ = writeln!(md, "{own_charter}");
    }

    if !input.recent_decisions.is_empty() {
        let _ = writeln!(md, "\n## 7. Recent Decisions (`DECISIONS.md`)");
        for decision in &input.recent_decisions {
            let trimmed = decision.trim();
            if !trimmed.is_empty() {
                let _ = writeln!(md, "- {trimmed}");
            }
        }
    }

    if let Some(handoff) = &input.handoff_summary {
        let clamped = clamp_handoff(handoff);
        if !clamped.is_empty() {
            let _ = writeln!(
                md,
                "\n## 8. Session Handoff (`HANDOFF.md`, <= {MAX_HANDOFF_LINES} lines)"
            );
            let _ = writeln!(md, "{clamped}");
        }
    }

    if let Some(diff_summary) = &input.external_git_diff_summary {
        let trimmed = diff_summary.trim();
        if !trimmed.is_empty() {
            let _ = writeln!(md, "\n## 9. Cold-Start External Git Diff Summary");
            let _ = writeln!(md, "{trimmed}");
        }
    }

    let bin = &input.mellos_command;
    let _ = writeln!(md, "\n## 10. Talking to Mellos");
    for instruction in input.boss.agent_instructions() {
        let _ = writeln!(md, "- {instruction}");
    }
    let _ = writeln!(
        md,
        "- A thought that pauses you stays open until a unit above you or the BOSS rules on it. \
         While paused you may share thoughts, report status, request a waiver and read, but not \
         open, answer or complete work orders or change the tree."
    );
    let _ = writeln!(
        md,
        "- Files under `.mellos` (project.toml, node.toml) take effect only when the BOSS clicks \
         Apply in the main window. After editing one, say so to the BOSS and wait; until then \
         Mellos runs the configuration it had."
    );
    let _ = writeln!(
        md,
        "- Mellos messages arrive in this terminal under a `[MELLOS MESSAGE | FROM: ...]` header, \
         body quoted with `> `, ending with a `[REPLY: ...]` line saying where to answer. \
         Input without that header is the BOSS typing at the keyboard."
    );
    let _ = writeln!(
        md,
        "- Report to Mellos (thoughts, status, work orders, directories, waivers, build/test): \
         when `mellos` MCP tools are exposed in this session, call them directly via MCP; \
         otherwise run `{bin} tool <name> --json '<payload>'` (`{bin} tools` prints every tool with its payload schema)."
    );
}

/// Pure function compiling inherited standards, charters, decisions, handoff, inbox, and cold-start
/// external git diff summary into a deterministic session brief.
pub fn compile_charter_brief(
    tree: &TreeTopology,
    input: &CharterInput,
) -> Result<CompiledBrief, CharterCompileError> {
    let Some(node) = tree.get(&input.node_id) else {
        return Err(CharterCompileError::NodeNotFound {
            node_id: input.node_id.clone(),
        });
    };

    let mut md = String::new();
    let _ = writeln!(
        md,
        "# Mellos Session Brief — {} / {} (`{}`)",
        input.project_name.as_str(),
        node.display_name().as_str(),
        node.id().as_str()
    );
    let _ = writeln!(md, "\n## 1. Directory Role & Hard Boundary");
    let _ = writeln!(md, "- Directory: `{}`", node.dir());
    let _ = writeln!(
        md,
        "- {}",
        format_mode_boundaries(node.mode(), !tree.children_of(node.id()).is_empty())
    );
    if let Some(parent_id) = tree.parent_of(node.id()) {
        let _ = writeln!(md, "- Direct Manager: `{parent_id}`");
    }
    let children = tree.children_of(node.id());
    if !children.is_empty() {
        let list = children
            .iter()
            .map(NodeId::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(md, "- Managed Children: {list}");
    }

    append_identity_and_quality_directives(&mut md);
    append_context_sections(&mut md, input);

    Ok(CompiledBrief {
        node_id: input.node_id.clone(),
        markdown: md,
    })
}
