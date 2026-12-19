# Charter: Dual-Track Quality Gate & Metrics (`crates/mellos-metrics`)

## 1. Core Mission
Implement Track-A deterministic quality telemetry (`tree-sitter` 4-language structural scanner with anti-gaming short-function ratio & deltas, `git log --numstat` churn x complexity hotspots, C++ `#include` boundary + Sandbox isolation + `clang-tidy` plugin, Rust/TS/Python diagnostic parsers) and Track-B strictly read-only cross-vendor anti-demo soft review.

## 2. Non-Goals & Hard Boundaries
- NEVER synthesize a single composite quality score (prevents Goodhart gaming).
- Track-B anti-demo reviewers are STRICTLY READ-ONLY and may never edit repository files.
- Strictly `#![forbid(unsafe_code)]`.

## 3. External Contracts & Core Invariants
- `cpp_plugin` enforces `TreeTopology` `allowed_deps`, Contract `allowed_readers`, `public_api_globs` private-header protection, `Contract -> Frozen` vendor access, and hard formal-to-`Sandbox` isolation, while degrading smoothly when `compile_commands.json` or `clang-tidy` is absent.
- `anti_demo_review` parses direct JSON, Claude/Agy envelopes (`structured_output`/`result`), and multi-line Codex JSONL streams into `mellos_store::metrics_repo::AntiDemoFindingRecord` with the exact 5-variant `AntiDemoCategory`.

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if a single composite score is requested, if a missing C++ `compile_commands.json` hard-fails builds, or if a formal node references a `Sandbox` path undetected.
