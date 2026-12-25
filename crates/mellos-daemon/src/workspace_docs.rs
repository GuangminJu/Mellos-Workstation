//! Workspace Markdown document discovery (respecting `.gitignore`), path containment validation,
//! and segmented incremental document translation.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use mellos_core::data::language::TranslationDirection;
use mellos_core::data::node::NodeId;
use mellos_core::data::paths::RepoRoot;
use mellos_core::data::workspace::WorkspaceId;
use mellos_core::rules::translation::{
    MarkdownSegment, needs_translation, segment_markdown, source_hash,
};
use serde::{Deserialize, Serialize};

use crate::api_error::ApiError;
use crate::dto::decode_node_param;
use crate::events::{ServerEvent, TranslationScope, TranslationUpdateStatus};
use crate::orchestrator::{Orchestrator, node_not_found};
use crate::translation_service::TranslationPriority;
use crate::unit_replies::TranslationStatus;

/// Maximum UTF-8 file size accepted by `POST /api/v1/workspaces/{id}/translate-document`.
pub const MAX_TRANSLATE_DOC_BYTES: usize = 512 * 1024;
/// Documents whose translated text exceeds this size omit `translated_text` from WS pushes so
/// clients re-fetch via HTTP without flooding the 512-slot global broadcast channel.
pub const MAX_WS_TRANSLATION_BYTES: usize = 64 * 1024;

const ALWAYS_IGNORED_DOC_DIRS: &[&str] = &[".git", ".mellos", "target", "node_modules", "practice"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceDocFile {
    pub rel_path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslateDocumentKind {
    Charter,
    Instructions,
    File,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TranslateDocumentRequest {
    pub kind: TranslateDocumentKind,
    pub node_id: Option<String>,
    pub rel_path: Option<String>,
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranslateDocumentResponse {
    pub target_key: String,
    pub source_hash: String,
    pub original_md: String,
    pub translated_md: Option<String>,
    pub status: TranslationStatus,
    pub blocks_total: usize,
    pub blocks_ready: usize,
    pub error: Option<String>,
}

/// Lists readable `.md` files under `repo_root` sorted by POSIX `rel_path`, skipping
/// `.git`/`.mellos`/`target`/`node_modules`/`practice`, symlinks, and `.gitignore` matches.
pub fn list_workspace_docs(repo_root: &RepoRoot) -> Result<Vec<WorkspaceDocFile>, ApiError> {
    let root = PathBuf::from(repo_root.as_str());
    let mut rules = Vec::new();
    let mut out = Vec::new();
    walk_docs(&root, "", &mut rules, &mut out)
        .map_err(|err| ApiError::internal(format!("failed scanning workspace docs: {err}")))?;
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(out)
}

/// Validates and reads a UTF-8 Markdown/text document strictly inside `repo_root`, rejecting
/// path traversal, symlink escapes, binary content, and files larger than 512 KiB.
pub fn read_workspace_doc_file(
    repo_root: &RepoRoot,
    raw_rel_path: &str,
) -> Result<(String, String), ApiError> {
    let normalized = normalize_rel_file_path(raw_rel_path)?;
    let root_path = PathBuf::from(repo_root.as_str());
    let canonical_root = fs::canonicalize(&root_path)
        .map_err(|err| ApiError::internal(format!("cannot canonicalize workspace root: {err}")))?;

    let candidate = root_path.join(&normalized);
    let canonical_target = fs::canonicalize(&candidate).map_err(|_| {
        ApiError::invalid_request(format!("document '{normalized}' does not exist"))
    })?;
    if !canonical_target.starts_with(&canonical_root) {
        return Err(ApiError::invalid_request(format!(
            "document '{normalized}' resolves outside the workspace"
        )));
    }

    let meta = fs::metadata(&canonical_target).map_err(|err| {
        ApiError::invalid_request(format!("cannot inspect '{normalized}': {err}"))
    })?;
    if !meta.is_file() {
        return Err(ApiError::invalid_request(format!(
            "'{normalized}' is not a regular file"
        )));
    }
    if meta.len() > MAX_TRANSLATE_DOC_BYTES as u64 {
        return Err(ApiError::invalid_request(format!(
            "document '{normalized}' exceeds the {} KB translation limit",
            MAX_TRANSLATE_DOC_BYTES / 1024
        )));
    }

    let bytes = fs::read(&canonical_target)
        .map_err(|err| ApiError::internal(format!("failed reading '{normalized}': {err}")))?;
    if bytes.len() > MAX_TRANSLATE_DOC_BYTES {
        return Err(ApiError::invalid_request(format!(
            "document '{normalized}' exceeds the {} KB translation limit",
            MAX_TRANSLATE_DOC_BYTES / 1024
        )));
    }
    if bytes.contains(&0) {
        return Err(ApiError::invalid_request(format!(
            "document '{normalized}' appears to be binary"
        )));
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        ApiError::invalid_request(format!("document '{normalized}' is not valid UTF-8"))
    })?;
    Ok((normalized, text))
}

fn normalize_rel_file_path(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return Err(ApiError::invalid_request(
            "rel_path must be a non-empty relative path",
        ));
    }
    let path = Path::new(&trimmed);
    let mut segments = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(seg) => {
                let Some(s) = seg.to_str() else {
                    return Err(ApiError::invalid_request("rel_path must be valid UTF-8"));
                };
                segments.push(s.to_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ApiError::invalid_request(
                    "rel_path cannot escape the workspace root",
                ));
            }
        }
    }
    if segments.is_empty() {
        return Err(ApiError::invalid_request("rel_path cannot be empty"));
    }
    Ok(segments.join("/"))
}

impl Orchestrator {
    pub fn list_workspace_docs(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Vec<WorkspaceDocFile>, ApiError> {
        let repo_root = self.with_workspace(workspace_id, |ws| Ok(ws.repo_root.clone()))?;
        list_workspace_docs(&repo_root)
    }

    /// Translates a unit's charter, unit's instructions, or a workspace Markdown file using
    /// per-block SQLite caching and background execution for uncached segments.
    pub fn translate_document(
        self: &Arc<Self>,
        workspace_id: &WorkspaceId,
        req: &TranslateDocumentRequest,
    ) -> Result<TranslateDocumentResponse, ApiError> {
        let (target_key, node_id, original_md) = self.resolve_document_source(workspace_id, req)?;
        let doc_hash = source_hash(&original_md);

        let Some(direction) = self.boss_language().and_then(TranslationDirection::to_boss) else {
            return Ok(TranslateDocumentResponse {
                target_key,
                source_hash: doc_hash,
                original_md,
                translated_md: None,
                status: TranslationStatus::None,
                blocks_total: 0,
                blocks_ready: 0,
                error: None,
            });
        };

        let segments = segment_markdown(&original_md);
        let mut translatable_indices = Vec::new();
        let mut cached_blocks: BTreeMap<usize, String> = BTreeMap::new();

        for (idx, seg) in segments.iter().enumerate() {
            if let MarkdownSegment::Translatable(body) = seg
                && needs_translation(body, direction)
            {
                translatable_indices.push(idx);
                if !req.refresh
                    && let Some(hit) = self.translator.lookup_cached(body, direction)
                {
                    cached_blocks.insert(idx, hit);
                }
            }
        }

        let blocks_total = translatable_indices.len();
        let blocks_ready = cached_blocks.len();

        if blocks_ready == blocks_total {
            let assembled = reassemble_markdown(&segments, &cached_blocks);
            return Ok(TranslateDocumentResponse {
                target_key,
                source_hash: doc_hash,
                original_md,
                translated_md: Some(assembled),
                status: TranslationStatus::Ready,
                blocks_total,
                blocks_ready,
                error: None,
            });
        }

        let job_seq = self.register_document_job(workspace_id, &target_key);
        let orch = Arc::clone(self);
        let ws_id = workspace_id.clone();
        let key = target_key.clone();
        let hash_clone = doc_hash.clone();
        let refresh = req.refresh;

        tokio::spawn(async move {
            orch.run_document_translation_job(
                ws_id,
                node_id,
                key,
                job_seq,
                hash_clone,
                direction,
                segments,
                translatable_indices,
                cached_blocks,
                refresh,
            )
            .await;
        });

        Ok(TranslateDocumentResponse {
            target_key,
            source_hash: doc_hash,
            original_md,
            translated_md: None,
            status: TranslationStatus::Pending,
            blocks_total,
            blocks_ready,
            error: None,
        })
    }

    fn resolve_document_source(
        &self,
        workspace_id: &WorkspaceId,
        req: &TranslateDocumentRequest,
    ) -> Result<(String, Option<NodeId>, String), ApiError> {
        match req.kind {
            TranslateDocumentKind::Charter | TranslateDocumentKind::Instructions => {
                let raw_node = req.node_id.as_deref().ok_or_else(|| {
                    ApiError::invalid_request("node_id is required for charter/instructions")
                })?;
                self.with_workspace(workspace_id, |ws| {
                    let node_id = decode_node_param(raw_node, &ws.config.topology)?;
                    if ws.config.topology.get(&node_id).is_none() {
                        return Err(node_not_found(&node_id));
                    }
                    let (prefix, text) = match req.kind {
                        TranslateDocumentKind::Charter => (
                            "charter",
                            ws.config
                                .charters
                                .get(&node_id)
                                .cloned()
                                .unwrap_or_default(),
                        ),
                        TranslateDocumentKind::Instructions => (
                            "instructions",
                            ws.config
                                .instructions
                                .get(&node_id)
                                .cloned()
                                .unwrap_or_default(),
                        ),
                        TranslateDocumentKind::File => unreachable!(),
                    };
                    Ok((format!("{prefix}:{node_id}"), Some(node_id), text))
                })
            }
            TranslateDocumentKind::File => {
                let raw_rel = req.rel_path.as_deref().ok_or_else(|| {
                    ApiError::invalid_request("rel_path is required when kind is 'file'")
                })?;
                let repo_root = self.with_workspace(workspace_id, |ws| Ok(ws.repo_root.clone()))?;
                let (normalized, text) = read_workspace_doc_file(&repo_root, raw_rel)?;
                Ok((format!("file:{normalized}"), None, text))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_document_translation_job(
        &self,
        workspace_id: WorkspaceId,
        node_id: Option<NodeId>,
        target_key: String,
        job_seq: u64,
        doc_hash: String,
        direction: TranslationDirection,
        segments: Vec<MarkdownSegment>,
        translatable_indices: Vec<usize>,
        mut translated_blocks: BTreeMap<usize, String>,
        refresh: bool,
    ) {
        let blocks_total = translatable_indices.len();
        for idx in translatable_indices {
            if !self.is_current_document_job(&workspace_id, &target_key, job_seq) {
                return;
            }
            if translated_blocks.contains_key(&idx) {
                continue;
            }
            let body = segments[idx].as_str();
            match self
                .translator
                .translate_text(body, direction, TranslationPriority::Background, refresh)
                .await
            {
                Ok(item) => {
                    translated_blocks.insert(idx, item.translated_text);
                }
                Err(err) => {
                    if self.is_current_document_job(&workspace_id, &target_key, job_seq) {
                        let _ = self.events.publish(
                            workspace_id,
                            ServerEvent::TranslationUpdated {
                                scope: TranslationScope::Document,
                                node_id,
                                target_id: target_key,
                                source_hash: doc_hash,
                                status: TranslationUpdateStatus::Failed,
                                translated_text: None,
                                blocks_ready: Some(translated_blocks.len()),
                                blocks_total: Some(blocks_total),
                                error: Some(err),
                            },
                        );
                    }
                    return;
                }
            }
        }

        if !self.is_current_document_job(&workspace_id, &target_key, job_seq) {
            return;
        }
        let assembled = reassemble_markdown(&segments, &translated_blocks);
        let inline_text = (assembled.len() <= MAX_WS_TRANSLATION_BYTES).then_some(assembled);
        let _ = self.events.publish(
            workspace_id,
            ServerEvent::TranslationUpdated {
                scope: TranslationScope::Document,
                node_id,
                target_id: target_key,
                source_hash: doc_hash,
                status: TranslationUpdateStatus::Ready,
                translated_text: inline_text,
                blocks_ready: Some(blocks_total),
                blocks_total: Some(blocks_total),
                error: None,
            },
        );
    }
}

fn reassemble_markdown(
    segments: &[MarkdownSegment],
    translated_blocks: &BTreeMap<usize, String>,
) -> String {
    let mut out = String::new();
    for (idx, seg) in segments.iter().enumerate() {
        match translated_blocks.get(&idx) {
            Some(translated) => out.push_str(translated),
            None => out.push_str(seg.as_str()),
        }
    }
    out
}

#[derive(Debug, Clone)]
struct GitignoreRule {
    base_rel: String,
    negated: bool,
    dir_only: bool,
    anchored: bool,
    pattern: String,
}

fn load_gitignore_rules(dir: &Path, base_rel: &str) -> Vec<GitignoreRule> {
    let Ok(raw) = fs::read_to_string(dir.join(".gitignore")) else {
        return Vec::new();
    };
    let mut rules = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.trim().is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (negated, rest) = match trimmed.strip_prefix('!') {
            Some(r) => (true, r),
            None => (false, trimmed),
        };
        let (dir_only, rest) = match rest.strip_suffix('/') {
            Some(r) => (true, r),
            None => (false, rest),
        };
        let (anchored, pat) = match rest.strip_prefix('/') {
            Some(r) => (true, r),
            None => (rest.contains('/'), rest),
        };
        if pat.is_empty() {
            continue;
        }
        rules.push(GitignoreRule {
            base_rel: base_rel.to_owned(),
            negated,
            dir_only,
            anchored,
            pattern: pat.to_owned(),
        });
    }
    rules
}

fn is_ignored_by_rules(rules: &[GitignoreRule], rel_path: &str, is_dir: bool) -> bool {
    let mut ignored = false;
    for rule in rules {
        if rule.dir_only && !is_dir {
            continue;
        }
        let relative = if rule.base_rel.is_empty() {
            rel_path
        } else if let Some(stripped) = rel_path.strip_prefix(&format!("{}/", rule.base_rel)) {
            stripped
        } else {
            continue;
        };
        let matched = if rule.anchored {
            glob_match(&rule.pattern, relative)
        } else {
            let basename = relative.rsplit('/').next().unwrap_or(relative);
            glob_match(&rule.pattern, basename) || glob_match(&rule.pattern, relative)
        };
        if matched {
            ignored = !rule.negated;
        }
    }
    ignored
}

/// Simple glob matching supporting `*` (single segment), `**` (any segments), and `?`.
fn glob_match(pattern: &str, text: &str) -> bool {
    if let Some((before, after)) = pattern.split_once("**") {
        let after = after.strip_prefix('/').unwrap_or(after);
        if before.is_empty() && after.is_empty() {
            return true;
        }
        if before.is_empty() {
            if glob_match(after, text) {
                return true;
            }
            for (idx, ch) in text.char_indices() {
                if ch == '/' && glob_match(after, &text[idx + 1..]) {
                    return true;
                }
            }
            return false;
        }
        let prefix = before.strip_suffix('/').unwrap_or(before);
        if !text.starts_with(prefix) {
            return false;
        }
        let rest = &text[prefix.len()..];
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        return glob_match(&format!("**/{after}"), rest);
    }

    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_p: Option<usize> = None;
    let mut star_t = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) && (p[pi] != '?' || t[ti] != '/') {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p
            && t[star_t] != '/'
        {
            star_t += 1;
            ti = star_t;
            pi = sp + 1;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn walk_docs(
    abs_dir: &Path,
    rel_dir: &str,
    rules: &mut Vec<GitignoreRule>,
    out: &mut Vec<WorkspaceDocFile>,
) -> std::io::Result<()> {
    let saved_len = rules.len();
    rules.extend(load_gitignore_rules(abs_dir, rel_dir));

    let mut entries = Vec::new();
    for entry in fs::read_dir(abs_dir)? {
        let entry = entry?;
        entries.push(entry);
    }
    entries.sort_by_key(fs::DirEntry::file_name);

    for entry in entries {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel_path = if rel_dir.is_empty() {
            name.clone()
        } else {
            format!("{rel_dir}/{name}")
        };
        if ft.is_dir() {
            if ALWAYS_IGNORED_DOC_DIRS.contains(&name.as_str())
                || is_ignored_by_rules(rules, &rel_path, true)
            {
                continue;
            }
            walk_docs(&entry.path(), &rel_path, rules, out)?;
        } else if ft.is_file() {
            let is_md = Path::new(&name)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("md"));
            if !is_md || is_ignored_by_rules(rules, &rel_path, false) {
                continue;
            }
            let size_bytes = entry.metadata().map_or(0, |m| m.len());
            out.push(WorkspaceDocFile {
                rel_path,
                size_bytes,
            });
        }
    }

    rules.truncate(saved_len);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_markdown_docs_skipping_ignored_dirs_and_respecting_gitignore() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir_all(root.join("docs/generated")).expect("dirs");
        fs::create_dir_all(root.join("practice/coding")).expect("practice");
        fs::create_dir_all(root.join("target/doc")).expect("target");
        fs::create_dir_all(root.join(".git")).expect("git");

        fs::write(
            root.join(".gitignore"),
            "# comment\nignored.md\ndocs/generated/\n*.draft.md\n!docs/generated/keep.md\n",
        )
        .expect("gitignore");
        fs::write(root.join("README.md"), "# Hello\n").expect("readme");
        fs::write(root.join("ignored.md"), "skip").expect("ignored");
        fs::write(root.join("notes.draft.md"), "skip draft").expect("draft");
        fs::write(root.join("docs/guide.md"), "# Guide\n").expect("guide");
        fs::write(root.join("docs/generated/out.md"), "skip gen").expect("gen");
        fs::write(root.join("practice/coding/case.md"), "skip practice").expect("practice");
        fs::write(root.join("target/doc/t.md"), "skip target").expect("target");
        fs::write(root.join("docs/code.rs"), "not markdown").expect("rs");

        let repo_root = RepoRoot::parse(&root.display().to_string()).expect("repo root");
        let docs = list_workspace_docs(&repo_root).expect("list docs");
        let paths: Vec<&str> = docs.iter().map(|d| d.rel_path.as_str()).collect();
        assert_eq!(paths, vec!["README.md", "docs/guide.md"]);
    }

    #[test]
    fn rejects_traversal_binary_and_oversized_document_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        fs::write(root.join("valid.md"), "# Title\n\nBody.\n").expect("valid");
        fs::write(root.join("bin.md"), b"hello\0world").expect("bin");
        fs::write(
            root.join("huge.md"),
            "a".repeat(MAX_TRANSLATE_DOC_BYTES + 1),
        )
        .expect("huge");

        let repo_root = RepoRoot::parse(&root.display().to_string()).expect("repo root");
        assert!(read_workspace_doc_file(&repo_root, "../escape.md").is_err());
        assert!(read_workspace_doc_file(&repo_root, "/abs.md").is_err());
        assert!(read_workspace_doc_file(&repo_root, "bin.md").is_err());
        assert!(read_workspace_doc_file(&repo_root, "huge.md").is_err());

        let (rel, text) = read_workspace_doc_file(&repo_root, "valid.md").expect("valid read");
        assert_eq!(rel, "valid.md");
        assert!(text.contains("# Title"));
    }
}
