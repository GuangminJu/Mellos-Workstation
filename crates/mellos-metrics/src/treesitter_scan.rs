use std::path::Path;

use mellos_core::data::paths::RelFilePath;
use mellos_core::data::project::LanguageKind;
use serde::Serialize;
use thiserror::Error;
use tree_sitter::{Node, Parser};

/// Threshold below which a function is considered "too short" for anti-fragmentation gaming detection.
pub const TOO_SHORT_FUNCTION_MAX_LINES: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ScanError {
    #[error("unsupported source file extension for path '{path}'")]
    UnsupportedExtension { path: String },
    #[error("failed to configure tree-sitter grammar for {language:?}: {detail}")]
    GrammarInit {
        language: LanguageKind,
        detail: String,
    },
    #[error("tree-sitter failed to parse '{path}'")]
    ParseFailed { path: String },
}

/// Deterministic structural metrics for a single source file (never collapsed into a composite score).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileStructuralMetrics {
    pub rel_path: RelFilePath,
    pub language: LanguageKind,
    pub total_lines: u32,
    pub function_count: u32,
    pub max_function_lines: u32,
    pub max_nesting_depth: u32,
    pub approximate_cyclomatic: u32,
    pub short_function_count: u32,
    pub short_function_ratio: f64,
    pub marker_counts: DebtMarkerCounts,
}

/// Counts of explicit debt/demo markers (`TODO`, `FIXME`, `HACK`, `DEMO`, `TEMP`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct DebtMarkerCounts {
    pub todo: u32,
    pub fixme: u32,
    pub hack: u32,
    pub demo: u32,
    pub temp: u32,
}

impl DebtMarkerCounts {
    #[must_use]
    pub const fn total(self) -> u32 {
        self.todo + self.fixme + self.hack + self.demo + self.temp
    }
}

/// Explicit before/after structural delta for a file or node diff (anti-gaming & regression check).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StructuralMetricsDelta {
    pub total_lines_delta: i32,
    pub max_function_lines_delta: i32,
    pub max_nesting_delta: i32,
    pub cyclomatic_delta: i32,
    pub todo_hack_demo_delta: i32,
    pub current_short_function_ratio: f64,
}

/// Infers `LanguageKind` from a normalized relative file path extension.
#[must_use]
pub fn detect_language(path: &Path) -> Option<LanguageKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "hxx" | "inl" => Some(LanguageKind::Cpp),
        "rs" => Some(LanguageKind::Rust),
        "ts" | "tsx" | "js" | "jsx" => Some(LanguageKind::TypeScript),
        "py" => Some(LanguageKind::Python),
        _ => None,
    }
}

fn is_tsx_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("tsx") || e.eq_ignore_ascii_case("jsx"))
}

fn configure_parser(language: LanguageKind, tsx: bool) -> Result<Parser, ScanError> {
    let mut parser = Parser::new();
    let result = match language {
        LanguageKind::Cpp => parser.set_language(&tree_sitter_cpp::LANGUAGE.into()),
        LanguageKind::Rust => parser.set_language(&tree_sitter_rust::LANGUAGE.into()),
        LanguageKind::TypeScript => {
            if tsx {
                parser.set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
            } else {
                parser.set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
            }
        }
        LanguageKind::Python => parser.set_language(&tree_sitter_python::LANGUAGE.into()),
    };
    result.map_err(|err| ScanError::GrammarInit {
        language,
        detail: err.to_string(),
    })?;
    Ok(parser)
}

fn is_function_node(language: LanguageKind, kind: &str) -> bool {
    match language {
        LanguageKind::Cpp => matches!(kind, "function_definition" | "lambda_expression"),
        LanguageKind::Rust => matches!(kind, "function_item" | "closure_expression"),
        LanguageKind::TypeScript => matches!(
            kind,
            "function_declaration"
                | "method_definition"
                | "arrow_function"
                | "function_expression"
        ),
        LanguageKind::Python => matches!(kind, "function_definition" | "lambda"),
    }
}

fn is_branch_node(language: LanguageKind, kind: &str) -> bool {
    match language {
        LanguageKind::Cpp => matches!(
            kind,
            "if_statement"
                | "for_statement"
                | "for_range_loop"
                | "while_statement"
                | "do_statement"
                | "switch_statement"
                | "case_statement"
                | "conditional_expression"
                | "catch_clause"
        ),
        LanguageKind::Rust => matches!(
            kind,
            "if_expression"
                | "for_expression"
                | "while_expression"
                | "loop_expression"
                | "match_arm"
        ),
        LanguageKind::TypeScript => matches!(
            kind,
            "if_statement"
                | "for_statement"
                | "for_in_statement"
                | "while_statement"
                | "do_statement"
                | "switch_case"
                | "ternary_expression"
                | "catch_clause"
        ),
        LanguageKind::Python => matches!(
            kind,
            "if_statement"
                | "elif_clause"
                | "for_statement"
                | "while_statement"
                | "except_clause"
                | "conditional_expression"
                | "case_clause"
        ),
    }
}

fn is_nesting_node(language: LanguageKind, kind: &str) -> bool {
    match language {
        LanguageKind::Cpp => matches!(
            kind,
            "if_statement"
                | "for_statement"
                | "for_range_loop"
                | "while_statement"
                | "do_statement"
                | "switch_statement"
                | "try_statement"
        ),
        LanguageKind::Rust => matches!(
            kind,
            "if_expression"
                | "for_expression"
                | "while_expression"
                | "loop_expression"
                | "match_expression"
        ),
        LanguageKind::TypeScript => matches!(
            kind,
            "if_statement"
                | "for_statement"
                | "for_in_statement"
                | "while_statement"
                | "do_statement"
                | "switch_statement"
                | "try_statement"
        ),
        LanguageKind::Python => matches!(
            kind,
            "if_statement"
                | "for_statement"
                | "while_statement"
                | "try_statement"
                | "with_statement"
                | "match_statement"
        ),
    }
}

#[derive(Default)]
struct WalkAccumulator {
    function_count: u32,
    max_function_lines: u32,
    short_function_count: u32,
    max_nesting_depth: u32,
    branch_count: u32,
}

fn walk_ast(
    node: Node<'_>,
    language: LanguageKind,
    source: &str,
    nesting: u32,
    acc: &mut WalkAccumulator,
) {
    let kind = node.kind();

    if is_function_node(language, kind) {
        acc.function_count = acc.function_count.saturating_add(1);
        let start_row = node.start_position().row;
        let end_row = node.end_position().row;
        let span_lines = u32::try_from(end_row.saturating_sub(start_row) + 1).unwrap_or(u32::MAX);
        if span_lines > acc.max_function_lines {
            acc.max_function_lines = span_lines;
        }
        if span_lines <= TOO_SHORT_FUNCTION_MAX_LINES {
            acc.short_function_count = acc.short_function_count.saturating_add(1);
        }
    }

    if is_branch_node(language, kind) {
        acc.branch_count = acc.branch_count.saturating_add(1);
    } else if matches!(kind, "binary_expression" | "boolean_operator")
        && let Ok(text) = node.utf8_text(source.as_bytes())
        && (text.contains("&&") || text.contains("||") || text.contains(" and ") || text.contains(" or "))
    {
        // Count logical short-circuit operators lazily via operator child token to avoid double counting.
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if matches!(child.kind(), "&&" | "||" | "and" | "or") {
                acc.branch_count = acc.branch_count.saturating_add(1);
            }
        }
    }

    let next_nesting = if is_nesting_node(language, kind) {
        let bumped = nesting.saturating_add(1);
        if bumped > acc.max_nesting_depth {
            acc.max_nesting_depth = bumped;
        }
        bumped
    } else {
        nesting
    };

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_ast(child, language, source, next_nesting, acc);
    }
}

fn scan_debt_markers(source: &str) -> DebtMarkerCounts {
    let mut counts = DebtMarkerCounts::default();
    for line in source.lines() {
        for token in line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
            match token {
                "TODO" => counts.todo = counts.todo.saturating_add(1),
                "FIXME" => counts.fixme = counts.fixme.saturating_add(1),
                "HACK" => counts.hack = counts.hack.saturating_add(1),
                "DEMO" => counts.demo = counts.demo.saturating_add(1),
                "TEMP" => counts.temp = counts.temp.saturating_add(1),
                _ => {}
            }
        }
    }
    counts
}

/// Scans in-memory source code using `tree-sitter` to produce deterministic structural metrics.
pub fn scan_source_str(
    rel_path: &RelFilePath,
    source: &str,
) -> Result<FileStructuralMetrics, ScanError> {
    let path_ref = Path::new(rel_path.as_str());
    let language = detect_language(path_ref).ok_or_else(|| ScanError::UnsupportedExtension {
        path: rel_path.as_str().to_owned(),
    })?;
    let mut parser = configure_parser(language, is_tsx_file(path_ref))?;
    let tree = parser
        .parse(source, None)
        .ok_or_else(|| ScanError::ParseFailed {
            path: rel_path.as_str().to_owned(),
        })?;

    let mut acc = WalkAccumulator::default();
    walk_ast(tree.root_node(), language, source, 0, &mut acc);

    let total_lines = u32::try_from(source.lines().count()).unwrap_or(u32::MAX);
    let approximate_cyclomatic = acc.branch_count.saturating_add(1);
    let short_function_ratio = if acc.function_count == 0 {
        0.0
    } else {
        f64::from(acc.short_function_count) / f64::from(acc.function_count)
    };

    Ok(FileStructuralMetrics {
        rel_path: rel_path.clone(),
        language,
        total_lines,
        function_count: acc.function_count,
        max_function_lines: acc.max_function_lines,
        max_nesting_depth: acc.max_nesting_depth,
        approximate_cyclomatic,
        short_function_count: acc.short_function_count,
        short_function_ratio,
        marker_counts: scan_debt_markers(source),
    })
}

fn signed_delta(after: u32, before: u32) -> i32 {
    let diff = i64::from(after) - i64::from(before);
    i32::try_from(diff).unwrap_or(if diff.is_positive() {
        i32::MAX
    } else {
        i32::MIN
    })
}

/// Computes the exact structural diff delta between a baseline snapshot and updated file metrics.
#[must_use]
pub fn compute_structural_delta(
    before: Option<&FileStructuralMetrics>,
    after: &FileStructuralMetrics,
) -> StructuralMetricsDelta {
    let (prev_lines, prev_max_fn, prev_nesting, prev_cyclo, prev_markers) = match before {
        Some(prev) => (
            prev.total_lines,
            prev.max_function_lines,
            prev.max_nesting_depth,
            prev.approximate_cyclomatic,
            prev.marker_counts.total(),
        ),
        None => (0, 0, 0, 1, 0),
    };

    StructuralMetricsDelta {
        total_lines_delta: signed_delta(after.total_lines, prev_lines),
        max_function_lines_delta: signed_delta(after.max_function_lines, prev_max_fn),
        max_nesting_delta: signed_delta(after.max_nesting_depth, prev_nesting),
        cyclomatic_delta: signed_delta(after.approximate_cyclomatic, prev_cyclo),
        todo_hack_demo_delta: signed_delta(after.marker_counts.total(), prev_markers),
        current_short_function_ratio: after.short_function_ratio,
    }
}
