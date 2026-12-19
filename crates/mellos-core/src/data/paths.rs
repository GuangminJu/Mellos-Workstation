use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PathError {
    #[error("path cannot be empty")]
    Empty,
    #[error("repository root must be an absolute path")]
    NotAbsolute,
    #[error("relative path cannot be absolute")]
    AbsoluteNotAllowed,
    #[error("path contains a null byte")]
    ContainsNullByte,
    #[error("path contains a control character")]
    ContainsControlChar,
    #[error("path contains forbidden parent traversal '..'")]
    ParentTraversal,
    #[error("path contains unnormalized '.' segment")]
    DotSegmentNotAllowed,
    #[error("path accesses reserved control directory '{segment}'")]
    ReservedControlDir { segment: String },
    #[error("file path cannot end with a directory separator")]
    TrailingSlashOnFile,
    #[error("file path cannot refer to the repository root")]
    RootNotAllowedForFile,
    #[error("path segment '{segment}' ends with '.' or a space, which Windows strips")]
    TrailingDotOrSpace { segment: String },
    #[error("path segment '{segment}' is a Windows device name")]
    DeviceName { segment: String },
    #[error("path contains forbidden character '{ch}'")]
    ForbiddenChar { ch: char },
    #[error("directory segment cannot contain path separators")]
    SeparatorInSegment,
    #[error("invalid glob pattern: {reason}")]
    InvalidGlobSyntax { reason: &'static str },
}

fn check_no_control_or_null(raw: &str) -> Result<(), PathError> {
    for ch in raw.chars() {
        if ch == '\0' {
            return Err(PathError::ContainsNullByte);
        }
        if ch.is_control() {
            return Err(PathError::ContainsControlChar);
        }
    }
    Ok(())
}

fn is_windows_drive_prefix(normalized: &str) -> bool {
    let bytes = normalized.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_reserved_control_segment(segment: &str) -> bool {
    segment.eq_ignore_ascii_case(".git") || segment.eq_ignore_ascii_case(".mellos")
}

const WIN32_DEVICE_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Win32 strips trailing dots and spaces from a path component and maps device names to
/// devices whatever their extension, so such a segment names something other than itself.
fn check_segment_names_itself(segment: &str) -> Result<(), PathError> {
    if segment.ends_with('.') || segment.ends_with(' ') {
        return Err(PathError::TrailingDotOrSpace {
            segment: segment.to_owned(),
        });
    }
    let stem = segment.split('.').next().unwrap_or(segment);
    if WIN32_DEVICE_NAMES
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
    {
        return Err(PathError::DeviceName {
            segment: segment.to_owned(),
        });
    }
    Ok(())
}

fn check_forbidden_path_chars(segment: &str, allow_glob_chars: bool) -> Result<(), PathError> {
    for ch in segment.chars() {
        let forbidden = match ch {
            '<' | '>' | ':' | '"' | '|' => true,
            '?' | '*' => !allow_glob_chars,
            _ => false,
        };
        if forbidden {
            return Err(PathError::ForbiddenChar { ch });
        }
    }
    Ok(())
}

/// Normalized absolute repository root path using forward slashes (`/`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct RepoRoot(String);

impl RepoRoot {
    pub fn parse(raw: &str) -> Result<Self, PathError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(PathError::Empty);
        }
        check_no_control_or_null(trimmed)?;

        let replaced = trimmed.replace('\\', "/");

        let (prefix, rest) = if let Some(after_unc) = replaced.strip_prefix("//") {
            let mut parts = after_unc.splitn(3, '/');
            let server = parts.next().unwrap_or("");
            let share = parts.next().unwrap_or("");
            if server.is_empty() || share.is_empty() {
                return Err(PathError::NotAbsolute);
            }
            let tail = parts.next().unwrap_or("");
            (format!("//{server}/{share}"), tail)
        } else if is_windows_drive_prefix(&replaced) {
            let bytes = replaced.as_bytes();
            if bytes.len() < 3 || bytes[2] != b'/' {
                return Err(PathError::NotAbsolute);
            }
            let drive = (bytes[0] as char).to_ascii_uppercase();
            (format!("{drive}:"), &replaced[3..])
        } else if let Some(after_slash) = replaced.strip_prefix('/') {
            (String::new(), after_slash)
        } else {
            return Err(PathError::NotAbsolute);
        };

        let mut segments = Vec::new();
        for seg in rest.split('/') {
            if seg.is_empty() {
                continue;
            }
            if seg == ".." {
                return Err(PathError::ParentTraversal);
            }
            if seg == "." {
                return Err(PathError::DotSegmentNotAllowed);
            }
            check_forbidden_path_chars(seg, false)?;
            segments.push(seg);
        }

        let normalized = if prefix.is_empty() {
            if segments.is_empty() {
                "/".to_owned()
            } else {
                format!("/{}", segments.join("/"))
            }
        } else if segments.is_empty() {
            if prefix.ends_with(':') {
                format!("{prefix}/")
            } else {
                prefix
            }
        } else {
            format!("{prefix}/{}", segments.join("/"))
        };

        Ok(Self(normalized))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for RepoRoot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Validated single directory name (no separators, no traversal, not `.git` or `.mellos`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct DirSegment(String);

impl DirSegment {
    pub fn parse(raw: &str) -> Result<Self, PathError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(PathError::Empty);
        }
        check_no_control_or_null(trimmed)?;
        if trimmed.contains('/') || trimmed.contains('\\') {
            return Err(PathError::SeparatorInSegment);
        }
        if trimmed == ".." {
            return Err(PathError::ParentTraversal);
        }
        if trimmed == "." {
            return Err(PathError::DotSegmentNotAllowed);
        }
        if is_reserved_control_segment(trimmed) {
            return Err(PathError::ReservedControlDir {
                segment: trimmed.to_owned(),
            });
        }
        check_segment_names_itself(trimmed)?;
        check_forbidden_path_chars(trimmed, false)?;
        Ok(Self(trimmed.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for DirSegment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn parse_relative_segments(
    raw: &str,
    allow_root: bool,
    allow_trailing_slash: bool,
    allow_glob_chars: bool,
) -> Result<Vec<String>, PathError> {
    check_no_control_or_null(raw)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return if allow_root {
            Ok(Vec::new())
        } else {
            Err(PathError::Empty)
        };
    }

    let replaced = trimmed.replace('\\', "/");

    if replaced.starts_with('/') || is_windows_drive_prefix(&replaced) {
        return Err(PathError::AbsoluteNotAllowed);
    }

    if !allow_trailing_slash && replaced.ends_with('/') {
        return Err(PathError::TrailingSlashOnFile);
    }

    let mut stripped = replaced.as_str();
    while let Some(next) = stripped.strip_prefix("./") {
        stripped = next;
    }

    if stripped.is_empty() || stripped == "." {
        return if allow_root {
            Ok(Vec::new())
        } else {
            Err(PathError::RootNotAllowedForFile)
        };
    }

    let mut segments = Vec::new();
    for seg in stripped.split('/') {
        if seg.is_empty() {
            continue;
        }
        if seg == ".." {
            return Err(PathError::ParentTraversal);
        }
        if seg == "." {
            return Err(PathError::DotSegmentNotAllowed);
        }
        if is_reserved_control_segment(seg) {
            return Err(PathError::ReservedControlDir {
                segment: seg.to_owned(),
            });
        }
        check_segment_names_itself(seg)?;
        check_forbidden_path_chars(seg, allow_glob_chars)?;
        segments.push(seg.to_owned());
    }

    if segments.is_empty() && !allow_root {
        return Err(PathError::RootNotAllowedForFile);
    }

    Ok(segments)
}

/// Normalized repository-relative directory path (`""` represents the repository root).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct RelDirPath(String);

impl RelDirPath {
    #[must_use]
    pub const fn root() -> Self {
        Self(String::new())
    }

    pub fn parse(raw: &str) -> Result<Self, PathError> {
        let segments = parse_relative_segments(raw, true, true, false)?;
        Ok(Self(segments.join("/")))
    }

    #[must_use]
    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/').filter(|s| !s.is_empty())
    }

    #[must_use]
    pub fn depth(&self) -> usize {
        self.segments().count()
    }

    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        if self.0.is_empty() {
            return None;
        }
        match self.0.rfind('/') {
            Some(idx) => Some(Self(self.0[..idx].to_owned())),
            None => Some(Self::root()),
        }
    }

    /// Returns all strict ancestors from direct parent up to repository root.
    #[must_use]
    pub fn ancestors_to_root(&self) -> Vec<Self> {
        let mut out = Vec::new();
        let mut cursor = self.parent();
        while let Some(dir) = cursor {
            cursor = dir.parent();
            out.push(dir);
        }
        out
    }

    #[must_use]
    pub fn is_ancestor_of(&self, other: &Self) -> bool {
        if self.0 == other.0 {
            return false;
        }
        if self.0.is_empty() {
            return !other.0.is_empty();
        }
        other
            .0
            .strip_prefix(&self.0)
            .is_some_and(|rest| rest.starts_with('/'))
    }

    #[must_use]
    pub fn is_same_or_ancestor_of(&self, other: &Self) -> bool {
        self == other || self.is_ancestor_of(other)
    }

    #[must_use]
    pub fn contains_file(&self, file: &RelFilePath) -> bool {
        let file_parent = file.parent_dir();
        self.is_same_or_ancestor_of(&file_parent)
    }

    #[must_use]
    pub fn join_segment(&self, segment: &DirSegment) -> Self {
        if self.0.is_empty() {
            Self(segment.0.clone())
        } else {
            Self(format!("{}/{}", self.0, segment.0))
        }
    }

    #[must_use]
    pub fn strip_prefix_dir(&self, ancestor: &Self) -> Option<Self> {
        if ancestor.is_root() {
            return Some(self.clone());
        }
        if self == ancestor {
            return Some(Self::root());
        }
        self.0
            .strip_prefix(&ancestor.0)
            .and_then(|rest| rest.strip_prefix('/'))
            .map(|rest| Self(rest.to_owned()))
    }

    #[must_use]
    pub fn relative_file(&self, file: &RelFilePath) -> Option<RelFilePath> {
        if self.is_root() {
            return Some(file.clone());
        }
        file.0
            .strip_prefix(&self.0)
            .and_then(|rest| rest.strip_prefix('/'))
            .map(|rest| RelFilePath(rest.to_owned()))
    }
}

impl std::fmt::Display for RelDirPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.is_empty() {
            f.write_str(".")
        } else {
            f.write_str(&self.0)
        }
    }
}

/// Normalized repository-relative file path using `/`, guaranteed non-root and free of escapes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct RelFilePath(String);

impl RelFilePath {
    pub fn parse(raw: &str) -> Result<Self, PathError> {
        let segments = parse_relative_segments(raw, false, false, false)?;
        Ok(Self(segments.join("/")))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn parent_dir(&self) -> RelDirPath {
        match self.0.rfind('/') {
            Some(idx) => RelDirPath(self.0[..idx].to_owned()),
            None => RelDirPath::root(),
        }
    }

    #[must_use]
    pub fn file_name(&self) -> &str {
        match self.0.rfind('/') {
            Some(idx) => &self.0[idx + 1..],
            None => &self.0,
        }
    }

    #[must_use]
    pub fn extension(&self) -> Option<&str> {
        let name = self.file_name();
        let dot = name.rfind('.')?;
        if dot == 0 || dot + 1 >= name.len() {
            return None;
        }
        Some(&name[dot + 1..])
    }

    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }
}

impl std::fmt::Display for RelFilePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Validated relative glob pattern supporting `*`, `**`, `?`, and `[...]` character classes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct RelGlob(String);

impl RelGlob {
    pub fn parse(raw: &str) -> Result<Self, PathError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(PathError::Empty);
        }
        let replaced = trimmed.replace('\\', "/");
        if replaced.ends_with('/') {
            return Err(PathError::InvalidGlobSyntax {
                reason: "glob cannot end with '/'",
            });
        }
        let segments = parse_relative_segments(trimmed, false, false, true)?;
        for seg in &segments {
            validate_glob_segment(seg)?;
        }
        Ok(Self(segments.join("/")))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn matches_file(&self, file: &RelFilePath) -> bool {
        let glob_segs: Vec<&str> = self.0.split('/').collect();
        let file_segs: Vec<&str> = file.segments().collect();
        match_segments(&glob_segs, &file_segs, false)
    }

    #[must_use]
    pub fn matches_under_dir(&self, base_dir: &RelDirPath, file: &RelFilePath) -> bool {
        let Some(rel_file) = base_dir.relative_file(file) else {
            return false;
        };
        self.matches_file(&rel_file)
    }

    /// Returns true if this glob (anchored at `base_dir`) can match any file path strictly inside
    /// `child_dir`. Matching uses ASCII case-insensitive directory checks to guard Windows paths.
    #[must_use]
    pub fn could_match_inside_dir(&self, base_dir: &RelDirPath, child_dir: &RelDirPath) -> bool {
        if !base_dir.is_ancestor_of(child_dir) {
            return false;
        }
        let Some(rel_child) = child_dir.strip_prefix_dir(base_dir) else {
            return false;
        };
        let child_segs: Vec<&str> = rel_child.segments().collect();
        if child_segs.is_empty() {
            return false;
        }
        let pat_segs: Vec<&str> = self.0.split('/').collect();
        let m = pat_segs.len();
        let n = child_segs.len();

        // reachable[p][c] means pat_segs[..p] can match child_segs[..c].
        let mut reachable = vec![vec![false; n + 1]; m + 1];
        reachable[0][0] = true;

        for p in 0..m {
            for c in 0..=n {
                if !reachable[p][c] {
                    continue;
                }
                if pat_segs[p] == "**" {
                    // `**` matches 0 segments.
                    reachable[p + 1][c] = true;
                    // `**` matches 1 segment and stays on `**`.
                    if c < n {
                        reachable[p][c + 1] = true;
                    }
                } else if c < n && match_single_segment(pat_segs[p], child_segs[c], true) {
                    reachable[p + 1][c + 1] = true;
                }
            }
        }

        // If any remaining pattern segment `p < m` is reachable at `c == n`, then the glob can
        // consume `child_segs` and still match at least one file segment inside `child_dir`.
        (0..m).any(|p| reachable[p][n])
    }
}

impl std::fmt::Display for RelGlob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn validate_glob_segment(seg: &str) -> Result<(), PathError> {
    if seg.contains("**") && seg != "**" {
        return Err(PathError::InvalidGlobSyntax {
            reason: "'**' must occupy a full path segment",
        });
    }
    let chars: Vec<char> = seg.chars().collect();
    let mut idx = 0;
    while idx < chars.len() {
        if chars[idx] == '[' {
            let start = idx + 1;
            let mut end = start;
            if end < chars.len() && (chars[end] == '!' || chars[end] == '^') {
                end += 1;
            }
            let content_start = end;
            while end < chars.len() && chars[end] != ']' {
                end += 1;
            }
            if end >= chars.len() {
                return Err(PathError::InvalidGlobSyntax {
                    reason: "unclosed '[' character class",
                });
            }
            if end == content_start {
                return Err(PathError::InvalidGlobSyntax {
                    reason: "empty '[]' character class",
                });
            }
            idx = end + 1;
        } else if chars[idx] == ']' {
            return Err(PathError::InvalidGlobSyntax {
                reason: "unmatched ']'",
            });
        } else {
            idx += 1;
        }
    }
    Ok(())
}

fn match_segments(pat: &[&str], path: &[&str], case_insensitive: bool) -> bool {
    let m = pat.len();
    let n = path.len();
    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[0][0] = true;

    for p in 0..m {
        for c in 0..=n {
            if !dp[p][c] {
                continue;
            }
            if pat[p] == "**" {
                dp[p + 1][c] = true;
                if c < n {
                    dp[p][c + 1] = true;
                }
            } else if c < n && match_single_segment(pat[p], path[c], case_insensitive) {
                dp[p + 1][c + 1] = true;
            }
        }
    }

    dp[m][n]
}

fn eq_char(a: char, b: char, case_insensitive: bool) -> bool {
    if case_insensitive {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

fn match_single_segment(pattern: &str, text: &str, case_insensitive: bool) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    match_chars(&p, &t, case_insensitive)
}

fn match_chars(pat: &[char], text: &[char], case_insensitive: bool) -> bool {
    let mut pat_idx = 0;
    let mut txt_idx = 0;
    let mut saved_star_pat: Option<usize> = None;
    let mut saved_star_txt = 0;

    while txt_idx < text.len() {
        if pat_idx < pat.len() && pat[pat_idx] == '*' {
            saved_star_pat = Some(pat_idx);
            saved_star_txt = txt_idx;
            pat_idx += 1;
        } else if pat_idx < pat.len() && pat[pat_idx] == '?' {
            pat_idx += 1;
            txt_idx += 1;
        } else if pat_idx < pat.len() && pat[pat_idx] == '[' {
            let (matched, next_pat) =
                match_char_class(pat, pat_idx, text[txt_idx], case_insensitive);
            if matched {
                pat_idx = next_pat;
                txt_idx += 1;
            } else if let Some(sp) = saved_star_pat {
                saved_star_txt += 1;
                txt_idx = saved_star_txt;
                pat_idx = sp + 1;
            } else {
                return false;
            }
        } else if pat_idx < pat.len() && eq_char(pat[pat_idx], text[txt_idx], case_insensitive) {
            pat_idx += 1;
            txt_idx += 1;
        } else if let Some(sp) = saved_star_pat {
            saved_star_txt += 1;
            txt_idx = saved_star_txt;
            pat_idx = sp + 1;
        } else {
            return false;
        }
    }

    while pat_idx < pat.len() && pat[pat_idx] == '*' {
        pat_idx += 1;
    }

    pat_idx == pat.len()
}

fn match_char_class(
    pat: &[char],
    open_idx: usize,
    ch: char,
    case_insensitive: bool,
) -> (bool, usize) {
    let mut idx = open_idx + 1;
    let negated = if idx < pat.len() && (pat[idx] == '!' || pat[idx] == '^') {
        idx += 1;
        true
    } else {
        false
    };

    let target = if case_insensitive {
        ch.to_ascii_lowercase()
    } else {
        ch
    };

    let mut found = false;
    while idx < pat.len() && pat[idx] != ']' {
        let start = if case_insensitive {
            pat[idx].to_ascii_lowercase()
        } else {
            pat[idx]
        };
        if idx + 2 < pat.len() && pat[idx + 1] == '-' && pat[idx + 2] != ']' {
            let end = if case_insensitive {
                pat[idx + 2].to_ascii_lowercase()
            } else {
                pat[idx + 2]
            };
            if start <= target && target <= end {
                found = true;
            }
            idx += 3;
        } else {
            if target == start {
                found = true;
            }
            idx += 1;
        }
    }

    let next_pi = if idx < pat.len() && pat[idx] == ']' {
        idx + 1
    } else {
        idx
    };

    (if negated { !found } else { found }, next_pi)
}
