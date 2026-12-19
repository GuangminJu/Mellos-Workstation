# Mellos Workstation Wire Protocol & Control Plane Specification (v1.0)

> **Status**: Frozen v1.0 Single Source of Truth (Synchronized with Route A Implementation)  
> **Scope**: Authoritative wire contract shared by `mellos-daemon` (`mellosd`), `mellos-cli` (`mellos`), `mellos-core`, `mellos-store`, `apps/desktop` (React/TS + Tauri v2 thin shell), and all agent adapters.  
> **Companion Spec**: [2026-12-19-mellos-workstation-architecture.md](2026-12-19-mellos-workstation-architecture.md)

---

## 1. Transport, Discovery & Security Baseline

### 1.1 Binding & Runtime Discovery
- `mellosd` MUST bind strictly to **`127.0.0.1`** (never `0.0.0.0` or non-loopback interfaces). Default port: `47890` (configurable via `MELLOS_PORT` or automatic fallback to an ephemeral loopback port if occupied).
- On startup, `mellosd` atomically writes runtime discovery metadata to `%LOCALAPPDATA%\mellos\daemon.json`:
  ```json
  {
    "protocol_version": "1.0",
    "daemon_version": "0.1.0",
    "host": "127.0.0.1",
    "port": 47890,
    "pid": 12345,
    "started_at": "2026-12-19T03:00:00Z"
  }
  ```
- Base URLs:
  - HTTP REST: `http://127.0.0.1:<port>/api/v1`
  - Events WebSocket: `ws://127.0.0.1:<port>/ws/events`
  - PTY Binary WebSocket: `ws://127.0.0.1:<port>/ws/pty/:pty_id` (connected **directly** from `xterm.js`; NEVER proxied through Tauri IPC).

### 1.2 Authentication & Channel Isolation
Two strictly separated credentials isolate browser/UI management routes from managed agent tool calls (and prevent browser CSRF or accidental cross-channel misuse; note that local processes running under the same OS user without OS-level container/sandbox isolation share user file permissions, so write isolation relies on per-node worktrees / agent native sandboxes + the non-bypassable Scope Gate):

| Channel | Credential | Delivery | Allowed Routes |
| :--- | :--- | :--- | :--- |
| **BOSS / Desktop UI / Management CLI** | Per-user 256-bit random `daemon.key` stored at `%LOCALAPPDATA%\mellos\daemon.key` (current-user-only Windows ACL; never logged) | HTTP header `X-Mellos-Key: <key>` (native WS clients may also send `X-Mellos-Key`; WebView/browser WS clients exchange `X-Mellos-Key` for a single-use 30-second ticket via `POST /api/v1/auth/ws-ticket` and pass `?ticket=<ticket>`) | All `/api/v1/*` management routes (excluding `/api/v1/agent/*`), `/ws/events`, `/ws/pty/:pty_id` |
| **Managed Agent Process** | Per-process 256-bit random `MELLOS_TOKEN` (`SessionToken`) injected in ConPTY env and bound in memory to `(workspace_id, branch, node_id, launch_id)` | HTTP header `Authorization: Bearer <MELLOS_TOKEN>` | **ONLY** `/api/v1/agent/tool/:name` |
| **Unauthenticated Liveness** | None | None | **ONLY** `GET /api/v1/health` (returns version & liveness only, zero sensitive state) |

- Agent `MELLOS_TOKEN` MUST return `403 Forbidden` on any BOSS/UI route.
- `X-Mellos-Key` MUST return `403 Forbidden` on `/api/v1/agent/*` routes (agents cannot bypass token binding).

### 1.3 Origin Whitelist (DNS Rebinding & CSRF Defense)
- Requests without an `Origin` header (native CLI, Rust tests, Tauri Rust shell) are permitted when authenticated.
- Requests **with** an `Origin` header MUST match the strict whitelist, otherwise `mellosd` returns `403 Forbidden` (`FORBIDDEN_ORIGIN`):
  - `tauri://localhost`
  - `https://tauri.localhost`
  - `http://tauri.localhost`
  - `http://localhost:<dev_port>` / `http://127.0.0.1:<dev_port>` (loopback dev server ports only, e.g. Vite `1420` / `5173`)
- CORS `Access-Control-Allow-Origin` echoes ONLY the validated whitelisted origin (never `*`).

### 1.4 Encoding & Common Conventions
- **JSON Field Casing**: `snake_case` on all object properties.
- **Timestamps**: RFC 3339 UTC strings (`"2026-12-19T03:15:00Z"`).
- **Paths**: Normalized POSIX relative paths using `/` (no leading `/`, no `..`, no `.git` or `.mellos` traversal).
- **`:node` URL Path Segment Encoding**:
  - Canonical `NodeId` values are lowercase POSIX paths like `"root"`, `"source"`, `"source/game-core"`.
  - In URL path parameters (`:node`), clients MUST apply `encodeURIComponent(node_id)` so `/` becomes `%2F` (e.g., `source%2Fgame-core`).
  - If a legacy/custom workspace root uses `"."` as its `NodeId`, clients MUST transmit the reserved path segment `"~root"` in `:node` to avoid RFC 3986 / WHATWG URL dot-segment collapse.
- **Quick Popup Launch URL (Desktop Shell)**:
  - `index.html?mode=popup&workspace=<workspace_id>&node=<encodeURIComponent(node_id)>&clicked_path=<optional_rel_path>`

### 1.5 Uniform Error Envelope
Every non-2xx HTTP response returns:
```json
{
  "error": {
    "code": "SCOPE_GATE_FAILED",
    "message": "Node 'source/game-core' modified files outside its owned subtree.",
    "details": {
      "violating_paths": ["Source/Rendering/Shader.cpp"]
    }
  }
}
```

Canonical error codes:
`UNAUTHORIZED`, `FORBIDDEN_ORIGIN`, `WORKSPACE_NOT_FOUND`, `NODE_NOT_FOUND`, `THOUGHT_NOT_FOUND`, `ORDER_NOT_FOUND`, `APPROVAL_NOT_FOUND`, `WAIVER_NOT_FOUND`, `PTY_NOT_FOUND`, `INVALID_REQUEST`, `TOPOLOGY_VALIDATION_FAILED`, `INVALID_NODE_MODE`, `SOFT_PAUSED`, `EMERGENCY_BRAKE_ACTIVE`, `CONCURRENCY_CAP_REACHED`, `SANDBOX_ISOLATION_VIOLATION`, `SCOPE_GATE_FAILED`, `REJECTION_INCOMPLETE`, `APPROVAL_REQUIRED`, `AGENT_UNAVAILABLE`, `BRANCH_MISMATCH`, `BUILD_IN_PROGRESS`, `INTERNAL_ERROR`.

---

## 2. Shared Domain DTO Schemas (TypeScript / Rust Boundary Reference)

```ts
export type WorkspaceId = string;        // deterministic hash slug of canonical RepoRoot
export type NodeId = string;             // e.g. "root", "source", "source/game-core"
export type ThoughtId = string;          // e.g. "tht_01..."
export type WorkOrderId = string;        // e.g. "ord_01..."
export type OrderGroupId = string;       // e.g. "grp_01..."
export type WaiverId = string;           // e.g. "wvr_01..."
export type ApprovalId = string;         // e.g. "apr_01..."
export type PtyId = string;              // e.g. "pty_01..."
export type BuildRunId = string;         // e.g. "bld_01..."
export type AttachmentId = string;       // e.g. "att_01..."
export type IsoTimestamp = string;       // RFC 3339 UTC

export type AgentKind = "agy" | "codex" | "claude" | "generic" | string;
export type GitMode = "inherit" | "single_worktree" | "per_node_worktree";
export type BoundaryLevel = "strict" | "guarded" | "audited";
export type ParticipationMode = "co_create" | "lead" | "focus";
export type WakePolicy = "on_demand" | "lru_evict" | "queue" | "reject_when_full";
export type PulseColor = "green" | "yellow" | "red";

/** Orthogonal runtime state of a node's agent session (never merged with PulseColor or GateState). */
export type NodeRuntimeState =
  | "Dormant"
  | "Working"
  | "NeedsApproval"
  | "PausedForBoss"
  | "Crashed";

/** Orthogonal write-gating state of a node. */
export type NodeGateState =
  | { kind: "open" }
  | { kind: "soft_paused"; thought_id: ThoughtId; reason: string }
  | { kind: "emergency_brake"; reason: string | null };

/** Valid-by-construction directory mode union (serde tag = "mode"). */
export type DirectoryModeConfig =
  // An ordinary unit. It is a manager while `children` is non-empty and a leaf otherwise;
  // that standing is derived from the tree and never stored or sent.
  | { mode: "unit"; allowed_deps: NodeId[]; public_api_globs: string[] }
  | {
      mode: "contract";
      allowed_readers: NodeId[];
      approver: "parent" | "boss";
      public_api_globs: string[];
    }
  | { mode: "frozen" }
  | { mode: "sandbox"; expires_at: IsoTimestamp | null };

export type DirectoryModeName = DirectoryModeConfig["mode"];

export type BossTrigger =
  | "direct_terminal"
  | "brief_card"
  | "conflict_ruling"
  | "voice_command"
  | "triage_approval"
  | "right_click_open";

export type SystemEventKind =
  | "cold_start_git_diff"
  | "boundary_block"
  | "build_failure"
  | "scope_gate_result"
  | "waiver_expired"
  | "boss_override_cc"
  | "branch_switched"
  | "emergency_brake"
  | "handoff_initiated"
  | "session_brief"
  | "session_resumed";

export type SenderIdentity =
  | { role: "boss"; trigger: BossTrigger; clicked_path: string | null }
  | { role: "manager"; node_id: NodeId }
  | { role: "peer"; node_id: NodeId }
  | { role: "system"; event_kind: SystemEventKind };

export type ThoughtLevel = "note" | "yellow" | "red";

export type ThoughtCategory =
  | "generality_erosion"
  | "hardcode_or_demo_risk"
  | "boundary_leak"
  | "design_tradeoff"
  | "ambiguous_requirement"
  | "dependency_conflict"
  | "progress_note";

export type ThoughtStatus = "open" | "watchlist" | "resolved";

export interface ThoughtOptionDto {
  id: string;
  label: string;
  tradeoff: string;
}

export interface ConflictContextDto {
  parent_node_id: NodeId;
  parent_display_name: string;
  work_order_id: WorkOrderId;
  work_order_title: string;
  parent_intent: string;
  parent_acceptance_criteria: string[];
  child_reason: string;
}

export interface ThoughtDto {
  id: ThoughtId;
  workspace_id: WorkspaceId;
  branch: string;
  node_id: NodeId;
  node_display_name: string;
  level: ThoughtLevel;
  category: ThoughtCategory;
  status: ThoughtStatus;
  summary: string;
  evidence: string[];
  options: ThoughtOptionDto[];
  conflict_context: ConflictContextDto | null;
  boss_reply: string | null;
  resolution: string | null;
  created_at: IsoTimestamp;
  updated_at: IsoTimestamp;
}

export type OrderState =
  | "open"
  | "accepted"
  | "countered"
  | "rejected"
  | "escalated"
  | "superseded_by_boss"
  | "completed"
  | "withdrawn";

export interface RejectionPayloadDto {
  violated_rule: string;  // non-empty
  alternative: string;    // non-empty
  tradeoff: string;       // non-empty
}

export interface WorkOrderDto {
  id: WorkOrderId;
  workspace_id: WorkspaceId;
  branch: string;
  group_id: OrderGroupId | null;
  from_node: NodeId;
  to_node: NodeId;
  sender_identity: SenderIdentity;
  title: string;
  intent: string;
  acceptance_criteria: string[];
  state: OrderState;
  round: number;
  max_rounds: number;
  rejection: RejectionPayloadDto | null;
  completion_summary: string | null;
  verification_notes: string | null;
  created_at: IsoTimestamp;
  updated_at: IsoTimestamp;
}

export interface WaiverDto {
  id: WaiverId;
  workspace_id: WorkspaceId;
  node_id: NodeId;
  rule: string;
  reason: string;
  scope_files: string[];
  status: "pending_boss" | "approved" | "rejected" | "expired";
  expires_at: IsoTimestamp;
  approved_by_boss_at: IsoTimestamp | null;
  created_at: IsoTimestamp;
}

export interface DirectoryDeleteApprovalDto {
  id: ApprovalId;
  workspace_id: WorkspaceId;
  requested_by_node: NodeId;
  target_rel_path: string;
  target_node_id: NodeId | null;
  is_non_empty: boolean;
  is_managed: boolean;
  file_count: number;
  reason: string;
  status: "pending_boss" | "approved" | "rejected";
  decided_at: IsoTimestamp | null;
  created_at: IsoTimestamp;
}

export interface TreeNodeDto {
  id: NodeId;
  parent_id: NodeId | null;
  rel_dir: string;                       // "" for workspace root, e.g. "Source/GameCore"
  display_name: string;
  mode_config: DirectoryModeConfig;
  agent: AgentKind | null;               // null for Frozen and agentless Contract/Sandbox nodes
  fallback_agents: AgentKind[];
  git_mode: GitMode;
  effective_git_mode: "single_worktree" | "per_node_worktree";
  boundary_level: BoundaryLevel;
  watch_voice: boolean;
  runtime_state: NodeRuntimeState;
  gate_state: NodeGateState;
  own_pulse: PulseColor;
  effective_pulse: PulseColor;           // includes bubbled worst pulse from descendants
  bubbled_red_count: number;
  bubbled_yellow_count: number;
  unread_thoughts: number;
  active_pty_id: PtyId | null;
  awaiting_boss_key: boolean;
  queued_terminal_messages: number;
  session_id: string | null;
  last_seen_commit: string | null;
  has_handoff: boolean;
  children: NodeId[];
}

export interface UnmanagedDirDto {
  rel_dir: string;
  owner_node_id: NodeId;
}

export interface DependencyEdgeDto {
  from_node: NodeId;
  to_node: NodeId;
  declared: boolean;
  illegal: boolean;
  reason: string | null;
  active_order_count: number;
}

export interface AntiDemoFindingDto {
  severity: "info" | "warning" | "error";
  category:
    | "hardcode_branch"
    | "demo_placeholder"
    | "generality_erosion"
    | "invariant_leak"
    | "other";
  rel_path: string;
  line: number | null;
  summary: string;
  reviewer_agent: AgentKind;
}

export interface WorkspaceSummaryDto {
  id: WorkspaceId;
  name: string;
  repo_root: string;
  branch: string;
  participation_mode: ParticipationMode;
  emergency_brake_active: boolean;
  emergency_brake_reason: string | null;
  max_active_agents: number;
  wake_policy: WakePolicy;
  active_agent_count: number;
  pending_boss_decisions: number;
  voice_config: VoiceConfigDto;
}

export interface VoiceConfigDto {
  enabled: boolean;
  announce_policy: "muted" | "red_only" | "red_and_watched" | "studio_all";
  tts_provider: "winrt" | "http";
  tts_http: {
    endpoint_url: string;
    voice_id: string | null;
    api_key_env: string | null;
  } | null;
  asr_provider: "none" | "http";
  asr_http: {
    endpoint_url: string;
    model: string | null;
    api_key_env: string | null;
  } | null;
  ptt_hotkey: string; // e.g. "Alt+Space"; also compatible with Windows Win+H
}

export interface AttributedDiagnosticDto {
  file_path: string;
  line: number | null;
  column: number | null;
  severity: "error" | "warning";
  message: string;
  owner_node_id: NodeId | null;
  attribution: "self_error" | "cross_node_breakage" | "contract_breakage" | "unmanaged_path";
}

export interface TimelineEntryDto {
  id: string;
  workspace_id: WorkspaceId;
  branch: string;
  node_id: NodeId;
  kind: "thought_raised" | "boss_ruling" | "conflict_ruled" | "waiver_decided" | "directory_approval" | "order_completed" | "commit_landed";
  summary: string;
  thought_id: ThoughtId | null;
  work_order_id: WorkOrderId | null;
  group_id: OrderGroupId | null;
  waiver_id: WaiverId | null;
  commit_hash: string | null;
  actor: SenderIdentity;
  created_at: IsoTimestamp;
}
```

---

## 3. HTTP REST API Specification (`/api/v1`)

### 3.1 Health & WebSocket Auth Ticket

#### `GET /api/v1/health` *(Unauthenticated)*
- **Response `200`**:
  ```json
  { "status": "ok", "protocol_version": "1.0", "daemon_version": "0.1.0" }
  ```

#### `POST /api/v1/auth/ws-ticket` *(Header: `X-Mellos-Key`)*
Issues a single-use, 30-second opaque ticket for browser/WebView WebSocket connections (`/ws/events`, `/ws/pty/:pty_id`) so `daemon.key` is never placed in URL query strings.
- **Request**: `{}` (empty JSON object)
- **Response `200`**:
  ```json
  { "ticket": "wst_9f8a...", "expires_at": "2026-12-19T03:00:30Z" }
  ```

#### `POST /api/v1/daemon/stop` *(Header: `X-Mellos-Key`)*
Stops `mellosd`: every agent session is ended and the process exits, which releases the workspace directories. The response is sent before shutdown begins.
- **Request**: `{}` (empty JSON object)
- **Response `200`**:
  ```json
  { "stopping": true }
  ```

---

### 3.2 Workspaces & Tree Topology *(Header: `X-Mellos-Key`)*

#### `GET /api/v1/workspaces`
Lists all registered/open workspaces managed by `mellosd`.
- **Response `200`**:
  ```json
  { "workspaces": [ /* WorkspaceSummaryDto[] */ ] }
  ```

#### `POST /api/v1/workspaces/open`
Registers and opens a repository root (initializing minimal `.mellos/project.toml` and root `node.toml` if `initialize_if_missing: true`), starts `.git/HEAD` branch watcher and FS watcher, and restores SQLite WAL state for `(workspace_id, current_branch)`.
- **Request**:
  ```json
  {
    "repo_root": "C:/Projects/AGame",
    "initialize_if_missing": false,
    "default_agent": "agy"
  }
  ```
- **Response `200`**:
  ```json
  {
    "workspace": { /* WorkspaceSummaryDto */ },
    "initialized": false
  }
  ```

#### `GET /api/v1/workspaces/:id/tree`
Returns the validated `TreeTopology` snapshot, live pulse states, bubbled counts, unmanaged folder entries (for right-click designation), dependency edges (for Global Topology Map), and `disk_config_pending` (non-null when on-disk `.mellos/` files changed and await explicit BOSS Apply via `POST /reload`).
- **Response `200`**:
  ```json
  {
    "workspace": { /* WorkspaceSummaryDto */ },
    "root_node_id": "root",
    "nodes": [ /* TreeNodeDto[] */ ],
    "unmanaged_dirs": [ /* UnmanagedDirDto[] */ ],
    "dependency_edges": [ /* DependencyEdgeDto[] */ ],
    "topology_error": null,
    "disk_config_pending": null
  }
  ```

#### `POST /api/v1/workspaces/:id/nodes/mode`
BOSS right-click designation of any folder in the tree as `manager`, `leaf`, `contract`, `frozen`, or `sandbox` (replaces heavy brownfield auto-scan wizard). Runs transactional `Verify -> Prepare -> Commit` before persisting `<dir>/.mellos/node.toml`.
- **Request**:
  ```json
  {
    "rel_dir": "Source/Experiments",
    "display_name": "Experiments",
    "mode_config": { "mode": "sandbox", "expires_at": "2027-01-15T00:00:00Z" },
    "agent": "codex",
    "fallback_agents": ["claude"],
    "mission": "Rapid combat physics prototype — never imported by formal code."
  }
  ```
  *(Field types: `agent: AgentKind | null` — MUST be `null` for `frozen`, optional/`null` for agentless `contract`/`sandbox`, required for `manager`/`leaf`; `mission: string | null` — optional/`null` for `frozen`.)*
- **Response `200`**:
  ```json
  { "node": { /* TreeNodeDto */ }, "reloaded": true }
  ```

#### `POST /api/v1/workspaces/:id/nodes/create`
BOSS creates a new managed subdirectory under an existing `unit` node.
- **Request**:
  ```json
  {
    "parent_node_id": "source",
    "name": "Audio",
    "mode_config": { "mode": "unit", "allowed_deps": ["source/shared"], "public_api_globs": ["Public/**/*.h"] },
    "agent": "claude",
    "mission": "Low-latency spatial audio mixing.",
    "non_goals": "No gameplay state mutation."
  }
  ```
  *(Field types: `agent: AgentKind | null` — `null` for `frozen`, optional for `contract`/`sandbox`; `mission: string | null` and `non_goals: string | null` — optional for `frozen`.)*
- **Response `201`**: `{ "node": { /* TreeNodeDto */ } }`

#### `POST /api/v1/workspaces/:id/nodes/:node/promote`
Splits a `unit` node into several child units in one atomic step. Each child spec may carry `mode` (`unit` by default, or `contract`, `frozen`, `sandbox`) and, for a sandbox, `expires_at`.
- **Request**:
  ```json
  {
    "child_specs": [
      { "rel_subdir": "Combat", "display_name": "Combat", "agent": "codex", "mission": "Combat rules", "allowed_deps": ["source/shared"] }
    ]
  }
  ```
- **Response `200`**: `{ "parent": { /* TreeNodeDto */ }, "children": [ /* TreeNodeDto[] */ ] }`

#### `PATCH /api/v1/workspaces/:id/nodes/:node/watch-voice`
Toggles per-node `watch_voice` (whether Yellow alerts also announce via TTS).
- **Request**: `{ "watch_voice": true }`
- **Response `200`**: `{ "node_id": "source/game-core", "watch_voice": true }`

#### `POST /api/v1/workspaces/:id/reload`
Forces explicit BOSS transactional `Verify -> Prepare -> Commit` reload of `.mellos/project.toml`, all `node.toml`, `STANDARDS.md`, and `CHARTER.md`, clearing `disk_config_pending`. Approved waivers remain strictly authoritative in SQLite WAL (never loaded from disk `waivers.toml`). On verification failure, retains previous valid topology and returns `422` (`TOPOLOGY_VALIDATION_FAILED`) with exact file/key diagnostics.
- **Request**: `{}`
- **Response `200`**: `{ "reloaded": true, "node_count": 7, "reloaded_at": "2026-12-19T03:10:00Z" }`

---

### 3.3 Sessions, Right-Click Open, Handoff, Failover & Screenshots *(Header: `X-Mellos-Key`)*

#### `POST /api/v1/open`
Deterministic 4-state router invoked by `mellos open <path>` (Windows Explorer context menu, IDE external tool, or CLI).
- **Request**:
  ```json
  {
    "abs_path": "C:/Projects/AGame/Source/GameCore/Combat/Skills",
    "ui_mode": "focus_main" | "popup" | "terminal_attach"
  }
  ```
- **Response `200`** (tagged by `"outcome"`):
  ```json
  {
    "outcome": "attached_live" | "resumed_dormant" | "started_fresh" | "unmanaged_directory",
    "workspace_id": "ws_agame_a1b2",
    "branch": "main",
    "node_id": "source/game-core",
    "clicked_rel_path": "Source/GameCore/Combat/Skills",
    "agent": "agy",
    "pty_id": "pty_01...",
    "session_id": "conv_...",
    "popup_url": "index.html?mode=popup&workspace=ws_agame_a1b2&node=source%2Fgame-core&clicked_path=Source%2FGameCore%2FCombat%2FSkills"
  }
  ```
  *(When `outcome == "unmanaged_directory"`, `workspace_id`, `branch`, `node_id`, `clicked_rel_path`, `agent`, `pty_id`, `session_id`, and `popup_url` are `null`, and UI displays the lightweight "Initialize as Mellos Workspace / Start Temp Session" prompt.)*

#### `POST /api/v1/workspaces/:id/nodes/:node/wake`
Wakes a `Dormant` or `Crashed` node (respecting `max_active_agents` + `wake_policy`). On same-branch per-directory resume (`ContinueLastInDir` in `per_node_worktree`, or in `single_worktree` only when the node's most recent launch was on the current branch), injects a concise delta-only `SYSTEM:session_resumed` envelope ONLY if external `git diff`, `HANDOFF.md`, or compiled governance brief digest changed; on `Fresh` launch, delivers the full `SYSTEM:session_brief` envelope and records `base_commit` + `single_worktree` SHA-256 external baseline digests. Returns existing `pty_id` idempotently if already live. Calling `/wake` on a `frozen` or agentless (`agent == null`) node returns `422 INVALID_NODE_MODE`.
- **Request**:
  ```json
  {
    "clicked_rel_path": null,
    "initial_prompt": null,
    "attachment_ids": [],
    "force_fresh_session": false
  }
  ```
- **Response `200`**:
  ```json
  {
    "node_id": "source/game-core",
    "branch": "main",
    "pty_id": "pty_01...",
    "session_id": "sess_...",
    "agent": "agy",
    "runtime_state": "Working",
    "cold_start_diff_injected": true,
    "evicted_node_id": null
  }
  ```

#### `POST /api/v1/workspaces/:id/nodes/:node/handoff`
Performs Graceful Handoff: captures/writes a concise `<= 10`-line `HANDOFF.md`, persists summary in SQLite `sessions`, terminates the old bloated PTY cleanly, and optionally starts a fresh session immediately with `HANDOFF.md` injected.
- **Request**:
  ```json
  {
    "summary_lines": null,
    "auto_restart": true,
    "reason": "context_compaction"
  }
  ```
  *(If `summary_lines` is `null`, daemon generates/extracts `<= 10` lines from active work orders, thoughts, and recent git diff; if provided, validated to `<= 10` non-empty lines.)*
- **Response `200`**:
  ```json
  {
    "node_id": "source/game-core",
    "handoff_path": "Source/GameCore/.mellos/HANDOFF.md",
    "handoff_lines": ["Objective: ...", "Completed: ...", "Next: ..."],
    "new_pty_id": "pty_02...",
    "new_session_id": "sess_new"
  }
  ```

#### `POST /api/v1/workspaces/:id/nodes/:node/switch-agent`
One-click failover hot-swap (e.g., on `429` rate limit, quota exhaustion, or crash) or manual agent switch. Automatically snapshots `HANDOFF.md` (`<= 10` lines), closes current PTY, switches active adapter to `target_agent`, and starts fresh session carrying forward open work orders and handoff context.
- **Request**:
  ```json
  {
    "target_agent": "codex",
    "persist_to_node_toml": false,
    "reason": "rate_limit_429"
  }
  ```
- **Response `200`**:
  ```json
  {
    "node_id": "source/game-core",
    "previous_agent": "claude",
    "active_agent": "codex",
    "pty_id": "pty_03...",
    "session_id": "codex_...",
    "handoff_injected": true
  }
  ```

#### `POST /api/v1/workspaces/:id/nodes/:node/boss-message`
Sends a structured `[WHO: BOSS]` envelope message (with optional uploaded screenshot attachments) from the Brief Card or BOSS Quick Message Bar into the node's active session (waking it if dormant).
- **Request**:
  ```json
  {
    "message": "Stop adding item-slot special cases; extract a generic attribute modifier.",
    "trigger": "brief_card",
    "clicked_path": "Source/GameCore/Inventory",
    "attachment_ids": ["att_01..."],
    "cc_parent": true
  }
  ```
- **Response `200`**:
  ```json
  {
    "delivered": true,
    "pty_id": "pty_01...",
    "cc_notified_nodes": ["source"],
    "timeline_entry_id": "tl_01..."
  }
  ```

#### `POST /api/v1/workspaces/:id/nodes/:node/screenshot`
Accepts a `Ctrl+V` pasted screenshot (either `multipart/form-data` with field `file`, or `application/json` with base64 payload) and persists it under `%LOCALAPPDATA%\mellos\tmp\<workspace_id>\screenshots\<att_id>.<ext>`.
- **JSON Request** *(or `multipart/form-data`)*:
  ```json
  {
    "mime_type": "image/png",
    "data_base64": "iVBORw0KGgo...",
    "filename_hint": "clip.png"
  }
  ```
- **Response `201`**:
  ```json
  {
    "attachment_id": "att_01...",
    "file_path": "C:/Users/.../AppData/Local/mellos/tmp/ws_agame/screenshots/att_01.png",
    "mime_type": "image/png",
    "size_bytes": 84210
  }
  ```
  *(Saved screenshots are attached universally via `[IMAGE: <abs_path>]` lines inside structured BOSS envelopes.)*

#### `GET /api/v1/workspaces/:id/nodes/:node/charter`
Returns compiled effective standards, inherited charter chain, recent `DECISIONS.md` entries, and current `HANDOFF.md` for the Desktop Right Pane `Charter & Decisions` tab.
- **Response `200`**:
  ```json
  {
    "node_id": "source/game-core",
    "standards_md": "...",
    "charter_chain": [
      { "node_id": "root", "charter_md": "..." },
      { "node_id": "source", "charter_md": "..." },
      { "node_id": "source/game-core", "charter_md": "..." }
    ],
    "decisions_md": "...",
    "handoff_md": "..."
  }
  ```

#### `GET /api/v1/workspaces/:id/nodes/:node/diff-gate`
Returns baseline-relative Scope Gate preview since the node's `base_commit` (including non-gate commits in `base_commit..HEAD`, `--no-renames -z` working-tree changes, `.mellos/` protected path blocks, `sandbox_violations`, and isolated worktree ahead-commit metadata `worktree_branch` / `worktree_ahead_commits`), plus recent anti-demo findings for the Desktop Right Pane `Diff & Gate` tab. Fails closed on Git errors.
- **Response `200`**:
  ```json
  {
    "node_id": "source/game-core",
    "changed_files": [ /* string[] (normalized rel paths attributed to this node or violating paths) */ ],
    "scope_gate_passed": true,
    "violations": [ /* string[] (out-of-scope or protected `.mellos/` rel paths without active waiver) */ ],
    "sandbox_violations": [ /* string[] (formal files referencing/touching sandbox paths) */ ],
    "worktree_branch": "mellos/main/source__game-core",
    "worktree_ahead_commits": 1,
    "anti_demo_findings": [ /* AntiDemoFindingDto[] */ ]
  }
  ```

#### `POST /api/v1/workspaces/:id/nodes/:node/merge-worktree`
Serializes and safely integrates committed `per_node_worktree` changes back into the workspace's primary branch (`fast_forward` when linear, `cherry_pick` when main moved ahead). Re-verifies Scope Gate over the full commit range, refuses with `status: "main_dirty_blocked"` if main has staged changes or dirty files overlapping the incoming patch (never silently stashes or overwrites BOSS edits), and on merge conflict immediately runs `git cherry-pick --abort`, preserves the node's worktree branch, and raises a Red `Thought`.
- **Request**: `{}`
- **Response `200`**:
  ```json
  {
    "node_id": "source/game-core",
    "main_branch": "main",
    "worktree_branch": "mellos/main/source__game-core",
    "status": "up_to_date" | "merged" | "main_dirty_blocked" | "conflict",
    "strategy": "fast_forward" | "cherry_pick" | null,
    "previous_main_head": "...",
    "new_main_head": "...",
    "merged_commits": ["..."],
    "merged_files": ["Source/GameCore/Combat/Hit.cpp"],
    "blocking_paths": [],
    "conflict_paths": [],
    "conflict_thought_id": null,
    "timeline_entry_id": "tl_09...",
    "message": "Merged 1 worktree commit(s)..."
  }
  ```

#### `POST /api/v1/workspaces/:id/nodes/:node/confirm-terminal-ready`
Explicitly clears the fresh-session `awaiting_boss_key` latch for a live PTY so queued envelopes (`SYSTEM:session_brief` / BOSS messages) deliver as soon as the terminal is quiet with bracketed paste enabled, without sending a stray keystroke into the CLI.
- **Request**: `{}`
- **Response `200`**:
  ```json
  {
    "node_id": "source/game-core",
    "confirmed": true,
    "awaiting_boss_key": false,
    "queued_terminal_messages": 1
  }
  ```

---

### 3.4 Thoughts, Pulse & Conflict Rulings *(Header: `X-Mellos-Key`)*

#### `GET /api/v1/workspaces/:id/thoughts`
Query parameters: `node_id?`, `level?` (`note|yellow|red`), `status?` (`open|watchlist|resolved`), `limit?` (default 50, max 200), `cursor?`.
- **Response `200`**:
  ```json
  { "thoughts": [ /* ThoughtDto[] */ ], "next_cursor": null }
  ```

#### `POST /api/v1/workspaces/:id/thoughts/:tid/reply`
BOSS sends a 1-line guidance reply to a Yellow/Red thought (optionally lifting Soft-Pause and attaching screenshots).
- **Request**:
  ```json
  {
    "message": "Use a table-driven modifier registry; keep it generic.",
    "lift_soft_pause": true,
    "attachment_ids": [],
    "cc_parent": true
  }
  ```
- **Response `200`**:
  ```json
  {
    "thought": { /* ThoughtDto */ },
    "cc_notified_nodes": ["source"],
    "timeline_entry_id": "tl_02..."
  }
  ```

#### `POST /api/v1/workspaces/:id/thoughts/:tid/resolve`
Marks a thought as `resolved` (lifting Soft-Pause) or moves it to `watchlist` (non-blocking amber tracking).
- **Request**:
  ```json
  {
    "status": "resolved" | "watchlist",
    "resolution": "BOSS approved generic modifier refactor."
  }
  ```
- **Response `200`**: `{ "thought": { /* ThoughtDto */ } }`

#### `POST /api/v1/workspaces/:id/thoughts/:tid/rule-conflict`
Executes the lightweight **Conflict Comparison Card** ruling (side-by-side Parent Work Order vs Child Red Alert). Atomically records the BOSS ruling, lifts Soft-Pause, updates/supersedes the linked work order if applicable, appends to both nodes' `DECISIONS.md` and Decision Causal Timeline, and auto-CCs **both** Parent and Child via `⚙️ SYSTEM` (`boss_override_cc`).
- **Request**:
  ```json
  {
    "ruling": "Supersede order #12: extract generic attribute modifier and grant 1 extra round.",
    "action": "override_parent" | "uphold_parent" | "re_scope" | "grant_waiver",
    "work_order_id": "ord_12",
    "attachment_ids": [],
    "waiver_spec": {
      "rule": "CHARTER §3: temporary cross-module bridge",
      "reason": "Optional; defaults to `ruling` when omitted or null",
      "expires_at": "2026-12-26T00:00:00Z",
      "scope_files": ["Source/GameCore/Inventory/Slot.cpp"]
    }
  }
  ```
  *(Schema note: `waiver_spec: { rule: string, reason?: string | null, expires_at: IsoTimestamp, scope_files: string[] (min 1) } | null` — required non-null when `action == "grant_waiver"`, MUST be `null` or omitted for all other actions; when `waiver_spec.reason` is omitted or `null`, the daemon defaults it to `ruling` and creates a BOSS-approved `Waiver`.)*
- **Response `200`**:
  ```json
  {
    "thought": { /* ThoughtDto */ },
    "updated_order": { /* WorkOrderDto | null */ },
    "created_waiver": { /* WaiverDto | null */ },
    "notified_nodes": ["source", "source/game-core"],
    "timeline_entry_id": "tl_03..."
  }
  ```

---

### 3.5 Work Orders, Linked Groups & Waivers *(Header: `X-Mellos-Key`)*

#### `GET /api/v1/workspaces/:id/orders`
Query parameters: `node_id?`, `group_id?`, `state?`.
- **Response `200`**:
  ```json
  {
    "orders": [ /* WorkOrderDto[] */ ],
    "groups": [
      {
        "group_id": "grp_01...",
        "total": 3,
        "completed": 1,
        "blocked": 1,
        "order_ids": ["ord_1", "ord_2", "ord_3"]
      }
    ]
  }
  ```

#### `POST /api/v1/workspaces/:id/orders`
Creates a work order (optionally linking it to a coordinated `group_id`).
- **Request**:
  ```json
  {
    "from_node": "source",
    "to_node": "source/game-core",
    "group_id": "grp_contract_v2",
    "title": "Adopt IAttributeSet v2",
    "intent": "Switch damage calculation to the shared v2 interface.",
    "acceptance_criteria": ["Zero direct calls to deprecated v1 getters", "Unit tests pass"]
  }
  ```
- **Response `201`**: `{ "order": { /* WorkOrderDto */ } }`

#### `POST /api/v1/workspaces/:id/orders/:oid/respond`
Records `accept`, `counter`, or structured `reject`. `rejection` is typed `RejectionPayloadDto | null`: when `action == "reject"`, `rejection` MUST be non-null with non-empty `violated_rule`, `alternative`, and `tradeoff` (otherwise `422 REJECTION_INCOMPLETE`); when `action` is `"accept"` or `"counter"`, `rejection` MUST be `null` or omitted. Exceeding `max_rounds` on `counter` auto-transitions to `escalated` and raises a Red alert.
- **Request**:
  ```json
  {
    "action": "accept" | "counter" | "reject",
    "reason": "Proposed patch adds a third special case to weapon slots.",
    "rejection": {
      "violated_rule": "CHARTER §4: >=2 special-case patches indicate generality erosion",
      "alternative": "Introduce generic ModifierTag trait in Source/Shared",
      "tradeoff": "+1 implementation round, eliminates recurring branch duplication"
    }
  }
  ```
- **Response `200`**: `{ "order": { /* WorkOrderDto */ }, "escalated_thought": null }`

#### `POST /api/v1/workspaces/:id/orders/:oid/complete`
Completes a work order after running the baseline-relative Scope Gate + Sandbox isolation check. On failure returns `422 SCOPE_GATE_FAILED` with `details: { violating_paths, sandbox_violations }`. When `create_commit: true`, stages and commits **only** the actor node's verified `commit_files` (never staging untouched pre-existing baseline files) and advances the node's `base_commit`.
- **Request**:
  ```json
  {
    "summary": "Migrated all combat formulas to IAttributeSet v2.",
    "verification_notes": "Singleflight build & test green; 0 cross-node errors.",
    "create_commit": true,
    "commit_message": "game-core: adopt IAttributeSet v2"
  }
  ```
- **Response `200`**:
  ```json
  {
    "order": { /* WorkOrderDto */ },
    "scope_gate_passed": true,
    "commit_hash": "a1b2c3d4",
    "timeline_entry_id": "tl_04..."
  }
  ```

#### `GET /api/v1/workspaces/:id/waivers`
Query: `status?` (`pending_boss|approved|rejected|expired`), `node_id?`.
- **Response `200`**: `{ "waivers": [ /* WaiverDto[] */ ] }`

#### `POST /api/v1/workspaces/:id/waivers/:wid/approve` *(BOSS-only)*
Approves a pending waiver (constructs `BossApprovalProof`), persists it to SQLite WAL (sole authoritative waiver store), writes a read-only export snapshot to `.mellos/waivers.toml`, and records a timeline entry.
- **Request**: `{ "expires_at": "2026-12-26T00:00:00Z", "note": "Temporary migration bridge." }`
- **Response `200`**: `{ "waiver": { /* WaiverDto */ }, "timeline_entry_id": "tl_05..." }`

#### `POST /api/v1/workspaces/:id/waivers/:wid/reject` *(BOSS-only)*
- **Request**: `{ "reason": "Fix the boundary cleanly instead of waiving." }`
- **Response `200`**: `{ "waiver": { /* WaiverDto */ }, "timeline_entry_id": "tl_06..." }`

---

### 3.6 Directory Approvals *(Header: `X-Mellos-Key`)*

#### `GET /api/v1/workspaces/:id/approvals/directory-deletes`
Query: `status?` (`pending_boss|approved|rejected`).
- **Response `200`**: `{ "approvals": [ /* DirectoryDeleteApprovalDto[] */ ] }`

#### `POST /api/v1/workspaces/:id/nodes/:node/delete-request`
Creates a directory delete request from UI (empty unmanaged dir executes immediately ONLY when `allow_immediate_empty: true`; non-empty or managed dirs ALWAYS create a `pending_boss` approval regardless of `allow_immediate_empty`).
- **Request**: `{ "target_rel_path": "Source/OldModule", "reason": "Replaced by Source/GameCore", "allow_immediate_empty": false }` *(field `allow_immediate_empty?: boolean`, defaults to `false`)*
- **Response `200`**: `{ "executed_immediately": false, "approval": { /* DirectoryDeleteApprovalDto | null (null iff executed_immediately === true) */ } }`

#### `POST /api/v1/workspaces/:id/approvals/directory-deletes/:aid/approve` *(BOSS-only)*
Executes the approved directory deletion and reloads topology atomically.
- **Request**: `{ "note": "Confirmed unused." }`
- **Response `200`**: `{ "approval": { /* DirectoryDeleteApprovalDto */ }, "timeline_entry_id": "tl_07..." }`

#### `POST /api/v1/workspaces/:id/approvals/directory-deletes/:aid/reject` *(BOSS-only)*
- **Request**: `{ "reason": "Keep archive until release." }`
- **Response `200`**: `{ "approval": { /* DirectoryDeleteApprovalDto */ }, "timeline_entry_id": "tl_08..." }`

---

### 3.7 Serialized Build/Test Runner, Metrics & Causal Timeline *(Header: `X-Mellos-Key`)*

#### `POST /api/v1/workspaces/:id/build-test`
Submits a build and/or test run to `mellosd`'s **serialized / singleflight runner**. If an identical build/test invocation is already running, callers coalesce onto the active `run_id` (`coalesced: true`); otherwise jobs queue serially so heavy C++/Rust toolchains never thrash build locks. Compiler/test error file paths are attributed via `resolve_owner(tree, rel_path)`.
- **Request**:
  ```json
  {
    "kind": "build" | "test" | "build_and_test",
    "requested_by_node": "source/game-core",
    "command_override": null
  }
  ```
- **Response `202`**:
  ```json
  {
    "run_id": "bld_01...",
    "status": "queued" | "running",
    "coalesced": false,
    "queue_position": 0
  }
  ```

#### `GET /api/v1/workspaces/:id/build-test/:run_id`
- **Response `200`**:
  ```json
  {
    "run_id": "bld_01...",
    "kind": "build_and_test",
    "requested_by_node": "source/game-core",
    "status": "queued" | "running" | "passed" | "failed" | "cancelled",
    "exit_code": 1,
    "duration_ms": 4210,
    "diagnostics": [ /* AttributedDiagnosticDto[] */ ],
    "self_error_count": 0,
    "cross_node_error_count": 2,
    "started_at": "2026-12-19T03:20:00Z",
    "finished_at": "2026-12-19T03:20:04Z"
  }
  ```

#### `GET /api/v1/workspaces/:id/metrics`
Query: `node_id?`. Returns deterministic Track-A metrics & Track-B anti-demo review findings (never a single composite quality score).
- **Response `200`**:
  ```json
  {
    "workspace_id": "ws_agame",
    "captured_at": "2026-12-19T03:21:00Z",
    "nodes": [
      {
        "node_id": "source/game-core",
        "org_coupling": {
          "orders_7d": 5,
          "red_alerts_7d": 1,
          "rejections_7d": 1,
          "boundary_blocks_7d": 0,
          "expired_waivers": 0
        },
        "code_delta": {
          "max_function_lines_delta": 12,
          "max_nesting_delta": 0,
          "short_function_ratio": 0.14,
          "todo_hack_demo_delta": 0,
          "hotspots": [
            { "rel_path": "Source/GameCore/Combat/Damage.cpp", "commits_30d": 14, "cyclomatic_approx": 18 }
          ]
        },
        "illegal_dependencies": [ /* DependencyEdgeDto[] */ ],
        "sandbox_reference_violations": [ /* string[] */ ],
        "anti_demo_findings": [ /* AntiDemoFindingDto[] */ ]
      }
    ]
  }
  ```

#### `GET /api/v1/workspaces/:id/timeline`
Returns the **Decision Causal Timeline** linking `Yellow/Red Thought -> BOSS Ruling / Waiver -> Work Order -> Commit Hash`.
Query: `node_id?`, `group_id?`, `limit?` (default 50), `cursor?`.
- **Response `200`**:
  ```json
  { "entries": [ /* TimelineEntryDto[] */ ], "next_cursor": null }
  ```

---

### 3.8 Controls & Voice *(Header: `X-Mellos-Key`)*

#### `PUT /api/v1/workspaces/:id/participation-mode`
- **Request**: `{ "mode": "co_create" | "lead" | "focus" }`
- **Response `200`**: `{ "workspace_id": "ws_agame", "participation_mode": "lead" }`

#### `POST /api/v1/workspaces/:id/emergency-brake`
Engages or disengages the top-bar **Emergency Brake (Pause All)**. Persisted in SQLite WAL across restarts; engaging enables per-PTY `pause_non_boss` gating (holding `MANAGER`/`PEER` terminal deliveries while still delivering `BOSS` messages) and immediately dispatches a `SYSTEM:emergency_brake` halt notice to every live PTY in affected workspaces.
- **Request**:
  ```json
  {
    "active": true,
    "reason": "Reviewing unexpected contract churn before further writes.",
    "scope": "workspace" | "global"
  }
  ```
- **Response `200`**:
  ```json
  {
    "active": true,
    "reason": "Reviewing unexpected contract churn before further writes.",
    "affected_workspaces": ["ws_agame"],
    "paused_node_count": 4
  }
  ```

#### `PUT /api/v1/workspaces/:id/voice-config`
Transactionally validates and updates voice configuration (`winrt` default TTS + optional external HTTP TTS/ASR providers).
- **Request**: `{ /* VoiceConfigDto */ }`
- **Response `200`**: `{ "voice_config": { /* VoiceConfigDto */ } }`

#### `POST /api/v1/workspaces/:id/voice/ptt-transcript`
Delivers a spoken BOSS transcript (from external HTTP ASR via PTT hotkey, or Windows native `Win+H` dictation routed through UI) with automatic node targeting and `[WHO: BOSS | TRIGGER: VoiceCommand]` envelope.
- **Request**:
  ```json
  {
    "transcript": "Tell GameCore to pause the inventory patch and extract a generic modifier.",
    "focused_node_id": "source/game-core",
    "last_announced_node_id": "source/game-core",
    "confirm_immediately": true
  }
  ```
- **Response `200`**:
  ```json
  {
    "routed_node_ids": ["source/game-core"],
    "delivered": true,
    "envelope_preview": "[MELLOS EVENT | WHO: BOSS (VoiceCommand) | TARGET: source/game-core] ..."
  }
  ```

---

### 3.9 Agent Internal Bridge *(Header: `Authorization: Bearer <MELLOS_TOKEN>`)*

#### `POST /api/v1/agent/tool/:name`
Invoked by `mellos tool <name>`, the one reporting channel of every agent. Identity (`node_id`, `workspace_id`, `branch`, `launch_id`) is derived strictly from `MELLOS_TOKEN`, never trusted from request body.
- **Request**: JSON object matching the input schema of `:name` in Section 5.
- **Response `200`**:
  ```json
  {
    "ok": true,
    "tool": "share_thought",
    "result": { /* tool-specific output object */ }
  }
  ```

---

## 4. WebSocket Protocols

### 4.1 Real-Time Event Stream: `GET /ws/events`
- **Auth**: `?ticket=<ws_ticket>` (preferred for browser/Tauri WebView) or `X-Mellos-Key` header, plus strict `Origin` check.
- **Optional Query**: `&workspace_id=<id>` (omit to subscribe across all open workspaces).
- **Server → Client Text Frame Union (`EventsWsServerFrame`)**:
  All Server → Client messages on `/ws/events` are JSON text frames matching one of two unambiguous top-level shapes — domain event envelopes (carrying `"seq"` + `"event"`) or unwrapped keepalive control frames (carrying `"type": "Pong"`):
  ```ts
  export type EventsWsServerFrame =
    | {
        seq: number;
        timestamp: IsoTimestamp;
        workspace_id: WorkspaceId;
        event: ServerEvent;
      }
    | {
        type: "Pong";
        ts: number;
      };
  ```
- **Exhaustive `ServerEvent` Union (`"type"` discriminator)**:

```ts
export type ServerEvent =
  | {
      type: "TreeUpdated";
      root_node_id: NodeId;
      nodes: TreeNodeDto[];
      unmanaged_dirs: UnmanagedDirDto[];
      dependency_edges: DependencyEdgeDto[];
      topology_error: string | null;
      disk_config_pending: string | null;
    }
  | {
      type: "PulseChanged";
      node_id: NodeId;
      own_pulse: PulseColor;
      effective_pulse: PulseColor;
      affected_ancestors: Array<{
        node_id: NodeId;
        effective_pulse: PulseColor;
        bubbled_red_count: number;
        bubbled_yellow_count: number;
      }>;
    }
  | {
      type: "ThoughtAdded";
      thought: ThoughtDto;
    }
  | {
      type: "ThoughtUpdated";
      thought: ThoughtDto;
    }
  | {
      type: "NodeRuntimeChanged";
      node_id: NodeId;
      branch: string;
      runtime_state: NodeRuntimeState;
      gate_state: NodeGateState;
      agent: AgentKind | null;
      active_pty_id: PtyId | null;
      awaiting_boss_key: boolean;
      queued_terminal_messages: number;
      session_id: string | null;
      failover_recommended: boolean;
      error_reason: string | null;
    }
  | {
      type: "ApprovalRequested";
      kind: "directory_delete" | "waiver";
      approval_id: string;
      node_id: NodeId;
      summary: string;
      pending_boss_decisions: number;
    }
  | {
      type: "BuildOutput";
      run_id: BuildRunId;
      status: "queued" | "running" | "passed" | "failed" | "cancelled";
      chunk: string | null;
      diagnostics: AttributedDiagnosticDto[];
    }
  | {
      type: "VoiceAnnounce";
      utterance_id: string;
      node_id: NodeId;
      node_display_name: string;
      priority: "red" | "approval" | "watched_yellow";
      spoken_text: string;
      provider: "winrt" | "http";
      state: "queued" | "speaking" | "completed" | "skipped";
    }
  | {
      type: "EmergencyBrakeChanged";
      active: boolean;
      reason: string | null;
      scope: "workspace" | "global";
    }
  | {
      type: "BranchSwitched";
      previous_branch: string;
      current_branch: string;
      suspended_nodes: NodeId[];
    }
  | {
      type: "WorkOrderChanged";
      order: WorkOrderDto;
    }
  | {
      type: "TimelineAppended";
      entry: TimelineEntryDto;
    };
```
- **Client → Server Text Control Frames**:
  - `{"type":"Ping","ts":1766114500000}` → Server replies `{"type":"Pong","ts":1766114500000}`

### 4.2 Direct PTY Stream: `GET /ws/pty/:pty_id`
- **Auth**: `?ticket=<ws_ticket>` or `X-Mellos-Key` header + `Origin` whitelist.
- **Framing Rules (Binary + JSON Control Multiplexed on One Socket)**:
  - **Binary Frames** (raw UTF-8 terminal byte streams; zero base64/JSON wrapping):
    - `Server → Client`: live ConPTY stdout bytes (including initial 512 KB ring-buffer replay).
    - `Client → Server`: raw UTF-8 stdin bytes from `xterm.js` `onData`.
  - **Text Frames** (JSON control frames):
    - `Server → Client`:
      - `{"type":"ReplayBegin","bytes":131072,"truncated":false}`
      - *(binary replay frames follow)*
      - `{"type":"ReplayEnd","cols":120,"rows":36,"live":true}`
      - `{"type":"PtyExited","exit_code":0,"reason":"process_exited"}`
      - `{"type":"PtyError","code":"PTY_WRITE_FAILED","message":"..."}`
    - `Client → Server`:
      - `{"type":"Resize","cols":120,"rows":36}` *(debounced 50 ms on client; daemon clamps to `[20..500] x [5..200]`)*
      - `{"type":"RequestReplay"}`
      - `{"type":"Ping","ts":1766114500000}` → Server replies `{"type":"Pong","ts":1766114500000}`

---

## 5. Governance Tool Schemas (12 Core Governance Tools + `run_build_test`)

Every tool below is a CLI subcommand (`mellos tool <name> --json '<payload>'` or ergonomic flags); `mellos tools` prints each tool with its payload schema.

All 13 calls forward to `POST /api/v1/agent/tool/:name` with `Authorization: Bearer <MELLOS_TOKEN>`. The daemon derives caller identity (`workspace_id`, `branch`, `node_id`, `launch_id`) strictly from `MELLOS_TOKEN` and never trusts caller identity fields from the request body.

| # | Tool Name | Caller Restriction | Input Schema (JSON) | Output Schema (JSON) |
| :- | :--- | :--- | :--- | :--- |
| 1 | `share_thought` | Any active node | `{ level: "note"\|"yellow"\|"red", category: ThoughtCategory, summary: string (1..=140 chars, human prose, no raw logs), evidence: string[] (min 1), options?: ThoughtOptionDto[], related_order_id?: WorkOrderId }` | `{ thought_id: ThoughtId, pulse_color: PulseColor, soft_paused: boolean, voice_queued: boolean }` |
| 2 | `resolve_thought` | Thought author or ancestor Manager | `{ thought_id: ThoughtId, resolution: string (non-empty) }` | `{ thought_id: ThoughtId, status: "resolved", soft_pause_lifted: boolean }` *(Note: Red alerts raised for generality erosion / boundary violations require BOSS confirmation to lift Soft-Pause unless BOSS already replied.)* |
| 3 | `report_status` | Any active node | `{ summary: string (1..=200 chars), state_hint: "idle"\|"working"\|"waiting_peer"\|"blocked" }` | `{ recorded: true, runtime_state: NodeRuntimeState }` |
| 4 | `create_directory_unit` | The parent unit itself or its direct superior | `{ parent_node: NodeId, name: string, mode: "unit"\|"contract"\|"frozen"\|"sandbox", agent?: AgentKind, mission: string, non_goals: string, allowed_deps?: NodeId[], expires_at?: IsoTimestamp }` | `{ created_node_id: NodeId, rel_dir: string, topology_reloaded: true }` *(Rejects if formal `allowed_deps` references a `sandbox` node.)* |
| 5 | `request_delete_directory` | Owner of the directory, or an ancestor of the unit | `{ target_rel_path: string, reason: string (non-empty) }` | `{ status: "deleted"\|"pending_boss_approval", approval_id: ApprovalId \| null }` *(Empty unmanaged subdir deletes immediately; ANY non-empty or managed directory ALWAYS returns `pending_boss_approval`.)* |
| 6 | `promote_leaf_to_manager` | The target unit itself or its direct superior | `{ target_node: NodeId, child_specs: Array<{ rel_subdir: string, display_name: string, agent: AgentKind, mission: string, allowed_deps?: NodeId[] }> }` | `{ promoted_node_id: NodeId, created_children: NodeId[], topology_reloaded: true }` |
| 7 | `open_work_order` | `Manager` (to child) or `Leaf`/`Manager` (to peer) | `{ to_node: NodeId, title: string, intent: string, acceptance_criteria: string[] (min 1), group_id?: OrderGroupId }` | `{ order_id: WorkOrderId, group_id: OrderGroupId \| null, cc_nodes: NodeId[] }` |
| 8 | `respond_work_order` | Recipient of order | `{ order_id: WorkOrderId, action: "accept"\|"counter"\|"reject", reason: string, violated_rule?: string, alternative?: string, tradeoff?: string }` *(Flat fields for ergonomic LLM tool calling; when `action == "reject"`, `violated_rule`, `alternative`, and `tradeoff` are ALL strictly required non-empty strings and are parsed at the daemon boundary directly into `RejectionPayloadDto`, returning `422 REJECTION_INCOMPLETE` if any is empty.)* | `{ order_id: WorkOrderId, state: OrderState, round: number, auto_escalated: boolean }` |
| 9 | `list_inbox` | Any active node | `{ filter?: "all"\|"orders"\|"boss_events"\|"conflict_rulings" }` | `{ orders: WorkOrderDto[], boss_events: Array<{ id: string, message: string, trigger: BossTrigger, created_at: IsoTimestamp }>, conflict_rulings: Array<{ thought_id: ThoughtId, ruling: string, work_order_id: WorkOrderId \| null, created_at: IsoTimestamp }> }` |
| 10 | `complete_work_order` | Assigned executor | `{ order_id: WorkOrderId, summary: string, verification_notes: string }` | `{ order_id: WorkOrderId, state: "completed"\|"gate_blocked", scope_gate_passed: boolean, violations: string[], sandbox_violations: string[], commit_hash: string \| null }` |
| 11 | `request_waiver` | Any active node | `{ rule: string, reason: string, expires_at: IsoTimestamp, scope_files: string[] (min 1) }` | `{ waiver_id: WaiverId, status: "pending_boss" }` *(AI can NEVER self-approve waivers.)* |
| 12 | `get_tree_topology` | Any active node | `{ scope: "self"\|"subtree"\|"full" }` | `{ root_node_id: NodeId, branch: string, nodes: TreeNodeDto[], active_alerts: Array<{ thought_id: ThoughtId, node_id: NodeId, level: ThoughtLevel, summary: string }> }` |
| 13 | `run_build_test` | Any active node | `{ kind: "build"\|"test"\|"build_and_test", wait?: boolean (default true) }` | `{ run_id: BuildRunId, coalesced: boolean, status: "passed"\|"failed"\|"running", exit_code: number \| null, self_errors: AttributedDiagnosticDto[], cross_node_errors: AttributedDiagnosticDto[] }` |

> **Explicitly Removed Tools (v1.0 Slimming)**: `escalate_to_boss` (use `share_thought(level="red", related_order_id=...)` which automatically opens the Conflict Comparison Card), `submit_huddle_position` (replaced by lightweight Conflict Comparison Card + BOSS ruling), and `transfer_files` (coordinate cross-directory moves via linked `group_id` work orders or BOSS-approved waiver).
