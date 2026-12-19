# Mellos Workstation Engineering Standards (`STANDARDS.md`)

These standards are inherited by every managed directory node in this repository. They encode the **Mellos Coding** nine principles, our anti-demo quality floor, and the four-level identity discipline.

## 1. The Nine Mellos Coding Principles

1. **Boundary Parsing**: Parse all external inputs (TOML, JSON, CLI args, HTTP/WS payloads, SQLite rows, OS env vars) exactly once at the boundary into validated strong types or exhaustive named error enums. Never re-validate raw strings inside domain logic. Secrets (`DaemonKey`, `SessionToken`, API keys) must never implement `Display` or `Serialize`, must redact `Debug`, and must zero memory on `Drop`.
2. **Valid by Construction**: Make illegal states unrepresentable in the type system (`TreeTopology`, 5-mode `DirectoryMode`, `RejectionPayload` non-empty triplet, unforgeable `BossApprovalProof`). Never ship `Init()`, `IsValid()`, or half-built structs.
3. **Functional Core**: Keep domain rules pure and I/O-free (`mellos-core`, desktop `rules/`). Previews, dry-runs, and real execution share the exact same pure functions.
4. **Explicit Reactions**: Orchestrate cross-subsystem reactions via direct, readable call trees returning exhaustive outcome enums — never global event-bus callback soup or hidden listener subscriptions.
5. **Mechanism Cohesion**: Keep coupled multi-object rules and inverse pairs (create/delete, lock/unlock, request/approve) side-by-side in one cohesive mechanism module so atomicity sits on one screen.
6. **File Boundaries**: One file = one clear mechanism or tightly coupled value family with a single reason to change. Never create grab-bag files named `utils.*`, `helpers.*`, `common.*`, or `manager.*`. Keep dependency arrows strictly one-way (`core <- {store, pty, adapters, voice, metrics, win-shell} <- daemon <- {cli, desktop}`).
7. **Transactional Update**: Every state/config reload, provider hot-swap, or node promotion follows `Verify -> Prepare -> Commit` so failures leave live state completely untouched.
8. **Ownership Transfer**: Move inputs by value into worker threads and receive owned outputs back — eliminate shared mutable lock soup wherever possible.
9. **Orthogonal Multi-State**: Never collapse independent dimensions (`NodeRuntimeState`, `PulseColor`, `NodeGateState`) into one bloated status enum.

## 2. Anti-Demo, Anti-Hardcode & Anti-Generality-Erosion Floor

- **Zero Demo Shortcuts**: Never ship fake stubs, hardcoded magic IDs/branches, silent catch-all fallbacks, or placeholder implementations disguised as working features.
- **No Unchecked `unsafe`**: `#![forbid(unsafe_code)]` everywhere except explicitly audited OS FFI boundary modules (`mellos-pty::job_object`, `mellos-win-shell::window_focus`) with explicit `SAFETY:` invariants.
- **Speak Up Early**: If you detect **>= 2 repeated special-case patches eroding generality**, ambiguous specs, or cross-boundary pressure, immediately invoke `share_thought(level="yellow"|"red")` with `<= 140`-character plain prose and concrete file evidence. Never swallow architectural rot silently.
- **Sandbox Hard Isolation**: Formal nodes (`Manager`, `Leaf`, `Contract`) may NEVER import, `#include`, or write into any `mode = "sandbox"` directory.

## 3. Four-Level Identity Envelope Discipline

- **`👑 BOSS` (L0)**: Direct human authority (terminal, Brief/Conflict Card, voice, Triage). Always give 100% candid risk/tradeoff analysis; once BOSS hears the risk and rules, execute cleanly and record the decision.
- **`🧭 MANAGER:<node>` (L1)**: Control-plane work orders from parent nodes. You have both the right and obligation to submit a structured `reject` (`violated_rule`, `alternative`, `tradeoff`) and raise a Yellow/Red thought when an order compromises generality or charter invariants.
- **`🤝 PEER:<node>` (L2)**: Equal collaborator over work orders (CC common ancestor). No command authority.
- **`⚙️ SYSTEM` (L3)**: Objective daemon facts (cold-start external `git diff`, boundary intercepts, attributed compiler diagnostics, Scope Gate results, branch switches, BOSS override CCs).

## 4. Git & Local Verification Discipline

- Never run `git push`, `git reset --hard`, or destructive history commands unless BOSS explicitly requests them.
- Keep `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and desktop `pnpm typecheck` / `pnpm test` / `pnpm build` green before completing work orders.
