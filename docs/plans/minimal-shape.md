# Mellos Workstation: the minimal shape

This replaces the earlier architecture and wire-protocol documents. Where they disagree with
this file, this file is right and the other text is to be deleted.

## What the product is

1. One agent terminal per directory unit. The BOSS (the person) talks only to the root unit.
2. Adjacent levels pass messages without the BOSS carrying them: a unit tells its direct
   superior, one of its direct subordinates, or a peer under the same superior, and Mellos types the message into that unit's
   terminal. A superior that cannot answer a question asks its own superior. The root's
   superior is the BOSS, whom it asks in its own terminal.
3. The BOSS sees every unit at a glance: whether it is running, what it says it is doing, and
   the recent messages between units.
4. An emergency stop that tells every agent to stop.

Kept because the BOSS asked for them separately: interface language, the
background daemon with tray icon, and right-click "open in Mellos".

Rules an agent can follow are told to it in its session brief. Mellos does not check them.

## What is removed

Thoughts (levels, categories, pulses, soft pause, watchlist, conflict rulings, War Room), work
orders (rounds, structured rejection, groups, completion), waivers, directory-delete
approvals, file-ownership checks, contract / frozen / sandbox modes and allowed dependencies,
scope gate and diff gate, the build runner and error attribution, metrics and anti-demo
findings, voice (TTS, push-to-talk, watch), participation depth, git integration (worktrees,
merge, branch watcher, cold-start diff), handoff and agent switch, the topology view, the
decision timeline, the "apply pending configuration" gate, and the crates `mellos-metrics` and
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

These are all the keys there are. A key or section that is not listed here is an error naming
the key and the file; every unit has an agent. Mellos reads no other file under `.mellos`.

A change to these files on disk takes effect by itself. If the changed files do not load, the
running configuration stays and the error is shown in the tree snapshot (`topology_error`).

## The session brief

Mellos keeps the brief in its own data folder (`briefs/<workspace>/<unit>/`), outside the
project. An agent whose program takes standing instructions from files (Claude: `BRIEF.md`; agy:
`AGENTS.md` and `GEMINI.md`) reads it there, on a fresh and on a continued session alike, and
keeps it when its conversation is compacted. Any other agent (Codex) gets the same text as its
first message. When a text on disk changes, Mellos rewrites the files of the running agents: agy
reads them again at its next turn; Claude reads them only at launch, so it is told of the change
when its conversation has been compacted, by when the message about the change may be gone. The
brief says, in this order:

- who it is: its unit, its directory, its superior (a unit, or the BOSS for the root) and its
  direct subordinates;
- how to open a matter with another unit, which it is told matters most in dealing with
  others: give the direction and the aim and keep its own method back, so that the other unit's
  view comes unshaped by its plan and the two can be checked against each other; when giving
  work, state the result and how it will be checked, and ask instead of writing the method;
- its charter, the instructions written for it alone when there are any, and the charters of
  the units above it; when one of these changes on disk while the agent runs, by the interface
  or by hand, Mellos sends the agent the new text. A changed charter is told to its unit and
  every unit below; changed instructions are told to their unit only;
- the convention on files: a file belongs to the nearest unit at or above its directory; change
  only your own files, and for anything else tell the unit that owns it through your superior
  or subordinate;
- how to talk: `tell_superior` for questions and results, `tell_subordinate` for plans and
  assignments, `tell_peer` for what a peer should know now; answer what you can answer yourself, and pass up what you cannot, with your own
  view attached; the root asks the BOSS in its terminal;
- to call `report_status`, with a line on what it is doing, when that changes;
- the BOSS profile lines (language) from `BossLanguage::agent_instruction`;
- that an emergency stop message means stop and wait for the BOSS;
- the path of the `mellos` command.

## HTTP, BOSS credential (`X-Mellos-Key`)

| Method and path | Body | Answer |
|---|---|---|
| `GET /api/v1/health` | | unchanged |
| `POST /api/v1/auth/ws-ticket` | | unchanged |
| `POST /api/v1/daemon/stop` | | unchanged |
| `POST /api/v1/open` | | unchanged |
| `GET`, `PUT /api/v1/settings/language` | | unchanged |
| `GET /api/v1/workspaces` | | `{ "workspaces": [WorkspaceSummary] }` |
| `POST /api/v1/workspaces/open` | `{ "repo_root" }` | `{ "workspace" }`; refused when the directory has no `.mellos/project.toml` (only `mellos init --agent` makes one) |
| `GET /api/v1/workspaces/{id}/tree` | | `TreeSnapshot` |
| `PUT /api/v1/workspaces/{id}/emergency-brake` | unchanged | unchanged |
| `POST /api/v1/workspaces/{id}/nodes/create` | `{ "parent_node_id", "rel_dir", "display_name", "agent", "mission" }` | `{ "node_id" }` |
| `POST /api/v1/workspaces/{id}/nodes/{node}/wake` | unchanged | unchanged |
| `POST /api/v1/workspaces/{id}/nodes/{node}/boss-message` | unchanged | unchanged |
| `POST /api/v1/workspaces/{id}/nodes/{node}/screenshot` | unchanged | unchanged |
| `POST /api/v1/workspaces/{id}/nodes/{node}/confirm-terminal-ready` | unchanged | unchanged |
| `PUT /api/v1/workspaces/{id}/nodes/{node}/agent` | `{ "agent" }` | `{ "node_id" }`; rewrites the unit's `node.toml`; a running unit is restarted with the new agent in a fresh conversation |
| `PUT /api/v1/workspaces/{id}/nodes/{node}/codex-app-listing` | `{ "listed": bool }` | `{ "node_id" }`; rewrites the unit's `node.toml`; takes effect when the unit's agent next starts |
| `GET /api/v1/workspaces/{id}/nodes/{node}/charter` | | `{ "node_id", "charter_md": string \| null, "instructions_md": string \| null }` |
| `PUT /api/v1/workspaces/{id}/nodes/{node}/charter` | `{ "charter_md" }` | The same as the `GET`, after the unit's `CHARTER.md` was replaced. |
| `PUT /api/v1/workspaces/{id}/nodes/{node}/instructions` | `{ "instructions_md" }` | The same as the `GET`, after the unit's `INSTRUCTIONS.md` was replaced. |
| `GET /api/v1/workspaces/{id}/messages?node={node}&limit={n}` | | `{ "messages": [Message] }`, newest first; `node` limits to messages from or to that unit |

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
  "agent": string | null, "listed_in_codex_app": bool,
  // Of a running unit: what its program says it is doing, never what the agent says.
  // Claude Code runs a Mellos command at the start and at each kind of end of a turn; the
  // Codex app server names the turns it starts and completes; agy reports its state in its
  // terminal output (OSC 7501). "Working" until the program has said anything.
  // "Waiting": at its input line. "Blocked": stopped on a question for a person.
  // "Failed": its turn ended in an error and the program still runs.
  "runtime_state": "Dormant" | "Working" | "Waiting" | "Blocked" | "Failed" | "Crashed",
  "status_summary": string | null,   // the last text given to report_status
  "status_at": string | null,        // RFC 3339
  "active_pty_id": string | null, "awaiting_boss_key": bool,
  "queued_terminal_messages": number, "session_id": string | null }

// Message
{ "id", "from_node", "to_node", "direction": "up" | "down", "body", "created_at" }
```

## Agent tools (`POST /api/v1/agent/tool/{name}`, agent token)

| Tool | Input | What it does |
|---|---|---|
| `inbox` | `{}` | `{ "messages": [string] }`: the messages that wait for the caller, oldest first, which are thereby taken out of its inbox. `mellos inbox` prints them as text. |
| `tell_superior` | `{ "body" }` | Sends to the caller's direct superior. Refused for the root with a message saying to ask the BOSS in the terminal. |
| `tell_subordinate` | `{ "to", "body" }` | Sends to a direct subordinate of the caller. Refused for any other unit, naming the caller's subordinates. |
| `tell_peer` | `{ "to", "body" }` | Sends to another unit under the caller's superior. Refused for any other unit, naming the caller's peers. |
| `read_screen` | `{ "to" }` | The text on the terminal screen of a direct subordinate, and whether it still waits to be started. |
| `press_keys` | `{ "to", "keys": [..] }` | Presses keys in a direct subordinate's terminal: each is `enter`, `esc`, `tab`, `space`, `up`, `down`, `left`, `right`, or text to type (letters, digits, punctuation marks and spaces). It answers a screen that waits for a choice, and gives the unit's program one of its own commands when the program has stopped on something its agent cannot get past. They do not count as the BOSS typing. |
| `confirm_started` | `{ "to" }` | Says a direct subordinate is past its start-up screens; it is then told to collect what waits for it. |
| `report_status` | `{ "summary" }` | Records, in a line, what the caller is doing. `summary` is at most 200 characters. |
| `create_unit` | `{ "rel_dir", "display_name", "agent", "mission" }` | Makes a directory under the caller's own directory a unit, as the caller's direct subordinate. |
| `set_agent` | `{ "to", "agent" }` | Changes which agent runs a direct subordinate. One that is running is restarted with the new agent in a new conversation. |
| `claude_inbox` | `{ "socket", "token" }` | Says where the calling Claude Code session takes messages. Called by the session's start hook, not by the agent. |
| `get_tree` | `{}` | The tree: every unit with its superior, subordinates, agent and state. |

Sending a message stores it, publishes `MessageSent`, and gives it to the recipient's agent in
the existing envelope format, saying who it is from and which tool answers it. A recipient
that is not running is woken first. A message is given as soon as it arrives, also while the
recipient is working: the agent takes it into the turn it is in. Messages are given in the
order they came.

How a message is given depends on how the agent runs (`LaunchPlan`):

- In its terminal (Claude, agy, custom agents): the message waits in the agent's inbox, and
  Mellos types one fixed line into the terminal, as a paste followed by Enter, that tells the
  agent to run `mellos inbox`, which prints what waits and takes it out. What others wrote
  never passes through the terminal's input line. One such line covers every message that
  arrives before the agent collects; the next message after that gets a new line. An agent
  that may open on a choice screen gets nothing typed until its start is confirmed (a key
  typed by the BOSS, the Ready button, or `confirm_started`). Messages an agent never
  collected go back to their senders when its terminal ends.
- Claude Code, once its session has reported its inbox: the same fixed line is put into that
  inbox and nothing is typed. Claude is started with a `SessionStart` hook, given on the
  command line for that session only, that runs `mellos report-claude-inbox`; this passes the
  name and token of the session's inbox pipe (Claude Code's cross-session messaging) to the
  agent tool `claude_inbox`, which takes only a pipe named the way Claude names them. A
  session that reports its inbox is thereby past its start-up screens. When the inbox no
  longer takes the line, the line is typed as above until the session reports again.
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

The BOSS writes to a unit by typing in its terminal, with everything the agent's own input
line offers. Text that arrives without a Mellos header is the BOSS typing.
Mellos never stops an agent to make room for another; how many run is left to the units. While the emergency stop is on,
messages between units are held and are delivered when it is released.

## Events (`/ws/events`)

`TreeUpdated`, `NodeRuntimeChanged` (carrying the Node fields that changed, including
`status_summary` and `status_at`), `MessageSent { message: Message }`,
`EmergencyBrakeChanged`, `Pong`. Every other event kind is gone.

## Store

SQLite keeps workspaces (id, name, repo root, emergency stop), each unit's
last session (what is needed to continue it and to show its state after a restart), and
messages. A migration removes the tables and columns of removed features from an existing
database and keeps the workspaces.

## Interface

One window per project, each with its own taskbar button, all showing the same view. Started
without a project, the app opens a window for every project the daemon has open, or one empty
window when there is none. Closing a window does not stop agents; the tray icon reopens the
windows and is the way to quit.

The view: the unit tree on the left, the selected unit's terminal in the middle, and on the
right the selected unit's status, its recent messages, and its two texts, the charter and the
instructions, each labelled with who is shown it; the BOSS can rewrite both there. The tree shows for each unit the name of its directory, the unit's name when
that differs, its agent, whether it is running, how many messages wait in its inbox, and its
status summary; two buttons open every directory or close all but the root. The terminal
keeps a scrollback with a scroll bar and two buttons that jump to its ends. The top bar holds
the project's name, the emergency stop, and the language selector; a bottom line shows
the daemon's connection and version, the project's path, and how many units are in each
state. A control whose meaning an icon carries shows the icon alone, with its name as the
tooltip. The window has no input
line of its own: the BOSS types in the terminal, and an image pasted there is saved and its
path is typed in.
The quick popup window stays. Every text goes through `t()` with a Chinese entry.
