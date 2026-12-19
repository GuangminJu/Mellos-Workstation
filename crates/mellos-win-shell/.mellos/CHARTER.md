# Charter: Windows Shell Integration (`crates/mellos-win-shell`)

## 1. Core Mission
Provide zero-admin Windows Explorer context-menu registration under `HKCU\Software\Classes\Directory\shell\MellosOpen` and `Directory\Background\shell\MellosOpen`, copyable IDE external-tool snippets (VS Code, JetBrains Rider, Visual Studio), and single-instance desktop window foreground activation.

## 2. Non-Goals & Hard Boundaries
- NEVER re-introduce Win11 MSIX Sparse Package or COM `IExplorerCommand` DLL complexity (explicitly cut in v1.0).
- NEVER require UAC elevation or write to `HKLM`.
- Any required Win32 `unsafe` FFI MUST remain strictly localized inside `src/window_focus.rs` with explicit `SAFETY:` invariants.

## 3. External Contracts & Core Invariants
- Context menu install/inspect/uninstall accepts an injectable `RegistryBasePath` so tests verify real HKCU operations strictly inside an isolated scratch subkey without touching the user's Explorer menu.
- Uninstall removes all Mellos keys cleanly with zero stale leftover subkeys.

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if tests mutate real Explorer registry paths, if elevation becomes required, or if `unsafe` leaks outside `window_focus.rs`.
