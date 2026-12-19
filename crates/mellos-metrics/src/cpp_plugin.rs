use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use mellos_core::data::node::DirectoryMode;
use mellos_core::data::paths::RelFilePath;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::tree::TreeTopology;
use mellos_core::rules::build_attribution::{BuildDiagnostic, DiagnosticSeverity};
use mellos_core::rules::path_ownership::resolve_owner;
use mellos_store::metrics_repo::{IllegalDependencyRecord, SandboxViolationRecord};
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CppPluginError {
    #[error("failed to read file '{path}': {detail}")]
    Io { path: String, detail: String },
}

/// Result of scanning C++ `#include` directives across files against `TreeTopology` boundaries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CppIncludeAuditReport {
    pub scanned_files: usize,
    pub illegal_deps: Vec<IllegalDependencyRecord>,
    pub sandbox_violations: Vec<SandboxViolationRecord>,
}

/// Outcome of optional `clang-tidy` execution (degrades cleanly when `compile_commands.json` or `clang-tidy` is absent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ClangTidyOutcome {
    Executed {
        diagnostics: Vec<BuildDiagnostic>,
        warning_count: u32,
        error_count: u32,
    },
    DegradedMissingCompileCommands {
        expected_path: String,
    },
    DegradedToolUnavailable {
        reason: String,
    },
}

/// Strips C/C++ `/* ... */` block comments (including multiple inline spans on one line)
/// and `// ...` line comments while preserving multi-line block comment state across lines.
fn strip_cpp_comments_from_line(raw_line: &str, in_block_comment: &mut bool) -> String {
    let mut out = String::with_capacity(raw_line.len());
    let mut rest = raw_line;

    while !rest.is_empty() {
        if *in_block_comment {
            if let Some(end) = rest.find("*/") {
                rest = &rest[end + 2..];
                *in_block_comment = false;
            } else {
                break;
            }
        } else {
            let block_start = rest.find("/*");
            let line_start = rest.find("//");
            match (block_start, line_start) {
                (Some(b), Some(l)) if l < b => {
                    out.push_str(&rest[..l]);
                    break;
                }
                (None, Some(l)) => {
                    out.push_str(&rest[..l]);
                    break;
                }
                (Some(b), _) => {
                    out.push_str(&rest[..b]);
                    out.push(' ');
                    rest = &rest[b + 2..];
                    *in_block_comment = true;
                }
                (None, None) => {
                    out.push_str(rest);
                    break;
                }
            }
        }
    }

    out
}

/// Extracts quoted and angled `#include` targets from C++ source text (accurately stripping
/// multi-line and inline `/* ... */` block comments as well as `//` line comments).
#[must_use]
pub fn extract_cpp_includes(source: &str) -> Vec<(u32, String, bool)> {
    let mut out = Vec::new();
    let mut in_block_comment = false;

    for (idx, raw_line) in source.lines().enumerate() {
        let cleaned = strip_cpp_comments_from_line(raw_line, &mut in_block_comment);
        let code = cleaned.trim();
        let Some(after_hash) = code.strip_prefix('#') else {
            continue;
        };
        let rest = after_hash.trim_start();
        let Some(after_inc) = rest.strip_prefix("include") else {
            continue;
        };
        let target = after_inc.trim_start();
        let line_no = u32::try_from(idx + 1).unwrap_or(u32::MAX);

        if let Some(quoted) = target.strip_prefix('"')
            && let Some(end) = quoted.find('"')
        {
            let inc = quoted[..end].trim();
            if !inc.is_empty() {
                out.push((line_no, inc.to_owned(), true));
            }
        } else if let Some(angled) = target.strip_prefix('<')
            && let Some(end) = angled.find('>')
        {
            let inc = angled[..end].trim();
            if !inc.is_empty() {
                out.push((line_no, inc.to_owned(), false));
            }
        }
    }

    out
}

/// Resolves an `#include` string against the source file's directory, repo root, and configured include roots.
#[must_use]
pub fn resolve_include_target(
    repo_root: &Path,
    source_file: &RelFilePath,
    include_target: &str,
    extra_include_roots: &[PathBuf],
) -> Option<RelFilePath> {
    let normalized_inc = include_target.replace('\\', "/");
    let source_dir = repo_root.join(source_file.parent_dir().as_str());

    let mut candidates = Vec::with_capacity(2 + extra_include_roots.len());
    candidates.push(source_dir.join(&normalized_inc));
    candidates.push(repo_root.join(&normalized_inc));
    for inc_root in extra_include_roots {
        candidates.push(inc_root.join(&normalized_inc));
    }

    for candidate in candidates {
        if let Some(rel) = normalize_to_repo_relative(repo_root, &candidate)
            && candidate.is_file()
        {
            return Some(rel);
        }
    }

    // Fallback: lexical resolution when the included path resolves lexically inside the repo
    // (catches synthetic/generated headers or sandbox paths even before build artifacts exist).
    let lexical_from_source =
        lexically_join_relative(source_file.parent_dir().as_str(), &normalized_inc);
    if let Some(rel) = lexical_from_source
        && (repo_root.join(rel.as_str()).exists() || looks_like_repo_path(&normalized_inc))
    {
        return Some(rel);
    }

    if let Ok(direct) = RelFilePath::parse(&normalized_inc)
        && repo_root.join(direct.as_str()).exists()
    {
        return Some(direct);
    }

    None
}

fn looks_like_repo_path(inc: &str) -> bool {
    inc.contains('/')
        && Path::new(inc)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("h")
                    || ext.eq_ignore_ascii_case("hpp")
                    || ext.eq_ignore_ascii_case("hh")
                    || ext.eq_ignore_ascii_case("inl")
            })
}

fn normalize_to_repo_relative(repo_root: &Path, abs_candidate: &Path) -> Option<RelFilePath> {
    let clean_root = lexically_clean(repo_root);
    let clean_cand = lexically_clean(abs_candidate);
    let rel = clean_cand.strip_prefix(&clean_root).ok()?;
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    RelFilePath::parse(&rel_str).ok()
}

fn lexically_clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn lexically_join_relative(base_dir: &str, rel_inc: &str) -> Option<RelFilePath> {
    let mut stack: Vec<&str> = base_dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in rel_inc.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            other => stack.push(other),
        }
    }
    RelFilePath::parse(&stack.join("/")).ok()
}

enum IncludeBoundaryVerdict {
    Allowed,
    SandboxLeak,
    IllegalDependency { reason: String },
}

/// Evaluates cross-node `#include` legality in one authoritative place:
/// - Formal -> Sandbox is always a hard `SandboxLeak` (strictly forbidden).
/// - Frozen targets (e.g. `ThirdParty/`) are readable by formal nodes (including `Contract`).
/// - Formal `Leaf` must list `to_id` in `allowed_deps`; `Contract` may only depend on `Frozen` vendor headers.
/// - Target `Contract` enforces `allowed_readers` (when non-empty).
/// - Target `Leaf`/`Contract` with non-empty `public_api_globs` rejects cross-node includes of private headers.
fn evaluate_include_boundary(
    tree: &TreeTopology,
    from_node: &mellos_core::data::node::ManagedNode,
    to_node: &mellos_core::data::node::ManagedNode,
    target_file: &RelFilePath,
    line_no: u32,
    inc_raw: &str,
) -> IncludeBoundaryVerdict {
    if !from_node.mode().is_sandbox() && to_node.mode().is_sandbox() {
        return IncludeBoundaryVerdict::SandboxLeak;
    }

    // Frozen vendor dirs and Sandbox prototypes do not trigger formal-node dependency rules on outgoing reads.
    if from_node.mode().is_sandbox() || from_node.mode().is_frozen() {
        return IncludeBoundaryVerdict::Allowed;
    }

    // Frozen targets (e.g., `ThirdParty/`) are read-only vendor dependencies accessible to formal nodes.
    if to_node.mode().is_frozen() {
        return IncludeBoundaryVerdict::Allowed;
    }

    let declared_allowed = match from_node.mode() {
        DirectoryMode::Leaf { allowed_deps, .. } => allowed_deps.contains(to_node.id()),
        DirectoryMode::Manager { .. } => tree.is_ancestor_of(from_node.id(), to_node.id()),
        DirectoryMode::Contract { .. } => false,
        DirectoryMode::Frozen | DirectoryMode::Sandbox { .. } => true,
    };

    if !declared_allowed {
        return IncludeBoundaryVerdict::IllegalDependency {
            reason: format!(
                "line {line_no}: #include \"{inc_raw}\" crosses from '{}' to '{}' without allowed_deps permission",
                from_node.id(),
                to_node.id()
            ),
        };
    }

    if let DirectoryMode::Contract {
        allowed_readers, ..
    } = to_node.mode()
        && !allowed_readers.is_empty()
        && !allowed_readers.contains(from_node.id())
    {
        return IncludeBoundaryVerdict::IllegalDependency {
            reason: format!(
                "line {line_no}: #include \"{inc_raw}\" reads contract '{}' which does not list '{}' in allowed_readers",
                to_node.id(),
                from_node.id()
            ),
        };
    }

    let target_public_globs = match to_node.mode() {
        DirectoryMode::Leaf {
            public_api_globs, ..
        }
        | DirectoryMode::Contract {
            public_api_globs, ..
        } => public_api_globs.as_slice(),
        DirectoryMode::Manager { .. } | DirectoryMode::Frozen | DirectoryMode::Sandbox { .. } => {
            &[]
        }
    };

    if !target_public_globs.is_empty()
        && !target_public_globs
            .iter()
            .any(|glob| glob.matches_under_dir(to_node.dir(), target_file))
    {
        return IncludeBoundaryVerdict::IllegalDependency {
            reason: format!(
                "line {line_no}: #include \"{inc_raw}\" accesses private header '{}' outside '{}' public_api_globs",
                target_file.as_str(),
                to_node.id()
            ),
        };
    }

    IncludeBoundaryVerdict::Allowed
}

/// Audits `#include` edges for the supplied C++ files in `repo_root` against `tree`.
/// Strictly flags:
/// 1. Any formal node referencing a `mode = "sandbox"` file (`SandboxViolationRecord`).
/// 2. Any cross-node `#include` violating `allowed_deps`, Contract `allowed_readers`, or `public_api_globs` (`IllegalDependencyRecord`).
pub fn audit_cpp_includes(
    repo_root: &Path,
    tree: &TreeTopology,
    cpp_files: &[RelFilePath],
    extra_include_roots: &[PathBuf],
) -> Result<CppIncludeAuditReport, CppPluginError> {
    let mut report = CppIncludeAuditReport::default();

    for source_file in cpp_files {
        let abs_path = repo_root.join(source_file.as_str());
        let content = fs::read_to_string(&abs_path).map_err(|err| CppPluginError::Io {
            path: abs_path.display().to_string(),
            detail: err.to_string(),
        })?;
        report.scanned_files += 1;

        let source_owner = resolve_owner(tree, source_file);
        let Some(from_node) = tree.get(&source_owner.owner_id) else {
            continue;
        };

        for (line_no, inc_raw, _is_quoted) in extract_cpp_includes(&content) {
            let Some(target_file) =
                resolve_include_target(repo_root, source_file, &inc_raw, extra_include_roots)
            else {
                continue;
            };
            let target_owner = resolve_owner(tree, &target_file);
            if target_owner.owner_id == source_owner.owner_id {
                continue;
            }
            let Some(to_node) = tree.get(&target_owner.owner_id) else {
                continue;
            };

            match evaluate_include_boundary(
                tree,
                from_node,
                to_node,
                &target_file,
                line_no,
                &inc_raw,
            ) {
                IncludeBoundaryVerdict::Allowed => {}
                IncludeBoundaryVerdict::SandboxLeak => {
                    report.sandbox_violations.push(SandboxViolationRecord {
                        source_file: source_file.clone(),
                        referenced_sandbox: target_owner.owner_id.clone(),
                        referenced_path: target_file,
                    });
                }
                IncludeBoundaryVerdict::IllegalDependency { reason } => {
                    let detail =
                        NonEmptyText::parse(&reason).expect("formatted detail is non-empty");
                    report.illegal_deps.push(IllegalDependencyRecord {
                        from_node: from_node.id().clone(),
                        to_node: to_node.id().clone(),
                        file_path: source_file.clone(),
                        detail,
                    });
                }
            }
        }
    }

    Ok(report)
}

/// Parses `clang-tidy` / Clang diagnostic output lines (`path:line:col: warning|error: message`).
#[must_use]
pub fn parse_clang_tidy_output(repo_root: &Path, output: &str) -> Vec<BuildDiagnostic> {
    let mut diagnostics = Vec::new();
    for line in output.lines() {
        let Some((severity_idx, severity)) = line
            .find(": error: ")
            .map(|i| (i, DiagnosticSeverity::Error))
            .or_else(|| {
                line.find(": warning: ")
                    .map(|i| (i, DiagnosticSeverity::Warning))
            })
        else {
            continue;
        };

        let prefix = &line[..severity_idx];
        let msg_offset = match severity {
            DiagnosticSeverity::Error => ": error: ".len(),
            DiagnosticSeverity::Warning => ": warning: ".len(),
        };
        let message_raw = line[severity_idx + msg_offset..].trim();
        let Ok(message) = NonEmptyText::parse(message_raw) else {
            continue;
        };

        // Split `<path>:<line>:<col>` from the right so Windows `C:\...` drive colons are preserved.
        let mut rev = prefix.rsplitn(3, ':');
        let col = rev.next().and_then(|s| s.trim().parse::<u32>().ok());
        let line_no = rev.next().and_then(|s| s.trim().parse::<u32>().ok());
        let path_part = rev.next().unwrap_or(prefix).trim();

        let rel_path = normalize_to_repo_relative(repo_root, Path::new(path_part))
            .or_else(|| RelFilePath::parse(&path_part.replace('\\', "/")).ok());

        if let Some(file) = rel_path {
            diagnostics.push(BuildDiagnostic {
                file,
                line: line_no,
                column: col,
                severity,
                message,
            });
        }
    }
    diagnostics
}

/// Auto-detects `compile_commands.json` and runs `clang-tidy` if available.
/// Smoothly degrades without error when `compile_commands.json` or `clang-tidy` is absent.
#[must_use]
pub fn run_clang_tidy_if_available(
    repo_root: &Path,
    compile_commands_rel: Option<&RelFilePath>,
    target_files: &[RelFilePath],
) -> ClangTidyOutcome {
    let rel = compile_commands_rel.map_or("build/compile_commands.json", RelFilePath::as_str);
    let compile_commands_abs = repo_root.join(rel);
    if !compile_commands_abs.is_file() {
        return ClangTidyOutcome::DegradedMissingCompileCommands {
            expected_path: compile_commands_abs.display().to_string(),
        };
    }

    let build_dir = compile_commands_abs.parent().unwrap_or(repo_root);

    let mut cmd = Command::new("clang-tidy");
    cmd.arg("-p").arg(build_dir);
    for file in target_files {
        cmd.arg(repo_root.join(file.as_str()));
    }

    let output = match cmd.output() {
        Ok(out) => out,
        Err(err) => {
            return ClangTidyOutcome::DegradedToolUnavailable {
                reason: err.to_string(),
            };
        }
    };

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let diagnostics = parse_clang_tidy_output(repo_root, &combined);
    let warning_count = u32::try_from(
        diagnostics
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Warning)
            .count(),
    )
    .unwrap_or(u32::MAX);
    let error_count = u32::try_from(
        diagnostics
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .count(),
    )
    .unwrap_or(u32::MAX);

    ClangTidyOutcome::Executed {
        diagnostics,
        warning_count,
        error_count,
    }
}
