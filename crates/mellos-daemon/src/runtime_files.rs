use std::fs;
use std::path::{Path, PathBuf};

use mellos_adapters::generic::CustomAgentRegistry;
use mellos_core::data::secret::DaemonKey;
use mellos_core::data::timestamp::TimestampMs;
use mellos_store::workspaces::WorkspaceId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::id_gen::generate_secret_hex_256;

pub const PROTOCOL_VERSION: &str = "1.0";
pub const DAEMON_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const LOOPBACK_HOST: &str = "127.0.0.1";
pub const DEFAULT_DAEMON_PORT: u16 = 47890;
pub const MAX_SCREENSHOT_BYTES: usize = 20 * 1024 * 1024;
/// Variables that hold the BOSS key or locate its file. Agents report back with their own
/// `MELLOS_TOKEN` and `MELLOS_DAEMON_URL`, so none of these reach an agent's environment.
pub const DAEMON_PRIVATE_ENV: [&str; 3] =
    ["MELLOS_DAEMON_KEY", "MELLOS_DATA_DIR", "MELLOS_RUNTIME_DIR"];

#[derive(Debug, Error)]
pub enum RuntimeFileError {
    #[error("unable to locate LOCALAPPDATA / MELLOS_DATA_DIR for daemon runtime files")]
    MissingDataDir,
    #[error("I/O failure at '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("another mellosd already holds the data directory '{data_dir}'")]
    AlreadyRunning { data_dir: String },
    #[error("daemon.key is invalid: {reason}")]
    InvalidDaemonKey { reason: String },
    #[error("unsupported screenshot MIME type '{mime}'")]
    UnsupportedMimeType { mime: String },
    #[error("screenshot exceeds maximum allowed size of {MAX_SCREENSHOT_BYTES} bytes")]
    ScreenshotTooLarge,
}

/// Discovery metadata atomically persisted to `%LOCALAPPDATA%\mellos\daemon.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonDiscoveryFile {
    pub protocol_version: String,
    pub daemon_version: String,
    pub host: String,
    pub port: u16,
    pub pid: u32,
    pub started_at: String,
}

impl DaemonDiscoveryFile {
    #[must_use]
    pub fn new(port: u16, pid: u32, started_at: TimestampMs) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION.to_owned(),
            daemon_version: DAEMON_VERSION.to_owned(),
            host: LOOPBACK_HOST.to_owned(),
            port,
            pid,
            started_at: started_at.to_rfc3339(),
        }
    }
}

/// Exclusive hold on a data directory, released when dropped.
#[derive(Debug)]
pub struct InstanceLock {
    _held: fs::File,
}

/// Resolved per-user runtime directory layout for `mellosd`.
#[derive(Debug, Clone)]
pub struct RuntimePaths {
    pub data_dir: PathBuf,
    pub daemon_key_path: PathBuf,
    pub daemon_json_path: PathBuf,
    pub db_path: PathBuf,
    pub tmp_dir: PathBuf,
    pub worktrees_dir: PathBuf,
}

impl RuntimePaths {
    pub fn resolve(override_data_dir: Option<PathBuf>) -> Result<Self, RuntimeFileError> {
        let data_dir = resolve_data_dir_from_values(
            override_data_dir,
            std::env::var("MELLOS_RUNTIME_DIR").ok(),
            std::env::var("MELLOS_DATA_DIR").ok(),
            std::env::var("LOCALAPPDATA").ok(),
        )?;
        Ok(Self::from_data_dir(data_dir))
    }

    #[must_use]
    pub fn from_data_dir(data_dir: PathBuf) -> Self {
        Self {
            daemon_key_path: data_dir.join("daemon.key"),
            daemon_json_path: data_dir.join("daemon.json"),
            db_path: data_dir.join("mellos.db"),
            tmp_dir: data_dir.join("tmp"),
            worktrees_dir: data_dir.join("worktrees"),
            data_dir,
        }
    }

    pub fn ensure_dirs(&self) -> Result<(), RuntimeFileError> {
        for dir in [&self.data_dir, &self.tmp_dir, &self.worktrees_dir] {
            fs::create_dir_all(dir).map_err(|source| RuntimeFileError::Io {
                path: dir.display().to_string(),
                source,
            })?;
        }
        Ok(())
    }

    /// Takes the data directory for this process: one `mellosd` per directory, so the SQLite
    /// file and `daemon.json` have a single writer.
    pub fn acquire_instance_lock(&self) -> Result<InstanceLock, RuntimeFileError> {
        self.ensure_dirs()?;
        let lock_path = self.data_dir.join("daemon.lock");
        let io_error = |source| RuntimeFileError::Io {
            path: lock_path.display().to_string(),
            source,
        };
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(io_error)?;
        match file.try_lock() {
            Ok(()) => Ok(InstanceLock { _held: file }),
            Err(fs::TryLockError::WouldBlock) => Err(RuntimeFileError::AlreadyRunning {
                data_dir: self.data_dir.display().to_string(),
            }),
            Err(fs::TryLockError::Error(source)) => Err(io_error(source)),
        }
    }

    /// Loads `%LOCALAPPDATA%\mellos\daemon.key` (or generates a 256-bit key if missing).
    /// Returns the parsed redacted `DaemonKey` (plaintext is NEVER logged).
    pub fn load_or_create_daemon_key(&self) -> Result<DaemonKey, RuntimeFileError> {
        self.ensure_dirs()?;

        if let Ok(raw_env) = std::env::var("MELLOS_DAEMON_KEY")
            && !raw_env.trim().is_empty()
        {
            return DaemonKey::parse(raw_env.trim()).map_err(|err| {
                RuntimeFileError::InvalidDaemonKey {
                    reason: err.to_string(),
                }
            });
        }

        if self.daemon_key_path.exists() {
            let raw = fs::read_to_string(&self.daemon_key_path).map_err(|source| {
                RuntimeFileError::Io {
                    path: self.daemon_key_path.display().to_string(),
                    source,
                }
            })?;
            return DaemonKey::parse(raw.trim()).map_err(|err| {
                RuntimeFileError::InvalidDaemonKey {
                    reason: err.to_string(),
                }
            });
        }

        let generated = generate_secret_hex_256().map_err(|source| RuntimeFileError::Io {
            path: self.daemon_key_path.display().to_string(),
            source,
        })?;
        let key =
            DaemonKey::parse(&generated).map_err(|err| RuntimeFileError::InvalidDaemonKey {
                reason: err.to_string(),
            })?;

        atomic_write_bytes(&self.daemon_key_path, generated.as_bytes())?;
        restrict_key_file_acl(&self.daemon_key_path);
        Ok(key)
    }

    /// Atomically writes `daemon.json` via temporary sibling file + rename.
    pub fn write_discovery_file(&self, info: &DaemonDiscoveryFile) -> Result<(), RuntimeFileError> {
        self.ensure_dirs()?;
        let payload = serde_json::to_vec_pretty(info).map_err(|err| RuntimeFileError::Io {
            path: self.daemon_json_path.display().to_string(),
            source: std::io::Error::other(err.to_string()),
        })?;
        atomic_write_bytes(&self.daemon_json_path, &payload)
    }

    /// Removes `daemon.json` only if it still points to `our_pid`.
    pub fn cleanup_discovery_file_if_owned(&self, our_pid: u32) {
        if let Ok(raw) = fs::read_to_string(&self.daemon_json_path)
            && let Ok(parsed) = serde_json::from_str::<DaemonDiscoveryFile>(&raw)
            && parsed.pid == our_pid
        {
            let _ = fs::remove_file(&self.daemon_json_path);
        }
    }

    /// Persists a pasted `Ctrl+V` screenshot in `%LOCALAPPDATA%\mellos\tmp\<ws>\screenshots\`.
    pub fn save_screenshot_bytes(
        &self,
        workspace_id: &WorkspaceId,
        attachment_id: &str,
        mime_type: &str,
        bytes: &[u8],
    ) -> Result<PathBuf, RuntimeFileError> {
        if bytes.is_empty() || bytes.len() > MAX_SCREENSHOT_BYTES {
            return Err(RuntimeFileError::ScreenshotTooLarge);
        }
        let ext =
            extension_for_mime(mime_type).ok_or_else(|| RuntimeFileError::UnsupportedMimeType {
                mime: mime_type.to_owned(),
            })?;

        let dir = self.tmp_dir.join(workspace_id.as_str()).join("screenshots");
        fs::create_dir_all(&dir).map_err(|source| RuntimeFileError::Io {
            path: dir.display().to_string(),
            source,
        })?;

        let file_path = dir.join(format!("{attachment_id}.{ext}"));
        atomic_write_bytes(&file_path, bytes)?;
        Ok(file_path)
    }
}

/// Pure precedence resolver: `override_data_dir` -> `MELLOS_RUNTIME_DIR` -> `MELLOS_DATA_DIR` -> `LOCALAPPDATA\mellos`.
pub fn resolve_data_dir_from_values(
    override_data_dir: Option<PathBuf>,
    mellos_runtime_dir: Option<String>,
    mellos_data_dir: Option<String>,
    local_app_data: Option<String>,
) -> Result<PathBuf, RuntimeFileError> {
    if let Some(dir) = override_data_dir {
        return Ok(dir);
    }
    if let Some(env_dir) = mellos_runtime_dir
        && !env_dir.trim().is_empty()
    {
        return Ok(PathBuf::from(env_dir.trim()));
    }
    if let Some(env_dir) = mellos_data_dir
        && !env_dir.trim().is_empty()
    {
        return Ok(PathBuf::from(env_dir.trim()));
    }
    if let Some(local) = local_app_data
        && !local.trim().is_empty()
    {
        return Ok(PathBuf::from(local.trim()).join("mellos"));
    }
    Err(RuntimeFileError::MissingDataDir)
}

/// Atomically writes `bytes` to `target` by creating a sibling temp file and renaming it into place.
pub fn atomic_write_bytes(target: &Path, bytes: &[u8]) -> Result<(), RuntimeFileError> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|source| RuntimeFileError::Io {
            path: parent.display().to_string(),
            source,
        })?;
    }

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("mellos.tmp");
    let nonce = crate::id_gen::generate_prefixed_id("tmp");
    let tmp_path = target.with_file_name(format!(".{file_name}.{nonce}"));

    fs::write(&tmp_path, bytes).map_err(|source| RuntimeFileError::Io {
        path: tmp_path.display().to_string(),
        source,
    })?;

    if let Err(err) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(RuntimeFileError::Io {
            path: target.display().to_string(),
            source: err,
        });
    }

    Ok(())
}

/// Loads `%USERPROFILE%\.mellos\agents.toml` (or `MELLOS_AGENTS_TOML`) if present and valid.
#[must_use]
pub fn load_custom_agent_registry() -> CustomAgentRegistry {
    let candidate = std::env::var("MELLOS_AGENTS_TOML")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("USERPROFILE")
                .ok()
                .map(|home| PathBuf::from(home).join(".mellos").join("agents.toml"))
        });

    let Some(path) = candidate else {
        return CustomAgentRegistry::empty();
    };
    let Ok(raw) = fs::read_to_string(&path) else {
        return CustomAgentRegistry::empty();
    };
    CustomAgentRegistry::parse_toml(&raw).unwrap_or_else(|_| CustomAgentRegistry::empty())
}

#[must_use]
pub fn extension_for_mime(mime: &str) -> Option<&'static str> {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/webp" => Some("webp"),
        "image/gif" => Some("gif"),
        _ => None,
    }
}

#[cfg(windows)]
fn restrict_key_file_acl(path: &Path) {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(username) = std::env::var("USERNAME") else {
        return;
    };
    let trimmed = username.trim();
    if trimmed.is_empty() {
        return;
    }
    let grant = format!("{trimmed}:(R,W)");
    let _ = Command::new("icacls")
        .arg(path)
        .args(["/inheritance:r", "/grant:r", &grant])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

#[cfg(not(windows))]
fn restrict_key_file_acl(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_paths_create_load_key_and_write_discovery_atomically() {
        let dir = std::env::temp_dir().join(crate::id_gen::generate_prefixed_id("mellos_rt"));
        let paths = RuntimePaths::from_data_dir(dir.clone());

        let key1 = paths.load_or_create_daemon_key().expect("create key");
        let raw = fs::read_to_string(&paths.daemon_key_path).expect("read key file");
        assert!(key1.matches(raw.trim()));

        let key2 = paths.load_or_create_daemon_key().expect("reload key");
        assert!(key2.matches_key(&key1));

        let discovery = DaemonDiscoveryFile::new(
            47890,
            std::process::id(),
            TimestampMs::from_epoch_ms(1_766_114_500_000),
        );
        paths
            .write_discovery_file(&discovery)
            .expect("write daemon.json");
        let loaded: DaemonDiscoveryFile =
            serde_json::from_str(&fs::read_to_string(&paths.daemon_json_path).expect("read json"))
                .expect("parse discovery");
        assert_eq!(loaded, discovery);

        paths.cleanup_discovery_file_if_owned(std::process::id());
        assert!(!paths.daemon_json_path.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_data_dir_prefers_mellos_runtime_dir_over_data_dir_and_localappdata() {
        let override_dir = PathBuf::from(r"C:\override");
        assert_eq!(
            resolve_data_dir_from_values(
                Some(override_dir.clone()),
                Some(r"C:\runtime".to_owned()),
                Some(r"C:\data".to_owned()),
                Some(r"C:\local".to_owned()),
            )
            .expect("override wins"),
            override_dir
        );
        assert_eq!(
            resolve_data_dir_from_values(
                None,
                Some(r"C:\runtime".to_owned()),
                Some(r"C:\data".to_owned()),
                Some(r"C:\local".to_owned()),
            )
            .expect("MELLOS_RUNTIME_DIR wins"),
            PathBuf::from(r"C:\runtime")
        );
        assert_eq!(
            resolve_data_dir_from_values(
                None,
                Some("   ".to_owned()),
                Some(r"C:\data".to_owned()),
                Some(r"C:\local".to_owned()),
            )
            .expect("MELLOS_DATA_DIR fallback"),
            PathBuf::from(r"C:\data")
        );
        assert_eq!(
            resolve_data_dir_from_values(None, None, None, Some(r"C:\local".to_owned()))
                .expect("LOCALAPPDATA fallback"),
            PathBuf::from(r"C:\local").join("mellos")
        );
        assert!(resolve_data_dir_from_values(None, None, None, None).is_err());
    }
}
