# Charter: Local Control-Plane Daemon (`crates/mellos-daemon` / `mellosd`)

## 1. Core Mission
Compose all Mellos backend libraries into the resident `mellosd` daemon: loopback-only HTTP REST + WebSocket server strictly matching `docs/plans/wire-protocol.md`, explicit direct-reaction orchestration, multi-workspace & `.git/HEAD` branch-switch isolation, subtree write locking + Scope Gate commits, serialized singleflight build/test runner with `resolve_owner` attribution, concurrency cap & Emergency Brake, `Ctrl+V` screenshot staging, and crash/reboot SQLite WAL recovery.

## 2. Non-Goals & Hard Boundaries
- NEVER bind to `0.0.0.0` or non-loopback interfaces; NEVER bypass `Origin` whitelist or mix `X-Mellos-Key` with `Bearer MELLOS_TOKEN` routes.
- NEVER build callback/event-bus soup — drive every cross-subsystem reaction explicitly in one readable call tree.
- NEVER auto-run `git push` or destructive git history commands.
- Strictly `#![forbid(unsafe_code)]`.

## 3. External Contracts & Core Invariants
- Strictly implements every REST path, `:node` percent-decoding (`~root`), error code, 12-variant `/ws/events` + unwrapped `Pong` frame, binary + JSON `/ws/pty/:pty_id` framing, and all 12+1 agent tools specified in `docs/plans/wire-protocol.md`.
- Only authenticated BOSS endpoints may construct `BossApprovalProof` or approve non-empty directory deletions / waivers.
- Sessions are indexed by `(workspace_id, branch, node_id)` and survive GUI reloads cleanly.

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if an endpoint drifts from `wire-protocol.md`, if auth/Origin checks weaken, or if an orchestration module balloons into a monolithic god-manager.
