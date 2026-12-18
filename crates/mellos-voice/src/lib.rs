//! Thin voice layer (zero bundled heavy ONNX/Whisper models):
//! - Windows native WinRT / System.Speech TTS default on a dedicated worker thread
//! - Pluggable external HTTP TTS/ASR client with redacted secrets and transactional hot-swap
//! - Priority announcement queue (`Red > Approval > WatchedYellow`, burst coalescing, `<= 15s`)
//! - Spoken transcript router targeting `TreeTopology` nodes with `BossTrigger::VoiceCommand` envelopes

#![forbid(unsafe_code)]

pub mod announce_queue;
pub mod ptt_router;
pub mod remote_provider;
pub mod secret;
pub mod winrt_tts;
