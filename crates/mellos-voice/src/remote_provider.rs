use std::collections::BTreeMap;
use std::fmt;
use std::sync::RwLock;
use std::time::Duration;

use mellos_core::data::project::{AsrProvider, TtsProvider, VoiceConfig};
use mellos_core::data::text::NonEmptyText;
use reqwest::header::AUTHORIZATION;
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

use crate::ptt_router::{HotkeyError, HotkeySpec};
use crate::secret::{ApiSecretError, ApiSecretKey};

pub const DEFAULT_HTTP_VOICE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Error)]
pub enum RemoteVoiceError {
    #[error("HTTP TTS provider selected but [voice.tts_http] config is missing")]
    MissingTtsHttpConfig,
    #[error("HTTP ASR provider selected but [voice.asr_http] config is missing")]
    MissingAsrHttpConfig,
    #[error("invalid endpoint URL '{raw}': {reason}")]
    InvalidEndpointUrl { raw: String, reason: String },
    #[error("endpoint URL scheme '{scheme}' is not allowed (expected http or https)")]
    UnsupportedUrlScheme { scheme: String },
    #[error("environment variable '{env_var}' referenced for voice API key is not set")]
    MissingApiKeyEnv { env_var: String },
    #[error("invalid voice API key in environment variable '{env_var}': {source}")]
    InvalidApiKey {
        env_var: String,
        #[source]
        source: ApiSecretError,
    },
    #[error("invalid PTT hotkey in voice config: {0}")]
    InvalidHotkey(#[from] HotkeyError),
    #[error("failed to build HTTP client: {reason}")]
    ClientBuildFailed { reason: String },
    #[error("provider verification failed: {reason}")]
    VerificationFailed { reason: String },
    #[error("HTTP TTS is not active on the current voice profile")]
    HttpTtsNotActive,
    #[error("HTTP ASR is not active on the current voice profile")]
    HttpAsrNotActive,
    #[error("HTTP request to voice provider failed: {reason}")]
    HttpRequestFailed { reason: String },
    #[error("voice provider returned HTTP error status {status}: {body_preview}")]
    HttpStatusError { status: u16, body_preview: String },
    #[error("voice provider returned empty or invalid payload: {reason}")]
    InvalidResponsePayload { reason: String },
}

/// Valid-by-construction HTTP/HTTPS endpoint URL for remote TTS/ASR providers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEndpointUrl(Url);

impl RemoteEndpointUrl {
    pub fn parse(raw: &str) -> Result<Self, RemoteVoiceError> {
        let trimmed = raw.trim();
        let parsed = Url::parse(trimmed).map_err(|err| RemoteVoiceError::InvalidEndpointUrl {
            raw: raw.to_owned(),
            reason: err.to_string(),
        })?;
        match parsed.scheme() {
            "http" | "https" => {}
            other => {
                return Err(RemoteVoiceError::UnsupportedUrlScheme {
                    scheme: other.to_owned(),
                });
            }
        }
        if parsed.host_str().is_none() {
            return Err(RemoteVoiceError::InvalidEndpointUrl {
                raw: raw.to_owned(),
                reason: "URL must include a host".to_owned(),
            });
        }
        Ok(Self(parsed))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Dependency-injected environment lookup so secret resolution is testable without mutating globals.
pub trait EnvLookup {
    fn get_var(&self, key: &str) -> Option<String>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemEnvLookup;

impl EnvLookup for SystemEnvLookup {
    fn get_var(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }
}

#[derive(Debug, Default, Clone)]
pub struct MapEnvLookup {
    vars: BTreeMap<String, String>,
}

impl MapEnvLookup {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_var(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.vars.insert(key.into(), value.into());
        self
    }
}

impl EnvLookup for MapEnvLookup {
    fn get_var(&self, key: &str) -> Option<String> {
        self.vars.get(key).cloned()
    }
}

/// Optional verification hook executed during the `Verify` phase before transactional `Commit`.
pub trait ProfileVerifier {
    fn verify(&self, prepared: &PreparedVoiceProfile) -> Result<(), String>;
}

#[derive(Debug, Clone)]
pub struct PreparedHttpTts {
    pub endpoint: RemoteEndpointUrl,
    pub voice_id: Option<NonEmptyText>,
    pub api_key: Option<ApiSecretKey>,
}

#[derive(Debug, Clone)]
pub struct PreparedHttpAsr {
    pub endpoint: RemoteEndpointUrl,
    pub model: Option<NonEmptyText>,
    pub api_key: Option<ApiSecretKey>,
}

#[derive(Debug, Clone)]
pub enum ActiveTtsBackend {
    WinRt,
    Http(PreparedHttpTts),
}

#[derive(Debug, Clone)]
pub enum ActiveAsrBackend {
    None,
    Http(PreparedHttpAsr),
}

/// Raw audio bytes returned by an external HTTP TTS provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SynthesizedAudio {
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// Audio payload submitted to an external HTTP ASR transcription endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioUpload {
    pub filename: NonEmptyText,
    pub mime_type: NonEmptyText,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Serialize)]
struct OpenAiTtsPayload<'a> {
    model: &'static str,
    input: &'a str,
    voice: &'a str,
}

#[derive(Debug, Deserialize)]
struct OpenAiAsrResponse {
    text: String,
}

/// Valid-by-construction prepared voice profile produced by `Verify -> Prepare` before `Commit`.
#[derive(Clone)]
pub struct PreparedVoiceProfile {
    config: VoiceConfig,
    hotkey: HotkeySpec,
    tts: ActiveTtsBackend,
    asr: ActiveAsrBackend,
    client: reqwest::Client,
}

impl fmt::Debug for PreparedVoiceProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedVoiceProfile")
            .field("enabled", &self.config.enabled)
            .field("announce_policy", &self.config.announce_policy)
            .field("hotkey", &self.hotkey)
            .field("tts", &self.tts)
            .field("asr", &self.asr)
            .finish_non_exhaustive()
    }
}

impl PreparedVoiceProfile {
    /// Executes phases 1 (`Verify`) and 2 (`Prepare`) locally without touching any live slot.
    pub fn prepare(
        config: VoiceConfig,
        env: &dyn EnvLookup,
        verifier: Option<&dyn ProfileVerifier>,
    ) -> Result<Self, RemoteVoiceError> {
        let hotkey = HotkeySpec::parse(config.ptt_hotkey.as_str())?;

        let tts = match config.tts_provider {
            TtsProvider::WinRt => ActiveTtsBackend::WinRt,
            TtsProvider::Http => {
                let http_cfg = config
                    .tts_http
                    .as_ref()
                    .ok_or(RemoteVoiceError::MissingTtsHttpConfig)?;
                let endpoint = RemoteEndpointUrl::parse(http_cfg.endpoint_url.as_str())?;
                let api_key = resolve_optional_secret(http_cfg.api_key_env.as_ref(), env)?;
                ActiveTtsBackend::Http(PreparedHttpTts {
                    endpoint,
                    voice_id: http_cfg.voice_id.clone(),
                    api_key,
                })
            }
        };

        let asr = match config.asr_provider {
            AsrProvider::None => ActiveAsrBackend::None,
            AsrProvider::Http => {
                let http_cfg = config
                    .asr_http
                    .as_ref()
                    .ok_or(RemoteVoiceError::MissingAsrHttpConfig)?;
                let endpoint = RemoteEndpointUrl::parse(http_cfg.endpoint_url.as_str())?;
                let api_key = resolve_optional_secret(http_cfg.api_key_env.as_ref(), env)?;
                ActiveAsrBackend::Http(PreparedHttpAsr {
                    endpoint,
                    model: http_cfg.model.clone(),
                    api_key,
                })
            }
        };

        let client = reqwest::Client::builder()
            .timeout(DEFAULT_HTTP_VOICE_TIMEOUT)
            .build()
            .map_err(|err| RemoteVoiceError::ClientBuildFailed {
                reason: err.to_string(),
            })?;

        let prepared = Self {
            config,
            hotkey,
            tts,
            asr,
            client,
        };

        if let Some(check) = verifier {
            check
                .verify(&prepared)
                .map_err(|reason| RemoteVoiceError::VerificationFailed { reason })?;
        }

        Ok(prepared)
    }

    pub const fn config(&self) -> &VoiceConfig {
        &self.config
    }

    pub const fn hotkey(&self) -> &HotkeySpec {
        &self.hotkey
    }

    pub const fn tts_backend(&self) -> &ActiveTtsBackend {
        &self.tts
    }

    pub const fn asr_backend(&self) -> &ActiveAsrBackend {
        &self.asr
    }

    /// Synthesizes spoken audio bytes through the prepared external HTTP TTS endpoint.
    pub async fn synthesize_http(
        &self,
        text: &NonEmptyText,
        voice_override: Option<&str>,
    ) -> Result<SynthesizedAudio, RemoteVoiceError> {
        let ActiveTtsBackend::Http(cfg) = &self.tts else {
            return Err(RemoteVoiceError::HttpTtsNotActive);
        };

        let voice = voice_override
            .or_else(|| cfg.voice_id.as_ref().map(NonEmptyText::as_str))
            .unwrap_or("alloy");
        let payload = OpenAiTtsPayload {
            model: "tts-1",
            input: text.as_str(),
            voice,
        };

        let mut req = self.client.post(cfg.endpoint.as_str()).json(&payload);
        if let Some(secret) = &cfg.api_key {
            let header =
                secret
                    .bearer_header_value()
                    .map_err(|source| RemoteVoiceError::InvalidApiKey {
                        env_var: "tts_http.api_key_env".to_owned(),
                        source,
                    })?;
            req = req.header(AUTHORIZATION, header);
        }

        let response = req
            .send()
            .await
            .map_err(|err| RemoteVoiceError::HttpRequestFailed {
                reason: err.to_string(),
            })?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(RemoteVoiceError::HttpStatusError {
                status: status.as_u16(),
                body_preview: body.chars().take(200).collect(),
            });
        }

        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|val| val.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        let bytes = response
            .bytes()
            .await
            .map_err(|err| RemoteVoiceError::HttpRequestFailed {
                reason: err.to_string(),
            })?
            .to_vec();

        if bytes.is_empty() {
            return Err(RemoteVoiceError::InvalidResponsePayload {
                reason: "TTS endpoint returned 0 audio bytes".to_owned(),
            });
        }

        Ok(SynthesizedAudio {
            content_type,
            bytes,
        })
    }

    /// Transcribes spoken audio bytes through the prepared external HTTP ASR endpoint.
    pub async fn transcribe_http(
        &self,
        audio: AudioUpload,
    ) -> Result<NonEmptyText, RemoteVoiceError> {
        let ActiveAsrBackend::Http(cfg) = &self.asr else {
            return Err(RemoteVoiceError::HttpAsrNotActive);
        };

        if audio.bytes.is_empty() {
            return Err(RemoteVoiceError::InvalidResponsePayload {
                reason: "audio upload cannot be empty".to_owned(),
            });
        }

        let file_part = Part::bytes(audio.bytes)
            .file_name(audio.filename.as_str().to_owned())
            .mime_str(audio.mime_type.as_str())
            .map_err(|err| RemoteVoiceError::InvalidResponsePayload {
                reason: err.to_string(),
            })?;
        let mut form = Form::new().part("file", file_part);
        if let Some(model) = &cfg.model {
            form = form.text("model", model.as_str().to_owned());
        }

        let mut req = self.client.post(cfg.endpoint.as_str()).multipart(form);
        if let Some(secret) = &cfg.api_key {
            let header =
                secret
                    .bearer_header_value()
                    .map_err(|source| RemoteVoiceError::InvalidApiKey {
                        env_var: "asr_http.api_key_env".to_owned(),
                        source,
                    })?;
            req = req.header(AUTHORIZATION, header);
        }

        let response = req
            .send()
            .await
            .map_err(|err| RemoteVoiceError::HttpRequestFailed {
                reason: err.to_string(),
            })?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(RemoteVoiceError::HttpStatusError {
                status: status.as_u16(),
                body_preview: body.chars().take(200).collect(),
            });
        }

        let raw_body =
            response
                .text()
                .await
                .map_err(|err| RemoteVoiceError::HttpRequestFailed {
                    reason: err.to_string(),
                })?;

        let parsed_text = if let Ok(json) = serde_json::from_str::<OpenAiAsrResponse>(&raw_body) {
            json.text
        } else {
            raw_body
        };

        NonEmptyText::parse(&parsed_text).map_err(|err| RemoteVoiceError::InvalidResponsePayload {
            reason: err.to_string(),
        })
    }
}

fn resolve_optional_secret(
    env_var: Option<&NonEmptyText>,
    env: &dyn EnvLookup,
) -> Result<Option<ApiSecretKey>, RemoteVoiceError> {
    let Some(var_name) = env_var else {
        return Ok(None);
    };
    let raw = env
        .get_var(var_name.as_str())
        .ok_or_else(|| RemoteVoiceError::MissingApiKeyEnv {
            env_var: var_name.as_str().to_owned(),
        })?;
    let parsed = ApiSecretKey::parse(&raw).map_err(|source| RemoteVoiceError::InvalidApiKey {
        env_var: var_name.as_str().to_owned(),
        source,
    })?;
    Ok(Some(parsed))
}

/// Transactional `Verify -> Prepare -> Commit` holder for hot-swapping active voice providers.
///
/// Always holds a valid `PreparedVoiceProfile`; failed reloads leave the live provider untouched.
#[derive(Debug)]
pub struct VoiceProviderSlot {
    current: RwLock<PreparedVoiceProfile>,
}

impl VoiceProviderSlot {
    pub const fn new(initial: PreparedVoiceProfile) -> Self {
        Self {
            current: RwLock::new(initial),
        }
    }

    /// Returns a cheap cloned snapshot (`reqwest::Client` shares its internal connection pool via `Arc`).
    pub fn snapshot(&self) -> PreparedVoiceProfile {
        self.current
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Phase 3 (`Commit`): infallible atomic swap accepting only an already-prepared profile.
    pub fn commit(&self, prepared: PreparedVoiceProfile) -> PreparedVoiceProfile {
        let mut guard = self
            .current
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::replace(&mut *guard, prepared)
    }

    /// Full transactional hot-swap (`Verify -> Prepare -> Commit`).
    ///
    /// On any verification or preparation error, the previous profile remains completely intact.
    pub fn reload(
        &self,
        next_config: VoiceConfig,
        env: &dyn EnvLookup,
        verifier: Option<&dyn ProfileVerifier>,
    ) -> Result<PreparedVoiceProfile, RemoteVoiceError> {
        let prepared = PreparedVoiceProfile::prepare(next_config, env, verifier)?;
        let previous = self.commit(prepared);
        Ok(previous)
    }
}
