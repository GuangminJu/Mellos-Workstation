use std::fs;
use std::path::{Path, PathBuf};

use mellos_core::data::text::NonEmptyText;

use crate::adapter::{AdapterError, LaunchSpec};
use crate::handoff::HandoffDocument;

/// Computes the isolated runtime directory `<local_app_data>/mellos/runtime/<session_id>`
/// so ephemeral hook/MCP configs never pollute the managed Git repository.
pub fn runtime_dir_for_session(
    local_app_data_root: &Path,
    session_id: &NonEmptyText,
) -> Result<PathBuf, AdapterError> {
    let raw = session_id.as_str();
    if raw.contains('/') || raw.contains('\\') || raw.contains("..") {
        return Err(AdapterError::InvalidRuntimePath {
            reason: format!("session_id '{raw}' contains path separators or traversal"),
        });
    }
    Ok(local_app_data_root
        .join("mellos")
        .join("runtime")
        .join(raw))
}

/// Materialized runtime directory handle pointing to all written ephemeral files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedRuntime {
    pub runtime_dir: PathBuf,
    pub written_files: Vec<PathBuf>,
    pub copied_auth_seed: Option<PathBuf>,
}

/// Materializes ephemeral runtime configs for `spec` into `runtime_dir` (outside the Git repo).
/// For Codex isolated `CODEX_HOME`, safely copies only `auth.json` if `MELLOS_CODEX_AUTH_SEED` exists.
pub fn materialize_runtime_files(
    runtime_dir: &Path,
    spec: &LaunchSpec,
) -> Result<MaterializedRuntime, AdapterError> {
    fs::create_dir_all(runtime_dir).map_err(|err| AdapterError::Io {
        path: runtime_dir.display().to_string(),
        detail: err.to_string(),
    })?;

    let mut written_files = Vec::with_capacity(spec.ephemeral_files.len());
    for file in &spec.ephemeral_files {
        let dest = runtime_dir.join(file.rel_path.as_str());
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|err| AdapterError::Io {
                path: parent.display().to_string(),
                detail: err.to_string(),
            })?;
        }
        fs::write(&dest, &file.content).map_err(|err| AdapterError::Io {
            path: dest.display().to_string(),
            detail: err.to_string(),
        })?;
        written_files.push(dest);
    }

    let mut copied_auth_seed = None;
    if let (Some(codex_home), Some(seed_path)) = (
        spec.env.get("CODEX_HOME"),
        spec.env.get("MELLOS_CODEX_AUTH_SEED"),
    ) {
        let src = PathBuf::from(seed_path);
        if src.is_file() {
            let dest_dir = PathBuf::from(codex_home);
            fs::create_dir_all(&dest_dir).map_err(|err| AdapterError::Io {
                path: dest_dir.display().to_string(),
                detail: err.to_string(),
            })?;
            let dest = dest_dir.join("auth.json");
            fs::copy(&src, &dest).map_err(|err| AdapterError::Io {
                path: dest.display().to_string(),
                detail: err.to_string(),
            })?;
            copied_auth_seed = Some(dest);
        }
    }

    Ok(MaterializedRuntime {
        runtime_dir: runtime_dir.to_path_buf(),
        written_files,
        copied_auth_seed,
    })
}

/// Persists a verified `<= 10`-line `HANDOFF.md` under `<node_dir>/.mellos/HANDOFF.md`.
pub fn write_handoff_file(
    node_abs_dir: &Path,
    handoff: &HandoffDocument,
) -> Result<PathBuf, AdapterError> {
    let mellos_dir = node_abs_dir.join(".mellos");
    fs::create_dir_all(&mellos_dir).map_err(|err| AdapterError::Io {
        path: mellos_dir.display().to_string(),
        detail: err.to_string(),
    })?;
    let target = mellos_dir.join("HANDOFF.md");
    fs::write(&target, handoff.to_markdown()).map_err(|err| AdapterError::Io {
        path: target.display().to_string(),
        detail: err.to_string(),
    })?;
    Ok(target)
}

/// Formats `[IMAGE_ATTACHMENT: <path>]` lines appended to a BOSS envelope when an adapter
/// does not accept a native CLI image flag (or when delivering to an already-live session).
#[must_use]
pub fn format_envelope_image_attachments(attachments: &[PathBuf]) -> String {
    attachments
        .iter()
        .map(|p| format!("[IMAGE_ATTACHMENT: {}]", p.display()))
        .collect::<Vec<_>>()
        .join("\n")
}
