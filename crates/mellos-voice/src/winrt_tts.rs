use std::fmt;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use mellos_core::data::node::NodeId;
use mellos_core::data::text::NonEmptyText;
use serde::Serialize;
use thiserror::Error;

pub const MAX_TTS_DURATION_SECS: u8 = 15;
pub const MIN_SPEECH_RATE: i8 = -10;
pub const MAX_SPEECH_RATE: i8 = 10;
pub const MAX_SPEECH_VOLUME: u8 = 100;

/// Deterministic per-node voice routing slot so each directory node speaks in a stable voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct VoiceSlotIndex(pub usize);

impl VoiceSlotIndex {
    /// Computes a stable FNV-1a 64-bit slot index from a canonical `NodeId`.
    pub fn for_node(node_id: &NodeId) -> Self {
        const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
        const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

        let mut hash = FNV_OFFSET_BASIS;
        for byte in node_id.as_str().as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
        Self(usize::try_from(hash & 0xffff_ffff).unwrap_or(0))
    }

    pub const fn pick_index(self, available_voices: usize) -> Option<usize> {
        if available_voices == 0 {
            None
        } else {
            Some(self.0 % available_voices)
        }
    }
}

/// Validated speech rate in Windows `System.Speech` range `[-10..=10]`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SpeechRate(i8);

impl SpeechRate {
    pub const fn clamped(raw: i8) -> Self {
        if raw < MIN_SPEECH_RATE {
            Self(MIN_SPEECH_RATE)
        } else if raw > MAX_SPEECH_RATE {
            Self(MAX_SPEECH_RATE)
        } else {
            Self(raw)
        }
    }

    pub const fn as_i8(self) -> i8 {
        self.0
    }
}

/// Validated speech volume in `[0..=100]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SpeechVolume(u8);

impl SpeechVolume {
    pub const fn clamped(raw: u8) -> Self {
        if raw > MAX_SPEECH_VOLUME {
            Self(MAX_SPEECH_VOLUME)
        } else {
            Self(raw)
        }
    }

    pub const fn as_u8(self) -> u8 {
        self.0
    }
}

impl Default for SpeechVolume {
    fn default() -> Self {
        Self(100)
    }
}

/// Owned speech job transferred by value to the dedicated TTS worker thread (no shared mutable state).
#[derive(Debug, PartialEq, Eq)]
pub struct SpeechRequest {
    pub utterance_id: NonEmptyText,
    pub text: NonEmptyText,
    pub voice_slot: VoiceSlotIndex,
    pub rate: SpeechRate,
    pub volume: SpeechVolume,
    pub max_duration_secs: u8,
}

impl SpeechRequest {
    pub fn new(utterance_id: NonEmptyText, text: NonEmptyText, voice_slot: VoiceSlotIndex) -> Self {
        Self {
            utterance_id,
            text,
            voice_slot,
            rate: SpeechRate::default(),
            volume: SpeechVolume::default(),
            max_duration_secs: MAX_TTS_DURATION_SECS,
        }
    }

    #[must_use]
    pub const fn with_rate(mut self, rate: SpeechRate) -> Self {
        self.rate = rate;
        self
    }

    #[must_use]
    pub const fn with_volume(mut self, volume: SpeechVolume) -> Self {
        self.volume = volume;
        self
    }

    #[must_use]
    pub const fn with_max_duration_secs(mut self, secs: u8) -> Self {
        self.max_duration_secs = if secs == 0 {
            1
        } else if secs > MAX_TTS_DURATION_SECS {
            MAX_TTS_DURATION_SECS
        } else {
            secs
        };
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SpeakOutcome {
    pub utterance_id: NonEmptyText,
    pub backend: &'static str,
    pub voice_used: Option<String>,
}

#[derive(Debug, Error)]
pub enum TtsError {
    #[error("TTS worker thread is shut down")]
    WorkerClosed,
    #[error("failed to spawn TTS worker thread: {source}")]
    ThreadSpawnFailed {
        #[source]
        source: std::io::Error,
    },
    #[error("native Windows TTS execution failed: {reason}")]
    BackendFailed { reason: String },
    #[error("native Windows TTS timed out after {timeout_secs}s")]
    TimedOut { timeout_secs: u8 },
    #[error("Windows native TTS backend is only supported on Windows")]
    UnsupportedPlatform,
}

/// Injectable blocking TTS boundary owned exclusively by `WinRtTtsWorker`'s dedicated thread.
pub trait SpeechBackend: Send + 'static {
    fn backend_name(&self) -> &'static str;
    fn speak_blocking(&mut self, request: SpeechRequest) -> Result<SpeakOutcome, TtsError>;
}

/// Native Windows zero-bloat TTS backend (`System.Speech.Synthesis.SpeechSynthesizer` boundary).
///
/// Spoken text is passed strictly via UTF-8 stdin (never interpolated into shell command strings)
/// so arbitrary Unicode, quotes, or symbols cannot cause script injection.
#[derive(Debug, Default, Clone, Copy)]
pub struct WinRtTtsBackend;

#[cfg(windows)]
const WIN_SPEECH_SCRIPT: &str = r"
[Console]::InputEncoding = [System.Text.Encoding]::UTF8
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Speech
$text = [Console]::In.ReadToEnd()
if ([string]::IsNullOrWhiteSpace($text)) { exit 0 }
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
try {
    $voices = @($synth.GetInstalledVoices() | Where-Object { $_.Enabled })
    $selected = ''
    if ($voices.Count -gt 0) {
        $slot = 0
        [void][int]::TryParse($env:MELLOS_TTS_VOICE_SLOT, [ref]$slot)
        $idx = [Math]::Abs($slot) % $voices.Count
        $selected = $voices[$idx].VoiceInfo.Name
        $synth.SelectVoice($selected)
    }
    $rate = 0
    [void][int]::TryParse($env:MELLOS_TTS_RATE, [ref]$rate)
    $synth.Rate = [Math]::Max(-10, [Math]::Min(10, $rate))
    $vol = 100
    [void][int]::TryParse($env:MELLOS_TTS_VOLUME, [ref]$vol)
    $synth.Volume = [Math]::Max(0, [Math]::Min(100, $vol))
    $synth.Speak($text)
    if ($selected -ne '') { [Console]::Out.Write($selected) }
} finally {
    $synth.Dispose()
}
";

#[cfg(windows)]
const WIN_LIST_VOICES_SCRIPT: &str = r"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
try {
    $synth.GetInstalledVoices() | Where-Object { $_.Enabled } | ForEach-Object { $_.VoiceInfo.Name }
} finally {
    $synth.Dispose()
}
";

impl WinRtTtsBackend {
    /// Lists enabled Windows system voices installed on the local machine.
    #[cfg(windows)]
    pub fn list_installed_voices() -> Result<Vec<String>, TtsError> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let output = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                WIN_LIST_VOICES_SCRIPT,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|err| TtsError::BackendFailed {
                reason: err.to_string(),
            })?;

        if !output.status.success() {
            return Err(TtsError::BackendFailed {
                reason: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }

        let voices = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        Ok(voices)
    }

    #[cfg(not(windows))]
    pub fn list_installed_voices() -> Result<Vec<String>, TtsError> {
        Err(TtsError::UnsupportedPlatform)
    }
}

#[cfg(windows)]
/// RAII guard guaranteeing a spawned PowerShell TTS child is always killed and reaped on early exit.
struct ChildReaper {
    child: Option<std::process::Child>,
}

#[cfg(windows)]
impl ChildReaper {
    const fn new(child: std::process::Child) -> Self {
        Self { child: Some(child) }
    }

    fn as_mut(&mut self) -> &mut std::process::Child {
        self.child
            .as_mut()
            .expect("ChildReaper still owns child before completion")
    }

    fn read_outputs_and_reap(mut self) -> (String, String) {
        use std::io::Read;

        let mut child = self
            .child
            .take()
            .expect("ChildReaper disarmed strictly once");
        let mut stdout_buf = String::new();
        if let Some(mut out) = child.stdout.take() {
            let _ = out.read_to_string(&mut stdout_buf);
        }
        let mut stderr_buf = String::new();
        if let Some(mut err_pipe) = child.stderr.take() {
            let _ = err_pipe.read_to_string(&mut stderr_buf);
        }
        let _ = child.wait();
        (stdout_buf, stderr_buf)
    }
}

#[cfg(windows)]
impl Drop for ChildReaper {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl SpeechBackend for WinRtTtsBackend {
    fn backend_name(&self) -> &'static str {
        "winrt"
    }

    #[cfg(windows)]
    fn speak_blocking(&mut self, request: SpeechRequest) -> Result<SpeakOutcome, TtsError> {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let spawned = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                WIN_SPEECH_SCRIPT,
            ])
            .env("MELLOS_TTS_VOICE_SLOT", request.voice_slot.0.to_string())
            .env("MELLOS_TTS_RATE", request.rate.as_i8().to_string())
            .env("MELLOS_TTS_VOLUME", request.volume.as_u8().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|err| TtsError::BackendFailed {
                reason: err.to_string(),
            })?;

        let mut reaper = ChildReaper::new(spawned);

        if let Some(mut stdin) = reaper.as_mut().stdin.take() {
            stdin
                .write_all(request.text.as_str().as_bytes())
                .map_err(|err| TtsError::BackendFailed {
                    reason: err.to_string(),
                })?;
        }

        let deadline = Instant::now() + Duration::from_secs(u64::from(request.max_duration_secs));
        loop {
            match reaper.as_mut().try_wait() {
                Ok(Some(status)) => {
                    let (stdout_buf, stderr_buf) = reaper.read_outputs_and_reap();
                    if !status.success() {
                        return Err(TtsError::BackendFailed {
                            reason: stderr_buf.trim().to_owned(),
                        });
                    }
                    let voice_used = {
                        let trimmed = stdout_buf.trim();
                        if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed.to_owned())
                        }
                    };
                    return Ok(SpeakOutcome {
                        utterance_id: request.utterance_id,
                        backend: self.backend_name(),
                        voice_used,
                    });
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        return Err(TtsError::TimedOut {
                            timeout_secs: request.max_duration_secs,
                        });
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(err) => {
                    return Err(TtsError::BackendFailed {
                        reason: err.to_string(),
                    });
                }
            }
        }
    }

    #[cfg(not(windows))]
    fn speak_blocking(&mut self, _request: SpeechRequest) -> Result<SpeakOutcome, TtsError> {
        Err(TtsError::UnsupportedPlatform)
    }
}

/// Move-only single-collection handle for an asynchronous speech request running on `WinRtTtsWorker`.
pub struct SpeakTicket {
    rx: mpsc::Receiver<Result<SpeakOutcome, TtsError>>,
}

impl SpeakTicket {
    pub fn wait(self) -> Result<SpeakOutcome, TtsError> {
        self.rx.recv().map_err(|_| TtsError::WorkerClosed)?
    }

    pub fn wait_timeout(self, timeout: Duration) -> Result<SpeakOutcome, TtsError> {
        match self.rx.recv_timeout(timeout) {
            Ok(res) => res,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(TtsError::TimedOut {
                timeout_secs: u8::try_from(timeout.as_secs()).unwrap_or(MAX_TTS_DURATION_SECS),
            }),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(TtsError::WorkerClosed),
        }
    }
}

impl fmt::Debug for SpeakTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpeakTicket").finish_non_exhaustive()
    }
}

enum WorkerCommand {
    Speak {
        request: SpeechRequest,
        reply: mpsc::SyncSender<Result<SpeakOutcome, TtsError>>,
    },
    Shutdown,
}

/// Dedicated background TTS thread using pure value ownership transfer (zero shared mutable state).
pub struct WinRtTtsWorker {
    tx: Option<mpsc::Sender<WorkerCommand>>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl fmt::Debug for WinRtTtsWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WinRtTtsWorker")
            .field("active", &self.tx.is_some())
            .finish_non_exhaustive()
    }
}

impl WinRtTtsWorker {
    pub fn spawn_default() -> Result<Self, TtsError> {
        Self::spawn_with_backend(WinRtTtsBackend)
    }

    pub fn spawn_with_backend<B: SpeechBackend>(mut backend: B) -> Result<Self, TtsError> {
        let (tx, rx) = mpsc::channel::<WorkerCommand>();
        let handle = thread::Builder::new()
            .name("mellos-winrt-tts".to_owned())
            .spawn(move || {
                for command in rx {
                    match command {
                        WorkerCommand::Speak { request, reply } => {
                            let outcome = backend.speak_blocking(request);
                            let _ = reply.send(outcome);
                        }
                        WorkerCommand::Shutdown => break,
                    }
                }
            })
            .map_err(|source| TtsError::ThreadSpawnFailed { source })?;

        Ok(Self {
            tx: Some(tx),
            join: Mutex::new(Some(handle)),
        })
    }

    /// Transfers `request` by value to the worker thread without blocking the caller.
    pub fn submit(&self, request: SpeechRequest) -> Result<SpeakTicket, TtsError> {
        let tx = self.tx.as_ref().ok_or(TtsError::WorkerClosed)?;
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        tx.send(WorkerCommand::Speak {
            request,
            reply: reply_tx,
        })
        .map_err(|_| TtsError::WorkerClosed)?;
        Ok(SpeakTicket { rx: reply_rx })
    }

    /// Gracefully stops and joins the worker thread (idempotent).
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(WorkerCommand::Shutdown);
        }
        let handle = self
            .join
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(join) = handle {
            let _ = join.join();
        }
    }
}

impl Drop for WinRtTtsWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}
