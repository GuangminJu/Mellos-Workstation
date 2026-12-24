//! Building the list of conversations that the Codex units outside the user's Codex app share.

use std::fs;
use std::path::Path;
use std::time::Duration;

use mellos_adapters::adapter::LaunchSpec;
use mellos_adapters::codex::PrivateCodexIndex;
use mellos_pty::registry::PtyRegistry;
use tokio::sync::watch;

use crate::agent_start::build_spawn_spec;
use crate::codex_thread::server_address;

/// Codex builds a list it does not find from every conversation file of the user: 25 s for 660
/// files, measured with Codex 0.179.0.
const BUILD_LATEST: Duration = Duration::from_mins(15);

/// Mellos puts this file into the list's folder once the list is complete.
const BUILT_MARK: &str = "built-by-mellos";

/// Makes sure the list exists, complete. A Codex server stopped while it builds a list leaves
/// the list marked as being built, and every later server waits 30 s for that and gives up
/// (seen with Codex 0.179.0). So the list is built by a server nothing else waits for, and a
/// folder without the mark of a finished build is built anew: a unit's server never opens a
/// list that is still being built.
///
/// Registers the builder in `auxiliary_ptys` and aborts promptly when `shutdown` signals true,
/// removing the unfinished index folder so no stale lock or orphan process remains.
pub(crate) async fn ensure_built(
    index: &PrivateCodexIndex,
    mellos_bin: &Path,
    auxiliary_ptys: &PtyRegistry,
    shutdown: watch::Receiver<bool>,
) -> Result<(), String> {
    ensure_built_with_spec(
        index.dir(),
        &index.builder(),
        mellos_bin,
        auxiliary_ptys,
        shutdown,
    )
    .await
}

async fn ensure_built_with_spec(
    dir: &Path,
    builder_spec: &LaunchSpec,
    mellos_bin: &Path,
    auxiliary_ptys: &PtyRegistry,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), String> {
    let built_mark = dir.join(BUILT_MARK);
    if built_mark.exists() {
        return Ok(());
    }
    if *shutdown.borrow() {
        return Err("mellosd is stopping".to_owned());
    }
    let describe = |action: &str, err: &dyn std::fmt::Display| {
        format!(
            "cannot {action} Codex's conversation list '{}': {err}",
            dir.display()
        )
    };
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|err| describe("clear the unfinished", &err))?;
    }
    fs::create_dir_all(dir).map_err(|err| describe("create", &err))?;

    let builder = auxiliary_ptys
        .spawn_session(&build_spawn_spec(builder_spec, mellos_bin)?)
        .map_err(|err| describe("build", &err))?;
    if *shutdown.borrow() {
        if auxiliary_ptys.shutdown_session(builder.id()).is_err() {
            let _ = builder.shutdown();
        }
        let _ = fs::remove_dir_all(dir);
        return Err("mellosd is stopping".to_owned());
    }

    let built = tokio::select! {
        res = server_address(&builder, BUILD_LATEST) => res.map_err(|err| describe("build", &err)),
        _ = shutdown.wait_for(|&stopped| stopped) => Err("mellosd is stopping".to_owned()),
    };
    if auxiliary_ptys.shutdown_session(builder.id()).is_err() {
        let _ = builder.shutdown();
    }
    if let Err(err) = built {
        let _ = fs::remove_dir_all(dir);
        return Err(err);
    }

    fs::write(&built_mark, []).map_err(|err| describe("mark as built", &err))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::Arc;

    use mellos_core::data::node::AgentKind;

    use super::*;

    fn long_running_spec(working_dir: PathBuf) -> LaunchSpec {
        let (program, args) = if cfg!(windows) {
            (
                PathBuf::from("cmd.exe"),
                vec![
                    "/Q".to_owned(),
                    "/C".to_owned(),
                    "ping -n 30 127.0.0.1 >nul".to_owned(),
                ],
            )
        } else {
            (PathBuf::from("sleep"), vec!["30".to_owned()])
        };
        LaunchSpec {
            agent: AgentKind::Codex,
            program,
            args,
            working_dir,
            env: BTreeMap::new(),
            secret_env: Vec::new(),
        }
    }

    #[tokio::test]
    async fn shutdown_aborts_index_build_cleans_builder_and_removes_unfinished_dir() {
        let temp = tempfile::tempdir().expect("tempdir");
        let index_dir = temp.path().join("codex-index");
        let spec = long_running_spec(temp.path().to_path_buf());
        let aux = Arc::new(PtyRegistry::new());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let aux_for_task = Arc::clone(&aux);
        let dir_for_task = index_dir.clone();
        let build_task = tokio::spawn(async move {
            ensure_built_with_spec(
                &dir_for_task,
                &spec,
                Path::new("mellos.exe"),
                &aux_for_task,
                shutdown_rx,
            )
            .await
        });

        // Wait until the builder is registered in auxiliary_ptys.
        tokio::time::timeout(Duration::from_secs(5), async {
            while aux.is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("builder spawned and registered");

        shutdown_tx.send(true).expect("signal shutdown");
        let outcome = tokio::time::timeout(Duration::from_secs(5), build_task)
            .await
            .expect("build task stops promptly on shutdown")
            .expect("join ok");
        assert!(outcome.is_err());
        assert!(
            aux.is_empty(),
            "builder must be unregistered and shut down cleanly"
        );
        assert!(
            !index_dir.join(BUILT_MARK).exists(),
            "interrupted build must not write built mark"
        );
        assert!(
            !index_dir.exists(),
            "interrupted build must remove unfinished index directory"
        );
    }
}
