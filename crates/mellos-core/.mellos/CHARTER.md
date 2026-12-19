# Charter: Pure Functional Domain Core (`crates/mellos-core`)

## 1. Core Mission
Own the zero-I/O pure functional domain kernel of Mellos Workstation: strong value types (`paths`, `secret`, `node`, `tree`, `identity`, `thought`, `work_order`, `waiver`, `project`, `timestamp`), strict TOML boundary parsers (`parse/`), and pure rule engines (`path_ownership`, `directory_lifecycle`, `scope_gate`, `pulse_routing`, `work_order_transition`, `charter_compiler`, `voice_policy`, `build_attribution`).

## 2. Non-Goals & Hard Boundaries
- ZERO filesystem, network, clock (`SystemTime::now`), or subprocess I/O — all timestamps and external inputs must be passed explicitly.
- ZERO dependencies on any sibling crate (`mellos-store`, `mellos-daemon`, etc.).
- Strictly `#![forbid(unsafe_code)]`.

## 3. External Contracts & Core Invariants
- `TreeTopology` is valid by construction (root is `Manager`, non-Managers have zero managed children, formal nodes never depend on `Sandbox`, Manager `own_writable_globs` never invade child subtrees).
- `SessionToken` and `DaemonKey` never leak plaintext (no `Display`/`Serialize`, redacted `Debug`, constant-time `matches()`, zeroing `Drop`).
- `BossApprovalProof` is unforgeable outside BOSS authority; `RejectionPayload` guarantees non-empty `violated_rule`, `alternative`, and `tradeoff`.
- All JSON serialization strictly matches `docs/plans/wire-protocol.md` (e.g., RFC 3339 `TimestampMs`, `"winrt"`, `"escalated"`).

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if asked to add I/O, weaken a valid-by-construction invariant with raw booleans/strings, or collapse orthogonal states (`NodeRuntimeState` / `PulseColor` / `NodeGateState`).
