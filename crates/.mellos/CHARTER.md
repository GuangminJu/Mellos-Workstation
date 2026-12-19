# Charter: Rust Crates Manager (`crates`)

## 1. Core Mission
Govern the Rust crate dependency graph, crate boundary ownership, and cross-crate integration across all nine backend crates (`mellos-core`, `mellos-store`, `mellos-pty`, `mellos-win-shell`, `mellos-voice`, `mellos-adapters`, `mellos-metrics`, `mellos-daemon`, `mellos-cli`).

## 2. Non-Goals & Hard Boundaries
- NEVER edit source files inside any managed child crate (`crates/mellos-*`); coordinate changes exclusively via work orders (using `group_id` for coordinated multi-crate contract updates).
- Do not touch `apps/desktop/**` or root workspace configuration without coordinating with `root`.

## 3. External Contracts & Core Invariants
- Enforce strict one-way layering: `mellos-core` has zero internal crate dependencies; OS/storage/adapter/metrics libraries depend only downward; `mellos-daemon` composes them; `mellos-cli` stays thin and decoupled from `mellos-daemon` internals.
- Keep `#![forbid(unsafe_code)]` on all non-FFI crates and require audited `SAFETY:` comments in the two localized OS FFI boundary modules (`mellos-pty::job_object`, `mellos-win-shell::window_focus`).

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if any crate proposes adding a circular dependency, introducing `utils.rs`/`helpers.rs`/`manager.rs` grab-bags, or duplicating domain rules outside `mellos-core`.
