use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use mellos_core::data::daemon_location::{
    runtime_dir_from, DEFAULT_DAEMON_PORT, LOCAL_APP_DATA_ENV, PORT_ENV, RUNTIME_DIR_ENV,
};
use serde::{Deserialize, Serialize};

const DEFAULT_DAEMON_HOST: &str = "127.0.0.1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DaemonPort(u16);

impl DaemonPort {
    pub fn parse(raw: &str) -> Result<Self, ConfigError> {
        let trimmed = raw.trim();
        let port: u16 = trimmed.parse().map_err(|_| ConfigError::InvalidPort)?;
        Self::from_u16(port)
    }

    pub fn from_u16(port: u16) -> Result<Self, ConfigError> {
        if port == 0 {
            return Err(ConfigError::InvalidPort);
        }
        Ok(Self(port))
    }

    pub fn value(self) -> u16 {
        self.0
    }
}

pub struct DaemonKey {
    secret: String,
}

impl DaemonKey {
    pub fn parse(raw: &str) -> Result<Self, ConfigError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ConfigError::EmptyDaemonKey);
        }
        Ok(Self {
            secret: trimmed.to_owned(),
        })
    }

    pub fn into_ipc_secret(self) -> String {
        self.secret
    }

    pub(crate) fn as_header_value(&self) -> &str {
        &self.secret
    }
}

impl fmt::Debug for DaemonKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DaemonKey([REDACTED])")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigError {
    MissingLocalAppData,
    InvalidPort,
    InvalidHost,
    MalformedDiscoveryFile,
    EmptyDaemonKey,
    KeyReadFailed,
}

impl ConfigError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::MissingLocalAppData => "missing_local_app_data",
            Self::InvalidPort => "invalid_port",
            Self::InvalidHost => "invalid_host",
            Self::MalformedDiscoveryFile => "malformed_discovery_file",
            Self::EmptyDaemonKey => "empty_daemon_key",
            Self::KeyReadFailed => "key_read_failed",
        }
    }
}

#[derive(Deserialize)]
struct RawDaemonDiscovery {
    host: String,
    port: u16,
    #[serde(default)]
    pid: Option<u32>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct DaemonEndpoint {
    port: DaemonPort,
    pid: Option<u32>,
}

impl DaemonEndpoint {
    pub fn parse_discovery_json(raw: &str) -> Result<Self, ConfigError> {
        let parsed: RawDaemonDiscovery =
            serde_json::from_str(raw).map_err(|_| ConfigError::MalformedDiscoveryFile)?;
        if parsed.host.trim() != DEFAULT_DAEMON_HOST {
            return Err(ConfigError::InvalidHost);
        }
        let port = DaemonPort::from_u16(parsed.port)?;
        let pid = parsed.pid.filter(|&id| id > 0);
        Ok(Self { port, pid })
    }

    pub fn port(&self) -> DaemonPort {
        self.port
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonConnectionPayload {
    pub base_url: String,
    pub ws_base_url: String,
    pub daemon_key: Option<String>,
    pub key_status: &'static str,
}

pub fn resolve_mellos_dir() -> Result<PathBuf, ConfigError> {
    runtime_dir_from(
        std::env::var(RUNTIME_DIR_ENV).ok().as_deref(),
        std::env::var(LOCAL_APP_DATA_ENV).ok().as_deref(),
    )
    .map_err(|_| ConfigError::MissingLocalAppData)
}

pub fn read_daemon_connection() -> DaemonConnectionPayload {
    let mellos_dir = resolve_mellos_dir().ok();
    let port = resolve_port(mellos_dir.as_deref());
    let key_result = resolve_key(mellos_dir.as_deref());

    let (daemon_key, key_status) = match key_result {
        Ok(key) => (Some(key.into_ipc_secret()), "loaded"),
        Err(err) => (None, err.code()),
    };

    let port_num = port.value();
    DaemonConnectionPayload {
        base_url: format!("http://{DEFAULT_DAEMON_HOST}:{port_num}"),
        ws_base_url: format!("ws://{DEFAULT_DAEMON_HOST}:{port_num}"),
        daemon_key,
        key_status,
    }
}

pub(crate) fn resolve_port(mellos_dir: Option<&Path>) -> DaemonPort {
    if let Ok(env_port) = std::env::var(PORT_ENV) {
        if let Ok(parsed) = DaemonPort::parse(&env_port) {
            return parsed;
        }
    }
    if let Some(dir) = mellos_dir {
        if let Ok(raw) = fs::read_to_string(dir.join("daemon.json")) {
            if let Ok(endpoint) = DaemonEndpoint::parse_discovery_json(&raw) {
                return endpoint.port();
            }
        }
    }
    DaemonPort(DEFAULT_DAEMON_PORT)
}

pub(crate) fn resolve_daemon_pid(
    mellos_dir: Option<&Path>,
    expected_port: DaemonPort,
) -> Option<u32> {
    let dir = mellos_dir?;
    let raw = fs::read_to_string(dir.join("daemon.json")).ok()?;
    let endpoint = DaemonEndpoint::parse_discovery_json(&raw).ok()?;
    (endpoint.port() == expected_port)
        .then(|| endpoint.pid())
        .flatten()
}

pub(crate) fn resolve_key(mellos_dir: Option<&Path>) -> Result<DaemonKey, ConfigError> {
    if let Ok(env_key) = std::env::var("MELLOS_DAEMON_KEY") {
        return DaemonKey::parse(&env_key);
    }
    let dir = mellos_dir.ok_or(ConfigError::MissingLocalAppData)?;
    let raw = fs::read_to_string(dir.join("daemon.key")).map_err(|_| ConfigError::KeyReadFailed)?;
    DaemonKey::parse(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_rejects_zero_and_non_numeric() {
        assert_eq!(DaemonPort::parse("0"), Err(ConfigError::InvalidPort));
        assert_eq!(DaemonPort::parse("abc"), Err(ConfigError::InvalidPort));
        assert_eq!(DaemonPort::parse("47890").map(DaemonPort::value), Ok(47890));
    }

    #[test]
    fn discovery_file_enforces_loopback_host() {
        let valid = r#"{"protocol_version":"1.0","host":"127.0.0.1","port":47890}"#;
        assert_eq!(
            DaemonEndpoint::parse_discovery_json(valid).map(|e| e.port().value()),
            Ok(47890)
        );

        let non_loopback = r#"{"protocol_version":"1.0","host":"0.0.0.0","port":47890}"#;
        assert_eq!(
            DaemonEndpoint::parse_discovery_json(non_loopback),
            Err(ConfigError::InvalidHost)
        );
    }

    #[test]
    fn daemon_key_debug_never_exposes_secret() {
        let key = DaemonKey::parse("super-secret-value-123").expect("non-empty key");
        let formatted = format!("{key:?}");
        assert!(!formatted.contains("super-secret-value-123"));
        assert!(formatted.contains("REDACTED"));
    }
}
