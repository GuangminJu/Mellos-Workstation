# Charter: SQLite WAL Battlefield Store (`crates/mellos-store`)

## 1. Core Mission
Own crash/reboot-resilient SQLite WAL persistence (`rusqlite` bundled), versioned transactional schema migrations, and single-purpose scoped-borrow repositories (`workspaces`, `sessions`, `thoughts`, `work_orders`, `approvals`, `timeline`, `metrics_repo`) keyed cleanly by `(workspace_id, branch, node_id)`.

## 2. Non-Goals & Hard Boundaries
- No god-struct database manager; every aggregate owns its dedicated repository file.
- No business rule duplication from `mellos-core`; no HTTP/WS/PTY/process I/O.
- Strictly `#![forbid(unsafe_code)]`.

## 3. External Contracts & Core Invariants
- Every row decoded at the SQLite boundary uses checked integer/timestamp conversion (`StoreError::CorruptRecord` on negative or malformed rows; never unchecked signed/unsigned casts).
- Zero unvalidated raw JSON string blobs exposed in repository structs — decode into typed `Vec<...>` records (`AntiDemoFindingRecord`, `IllegalDependencyRecord`, `SandboxViolationRecord`, `AttributedDiagnostic`).
- Waivers persist full `pending_boss` / `approved` / `rejected` lifecycle across restarts with `BossApprovalProof` required for approval.

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if a schema change breaks reboot state restoration, bypasses `BossApprovalProof`, or leaks untyped raw JSON strings across repository boundaries.
