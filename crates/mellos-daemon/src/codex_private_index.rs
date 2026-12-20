//! Building the list of conversations that the Codex units outside the user's Codex app share.

use std::fs;
use std::path::Path;
use std::time::Duration;

use mellos_adapters::codex::PrivateCodexIndex;
use mellos_pty::protocol::PtyId;
use mellos_pty::session::PtySession;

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
pub(crate) async fn ensure_built(
    index: &PrivateCodexIndex,
    mellos_bin: &Path,
) -> Result<(), String> {
    let built_mark = index.dir().join(BUILT_MARK);
    if built_mark.exists() {
        return Ok(());
    }
    let describe = |action: &str, err: &dyn std::fmt::Display| {
        format!(
            "cannot {action} Codex's conversation list '{}': {err}",
            index.dir().display()
        )
    };
    if index.dir().exists() {
        fs::remove_dir_all(index.dir()).map_err(|err| describe("clear the unfinished", &err))?;
    }
    fs::create_dir_all(index.dir()).map_err(|err| describe("create", &err))?;

    let builder = PtySession::spawn(
        PtyId::next_generated(),
        &build_spawn_spec(&index.builder(), mellos_bin)?,
    )
    .map_err(|err| describe("build", &err))?;
    let built = server_address(&builder, BUILD_LATEST).await;
    let _ = builder.shutdown();
    built.map_err(|err| describe("build", &err))?;

    fs::write(&built_mark, []).map_err(|err| describe("mark as built", &err))
}
