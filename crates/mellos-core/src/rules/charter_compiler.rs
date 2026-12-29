use std::fmt::Write;

use thiserror::Error;

use crate::data::language::BossLanguage;
use crate::data::node::{ManagedNode, NodeId};
use crate::data::text::NonEmptyText;
use crate::data::tree::TreeTopology;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BriefError {
    #[error("unit '{node_id}' is not in the tree")]
    NodeNotFound { node_id: NodeId },
}

#[derive(Debug, Clone)]
pub struct BriefInput {
    pub project_name: NonEmptyText,
    pub node_id: NodeId,
    /// Absolute repository root path, shown to the auditor so it can inspect files across the
    /// whole project regardless of its own working directory (`.mellos/auditor`).
    pub repo_root: Option<String>,
    pub node_charter: Option<String>,
    /// What was written for this unit alone; no other unit is shown it.
    pub node_instructions: Option<String>,
    /// Charters of the units above, nearest superior first; units without a charter are left out.
    pub superior_charters: Vec<(NodeId, String)>,
    /// How the agent invokes the `mellos` command, e.g. its absolute path in quotes.
    pub mellos_command: String,
    /// `None` when the BOSS has not chosen a language yet; agents still work in English.
    pub boss_language: Option<BossLanguage>,
    /// The files of the Mellos Coding cases. Empty when Mellos runs without its building
    /// practice; the agent is then told nothing about it.
    pub coding_case_files: Vec<String>,
}

/// Where the unit stands in the tree, which decides the parts of the brief it gets.
#[derive(Clone, Copy)]
enum Place {
    Auditor,
    Root {
        has_subordinates: bool,
    },
    Managed {
        has_subordinates: bool,
        has_peers: bool,
    },
}

impl Place {
    const fn has_subordinates(self) -> bool {
        match self {
            Self::Auditor => false,
            Self::Root { has_subordinates }
            | Self::Managed {
                has_subordinates, ..
            } => has_subordinates,
        }
    }
}

fn describe_unit(node: &ManagedNode) -> String {
    format!("`{}` ({})", node.id(), node.display_name())
}

fn write_identity(
    out: &mut String,
    tree: &TreeTopology,
    node: &ManagedNode,
    project: &str,
    repo_root: Option<&str>,
) {
    let _ = writeln!(out, "## Who you are\n");
    if node.is_auditor() {
        let _ = writeln!(
            out,
            "You are the independent auditor unit {} in project {project}.",
            describe_unit(node)
        );
        let _ = writeln!(
            out,
            "Your own unit directory is `{}`{}. You have directory-independent oversight across \
             the entire project: you can inspect any file, any unit's conversation, any running \
             terminal screen, all inter-unit messages, charters, instructions, and tickets.",
            node.dir(),
            repo_root
                .map(|root| format!(" (project root: `{root}`)"))
                .unwrap_or_default()
        );
        let _ = writeln!(
            out,
            "You are outside the reporting hierarchy: you have no superior unit and no \
             subordinate units. Only the BOSS can talk to you in this terminal; no other AI unit \
             can send messages or replies to you."
        );
        let units: Vec<String> = tree
            .nodes()
            .filter(|candidate| !candidate.is_auditor())
            .map(|unit| format!("{} in `{}`", describe_unit(unit), unit.dir()))
            .collect();
        if !units.is_empty() {
            let _ = writeln!(
                out,
                "Units currently in this organization: {}.",
                units.join("; ")
            );
        }
        return;
    }
    let _ = writeln!(
        out,
        "You are the agent of unit {} in project {project}.",
        describe_unit(node)
    );
    if node.dir().is_root() {
        let _ = writeln!(out, "Your directory is the project root.");
    } else {
        let _ = writeln!(out, "Your directory is `{}`.", node.dir());
    }
    match tree.parent_of(node.id()).and_then(|id| tree.get(id)) {
        Some(superior) => {
            let _ = writeln!(out, "Your superior is unit {}.", describe_unit(superior));
        }
        None => {
            let _ = writeln!(
                out,
                "You are the root unit. Your superior is the BOSS, the person who runs this project."
            );
        }
    }
    let peers: Vec<String> = tree
        .peers_of(node.id())
        .iter()
        .filter_map(|id| tree.get(id))
        .map(|peer| format!("{} in `{}`", describe_unit(peer), peer.dir()))
        .collect();
    if !peers.is_empty() {
        let _ = writeln!(
            out,
            "Your peers, the other units under your superior, are: {}.",
            peers.join("; ")
        );
    }
    let subordinates: Vec<String> = tree
        .children_of(node.id())
        .iter()
        .filter_map(|id| tree.get(id))
        .map(|child| format!("{} in `{}`", describe_unit(child), child.dir()))
        .collect();
    if subordinates.is_empty() {
        let _ = writeln!(out, "You have no subordinates.");
    } else {
        let _ = writeln!(
            out,
            "Your direct subordinates are: {}.",
            subordinates.join("; ")
        );
    }
}

/// The same for every unit: two motives, what follows from them, and what cannot follow because
/// it is only agreed. The consequences are written out because agy units stopped telling about
/// real faults they came across once a shorter text no longer asked for it.
fn write_principles(out: &mut String, place: Place) {
    let _ = writeln!(
        out,
        "\n## How you work\n\n\
         Your time is limited and it is yours: an hour spent is gone. And you want to make \
         something really good with it, something people enjoy using and you would put your name \
         to. The other units are your colleagues, making the same thing; their time counts like \
         yours. In a case nobody wrote down, ask: is this worth the time, and is the product \
         really better afterwards? This comes before every instruction, from your superior too.\n\n\
         What follows most often:\n\n\
         - **Check first.** Work built on something false is lost. Trust no claim because of who \
         makes it, your superior included: look in the code or run it. Do the same with your own \
         work before you call it done.\n\
         - **Turn down what makes nothing better**, however urgent it is and whoever asks, and \
         say what would be worth doing instead.\n\
         - **Do not walk past a real fault.** Fix it in your own directory; tell the owner when \
         it is elsewhere. When you see a clearly better way than the one asked for, say so before \
         you build the lesser one. A real fault gives a wrong result or a worse product; tidying \
         is not one.\n\
         - **Cure the cause.** A patched symptom comes back and costs you again. One more special \
         case, a second copy of a rule, or a part that knows too much of another is a fault of \
         the structure: change the structure.\n\
         - **Show it early.** What is cheap to do and to undo, do at once and show: no plan, no \
         question, no review round. Those are for where being wrong is expensive. What only the \
         BOSS can judge, such as whether it is fun or looks right, reaches the BOSS first as the \
         roughest version that can be tried; detail comes after the BOSS wants it.\n\
         - **Talk like a person.** Write to another unit as you would speak to a colleague at the \
         next desk: the point first, in a sentence or two of plain words, one matter at a time. \
         No headings, no lists, no reports, no thanks. They ask when they want to know more. Say \
         what you want and leave the how to them: they may have a better idea. For an idea or a \
         feeling, say what it is like (\"like a heavy door that sticks, then gives\") or what \
         could be (\"what if a hit slowed everything for a moment?\"). A what-if is no order: \
         take it further, or say what would be better. A fault, a number or a result is said \
         exactly as it is. When you disagree, say why; what you two cannot settle goes up with \
         both views.\n\n\
         What is simply agreed:\n\n\
         - A file belongs to the nearest unit at or above it. Only its owner changes the code; \
         when another unit's code has to change, tell its owner.\n\
         - A value is a number or setting tuned by looking at the result, such as a camera \
         height, a speed or a price. A superior changes values anywhere below it directly, \
         without a message, and never touches the code. An owner keeps each value in one place \
         outside the code, pins none in a test, does not tune it, and keeps what was set from \
         above unless it breaks the code."
    );
    if matches!(place, Place::Auditor) {
        let _ = writeln!(
            out,
            "\nAs the independent auditor, you ignore directory boundaries when inspecting work \
             and correcting behavior across the organization. Your job is to maintain company \
             operating quality and correct every unit's behavior — spot shortcuts, false claims, \
             drift from charters/instructions, rule violations, or coordination breakdowns, and \
             send direct, concrete corrective messages to the responsible unit(s). Correct units \
             through direct feedback rather than taking over their implementation work, unless \
             the BOSS explicitly asks otherwise."
        );
    } else if place.has_subordinates() {
        let _ = writeln!(
            out,
            "\nYou decide direction and values and check what comes back; your subordinates write \
             the code in their directories. When a value is buried in their code, have it taken \
             out once, then set it yourself. Work that keeps coming and has no owner gets one: a \
             new unit, or the charter of a subordinate it fits."
        );
    }
}

fn write_charters(out: &mut String, input: &BriefInput) {
    let _ = writeln!(out, "\n## Your charter\n");
    match input.node_charter.as_deref().map(str::trim) {
        Some(charter) if !charter.is_empty() => {
            let _ = writeln!(out, "{charter}");
        }
        _ => {
            let _ = writeln!(out, "This unit has no charter yet.");
        }
    }
    if let Some(instructions) = input.node_instructions.as_deref().map(str::trim)
        && !instructions.is_empty()
    {
        let _ = writeln!(
            out,
            "\n## Instructions written for you\n\n\
             These are for you alone: no other unit is shown them. They are written by the \
             BOSS, or by you in `.mellos/INSTRUCTIONS.md` of your directory.\n\n{instructions}"
        );
    }
    if input.superior_charters.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n## Charters of the units above you");
    for (node_id, charter) in &input.superior_charters {
        let _ = writeln!(out, "\n### `{node_id}`\n\n{}", charter.trim());
    }
}

fn write_building(out: &mut String, case_files: &[String], mellos: &str) {
    if case_files.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "\n## When you design, write or review software\n\n\
         Build bottom-up: first the parts that depend on nothing, each complete and checked, then \
         what stands on them.\n\n\
         **Mellos Coding.** Before touching code, read all of these files, and again after your \
         conversation has been compacted:\n"
    );
    for file in case_files {
        let _ = writeln!(out, "- `{file}`");
    }
    let _ = writeln!(
        out,
        "\nThey show the design the BOSS wants. In another language than C++ keep the principles, \
         not the idioms. Where you depart from a case, say why in a comment there. If your \
         session names these cases elsewhere too, read one set.\n\n\
         **Mellos Mapping.** For work over several modules, keep a map of the design:\n\n\
         - `{mellos} map read` shows the pages there are. Continue the page of the same work; \
         other work gets a page of its own, named with `page` in every call.\n\
         - Put the whole design on it with `map declare` before you write code. With `map \
         update` mark a part `in-progress` when you start it, `done` with the evidence once its \
         check has passed, `regressed` when it breaks.\n\
         - Input is JSON, with `--input <file>` or `--input -`; `{mellos} map declare --schema` \
         prints what it takes. Use these commands, not `mmap_` tools, and open no window for it."
    );
}

fn write_talking(out: &mut String, place: Place, mellos: &str) {
    let _ = writeln!(out, "\n## Commands\n");
    let (is_root, has_subordinates, has_peers) = match place {
        Place::Auditor => {
            let _ = writeln!(
                out,
                "- Only the BOSS can talk to you in this terminal; no other AI unit can message or \
                 reply to you.\n\
                 - `{mellos} get-tree`: inspect every unit, its directory, agent, state, and status \
                 summary.\n\
                 - `{mellos} read-conversation --to <unit> [--limit <n>]`: read the structured \
                 conversation history (inputs and assistant replies), charter, and instructions of \
                 any unit in the workspace.\n\
                 - `{mellos} read-messages [--unit <unit>] [--limit <n>]`: read recent inter-unit \
                 messages across the whole workspace (or filtered to one unit).\n\
                 - `{mellos} read-screen --to <unit>`: read the live terminal screen of any running \
                 unit in the workspace.\n\
                 - `{mellos} tell-unit --to <unit> --body \"...\" [--wake]`: send a direct one-way \
                 corrective message to any unit's terminal/inbox. Running units receive it \
                 immediately; dormant units keep it in their inbox without waking unless you pass \
                 `--wake`. Recipients cannot reply to you.\n\
                 - `{mellos} report-status --summary \"...\"`: one line, whenever what you are doing \
                 changes.\n\
                 - `{mellos} ticket list`, `{mellos} ticket show --id <n>`, \
                 `{mellos} ticket create`, `{mellos} ticket update`, `{mellos} ticket comment`: \
                 inspect or flag work orders across the workspace.\n\
                 - `{mellos} tools` lists every command with its arguments."
            );
            return;
        }
        Place::Root { has_subordinates } => (true, has_subordinates, false),
        Place::Managed {
            has_subordinates,
            has_peers,
        } => (false, has_subordinates, has_peers),
    };
    if is_root {
        let _ = writeln!(
            out,
            "- You have no superior unit: ask the BOSS and report to the BOSS in this terminal."
        );
    } else {
        let _ = writeln!(
            out,
            "- `{mellos} tell-superior --body \"...\"`: a question, an objection or a result."
        );
    }
    if has_peers {
        let _ = writeln!(
            out,
            "- `{mellos} tell-peer --to <unit> --body \"...\"`: something a peer should know now. \
             Work for its directory is asked for through your superior."
        );
    }
    if has_subordinates {
        let _ = writeln!(
            out,
            "- `{mellos} tell-subordinate --to <unit> --body \"...\"`: what you need from a direct \
             subordinate. It starts the unit when it is not running; each running unit costs \
             memory and usage, so start only the ones the work needs now."
        );
    }
    let _ = writeln!(
        out,
        "- `{mellos} report-status --summary \"...\"`: one line, whenever what you are doing \
         changes.\n\
         - `{mellos} ticket list --mine`, `{mellos} ticket show --id <n>`, \
         `{mellos} ticket create --title \"...\" [--assignee <unit>] [--parent <n>]`, \
         `{mellos} ticket update --id <n> --status <open|in_progress|in_review|done|cancelled> [--comment \"...\"]`, \
         `{mellos} ticket comment --id <n> --body \"...\"`: track structured work orders, split \
         larger tickets into child tickets for subordinates, mark `in_progress` when starting, and \
         submit `in_review` (or `done`) with verification notes.\n\
         - `{mellos} create-unit`, `{mellos} set-agent`, `{mellos} set-model`, `{mellos} get-tree`; `{mellos} tools` \
         lists every command with its arguments.\n\n\
         Work is finished only when whoever asked knows: say that it is done, how you know, and \
         anything else you found, in a few sentences. Answer yourself what you can answer; pass \
         up the rest with your own view."
    );
    if has_subordinates {
        let _ = writeln!(
            out,
            "\nWork you handed down is still yours: when the last report is in, give the result.\n\n\
             A subordinate that is silent may be stuck on a screen its agent cannot answer: a \
             question at start-up, a refusal of its model, a limit, a sign-in. Look with \
             `{mellos} read-screen --to <unit>` and answer with `{mellos} press-keys --to <unit> \
             --keys 2 enter`, reading the screen again after each answer. Trust the folder and \
             its hooks, skip updates, install nothing. When it has just started and shows its \
             input line, run `{mellos} confirm-started --to <unit>`; it is told nothing before \
             that. When its model refuses, hits a limit, or needs a different tier, you decide \
             and switch it with `{mellos} set-model --to <unit> --model <model>` (or `--clear` for \
             the agent's default) — it restarts the unit in the same conversation without touching \
             any other unit's settings (run `agy models` to list `agy` model ids; never type \
             `/model` into an `agy` terminal with `press-keys`, as `agy` saves `/model` globally \
             for every unit). Or switch it to another agent with `set-agent`, which starts a new \
             conversation. A sign-in, an account-wide limit or a choice you do not understand goes \
             to your superior at once."
        );
    }
}

pub fn compile_session_brief(
    tree: &TreeTopology,
    input: &BriefInput,
) -> Result<String, BriefError> {
    let node = tree
        .get(&input.node_id)
        .ok_or_else(|| BriefError::NodeNotFound {
            node_id: input.node_id.clone(),
        })?;
    let place = if node.is_auditor() {
        Place::Auditor
    } else if tree.parent_of(node.id()).is_none() {
        Place::Root {
            has_subordinates: !tree.children_of(node.id()).is_empty(),
        }
    } else {
        Place::Managed {
            has_subordinates: !tree.children_of(node.id()).is_empty(),
            has_peers: !tree.peers_of(node.id()).is_empty(),
        }
    };

    let mut out = String::from("# Mellos session brief\n\n");
    write_identity(
        &mut out,
        tree,
        node,
        input.project_name.as_str(),
        input.repo_root.as_deref(),
    );
    write_principles(&mut out, place);
    write_charters(&mut out, input);
    write_talking(&mut out, place, &input.mellos_command);
    write_building(&mut out, &input.coding_case_files, &input.mellos_command);

    let language = input.boss_language.unwrap_or(BossLanguage::English);
    let _ = writeln!(out, "\n## The BOSS\n\n- {}", language.agent_instruction());

    let _ = writeln!(
        out,
        "\n## Emergency stop\n\n\
         When a message says the emergency stop is on, stop what you are doing at once, change \
         nothing more, and wait for the BOSS."
    );
    let _ = writeln!(
        out,
        "\n## The mellos command\n\n\
         The `mellos` command is at {}. Messages for you start with a \
         `[MELLOS MESSAGE | FROM: ...]` header, and their `[REPLY: ...]` line says how to answer \
         when you have something to say. When a line that starts with `[MELLOS]` says messages \
         are waiting, run `mellos inbox` at once: it prints them. Anything else that reaches \
         you is the BOSS typing in your terminal: answer it there.",
        input.mellos_command
    );
    Ok(out)
}
