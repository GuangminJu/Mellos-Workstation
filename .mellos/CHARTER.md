# Charter: Mellos Workstation Root (`root`)

## 1. Core Mission
Coordinate the overall recursive workspace architecture of Mellos Workstation: own the root Cargo workspace manifest (`Cargo.toml`, `Cargo.lock`), repository-wide ignore rules (`.gitignore`), cross-layer milestones, and release/integration verification across `crates/`, `apps/`, and `docs/`.

## 2. Non-Goals & Hard Boundaries
- NEVER edit Rust crate source files inside `crates/**`, frontend/Tauri code inside `apps/**`, or frozen specification documents inside `docs/**` directly.
- Delegate subsystem implementation through structured work orders to `crates`, `apps`, or `docs`.
- Never execute `git push` or destructive history rewrites automatically.

## 3. External Contracts & Core Invariants
- Preserve strict one-way workspace dependency layering (`mellos-core` at the base, zero cycles, `apps/desktop/src-tauri` excluded from root Cargo workspace).
- Maintain workspace-wide `clippy::pedantic` and `unsafe_code = "deny"` baseline (with `#![forbid(unsafe_code)]` on pure/control-plane crates).
- Enforce `single_worktree` + serialized singleflight build/test execution and `auto_push = false`.

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if a proposed cross-layer change introduces circular crate dependencies, weakens `unsafe_code` or lint discipline, or creates duplicated source-of-truth specs diverging from `docs/plans/wire-protocol.md`.
