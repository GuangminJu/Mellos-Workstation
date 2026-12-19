use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The extensions Windows treats as programs when `PATHEXT` is not set.
pub const DEFAULT_PROGRAM_EXTENSIONS: &str = ".COM;.EXE;.BAT;.CMD";

/// Finds the file Windows would run for a bare program name such as `codex`: the first
/// `<directory>/<name><extension>` over the search path, extensions in their given order.
///
/// A file with the bare name itself is not a program on Windows. npm installs one next to
/// `<name>.cmd` (a shell script for Unix shells), and starting it fails with error 193.
///
/// A name that already carries a directory or an extension is returned as it is.
#[must_use]
pub fn find_program(program: &str, search_path: &OsStr, extensions: &str) -> Option<PathBuf> {
    let given = Path::new(program);
    if given.components().count() > 1 || given.extension().is_some() {
        return Some(given.to_path_buf());
    }
    std::env::split_paths(search_path)
        .flat_map(|directory| {
            extensions
                .split(';')
                .filter(|extension| !extension.is_empty())
                .map(move |extension| directory.join(format!("{program}{extension}")))
        })
        .find(|candidate| candidate.is_file())
}
