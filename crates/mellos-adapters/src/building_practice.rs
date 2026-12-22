use std::fs;
use std::path::{Path, PathBuf};

/// What the units that build software work with, whichever agent runs them: the reference
/// cases of Mellos Coding and the map server of Mellos Mapping. The installer puts them in one
/// folder beside the programs. They are not installed into the person's own agents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildingPractice {
    case_files: Vec<PathBuf>,
    map_server: PathBuf,
}

impl BuildingPractice {
    /// `None` when the folder is not there, as beside programs run from the build directory.
    pub fn beside(program: &Path) -> std::io::Result<Option<Self>> {
        let folder = program.with_file_name("practice");
        if !folder.is_dir() {
            return Ok(None);
        }
        let mut case_files = fs::read_dir(folder.join("coding"))?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()?;
        case_files.sort();
        Ok(Some(Self {
            case_files,
            map_server: folder.join("mapping").join("dist").join("server.mjs"),
        }))
    }

    #[must_use]
    pub fn case_files(&self) -> &[PathBuf] {
        &self.case_files
    }

    #[must_use]
    pub fn map_server(&self) -> &Path {
        &self.map_server
    }
}
