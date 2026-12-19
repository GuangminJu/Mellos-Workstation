# Rust crates

Owns the dependency direction between the crates: `core` is used by `store`, `pty`, `adapters` and `win-shell`, and the daemon composes them. The CLI and the desktop shell talk to the daemon only over its HTTP and WebSocket interface.
