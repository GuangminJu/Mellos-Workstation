use std::fs;
use std::path::{Path, PathBuf};

use mellos_adapters::generic::CustomAgentRegistry;
use mellos_core::data::daemon_location::{
    LOCAL_APP_DATA_ENV, RUNTIME_DIR_ENV, RuntimeDirUnknown, runtime_dir_from,
};
use mellos_core::data::language::{BossLanguage, UnsupportedLanguage};
use mellos_core::data::secret::DaemonKey;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::workspace::WorkspaceId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::id_gen::generate_secret_hex_256;

pub const PROTOCOL_VERSION: &str = "1.0";
/// The crate version and the commit it is built from, as `0.1.0 186cc76 2026-12-20 23:10`.
pub const DAEMON_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " ", env!("MELLOS_COMMIT"));
pub const LOOPBACK_HOST: &str = "127.0.0.1";
pub const MAX_SCREENSHOT_BYTES: usize = 20 * 1024 * 1024;
/// Variables that hold the BOSS key or locate its file. Agents report back with their own
/// `MELLOS_TOKEN` and `MELLOS_DAEMON_URL`, so none of these reach an agent's environment.
pub const DAEMON_PRIVATE_ENV: [&str; 2] = ["MELLOS_DAEMON_KEY", RUNTIME_DIR_ENV];

#[derive(Debug, Error)]
pub enum RuntimeFileError {
    #[error(transparent)]
    RuntimeDirUnknown(#[from] RuntimeDirUnknown),
    #[error("'{path}' does not hold a language Mellos supports: {source}")]
    StoredLanguage {
        path: String,
        #[source]
        source: UnsupportedLanguage,
    },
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
    pub boss_language_path: PathBuf,
}

impl RuntimePaths {
    pub fn resolve(override_data_dir: Option<PathBuf>) -> Result<Self, RuntimeFileError> {
        let data_dir = match override_data_dir {
            Some(dir) => dir,
            None => runtime_dir_from(
                std::env::var(RUNTIME_DIR_ENV).ok().as_deref(),
                std::env::var(LOCAL_APP_DATA_ENV).ok().as_deref(),
            )?,
        };
        Ok(Self::from_data_dir(data_dir))
    }

    #[must_use]
    pub fn from_data_dir(data_dir: PathBuf) -> Self {
        Self {
            daemon_key_path: data_dir.join("daemon.key"),
            daemon_json_path: data_dir.join("daemon.json"),
            db_path: data_dir.join("mellos.db"),
            tmp_dir: data_dir.join("tmp"),
            boss_language_path: data_dir.join("language"),
            data_dir,
        }
    }

    /// The language the BOSS chose, or `None` when none has been chosen on this machine yet.
    pub fn load_boss_language(&self) -> Result<Option<BossLanguage>, RuntimeFileError> {
        let raw = match fs::read_to_string(&self.boss_language_path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(RuntimeFileError::Io {
                    path: self.boss_language_path.display().to_string(),
                    source,
                });
            }
        };
        BossLanguage::parse(&raw)
            .map(Some)
            .map_err(|source| RuntimeFileError::StoredLanguage {
                path: self.boss_language_path.display().to_string(),
                source,
            })
    }

    pub fn save_boss_language(&self, language: BossLanguage) -> Result<(), RuntimeFileError> {
        atomic_write_bytes(&self.boss_language_path, language.tag().as_bytes())
    }

    pub fn ensure_dirs(&self) -> Result<(), RuntimeFileError> {
        for dir in [&self.data_dir, &self.tmp_dir] {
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
}
