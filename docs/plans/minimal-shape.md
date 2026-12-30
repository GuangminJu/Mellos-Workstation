# Mellos Workstation: the minimal shape

The product and interface specification of Mellos Workstation. Code follows this file; when
the two disagree, one of them is changed in the same piece of work.

## What the product is

1. One agent terminal per directory unit. The BOSS (the person) talks only to the root unit.
2. Adjacent levels pass messages without the BOSS carrying them: a unit tells its direct
   superior, one of its direct subordinates, or a peer under the same superior, and Mellos
   delivers the message to that unit's agent. A superior that cannot answer a question asks its own superior. The root's
   superior is the BOSS, whom it asks in its own terminal.
3. The BOSS sees every unit at a glance: whether it is running, what it says it is doing, and
   the recent messages between units.
4. An emergency stop that tells every agent to stop.
5. A lightweight ticket board shared by the BOSS and agents: numbered tickets (`#1`, `#2`, …)
   with status (`open` / `in_progress` / `in_review` / `done` / `cancelled`), priority
   (`urgent` / `high` / `normal` / `low`), parent/child breakdown with rolled-up child
   progress, and a comment timeline. Stored in local SQLite (`mellos.db`), never in project
   Git.
6. An optional independent **auditor unit** at `<repo>/.mellos/auditor/`: outside the reporting
   hierarchy, owns no project directory, accepts no messages or ticket notices from other AI
   units (only the BOSS can talk to it), has directory-independent oversight across the whole
   project (`read-conversation`, `read-messages`, `read-screen`), and can send one-way
   corrective messages to any unit (`tell-unit [--wake]`).

Kept because the BOSS asked for them separately: interface language (with automatic outer
bidirectional translation when non-English), the background daemon with tray icon, and
right-click "open in Mellos".

Rules an agent can follow are told to it in its session brief. Mellos does not check them.

## What is removed

Thoughts (levels, categories, pulses, soft pause, watchlist, conflict rulings, War Room), legacy
work orders (rounds, structured rejection, groups, completion), waivers, directory-delete
approvals, file-ownership checks, contract / frozen / sandbox modes and allowed dependencies,
scope gate and diff gate, the build runner and error attribution, metrics and anti-demo
findings, voice (TTS, push-to-talk, watch), participation depth, git integration (worktrees,
merge, branch watcher, cold-start diff), session handoff, the topology view, the
decision timeline, the "apply pending configuration" gate, the CLI commands `mellos ide-snippet`,
`mellos attach`, and `mellos open --terminal`, and the crates `mellos-metrics` and
`mellos-voice`.

## Files on disk

`<repo>/.mellos/project.toml`

```toml
schema_version = 1
name = "GTA7"
```

`<unit dir>/.mellos/node.toml`

```toml
schema_version = 1
id = "simulation"
display_name = "Simulation"
agent = "claude"
model = "sonnet"             # optional; session-only override, never edits global CLI settings
listed_in_codex_app = true   # optional
```

`listed_in_codex_app` says whether the unit's Codex conversation is in the list the user's own
Codex app shows (the app also carries that list to the user's other devices). Left out, the
root is listed and every other unit is not.

`<unit dir>/.mellos/CHARTER.md` holds the unit's mission in free text: what it is responsible
for. The unit and every unit below it are shown it.

`<unit dir>/.mellos/INSTRUCTIONS.md` holds, in free text, what is asked of the unit itself: how
it is to go about things. No other unit is shown it. The BOSS writes it in the interface, and
the unit may write it in its own directory; a superior that wants something of a subordinate
tells it in a message.

These are all the keys there are in `project.toml` and `node.toml`. A key or section that is
not listed here is an error naming the key and the file; every unit has an agent. The
workspace configuration loader reads no other file under `.mellos`.

Three subsystem entries also live under `<unit dir>/.mellos/`:
- `codex-thread`: written and read by Codex units to record the unit's Codex thread id.
- `agy-conversation`: written and read by `agy` units to record the unit's `conversation_id`
  across directory moves or renames (falling back to `agy`'s own
  `~/.gemini/antigravity-cli/cache/last_conversations.json` when absent).
- `pages/`: design map pages maintained by `mellos map` (Mellos Mapping).

An optional independent auditor unit lives directly at `<repo>/.mellos/auditor/` (holding its
own `node.toml`, `CHARTER.md`, `INSTRUCTIONS.md`, `agy-conversation`, `codex-thread` directly
inside `.mellos/auditor/`, with no extra `node.toml` key — its directory defines its `auditor`
role). Its agent working directory is `<repo>/.mellos/auditor/` so per-directory conversation
records never collide with the root unit, while its brief grants directory-independent read
oversight over the entire repository.

A change to the configuration files on disk takes effect by itself. If the changed files do
not load, the running configuration stays and the error is shown in the tree snapshot
(`topology_error`).

### Custom agents (`%USERPROFILE%\.mellos\agents.toml`)

Custom CLI agents are registered outside the repository in `%USERPROFILE%\.mellos\agents.toml`
(or the path in `MELLOS_AGENTS_TOML`), loaded when `mellosd` starts:

```toml
schema_version = 1

[agents.my-agent]
program = "my-agent-cli"
start_args = ["--dir", "{dir}"]       # optional; `{dir}` expands to the unit's directory
continue_args = ["--continue"]        # optional; omit when resuming is unsupported
env = { FOO = "bar" }                 # optional; `MELLOS_*` keys are forbidden
```

Unknown keys are rejected, and built-in agent names (`claude`, `codex`, `agy`) are reserved.
A unit whose `node.toml` names a registered custom agent runs it via the terminal `LaunchPlan`.

### Local translation data (`%LOCALAPPDATA%\mellos\`)

Bidirectional translation keeps all state outside the repository so Git is never polluted:
- `mellos.db` (`translation_cache` table): local SQLite cache (64 MB LRU).
- `glossary.toml` (optional): user-level terminology overrides layered on top of Mellos's
  built-in default glossary.
- `translator/`: isolated working directory for the translation worker pool.

No translation files or glossaries are written under `<repo>/.mellos/`.

## The session brief

Mellos keeps the brief in its own data folder (`briefs/<workspace>/<unit>/`), outside the
project. An agent whose program takes standing instructions from files (Claude: `BRIEF.md`; agy:
`AGENTS.md` and `GEMINI.md`, alongside `.agents/hooks.json` for its hooks) reads it there, on a fresh and on a continued session alike, and
keeps it when its conversation is compacted. Any other agent (Codex, custom agents) gets the
same text as its first message. When a text on disk (`CHARTER.md`, `INSTRUCTIONS.md`) or the
unit tree changes, Mellos rewrites the brief files of the running
agents: agy reads them again at its next turn; Claude reads them only at launch, so it is told
of the change when its conversation has been compacted, by when the message about the change
may be gone. The brief says, in this order:

- **Who you are**: its unit, its directory, its superior (a unit, or the BOSS for the root),
  its peers (other units under the same superior), and its direct subordinates;
- **How you work**: one short section, the same for every unit. It starts from two motives:
  its time is limited and its own, and it wants to make something really good with it. What
  follows most often is written out, because agents stopped doing what a shorter text left
  unsaid: check first, turn down what makes nothing better, do not walk past a real fault,
  cure the cause, show it early, and talk like a person (including analogies and "what-ifs"
  when expressing an idea or feeling). What cannot follow is given as agreed: who owns a
  file, and values (numbers or settings tuned by looking at the result, such as a camera's
  height, a speed, or a price — a superior changes them anywhere below directly, without a
  message, and never touches the code; the owner keeps each in one place apart from the code).
  A unit with subordinates also gets a short paragraph on deciding direction and values,
  having buried values pulled out of code, and giving recurring work an owner;
- **Your charter, instructions, and superior charters**: its charter, the instructions written
  for it alone when there are any, and the charters of the units above it; when one of these
  changes on disk while the agent runs, by the interface or by hand, Mellos sends the agent
  the new text. A changed charter is told to its unit and every unit below; changed
  instructions are told to their unit only;
- **Commands**: how to talk (`tell-superior` for questions, objections, and results, with the
  root asking the BOSS in its terminal; `tell-peer` for what a peer should know now;
  `tell-subordinate` for plans and assignments), `report-status` (a line on what it is doing
  whenever that changes), `ticket` (`list`, `show`, `create`, `update`, `comment` for tracking
  work orders and splitting child tickets to subordinates), `create-unit`, `set-agent`,
  `set-model`, `get-tree`, and `tools`; answer what you
  can answer yourself, and pass up what you cannot with your own view attached. A unit with
  subordinates is also told how to inspect and unstick a silent subordinate with
  `read-screen`, `press-keys`, `confirm-started`, `set-model`, or `set-agent` (never typing
  `/model` into an `agy` terminal, since `agy` saves `/model` globally);
- **When you design, write or review software**: included for every unit whenever Mellos's
  building practice is installed beside the program (left out when not installed; the section
  heading scopes it to software work rather than introducing a per-unit config flag). It asks
  the unit to build bottom-up, read all Mellos Coding case files before touching code and
  again after compaction, and keep design maps with `mellos map` in the unit's `.mellos/pages/`
  for work spanning several modules. Both come with Mellos and are not installed into the
  person's own agents;
- **Language**: every unit keeps its working communication (replies, inter-unit messages, status
  reports, tickets, charters, instructions) and default internal documents in English; Mellos
  provides bidirectional translation outside the agents for the BOSS, so units do not drift out
  of English when encountering non-English text, while explicitly requested non-English
  deliverables (presentations, UI, localizations, user-facing documents) are written in the
  requested language;
- **Emergency stop**: that an emergency stop message means stop at once, change nothing more,
  and wait for the BOSS;
- **The mellos command**: the path of the `mellos` command, message envelope headers, and
  running `mellos inbox` when a `[MELLOS]` line says messages are waiting.

## Bidirectional translation

Agent working communication (conversations, inter-unit messages, status reports, tickets,
charters, instructions) and default internal repository documents remain in English (while
explicitly requested non-English deliverables such as presentations, localized UI, or
user-facing guides are written in the requested language).
`GET` / `PUT /api/v1/settings/language` (`en` | `zh-CN`) is the single switch (no separate
translation toggle): `en` turns the translation layer off completely; any non-English language
automatically enables outer bidirectional translation.

- **Graceful degradation**: if translation fails or `agy` is unavailable, the interface falls
  back to the English original with a non-blocking notice; translation never blocks the native
  terminal or saving.
- **Structured sources only**: Mellos never scrapes raw PTY bytes for translation. It
  translates structured assistant replies (for agents with structured session logs; others
  report `supported: false`), inter-unit messages, status summaries, unit charters and
  instructions, and on-demand repository Markdown files (chunked by Markdown blocks, skipping
  code blocks).
- **Cache and glossary**: translations are cached in `%LOCALAPPDATA%\mellos\mellos.db`
  (`translation_cache` table, keyed by hash of source content, direction, matched glossary
  subset, model, and prompt version; 64 MB LRU), using a built-in default glossary plus
  optional user-level `%LOCALAPPDATA%\mellos\glossary.toml`.
- **Isolated worker pool**: `mellosd` runs a resident `stream-json` two-lane worker pool — one
  high-priority interactive lane (BOSS input and charter/instructions saves) and one background
  lane (replies and documents for the currently viewed unit) — executing a stripped tool-less
  `mellos-translator` (`--model gemini-helium-low`) in `%LOCALAPPDATA%\mellos\translator\`.
  Workers communicate over plain pipes inside a Win32 Job Object (reclaimed on daemon stop),
  strip all `MELLOS_*` credentials, omit `--dangerously-skip-permissions`, are not counted as
  unit runtime state, and asynchronously clean up rotated sessions via `agy conversations clean`
  so unit conversation records are never polluted.

## HTTP, BOSS credential (`X-Mellos-Key`)

| Method and path | Body | Answer |
|---|---|---|
| `GET /api/v1/health` | | unchanged |
| `POST /api/v1/auth/ws-ticket` | | unchanged |
| `POST /api/v1/daemon/stop` | `{ "preserve_sessions"?: bool }` (optional) | `{ "stopping": true, "preserve_sessions": bool }`; when `preserve_sessions` is true (tray restart), running units stay recorded as running in SQLite so the restarted daemon automatically resumes them |
| `POST /api/v1/open` | | unchanged |
| `GET`, `PUT /api/v1/settings/language` | `{ "language": "en" \| "zh-CN" }` | `{ "language" }`; single switch for interface language and outer translation (`en` = off, non-`en` = enabled) |
| `GET /api/v1/workspaces` | | `{ "workspaces": [WorkspaceSummary] }` |
| `POST /api/v1/workspaces/open` | `{ "repo_root" }` | `{ "workspace" }`; refused when the directory has no `.mellos/project.toml` (only `mellos init --agent` makes one) |
| `GET /api/v1/workspaces/{id}/tree` | | `TreeSnapshot` |
| `POST /api/v1/workspaces/{id}/auditor` | `{ "display_name"?, "agent", "model"?, "mission"? }` | `{ "node_id" }`; creates `.mellos/auditor/` (`node.toml` + `CHARTER.md`) as the independent auditor unit |
| `PUT /api/v1/workspaces/{id}/emergency-brake` | unchanged | unchanged |
| `POST /api/v1/workspaces/{id}/nodes/create` | `{ "parent_node_id", "rel_dir", "display_name", "agent", "model"?, "mission" }` | `{ "node_id" }` |
| `POST /api/v1/workspaces/{id}/nodes/{node}/wake` | unchanged | unchanged |
| `POST /api/v1/workspaces/{id}/nodes/{node}/boss-message` | `{ "message", "clicked_path"?, "attachment_ids"? }` | `{ "delivered": bool, "pty_id": string \| null, "interrupted_wait"?: bool }` (`interrupted_wait: true` when Claude was stopped by Esc and waits for terminal input) |
| `POST /api/v1/workspaces/{id}/nodes/{node}/screenshot` | unchanged | unchanged |
| `POST /api/v1/workspaces/{id}/nodes/{node}/confirm-terminal-ready` | unchanged | unchanged |
| `PUT /api/v1/workspaces/{id}/nodes/{node}/agent` | `{ "agent" }` | `{ "node_id" }`; rewrites the unit's `node.toml` (clearing any previous agent's `model`); a running unit is restarted with the new agent in a fresh conversation |
| `PUT /api/v1/workspaces/{id}/nodes/{node}/model` | `{ "model": string \| null }` | `{ "node_id", "model": string \| null }`; rewrites the unit's `node.toml`; a running unit is restarted in the same conversation with the new model (`null` clears to default) |
| `PUT /api/v1/workspaces/{id}/nodes/{node}/codex-app-listing` | `{ "listed": bool }` | `{ "node_id" }`; rewrites the unit's `node.toml`; takes effect when the unit's agent next starts |
| `GET /api/v1/workspaces/{id}/nodes/{node}/charter` | | `{ "node_id", "charter_md": string \| null, "instructions_md": string \| null }` |
| `PUT /api/v1/workspaces/{id}/nodes/{node}/charter` | `{ "charter_md" }` | The same as the `GET`, after the unit's `CHARTER.md` was replaced. |
| `PUT /api/v1/workspaces/{id}/nodes/{node}/instructions` | `{ "instructions_md" }` | The same as the `GET`, after the unit's `INSTRUCTIONS.md` was replaced. |
| `GET /api/v1/workspaces/{id}/messages?node={node}&limit={n}` | | `{ "messages": [Message] }`, newest first; `node` limits to messages from or to that unit |
| `GET /api/v1/workspaces/{id}/tickets?status=&assignee=&parent_id=` | | `{ "tickets": [Ticket] }`; lists workspace tickets with rolled-up `child_progress` and `comment_count` |
| `POST /api/v1/workspaces/{id}/tickets` | `{ "title", "description"?, "assignee", "priority"?, "parent_id"? }` | `{ "ticket": Ticket }`; creates a numbered ticket as BOSS and notifies the assignee's inbox |
| `GET /api/v1/workspaces/{id}/tickets/{ticket}` | | `{ "ticket": Ticket, "comments": [TicketComment], "children": [Ticket] }`; accepts `tkt_...`, `12`, or `#12` |
| `PATCH /api/v1/workspaces/{id}/tickets/{ticket}` | `{ "title"?, "description"?, "status"?, "priority"?, "assignee"?, "parent_id"?, "comment"? }` | `{ "ticket": Ticket }`; atomically updates fields (and optional comment), refreshes parent progress, and notifies the assignee |
| `POST /api/v1/workspaces/{id}/tickets/{ticket}/comments` | `{ "body" }` | `{ "comment": TicketComment, "ticket": Ticket }` |
| `POST /api/v1/workspaces/{id}/translate` | `{ "direction": "to_english" \| "to_boss", "texts": [string], "priority"?: "interactive" \| "background" }` | `{ "items": [{ "source_hash": string, "translated_text": string, "cached": bool }] }` |
| `GET /api/v1/workspaces/{id}/nodes/{node}/replies?limit={n}&translate={bool}` | | `{ "node_id": string, "supported": bool, "replies": [Reply] }`; when `translate=true` and language is non-`en`, cache hits return `ready` and misses return `pending` while enqueuing background translation |
| `GET /api/v1/workspaces/{id}/docs` | | `{ "files": [{ "rel_path": string, "size_bytes": number }] }`; lists readable `.md` files in the repository, honoring `.gitignore` and skipping `.git`, `target`, `node_modules`, and `practice` |
| `POST /api/v1/workspaces/{id}/translate-document` | `{ "kind": "charter" \| "instructions" \| "file", "node_id"?: string, "rel_path"?: string, "refresh"?: bool }` | `{ "target_key": string, "source_hash": string, "original_md": string, "translated_md": string \| null, "status": "none" \| "pending" \| "ready" \| "failed", "blocks_total": number, "blocks_ready": number, "error": string \| null }`; strictly validates `rel_path` within `repo_root`, rejects binary files and files > 512 KB, caches Markdown blocks incrementally, and skips code blocks |

Every other path that existed before is gone.

```jsonc
// WorkspaceSummary
{ "id", "name", "repo_root",
  "emergency_brake_active": bool, "emergency_brake_reason": string | null }

// TreeSnapshot
{ "workspace": WorkspaceSummary,
  "nodes": [Node],
  "unmanaged_dirs": [ /* unchanged */ ],
  "topology_error": string | null }

// Node
{ "id", "parent_id": string | null, "children": [string], "rel_dir", "display_name",
  "role": "standard" | "auditor",
  "agent": string, "model": string | null, "listed_in_codex_app": bool,
  // Of a running unit: what its program says it is doing, never what the agent says.
  // Claude Code runs a Mellos command at the start and at each kind of end of a turn; the
  // Codex app server names the turns it starts and completes; agy fuses structured HTTP
  // reports from its session-only `--settings` title command (`mellos report-agy-state`) with
  // lossless OSC 7501 (`AGY_CLI_OSC7501_MESSAGES=brief`) to detect post-idle `ask_question`
  // blocking without startup auth false positives, and latches "Failed" on error turns from
  // its `Stop` hook until a new turn starts. "Working" until the program has said anything.
  // "Waiting": at its input line. "Blocked": stopped on a question for a person.
  // "Failed": its turn ended in an error and the program still runs.
  "runtime_state": "Dormant" | "Working" | "Waiting" | "Blocked" | "Failed" | "Crashed",
  "status_summary": string | null,   // the last text given to report_status
  "status_at": string | null,        // RFC 3339
  "active_pty_id": string | null, "awaiting_boss_key": bool,
  "queued_terminal_messages": number, "session_id": string | null }

// Message
{ "id", "from_node", "to_node", "direction": "up" | "down" | "across" | "audit", "body", "created_at" }

// Ticket
{ "id", "workspace_id", "number": number, "parent_id": string | null,
  "title": string, "description": string,
  "status": "open" | "in_progress" | "in_review" | "done" | "cancelled",
  "priority": "urgent" | "high" | "normal" | "low",
  "assignee": string,
  "created_by": { "kind": "boss" } | { "kind": "unit", "node_id": string },
  "created_at": string, "updated_at": string, "closed_at": string | null,
  "child_progress": { "total": number, "done": number, "in_review": number, "in_progress": number, "open": number, "cancelled": number },
  "comment_count": number }

// TicketComment
{ "id", "ticket_id", "author": { "kind": "boss" } | { "kind": "unit", "node_id": string },
  "body": string, "created_at": string }

// Reply
{ "id": string, "created_at": string, "original_text": string,
  "translated_text": string | null,
  "translation_status": "none" | "pending" | "ready" | "failed",
  "translation_error": string | null }
```

## Agent tools (`POST /api/v1/agent/tool/{name}`, agent token)

| Tool | Input | What it does |
|---|---|---|
| `inbox` | `{}` | `{ "messages": [string] }`: the messages that wait for the caller, oldest first, which are thereby taken out of its inbox. `mellos inbox` prints them as text. |
| `tell_superior` | `{ "body" }` | Sends to the caller's direct superior. Refused for the root with a message saying to ask the BOSS in the terminal. |
| `tell_subordinate` | `{ "to", "body" }` | Sends to a direct subordinate of the caller. Refused for any other unit, naming the caller's subordinates. |
| `tell_peer` | `{ "to", "body" }` | Sends to another unit under the caller's superior. Refused for any other unit, naming the caller's peers. |
| `tell_unit` | `{ "to", "body", "wake"?: bool }` | Auditor only: sends a direct one-way corrective message (`direction: "audit"`) to any other unit. Running units receive it immediately; dormant units queue it without waking unless `wake: true`. Recipients cannot reply to the auditor. |
| `read_conversation` | `{ "to", "limit"?: number }` | Auditor only: reads the structured conversation history (user inputs and final assistant replies), charter, instructions, and live status of any unit in the workspace. |
| `read_messages` | `{ "unit"?: string, "limit"?: number }` | Auditor only: reads recent inter-unit messages across the workspace (optionally filtered to one unit). |
| `read_screen` | `{ "to" }` | The text on the terminal screen of a direct subordinate (or any running unit when called by the auditor), and whether it still waits to be started. |
| `press_keys` | `{ "to", "keys": [..] }` | Presses keys in a direct subordinate's terminal: each is `enter`, `esc`, `tab`, `space`, `up`, `down`, `left`, `right`, or text to type (letters, digits, punctuation marks and spaces). It answers a screen that waits for a choice, and gives the unit's program one of its own commands when the program has stopped on something its agent cannot get past. They do not count as the BOSS typing. |
| `confirm_started` | `{ "to" }` | Says a direct subordinate is past its start-up screens; it is then told to collect what waits for it. |
| `report_status` | `{ "summary" }` | Records, in a line, what the caller is doing. `summary` is at most 200 characters. |
| `create_unit` | `{ "rel_dir", "display_name", "agent", "mission" }` | Makes a directory under the caller's own directory a unit, as the caller's direct subordinate. |
| `set_agent` | `{ "to", "agent" }` | Changes which agent runs a direct subordinate. One that is running is restarted with the new agent in a new conversation. |
| `set_model` | `{ "to", "model": string \| null }` | Overrides or clears a direct subordinate's model in its `node.toml`, restarting a running subordinate in the same conversation. |
| `get_tree` | `{}` | The tree: every unit with its superior, subordinates, agent and state. |
| `ticket_list` | `{ "status"?, "assignee"?, "parent_id"?, "mine"?, "include_closed"? }` | Lists tickets in the workspace with rolled-up child progress. |
| `ticket_show` | `{ "ticket" }` | Returns a ticket's full details, comments timeline, and direct child tickets (accepts `#12`, `12`, or `tkt_...`). |
| `ticket_create` | `{ "title", "description"?, "assignee"?, "priority"?, "parent_id"? }` | Creates a ticket for self or any subordinate in the caller's subtree (splitting under a parent ticket when `parent_id` is given) and wakes/notifies the assignee. |
| `ticket_update` | `{ "ticket", "status"?, "priority"?, "assignee"?, "title"?, "description"?, "parent_id"?, "comment"? }` | Updates a ticket owned by the caller or its subtree (optionally recording a comment atomically) and notifies the relevant unit. |
| `ticket_comment` | `{ "ticket", "body" }` | Adds a comment to a ticket and notifies the assignee when commented by another actor. |

Internal hook tools on the same endpoint (hidden CLI subcommands called by Claude Code and
`agy` session hooks / title command, not by the agent):

| Tool | Input | What it does |
|---|---|---|
| `wait_for_messages` | `{ "turn" }` | Answers when messages wait for the caller, or with nothing when a newer call waits instead. `turn` is `runs`, `ended`, `broken_off`, or `interrupted`. |
| `program_activity` | `{ "is" (or "activity"), "source"?, "conversation_id"? }` | Reports what the unit's program is doing (`working`, `at_input`, `blocked`, `interrupted`, or `failed`), updating its `runtime_state` (marking an interrupted turn and recording `.mellos/agy-conversation` when `conversation_id` is present). Called by Claude Code hooks (`mellos report-program-activity`) and `agy`'s `--settings` title command (`mellos report-agy-state`, `source: "agy_title"`). |
| `agy_hook` | `{ "event", "conversation_id"?, "termination_reason"?, "continuation_active"?, "fully_idle"? }` | Called by `agy`'s `PreInvocation` and `Stop` hooks (`mellos agy-hook pre-invocation\|stop`); records `conversation_id` to `.mellos/agy-conversation`, updates out-of-band state (latching `Failed` on `ERROR` / `MAX_TOKEN_BUDGET_EXCEEDED` and marking `USER_CANCELED` interrupted), and atomically collects deliverable inbox messages (`{ "messages": [string] }`) to inject directly into the model call or continue a turn. |
| `compaction` | `{}` | Answers `{ "brief_change": string \| null }`: tells Claude after a compaction when its brief on disk has changed since launch. |

Local unit command (does not call the daemon): `mellos map <read|view|declare|update|batch|remove> [--input <file|-> | --schema]`
runs Mellos Mapping's MCP server for one call against `<unit dir>/.mellos/pages/` (located via `MELLOS_UNIT_DIR`).

Sending a message stores it, puts it into the recipient's inbox, and publishes `MessageSent`.
The recipient's agent gets it in the existing envelope format, saying who it is from and which
tool answers it, as soon as it arrives, also while it is working: the agent takes it into the
turn it is in. Messages are given in the order they came. A recipient that is not running is
started in the background, and the sender is told when that fails. The inbox is stored: a message
leaves it when the agent has read it, so it outlives the agent and Mellos itself. When an agent
ends with messages unread, their senders are told that the messages wait until it runs again.

How a message is given depends on how the agent runs (`LaunchPlan`):

- Custom agents (in their terminal): Mellos types one fixed line into the terminal, as a paste followed by Enter, that tells the
  agent to run `mellos inbox`, which prints what waits and takes it out. What others wrote
  never passes through the terminal's input line. One such line covers every message that
  arrives before the agent collects; the next message after that gets a new line. An agent
  that may open on a choice screen gets nothing typed until its start is confirmed (a key
  typed by the BOSS, the Ready button, or `confirm_started`).
- agy (hybrid hooks and idle terminal wakeup): `agy` 1.6.4 is launched with `--add-dir`
  pointing to its private brief folder (`AGENTS.md`, `GEMINI.md`, and `.agents/hooks.json`),
  session-only `--settings` (`trustedWorkspaces` and `title` command `mellos report-agy-state`),
  `AGY_CLI_OSC7501=on`, `AGY_CLI_OSC7501_MESSAGES=brief`, and `AGY_CLI_DISABLE_AUTO_UPDATE=1`.
  While a turn runs, its `PreInvocation` and `Stop` hooks call `mellos agy-hook` to collect
  waiting messages and emergency-stop notices directly into the model invocation
  (`injectSteps` / `decision: "continue"`, capped at 3 consecutive `Stop` continuations) with
  zero terminal pasting; nothing is pasted while working or blocked. Only when `agy` is idle at
  its input line (or resting after a failed turn on a new message) and the conversation-loading
  banner above the input box (`Loading conv`) has cleared does Mellos paste the fixed short
  `mellos inbox` wakeup line. Its conversation id is kept in `<unit dir>/.mellos/agy-conversation`
  (falling back to `~/.gemini/antigravity-cli/cache/last_conversations.json`), so resumption
  survives moving or renaming the project.
- Claude Code: nothing is typed. Claude is started with hooks, given on the command line for
  that session only, that run `mellos wait-for-messages` in the background when the session
  starts, when a turn starts or ends, and after `mellos inbox`. When messages wait, the newest
  of these commands ends with the same fixed line and exit code 2, and Claude gives the line to
  the agent (`asyncRewake`), waking it when it is idle. An agent that ends its turn without
  collecting is called again, three times at most until something new comes. One that a person stopped with Esc is not
  called until a person writes in its terminal, because Claude Code has it wait for that; its
  messages stay in the inbox. A session that runs
  one of these commands is past its start-up screens. Claude Code's own inbox for other
  programs is not used: it held such messages for a person to allow when many sessions started
  at once.
- Codex: each unit has a Codex app server of its own, started by Mellos, which holds the
  conversation; the unit's terminal runs Codex attached to that server. Mellos says a message
  to the server, into the running turn or as a new turn, so nothing is typed into the terminal
  and nothing waits for a screen in it. Only the unit's own terminal and Mellos can connect to
  the server: it listens on the loopback address and asks for a token made for that launch.
  The commands the agent runs are children of the server, which therefore carries the
  `MELLOS_*` environment. The server and the terminal end together.
  Which conversation is the unit's is written in the unit's own directory
  (`.mellos/codex-thread`, the thread's id), so it stays the unit's when the project is moved
  or renamed; a starting unit resumes it with its present directory as the working directory.
  A unit without that file that has run before takes up the conversation last used in its
  directory. Mellos does not follow a conversation the BOSS opens in the unit's terminal
  (`/resume`, `/new`): messages keep going into the recorded one.
  The programs of a unit that is not listed in the Codex app keep Codex's list of conversations
  in `codex-index` under Mellos's data folder (`CODEX_SQLITE_HOME`) in place of the user's own;
  the conversation files stay where Codex keeps them. Mellos builds that list once, before the
  first such unit starts, which takes about as long as Codex needs to read every conversation
  file of the user. A conversation the app already lists stays listed when its unit is
  switched off the list: Mellos does not edit the user's own list.

The BOSS writes to a unit by typing directly in its native terminal, with everything the
agent's own input line offers; text that arrives without a Mellos header is the BOSS typing.
When a non-English language is selected, the BOSS may also write in the collapsible
native-language input bar beneath the terminal, which translates to English and sends via
`boss-message` without touching the native terminal's rendering or interaction.
Mellos never stops an agent to make room for another; how many run is left to the units. While the emergency stop is on,
messages between units are held and are delivered when it is released.

Units come back by themselves. When Mellos ends without having been asked to (an update, a
crash), the units that were running start again when it next opens the project, superiors first,
each in its conversation; one that was in a turn is told that it was cut off and goes on. Units
that were running when Mellos was asked to stop (`mellos daemon stop`, the tray) stay stopped.
`agy` 1.6.4 handles local state file contention and runs with `AGY_CLI_DISABLE_AUTO_UPDATE=1`, so
`agy` units start concurrently rather than one after another.

## Events (`/ws/events`)

`TreeUpdated`, `NodeRuntimeChanged` (carrying the Node fields that changed, including
`status_summary` and `status_at`), `MessageSent { message: Message }`,
`TicketUpdated { ticket: Ticket }`, `TicketCommentAdded { ticket_id: string, comment: TicketComment }`,
`EmergencyBrakeChanged`, `NodeReplyUpdated { node_id: string, reply: Reply }`,
`TranslationUpdated { scope: "reply" | "document", node_id: string | null, target_id: string, source_hash: string, status: "ready" | "failed", translated_text: string | null, blocks_ready: number | null, blocks_total: number | null, error: string | null }`
(for large documents exceeding the push threshold, `translated_text` may be `null` and the
interface re-fetches via `translate-document`), `Pong`. Every other event kind is gone.

## Store

SQLite (`%LOCALAPPDATA%\mellos\mellos.db`) keeps workspaces (id, name, repo root, emergency
stop), each unit's last session (what is needed to continue it, its state, and with it whether
it is to run after a restart), the messages as a history, each unit's inbox, the `tickets` and
`ticket_comments` tables (schema v8), and the
`translation_cache` table (keyed by content / direction / matched glossary subset / model /
prompt version hash, 64 MB LRU). A migration removes the tables and columns of removed features
from an existing database and keeps the workspaces.

## Interface

One window per project, each with its own taskbar button, all showing the same view. Started
without a project, the app opens a window for every project the daemon has open, or one empty
window when there is none. Closing a window does not stop agents; the tray icon reopens the
windows, offers a one-click **Restart Mellos (restore sessions)** action (stopping `mellosd`
with `preserve_sessions: true`, relaunching `mellosd` and `mellos-desktop --wait-pid <pid> --restore`
to restore every open window and running unit cleanly), and is the way to quit.

The view: the unit tree on the left, the selected unit's native terminal in the middle, and
the selected unit's inspector on the right. The left pane switches between two views — units
only (each under its superior) or every folder of the project on disk (unmanaged directories
offer a Make unit action) — and has two buttons that open every directory or close all but the
root. Each unit row shows the name of its directory, the unit's name when that differs, its
agent, its status marker (including a distinct "subordinates working" marker when an idle
or dormant unit has any descendant currently `Working`, while preserving alert markers such
as `Blocked`, `Failed`, or `Crashed`), how many messages wait in its inbox, and its status
summary.
The middle pane keeps the native terminal untouched as the primary interactive surface — with
scrollback, a scroll bar, bottom-right controls (`KeyRecord` diagnostic log copy button without
recording typed text, plus jump-to-ends buttons), clickable web addresses opening in the default
browser while dragging still selects text, and pasted images saved with their path typed in.
When language is `en`, the window has no separate input line; when language is non-English, a
collapsible native-language input bar sits beneath the terminal (translating to English and
sending via `boss-message`) without disturbing the native terminal. The right pane shows the
selected unit's status, agent selector (restarting a running unit in a fresh conversation on
change), model override, and Codex app listing toggle (`listed_in_codex_app`, shown for Codex
units) in its upper section, and tabbed views in its lower section: in English mode, **Messages**,
**Tickets** (tickets assigned to this unit or its subtree), and **Charter**; in non-English
mode, **Translations** (translated clean assistant replies for the selected unit), **Tickets**,
**Messages** (recent inter-unit messages, with local translation), **Charter** (the unit's
charter and instructions, supporting local translated view and English-persisted editing), and
**Docs** (on-demand read-only viewer for repository `.md` files with local translation and no
Git writes). The top bar holds the project's name, a **Tickets** button (with active count and
in-review highlight) opening the global two-column Ticket Board overlay (cross-unit filters,
search, hierarchical parent/child list with progress bars, ticket creation/splitting, status
transitions, and translated comment timeline), the emergency stop, and the language
selector; a bottom line shows the daemon's connection and version, the project's path, and how
many units are in each state. A control whose meaning an icon carries shows the icon alone,
with its name as the tooltip.
The quick popup window stays, gaining the collapsible native-language input bar and a
default-collapsed translated-replies drawer when language is non-English. Every text goes
through `t()` with a Chinese entry.
