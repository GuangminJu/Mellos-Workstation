use std::path::{Path, PathBuf};
use std::time::Duration;

use mellos_adapters::adapter::LoopbackDaemonUrl;
use mellos_pty::protocol::PtyId;
use reqwest::header::AUTHORIZATION;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::credentials::{
    CredentialError, DAEMON_KEY_HEADER, DaemonRuntimePaths, RedactedDaemonKey,
    RedactedSessionToken, RedactedWsTicket,
};

pub const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Error)]
pub enum DaemonClientError {
    #[error("credential error: {0}")]
    Credential(#[from] CredentialError),
    #[error("failed to read daemon discovery file '{path}': {detail}")]
    DiscoveryReadFailed { path: PathBuf, detail: String },
    #[error("invalid daemon.json discovery metadata: {detail}")]
    DiscoveryInvalid { detail: String },
    #[error("daemon host '{host}' is not loopback 127.0.0.1")]
    NonLoopbackHost { host: String },
    #[error("daemon port must be > 0")]
    InvalidPort,
    #[error("invalid MELLOS_DAEMON_URL '{url}': must be http://127.0.0.1:<port>")]
    InvalidDaemonUrl { url: String },
    #[error("failed to construct HTTP client: {detail}")]
    HttpClientBuild { detail: String },
    #[error("daemon HTTP request failed: {detail}")]
    Transport { detail: String },
    #[error("daemon returned error {status} ({code}): {message}")]
    ApiError {
        status: u16,
        code: String,
        message: String,
        details: Option<serde_json::Value>,
    },
    #[error("failed to decode daemon JSON response: {detail}")]
    DecodeError { detail: String },
}

#[derive(Debug, Deserialize)]
struct RawDaemonDiscovery {
    #[serde(default)]
    protocol_version: Option<String>,
    #[serde(default)]
    daemon_version: Option<String>,
    #[serde(default)]
    version: Option<String>,
    host: String,
    port: u16,
    pid: u32,
    #[serde(default)]
    started_at: Option<String>,
}

/// Valid-by-construction runtime discovery metadata read from `%LOCALAPPDATA%\mellos\daemon.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DaemonDiscovery {
    pub protocol_version: String,
    pub daemon_version: String,
    pub base_url: LoopbackDaemonUrl,
    pub port: u16,
    pub pid: u32,
    pub started_at: Option<String>,
}

impl DaemonDiscovery {
    pub fn parse_json(raw: &str) -> Result<Self, DaemonClientError> {
        let parsed: RawDaemonDiscovery =
            serde_json::from_str(raw).map_err(|err| DaemonClientError::DiscoveryInvalid {
                detail: err.to_string(),
            })?;
        if parsed.host.trim() != "127.0.0.1" {
            return Err(DaemonClientError::NonLoopbackHost { host: parsed.host });
        }
        if parsed.port == 0 {
            return Err(DaemonClientError::InvalidPort);
        }
        let url_str = format!("http://127.0.0.1:{}", parsed.port);
        let base_url = LoopbackDaemonUrl::parse(&url_str).map_err(|_| {
            DaemonClientError::InvalidDaemonUrl {
                url: url_str.clone(),
            }
        })?;
        Ok(Self {
            protocol_version: parsed
                .protocol_version
                .or(parsed.version.clone())
                .unwrap_or_else(|| "1.0".to_owned()),
            daemon_version: parsed
                .daemon_version
                .or(parsed.version)
                .unwrap_or_else(|| "0.1.0".to_owned()),
            base_url,
            port: parsed.port,
            pid: parsed.pid,
            started_at: parsed.started_at,
        })
    }

    pub fn load_from_file(path: &Path) -> Result<Self, DaemonClientError> {
        let raw = std::fs::read_to_string(path).map_err(|err| {
            DaemonClientError::DiscoveryReadFailed {
                path: path.to_path_buf(),
                detail: err.to_string(),
            }
        })?;
        Self::parse_json(&raw)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct HealthResponse {
    pub status: String,
    #[serde(default)]
    pub protocol_version: Option<String>,
    #[serde(default)]
    pub daemon_version: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawWsTicketResponse {
    ticket: String,
    expires_at: String,
}

#[derive(Debug, Clone)]
pub struct WsTicketResponse {
    pub ticket: RedactedWsTicket,
    pub expires_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenUiMode {
    FocusMain,
    Popup,
    TerminalAttach,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenPathRequest {
    pub abs_path: String,
    pub ui_mode: OpenUiMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenOutcomeKind {
    AttachedLive,
    ResumedDormant,
    StartedFresh,
    UnmanagedDirectory,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct OpenPathResponse {
    pub outcome: OpenOutcomeKind,
    pub workspace_id: Option<String>,
    pub branch: Option<String>,
    pub node_id: Option<String>,
    pub clicked_rel_path: Option<String>,
    pub agent: Option<String>,
    pub pty_id: Option<String>,
    pub session_id: Option<String>,
    pub popup_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentHookRequest {
    pub agent: String,
    pub event: String,
    pub tool_name: Option<String>,
    pub target_paths: Vec<String>,
    pub command_line: Option<String>,
    pub raw_payload: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct SuggestedHookAction {
    pub tool: String,
    pub to_node: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct AgentHookResponse {
    pub decision: String,
    pub reason: Option<String>,
    pub suggested_action: Option<SuggestedHookAction>,
    pub prompt_prefix: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct AgentToolResponse {
    pub ok: bool,
    pub tool: String,
    pub result: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct ErrorEnvelopeBody {
    error: ErrorBodyInner,
}

#[derive(Debug, Deserialize)]
struct ErrorBodyInner {
    code: String,
    message: String,
    #[serde(default)]
    details: Option<serde_json::Value>,
}

fn build_http_client(timeout: Duration) -> Result<reqwest::Client, DaemonClientError> {
    reqwest::Client::builder()
        .timeout(timeout)
        .no_proxy()
        .build()
        .map_err(|err| DaemonClientError::HttpClientBuild {
            detail: err.to_string(),
        })
}

async fn decode_json_or_api_error<T: for<'de> Deserialize<'de>>(
    response: reqwest::Response,
) -> Result<T, DaemonClientError> {
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|err| DaemonClientError::Transport {
            detail: err.to_string(),
        })?;

    if !status.is_success() {
        if let Ok(envelope) = serde_json::from_str::<ErrorEnvelopeBody>(&body) {
            return Err(DaemonClientError::ApiError {
                status: status.as_u16(),
                code: envelope.error.code,
                message: envelope.error.message,
                details: envelope.error.details,
            });
        }
        return Err(DaemonClientError::ApiError {
            status: status.as_u16(),
            code: "HTTP_ERROR".to_owned(),
            message: body.chars().take(240).collect(),
            details: None,
        });
    }

    serde_json::from_str::<T>(&body).map_err(|err| DaemonClientError::DecodeError {
        detail: err.to_string(),
    })
}

/// Authenticated BOSS/management HTTP client (`X-Mellos-Key`, strictly loopback `127.0.0.1`).
///
/// Channel isolation is enforced by type: `BossDaemonClient` only exposes BOSS/UI/management routes.
#[derive(Debug, Clone)]
pub struct BossDaemonClient {
    base_url: LoopbackDaemonUrl,
    key: RedactedDaemonKey,
    http: reqwest::Client,
}

impl BossDaemonClient {
    pub fn new(
        base_url: LoopbackDaemonUrl,
        key: RedactedDaemonKey,
    ) -> Result<Self, DaemonClientError> {
        Ok(Self {
            base_url,
            key,
            http: build_http_client(DEFAULT_HTTP_TIMEOUT)?,
        })
    }

    pub fn from_runtime_paths(paths: &DaemonRuntimePaths) -> Result<Self, DaemonClientError> {
        let discovery = DaemonDiscovery::load_from_file(&paths.daemon_json_path())?;
        let key = RedactedDaemonKey::load_from_file(&paths.daemon_key_path())?;
        Self::new(discovery.base_url, key)
    }

    pub const fn base_url(&self) -> &LoopbackDaemonUrl {
        &self.base_url
    }

    /// Builds the direct loopback WebSocket URL for `/ws/pty/:pty_id?ticket=<encoded_ticket>`.
    pub fn ws_pty_connect_url(&self, pty_id: &PtyId, ws_ticket: &RedactedWsTicket) -> String {
        let ws_base = self.base_url.as_str().replacen("http://", "ws://", 1);
        format!(
            "{ws_base}/ws/pty/{}?ticket={}",
            pty_id.as_str(),
            ws_ticket.percent_encoded()
        )
    }

    /// Builds a log-safe redacted loopback WebSocket URL with the ticket replaced by `[REDACTED]`.
    pub fn ws_pty_redacted_url(&self, pty_id: &PtyId) -> String {
        let ws_base = self.base_url.as_str().replacen("http://", "ws://", 1);
        format!("{ws_base}/ws/pty/{}?ticket=[REDACTED]", pty_id.as_str())
    }

    pub async fn health(&self) -> Result<HealthResponse, DaemonClientError> {
        let url = format!("{}/api/v1/health", self.base_url.as_str());
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|err| DaemonClientError::Transport {
                detail: err.to_string(),
            })?;
        decode_json_or_api_error(resp).await
    }

    pub async fn request_ws_ticket(&self) -> Result<WsTicketResponse, DaemonClientError> {
        let url = format!("{}/api/v1/auth/ws-ticket", self.base_url.as_str());
        let resp = self
            .http
            .post(&url)
            .header(DAEMON_KEY_HEADER, self.key.header_value()?)
            .json(&serde_json::json!({}))
            .send()
            .await
            .map_err(|err| DaemonClientError::Transport {
                detail: err.to_string(),
            })?;
        let raw: RawWsTicketResponse = decode_json_or_api_error(resp).await?;
        let ticket = RedactedWsTicket::parse(&raw.ticket)?;
        Ok(WsTicketResponse {
            ticket,
            expires_at: raw.expires_at,
        })
    }

    pub async fn open_path(
        &self,
        request: &OpenPathRequest,
    ) -> Result<OpenPathResponse, DaemonClientError> {
        let url = format!("{}/api/v1/open", self.base_url.as_str());
        let resp = self
            .http
            .post(&url)
            .header(DAEMON_KEY_HEADER, self.key.header_value()?)
            .json(request)
            .send()
            .await
            .map_err(|err| DaemonClientError::Transport {
                detail: err.to_string(),
            })?;
        decode_json_or_api_error(resp).await
    }
}

/// Authenticated Agent-process HTTP client (`Authorization: Bearer <MELLOS_TOKEN>`).
///
/// Channel isolation is enforced by type: only `/api/v1/agent/hook` and `/api/v1/agent/tool/:name`.
#[derive(Debug, Clone)]
pub struct AgentDaemonClient {
    base_url: LoopbackDaemonUrl,
    token: RedactedSessionToken,
    http: reqwest::Client,
}

impl AgentDaemonClient {
    pub fn new(
        base_url: LoopbackDaemonUrl,
        token: RedactedSessionToken,
    ) -> Result<Self, DaemonClientError> {
        Ok(Self {
            base_url,
            token,
            http: build_http_client(DEFAULT_HTTP_TIMEOUT)?,
        })
    }

    /// Resolves `MELLOS_DAEMON_URL` (falling back to `daemon.json`) and `MELLOS_TOKEN` from boundary inputs.
    pub fn from_env_or_discovery(
        daemon_url_env: Option<&str>,
        token_raw: &str,
        paths: &DaemonRuntimePaths,
    ) -> Result<Self, DaemonClientError> {
        let base_url = match daemon_url_env.map(str::trim).filter(|s| !s.is_empty()) {
            Some(url_str) => {
                LoopbackDaemonUrl::parse(url_str).map_err(|_| DaemonClientError::InvalidDaemonUrl {
                    url: url_str.to_owned(),
                })?
            }
            None => DaemonDiscovery::load_from_file(&paths.daemon_json_path())?.base_url,
        };
        let token = RedactedSessionToken::parse(token_raw)?;
        Self::new(base_url, token)
    }

    pub async fn evaluate_hook(
        &self,
        request: &AgentHookRequest,
    ) -> Result<AgentHookResponse, DaemonClientError> {
        let url = format!("{}/api/v1/agent/hook", self.base_url.as_str());
        let resp = self
            .http
            .post(&url)
            .header(AUTHORIZATION, self.token.bearer_header_value()?)
            .json(request)
            .send()
            .await
            .map_err(|err| DaemonClientError::Transport {
                detail: err.to_string(),
            })?;
        decode_json_or_api_error(resp).await
    }

    pub async fn call_tool(
        &self,
        tool_name: &str,
        arguments: &serde_json::Value,
    ) -> Result<AgentToolResponse, DaemonClientError> {
        let url = format!("{}/api/v1/agent/tool/{tool_name}", self.base_url.as_str());
        let resp = self
            .http
            .post(&url)
            .header(AUTHORIZATION, self.token.bearer_header_value()?)
            .json(arguments)
            .send()
            .await
            .map_err(|err| DaemonClientError::Transport {
                detail: err.to_string(),
            })?;
        decode_json_or_api_error(resp).await
    }
}
