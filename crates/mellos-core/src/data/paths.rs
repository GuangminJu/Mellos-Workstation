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
    #[error("path segment '{segment}' ends with '.' or a space, which Windows strips")]
    TrailingDotOrSpace { segment: String },
    #[error("path segment '{segment}' is a Windows device name")]
    DeviceName { segment: String },
    #[error("path contains forbidden character '{ch}'")]
    ForbiddenChar { ch: char },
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

fn check_forbidden_path_chars(segment: &str) -> Result<(), PathError> {
    match segment
        .chars()
        .find(|ch| matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        Some(ch) => Err(PathError::ForbiddenChar { ch }),
        None => Ok(()),
    }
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
            check_forbidden_path_chars(seg)?;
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

fn parse_dir_segments(raw: &str) -> Result<Vec<String>, PathError> {
    check_no_control_or_null(raw)?;
    let replaced = raw.trim().replace('\\', "/");
    if replaced.starts_with('/') || is_windows_drive_prefix(&replaced) {
        return Err(PathError::AbsoluteNotAllowed);
    }

    let mut segments = Vec::new();
    for seg in replaced.split('/') {
        if seg.is_empty() {
            continue;
        }
        if seg == ".." {
            return Err(PathError::ParentTraversal);
        }
        if seg == "." {
            if segments.is_empty() {
                continue;
            }
            return Err(PathError::DotSegmentNotAllowed);
        }
        if is_reserved_control_segment(seg) {
            return Err(PathError::ReservedControlDir {
                segment: seg.to_owned(),
            });
        }
        check_segment_names_itself(seg)?;
        check_forbidden_path_chars(seg)?;
        segments.push(seg.to_owned());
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
        let segments = parse_dir_segments(raw)?;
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
