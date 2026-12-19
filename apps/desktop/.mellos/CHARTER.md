# Charter: Desktop Command Studio & Thin Tauri Shell (`apps/desktop`)

## 1. Core Mission
Deliver the studio-grade dark-engineering desktop frontend (React 19 + TypeScript + Vite + `xterm.js`) and ultra-thin standalone Tauri v2 shell (`src-tauri/`): Top Command Bar, Studio (Living Pulse Tree, 3-Second Brief & Conflict Comparison Card with `Ctrl+V` screenshot paste, split `xterm.js` terminal, 4-tab inspector), Global Topology Map, War Room Triage Inbox, and Quick Popup mode.

## 2. Non-Goals & Hard Boundaries
- NEVER proxy PTY byte streams through Tauri IPC; `xterm.js` connects directly to `mellosd` over binary WebSocket (`/ws/pty/:pty_id`).
- NEVER import Rust backend crates (`crates/**`) directly; communicate solely over `docs/plans/wire-protocol.md`.
- Keep dev preview harness strictly isolated and code-split under `src/preview/` (`?preview=1` only), with zero preview branches in live production code.

## 3. External Contracts & Core Invariants
- Runtime boundary decoders (`src/api/`) validate all HTTP/WS payloads with zero unsafe JSON/brand casts; WebSocket auth fails closed when `POST /api/v1/auth/ws-ticket` fails.
- `WebglContextPool` caps active `@xterm/addon-webgl` instances at 4 with LRU eviction, async/sync `onContextLoss` DOM fallback, and `releaseAll()` on unmount.
- Keep `pnpm typecheck`, `pnpm test`, `pnpm build`, and `src-tauri` `cargo check`/`test`/`clippy -D warnings` green.

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if UI DTOs drift from `docs/plans/wire-protocol.md`, if preview logic leaks into live handlers, or if any module grows into a monolithic god-file.
