use std::fs;
use std::path::{Path, PathBuf};

use mellos_core::data::text::NonEmptyText;

use crate::adapter::{AdapterError, LaunchSpec};
use crate::handoff::HandoffDocument;

/// Computes the runtime directory `<local_app_data>/mellos/runtime/<run_id>` that holds a
/// headless review's ephemeral files outside the managed Git repository.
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
}

/// Writes the ephemeral files of `spec` into `runtime_dir` (outside the Git repo).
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

    Ok(MaterializedRuntime {
        runtime_dir: runtime_dir.to_path_buf(),
        written_files,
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
