# Charter: Applications Manager (`apps`)

## 1. Core Mission
Govern client application boundaries under `apps/` (currently `apps/desktop`), ensuring strict protocol decoupling from `mellos-daemon`, ultra-thin desktop packaging, and zero workspace Cargo collisions.

## 2. Non-Goals & Hard Boundaries
- NEVER edit frontend React/TypeScript or Tauri Rust files inside `apps/desktop/**` directly; delegate via work orders.
- Never couple client apps directly to backend crate internals (`mellos-core`/`mellos-store`/`mellos-daemon`).

## 3. External Contracts & Core Invariants
- Every desktop application communicates exclusively via `docs/plans/wire-protocol.md` (HTTP REST + `/ws/events` + direct binary `/ws/pty/:pty_id`).
- `apps/desktop/src-tauri/Cargo.toml` stays an isolated standalone `[workspace]` outside the root Cargo workspace.

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if any app attempts to proxy PTY byte streams through Tauri IPC or embed Rust daemon state inside the GUI process.
