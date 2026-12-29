//! A unit's session brief: compiling it from the texts on disk, keeping the files its program
//! reads it from current, and what a program that read an older one is told.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use mellos_adapters::adapter::{BriefFile, resolve_adapter};
use mellos_core::data::node::NodeId;
use mellos_core::data::practice_layout::PracticeLayout;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::workspace::WorkspaceId;
use mellos_core::rules::charter_compiler::{BriefInput, compile_session_brief};

use crate::api_error::ApiError;
use crate::orchestrator::{Orchestrator, WorkspaceContext, node_not_found};
use crate::runtime_files::atomic_write_bytes;
use crate::security::AgentPrincipal;

fn rel_path_buf(rel_path: &str) -> PathBuf {
    rel_path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect()
}

fn prune_stale_entries(
    root: &Path,
    dir: &Path,
    expected: &BTreeSet<PathBuf>,
) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            prune_stale_entries(root, &path, expected)?;
            if fs::read_dir(&path)?.next().is_none() {
                fs::remove_dir(&path)?;
            }
        } else {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            if !expected.contains(rel) {
                fs::remove_file(&path)?;
            }
        }
    }
    Ok(())
}

/// Makes `folder` hold `files` (supporting nested relative subpaths like `.agents/hooks.json`)
/// and nothing else: a unit whose agent was changed loses stale files and empty subdirectories
/// of the agent before.
fn sync_brief_folder(folder: &Path, files: &[BriefFile]) -> std::io::Result<()> {
    fs::create_dir_all(folder)?;
    let expected: BTreeSet<PathBuf> = files
        .iter()
        .map(|file| rel_path_buf(file.rel_path))
        .collect();
    prune_stale_entries(folder, folder, &expected)?;
    for file in files {
        let path = folder.join(rel_path_buf(file.rel_path));
        if fs::read(&path).ok().as_deref() != Some(file.text.as_bytes()) {
            atomic_write_bytes(&path, file.text.as_bytes()).map_err(std::io::Error::other)?;
        }
    }
    Ok(())
}

impl Orchestrator {
    /// Outside the project, in Mellos's own data folder.
    pub(crate) fn brief_folder(&self, workspace_id: &WorkspaceId, node_id: &NodeId) -> PathBuf {
        self.paths
            .data_dir
            .join("briefs")
            .join(workspace_id.as_str())
            .join(node_id.as_str().replace('/', "--"))
    }

    pub(crate) fn compile_node_session_brief(
        &self,
        ws: &WorkspaceContext,
        node_id: &NodeId,
    ) -> Result<NonEmptyText, ApiError> {
        let superior_charters = ws
            .config
            .topology
            .ancestors_of(node_id)
            .into_iter()
            .filter_map(|superior| {
                let charter = ws.config.charters.get(&superior)?.clone();
                Some((superior, charter))
            })
            .collect();
        let coding_case_files = read_coding_case_files(&self.mellos_bin)?;
        let brief = compile_session_brief(
            &ws.config.topology,
            &BriefInput {
                project_name: ws.config.project.name.clone(),
                node_id: node_id.clone(),
                repo_root: Some(ws.repo_root.as_str().to_owned()),
                node_charter: ws.config.charters.get(node_id).cloned(),
                node_instructions: ws.config.instructions.get(node_id).cloned(),
                superior_charters,
                mellos_command: format!("\"{}\"", self.mellos_bin.display()),
                boss_language: self.boss_language(),
                coding_case_files,
            },
        )
        .map_err(|err| ApiError::internal(format!("session brief failed: {err}")))?;
        NonEmptyText::parse(&brief)
            .map_err(|err| ApiError::internal(format!("session brief is empty: {err}")))
    }

    /// Writes the brief a unit's agent is about to be launched with. Answers whether its program
    /// reads it from there.
    pub(crate) fn write_launch_brief(
        &self,
        folder: &Path,
        files: &[BriefFile],
    ) -> Result<bool, ApiError> {
        let _writing = self
            .writing_briefs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sync_brief_folder(folder, files)
            .map_err(|err| ApiError::internal(format!("cannot write the brief: {err}")))?;
        Ok(!files.is_empty())
    }

    /// Makes the brief files of the running agents read as the texts on disk make them now.
    pub(crate) fn bring_briefs_up_to_date(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<(), ApiError> {
        let _writing = self
            .writing_briefs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let running = self.with_workspace(workspace_id, |ws| {
            Ok(ws
                .nodes_runtime
                .iter()
                .filter(|(_, live)| live.active_pty_id.is_some())
                .filter_map(|(unit, live)| {
                    let agent = live.session_agent.clone()?;
                    Some((
                        unit.clone(),
                        agent,
                        self.compile_node_session_brief(ws, unit),
                    ))
                })
                .collect::<Vec<_>>())
        })?;
        for (unit, agent, brief) in running {
            let written = brief.map_err(|err| err.message).and_then(|brief| {
                let files = resolve_adapter(&agent, &self.custom_agents)
                    .and_then(|adapter| adapter.standing_brief(brief.as_str(), &self.mellos_bin))
                    .map_err(|err| err.to_string())?;
                sync_brief_folder(&self.brief_folder(workspace_id, &unit), &files)
                    .map_err(|err| err.to_string())
            });
            if let Err(err) = written {
                eprintln!("mellosd: the brief of '{unit}' stays as it was: {err}");
            }
        }
        Ok(())
    }

    /// What an agent whose program reads its brief once, at launch, is told when its
    /// conversation has been compacted: the notices of changed texts may be gone from it by
    /// then, and the brief it still holds is the one from the launch. `None` when that brief
    /// reads as it does now.
    pub(crate) fn brief_change_since_launch(
        &self,
        principal: &AgentPrincipal,
    ) -> Result<Option<String>, ApiError> {
        let node_id = &principal.node_id;
        self.with_workspace(&principal.workspace_id, |ws| {
            let live = ws
                .nodes_runtime
                .get(node_id)
                .ok_or_else(|| node_not_found(node_id))?;
            let now = self.compile_node_session_brief(ws, node_id)?;
            Ok((live.brief_at_launch.as_ref() != Some(&now)).then(|| {
                format!(
                    "Your session brief has changed since this session started; the one in your \
                     instructions is the old one. The files in this folder are your brief as it \
                     reads now and replace it. Read them before you go on: {}",
                    self.brief_folder(&ws.id, node_id).display()
                )
            }))
        })
    }
}

/// Collects regular files from `practice/coding/` beside `mellos_bin`, sorted by path.
/// Returns an empty list when the directory does not exist.
fn read_coding_case_files(mellos_bin: &Path) -> Result<Vec<String>, ApiError> {
    let dir = PracticeLayout::beside(mellos_bin).coding_cases_dir();
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            return Err(ApiError::internal(format!(
                "cannot read the building practice in '{}': {err}",
                dir.display()
            )));
        }
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| {
            ApiError::internal(format!(
                "cannot read an entry in '{}': {err}",
                dir.display()
            ))
        })?;
        let file_type = entry.file_type().map_err(|err| {
            ApiError::internal(format!(
                "cannot inspect '{}': {err}",
                entry.path().display()
            ))
        })?;
        if file_type.is_file() {
            files.push(entry.path());
        }
    }
    files.sort();
    Ok(files
        .into_iter()
        .map(|path| path.display().to_string())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_coding_cases_dir_yields_no_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("mellos.exe");
        assert_eq!(
            read_coding_case_files(&bin).expect("no error"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn coding_case_files_include_only_regular_files_in_sorted_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("mellos.exe");
        let cases_dir = PracticeLayout::beside(&bin).coding_cases_dir();
        fs::create_dir_all(cases_dir.join("nested_subdir")).expect("subdir");
        fs::write(cases_dir.join("cases.bundle.2.md"), "two").expect("file 2");
        fs::write(cases_dir.join("cases.bundle.1.md"), "one").expect("file 1");

        let files = read_coding_case_files(&bin).expect("read files");
        let names: Vec<_> = files
            .iter()
            .map(|p| Path::new(p).file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, ["cases.bundle.1.md", "cases.bundle.2.md"]);
    }

    #[test]
    fn the_folder_holds_the_files_of_the_present_agent_only() {
        let folder = tempfile::tempdir().expect("folder");
        let file = |rel_path, text: &str| BriefFile {
            rel_path,
            text: text.to_owned(),
        };
        let agy_files = [
            file("AGENTS.md", "old"),
            file("GEMINI.md", ""),
            file(".agents/hooks.json", "{\"mellos\":{}}"),
        ];
        sync_brief_folder(folder.path(), &agy_files).expect("written");
        assert_eq!(
            fs::read_to_string(folder.path().join(".agents/hooks.json")).expect("hooks"),
            "{\"mellos\":{}}"
        );

        // Hot-reloading the charter updates AGENTS.md without disturbing .agents/hooks.json.
        let agy_updated = [
            file("AGENTS.md", "updated"),
            file("GEMINI.md", ""),
            file(".agents/hooks.json", "{\"mellos\":{}}"),
        ];
        sync_brief_folder(folder.path(), &agy_updated).expect("reloaded");
        assert_eq!(
            fs::read_to_string(folder.path().join("AGENTS.md")).expect("agents"),
            "updated"
        );
        assert!(folder.path().join(".agents/hooks.json").exists());

        // Switching away from agy removes nested stale files and the empty .agents directory.
        sync_brief_folder(folder.path(), &[file("BRIEF.md", "new")]).expect("switched");

        let names: Vec<_> = fs::read_dir(folder.path())
            .expect("folder")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(names, ["BRIEF.md"]);
        assert!(!folder.path().join(".agents").exists());
        assert_eq!(
            fs::read_to_string(folder.path().join("BRIEF.md")).expect("brief"),
            "new"
        );
    }
}
