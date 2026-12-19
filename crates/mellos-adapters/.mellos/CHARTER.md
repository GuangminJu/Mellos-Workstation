# Charter: Multi-Agent CLI Adapters (`crates/mellos-adapters`)

## 1. Core Mission
Provide the capability-driven `AgentAdapter` layer supporting verified local CLI flags for `agy` (`1.6.0`), `codex` (`0.159.2`), `claude` (`2.1.312`), and boundary-parsed custom `generic` CLIs (`agents.toml`), plus ephemeral runtime materialization (`%LOCALAPPDATA%\mellos\runtime\<session_id>`), strict `<= 10`-line `HANDOFF.md` construction, failover hot-swap planning, and hook output formatting.

## 2. Non-Goals & Hard Boundaries
- Never pollute repository files or user global CLI settings (`~/.claude`, `~/.codex`) with session-specific hook/MCP configs.
- Strictly `#![forbid(unsafe_code)]`.
- Never scatter `if agent == "..."` logic into orchestrators — expose declarative `AdapterCapabilities` and truthful `BoundaryLevel`.

## 3. External Contracts & Core Invariants
- `SecretEnvVar` zeroes `Vec<u8>` bytes on `Drop` and forbids `Display`/`Serialize` (pinned by `compile_fail` doctests).
- Variadic CLI flags (`codex -i`, `claude --add-dir`) emit `--` before positional arguments so session IDs and prompts are never consumed as paths.
- Bare terminal runs without `MELLOS_TOKEN` always short-circuit to zero-pollution allow (`evaluate_bare_run_passthrough`); `agy` fail-open denies always exit 0 with JSON stdout.

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if an unverified CLI flag is assumed without probing, if repo files would be dirtied by adapter launch configs, or if `HANDOFF.md` exceeds 10 lines.
