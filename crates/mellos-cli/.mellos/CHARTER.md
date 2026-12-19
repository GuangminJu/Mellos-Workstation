# Charter: Single-Binary Bridge & MCP CLI (`crates/mellos-cli` / `mellos`)

## 1. Core Mission
Own the single-binary `mellos` CLI serving humans, Windows Explorer / IDE right-click entry points, and all managed AI agents: `mellos open` / `mellos attach`, zero-pollution `mellos hook`, JSON-RPC 2.0 stdio `mellos mcp` exposing all 12+1 isomorphic tools, direct CLI subcommands for non-MCP `generic` agents, `mellos init`, and `mellos shell-install` / `ide-snippet`.

## 2. Non-Goals & Hard Boundaries
- Do not embed daemon orchestration or SQLite state directly inside `mellos-cli`; communicate strictly over `docs/plans/wire-protocol.md`.
- Strictly `#![forbid(unsafe_code)]`.
- Never log `daemon.key` or `MELLOS_TOKEN` to stdout/stderr.

## 3. External Contracts & Core Invariants
- Bare terminal zero-pollution guarantee: when `MELLOS_TOKEN` is unset, `mellos hook` exits allow in milliseconds with zero network calls.
- `mellos hook --agent agy` renders fail-open `exit 0` + JSON stdout on deny; `claude`/`codex` render strict exit-2/JSON via `mellos_adapters::adapter::render_hook_output`.
- `mellos mcp` exposes the exact 12+1 tools and schemas frozen in `docs/plans/wire-protocol.md` §5, authenticated strictly with `Bearer MELLOS_TOKEN`.
- `mellos init` outputs TOML files that parse cleanly through `mellos_core::parse::{parse_project_toml, parse_node_toml, parse_waivers_toml}`.

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if `mellos hook` introduces bare-run latency/side effects or if CLI/MCP tool schemas diverge from `wire-protocol.md`.
