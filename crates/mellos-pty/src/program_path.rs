use std::ffi::OsStr;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// The extensions Windows treats as programs when `PATHEXT` is not set.
pub const DEFAULT_PROGRAM_EXTENSIONS: &str = ".COM;.EXE;.BAT;.CMD";

/// Finds the file the OS would run for a bare program name on `search_path`.
///
/// When `extensions` is non-empty (Windows `PATHEXT` lookup), searches each directory on
/// `search_path` for `<name><extension>` in extension order using case-insensitive matching
/// and returns the actual on-disk path. A bare file without a matching extension is ignored
/// (for example, npm installs a Unix shell shim next to `<name>.cmd`).
///
/// When `extensions` is empty (POSIX lookup), searches each directory on `search_path` for
/// the bare `<name>` regular file (requiring at least one execute bit on Unix).
///
/// A name that already carries a directory component, or carries an extension when
/// `extensions` is non-empty, is returned as it is.
#[must_use]
pub fn find_program(program: &str, search_path: &OsStr, extensions: &str) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }

    let extensions: Vec<&str> = extensions
        .split(';')
        .filter(|extension| !extension.is_empty())
        .collect();

    let given = Path::new(program);
    if given.components().count() > 1 || (!extensions.is_empty() && given.extension().is_some()) {
        return Some(given.to_path_buf());
    }

    if search_path.is_empty() {
        return None;
    }

    if extensions.is_empty() {
        return std::env::split_paths(search_path)
            .map(|directory| directory.join(program))
            .find(|candidate| is_executable_file(candidate));
    }

    for directory in std::env::split_paths(search_path) {
        let Ok(read_dir) = std::fs::read_dir(&directory) else {
            continue;
        };
        let entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
        for extension in &extensions {
            let expected = format!("{program}{extension}");
            if let Some(matched) = entries.iter().find(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(&expected))
                    && entry.path().is_file()
            }) {
                return Some(matched.path());
            }
        }
    }

    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}
