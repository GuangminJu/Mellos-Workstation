use std::path::Path;
use std::process::Command;

use mellos_core::data::paths::RelFilePath;
use mellos_core::data::project::LanguageKind;
use mellos_core::data::text::NonEmptyText;
use mellos_core::rules::build_attribution::{BuildDiagnostic, DiagnosticSeverity};
use serde::{Deserialize, Serialize};

/// Uniform result returned by deterministic language plugin runners (`cargo clippy`, `tsc`, `ruff`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LangPluginOutcome {
    Executed {
        language: LanguageKind,
        tool: &'static str,
        exit_code: i32,
        diagnostics: Vec<BuildDiagnostic>,
    },
    ToolUnavailable {
        language: LanguageKind,
        tool: &'static str,
        reason: String,
    },
}

#[derive(Deserialize)]
struct CargoMessageEnvelope {
    reason: String,
    message: Option<CargoCompilerMessage>,
}

#[derive(Deserialize)]
struct CargoCompilerMessage {
    level: String,
    message: String,
    #[serde(default)]
    spans: Vec<CargoDiagnosticSpan>,
}

#[derive(Deserialize)]
struct CargoDiagnosticSpan {
    file_name: String,
    line_start: u32,
    column_start: u32,
    #[serde(default)]
    is_primary: bool,
}

/// Boundary parser for `cargo clippy --message-format=json` JSONL output.
#[must_use]
pub fn parse_cargo_clippy_json(stdout: &str) -> Vec<BuildDiagnostic> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(env) = serde_json::from_str::<CargoMessageEnvelope>(trimmed) else {
            continue;
        };
        if env.reason != "compiler-message" {
            continue;
        }
        let Some(msg) = env.message else {
            continue;
        };
        let severity = match msg.level.as_str() {
            "error" | "error: internal compiler error" => DiagnosticSeverity::Error,
            "warning" => DiagnosticSeverity::Warning,
            _ => continue,
        };
        let Some(span) = msg
            .spans
            .iter()
            .find(|s| s.is_primary)
            .or_else(|| msg.spans.first())
        else {
            continue;
        };
        let Ok(file) = RelFilePath::parse(&span.file_name) else {
            continue;
        };
        let Ok(message) = NonEmptyText::parse(&msg.message) else {
            continue;
        };
        out.push(BuildDiagnostic {
            file,
            line: Some(span.line_start),
            column: Some(span.column_start),
            severity,
            message,
        });
    }
    out
}

/// Boundary parser for `tsc --noEmit` output (`path(line,col): error TS2345: message`).
#[must_use]
pub fn parse_tsc_output(output: &str) -> Vec<BuildDiagnostic> {
    let mut out = Vec::new();
    for raw_line in output.lines() {
        let line = raw_line.trim();
        let Some(open_paren) = line.find('(') else {
            continue;
        };
        let Some(close_paren) = line[open_paren..].find("): ").map(|idx| open_paren + idx) else {
            continue;
        };
        let file_part = &line[..open_paren];
        let coords = &line[open_paren + 1..close_paren];
        let rest = &line[close_paren + 3..];

        let mut coord_parts = coords.split(',');
        let line_no = coord_parts
            .next()
            .and_then(|s| s.trim().parse::<u32>().ok());
        let col_no = coord_parts
            .next()
            .and_then(|s| s.trim().parse::<u32>().ok());

        let (severity, msg_raw) = if let Some(after) = rest.strip_prefix("error ") {
            (DiagnosticSeverity::Error, after)
        } else if let Some(after) = rest.strip_prefix("warning ") {
            (DiagnosticSeverity::Warning, after)
        } else {
            continue;
        };

        let Ok(file) = RelFilePath::parse(file_part) else {
            continue;
        };
        let Ok(message) = NonEmptyText::parse(msg_raw) else {
            continue;
        };
        out.push(BuildDiagnostic {
            file,
            line: line_no,
            column: col_no,
            severity,
            message,
        });
    }
    out
}

#[derive(Deserialize)]
struct RuffDiagnosticItem {
    filename: String,
    message: String,
    code: Option<String>,
    location: RuffLocation,
}

#[derive(Deserialize)]
struct RuffLocation {
    row: u32,
    column: u32,
}

/// Boundary parser for `ruff check --output-format=json` output.
#[must_use]
pub fn parse_ruff_json(repo_root: &Path, stdout: &str) -> Vec<BuildDiagnostic> {
    let Ok(items) = serde_json::from_str::<Vec<RuffDiagnosticItem>>(stdout) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let rel_candidate = Path::new(&item.filename)
            .strip_prefix(repo_root)
            .map_or_else(
                |_| item.filename.clone(),
                |stripped| stripped.to_string_lossy().into_owned(),
            );
        let Ok(file) = RelFilePath::parse(&rel_candidate) else {
            continue;
        };
        let formatted = match &item.code {
            Some(code) => format!("[{code}] {}", item.message),
            None => item.message.clone(),
        };
        let Ok(message) = NonEmptyText::parse(&formatted) else {
            continue;
        };
        let severity = if item
            .code
            .as_deref()
            .is_some_and(|c| c.starts_with('E') || c.starts_with('F'))
        {
            DiagnosticSeverity::Error
        } else {
            DiagnosticSeverity::Warning
        };
        out.push(BuildDiagnostic {
            file,
            line: Some(item.location.row),
            column: Some(item.location.column),
            severity,
            message,
        });
    }
    out
}

/// Runs `cargo clippy --message-format=json` in `repo_root`.
#[must_use]
pub fn run_rust_clippy(repo_root: &Path) -> LangPluginOutcome {
    let output = match Command::new("cargo")
        .current_dir(repo_root)
        .args(["clippy", "--all-targets", "--message-format=json"])
        .output()
    {
        Ok(out) => out,
        Err(err) => {
            return LangPluginOutcome::ToolUnavailable {
                language: LanguageKind::Rust,
                tool: "cargo clippy",
                reason: err.to_string(),
            };
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    LangPluginOutcome::Executed {
        language: LanguageKind::Rust,
        tool: "cargo clippy",
        exit_code: output.status.code().unwrap_or(-1),
        diagnostics: parse_cargo_clippy_json(&stdout),
    }
}

/// Runs `tsc --noEmit` in `project_dir`.
#[must_use]
pub fn run_typescript_check(project_dir: &Path) -> LangPluginOutcome {
    let output = match Command::new("tsc")
        .current_dir(project_dir)
        .arg("--noEmit")
        .output()
    {
        Ok(out) => out,
        Err(err) => {
            return LangPluginOutcome::ToolUnavailable {
                language: LanguageKind::TypeScript,
                tool: "tsc",
                reason: err.to_string(),
            };
        }
    };
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    LangPluginOutcome::Executed {
        language: LanguageKind::TypeScript,
        tool: "tsc",
        exit_code: output.status.code().unwrap_or(-1),
        diagnostics: parse_tsc_output(&combined),
    }
}

/// Runs `ruff check --output-format=json` in `repo_root`.
#[must_use]
pub fn run_python_ruff(repo_root: &Path) -> LangPluginOutcome {
    let output = match Command::new("ruff")
        .current_dir(repo_root)
        .args(["check", "--output-format=json", "."])
        .output()
    {
        Ok(out) => out,
        Err(err) => {
            return LangPluginOutcome::ToolUnavailable {
                language: LanguageKind::Python,
                tool: "ruff",
                reason: err.to_string(),
            };
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    LangPluginOutcome::Executed {
        language: LanguageKind::Python,
        tool: "ruff",
        exit_code: output.status.code().unwrap_or(-1),
        diagnostics: parse_ruff_json(repo_root, &stdout),
    }
}
