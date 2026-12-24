# Rust crates

负责各 crate 之间的依赖方向与公共边界：`mellos-core` 保持纯领域无 I/O，供 `mellos-store`、`mellos-pty`、`mellos-adapters`、`mellos-win-shell`、`mellos-daemon`、`mellos-cli` 及桌面端单向依赖；`mellos-daemon` 组合 `core`、`store`、`pty` 与 `adapters`；`mellos-cli` 与桌面端仅通过 HTTP/WebSocket 与 `mellos-daemon` 通信（`mellos-cli` 仅在离线本地命令中使用 `mellos-core` 与 `mellos-win-shell`，不依赖 `mellos-adapters` 或 `mellos-pty`）。
