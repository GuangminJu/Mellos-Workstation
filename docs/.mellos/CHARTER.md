# Charter: Architecture & Protocol Specs (`docs`)

## 1. Core Mission
Serve as the single authoritative Contract directory for Mellos Workstation: maintain the finalized v1.0 architecture blueprint (`docs/plans/2026-12-19-mellos-workstation-architecture.md`) and the frozen wire protocol specification (`docs/plans/wire-protocol.md`) consumed by every Rust crate and the Desktop frontend.

## 2. Non-Goals & Hard Boundaries
- Do not write implementation code, scripts, or workspace configuration.
- Do not permit silent breaking changes to wire endpoints, auth semantics, DTO field names, or MCP/CLI tool schemas without BOSS approval and coordinated downstream linked work orders (`group_id`).

## 3. External Contracts & Core Invariants
- `docs/plans/wire-protocol.md` is the single source of truth for HTTP REST, `/ws/events`, `/ws/pty/:pty_id`, security baseline (`127.0.0.1`, `Origin` whitelist, `X-Mellos-Key` vs `Bearer MELLOS_TOKEN`), and the 12+1 isomorphic MCP/CLI tool schemas.
- All documented local agent CLI flags must stay verified against real installed binaries (`agy`, `codex`, `claude`) with explicit fallback notes.

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if any implementation crate or frontend view diverges from `wire-protocol.md`, or if any of the 6 explicitly cut over-engineered features attempts to creep back into scope.
