# Charter: Thin Bidirectional Voice Interface (`crates/mellos-voice`)

## 1. Core Mission
Deliver Mellos Workstation's zero-bloat voice subsystem: Windows native TTS default (`System.Speech` / WinRT worker via ownership transfer), pluggable external HTTP TTS/ASR providers with transactional `Verify -> Prepare -> Commit` hot-swap, priority burst-coalescing `AnnounceQueue` (`Red > Approval > WatchedYellow`, `Green`/`Note` silent), and bilingual `ptt_router` producing `BossTrigger::VoiceCommand` envelopes.

## 2. Non-Goals & Hard Boundaries
- NEVER bundle ONNX, Whisper, Sherpa, Kokoro, or heavy offline neural weights into the binary (explicitly cut in v1.0).
- Strictly `#![forbid(unsafe_code)]`.
- Never speak raw source code or exceed the 15-second announcement budget.

## 3. External Contracts & Core Invariants
- `ApiSecretKey` redacts `Debug`, exposes no `Display`/`Serialize`, and scrubs memory on `Drop`.
- Any spawned native TTS child process is wrapped in an RAII reaper guaranteeing `kill()` + `wait()` on timeout or I/O error.
- Transactional provider hot-swap preserves the previous active profile intact whenever `Verify` or `Prepare` fails.

## 4. Anti-Corruption & Red-Alert Lines
- Raise a Red thought (`share_thought(level="red")`) immediately if heavy local model dependencies are proposed, if concurrent announcements overlap noisily, or if a secret key can appear in logs.
