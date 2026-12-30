//! Folders the user marked as Keep.
use std::path::{Path, PathBuf};
use std::{fs, io};

use sweep_scan::is_within;

/// The list and the file it is stored in.
#[derive(Clone, Debug, Default)]
pub struct Keeps {
    paths: Vec<PathBuf>,
    file: Option<PathBuf>,
}

impl Keeps {
    /// A list that isn't stored.
    pub fn new(paths: Vec<PathBuf>) -> Self {
        Self { paths, file: None }
    }

    /// Fails if the file exists but can't be used. Don't clean anything then, because
    /// nobody knows what should have been kept.
    pub fn load(file: PathBuf) -> io::Result<Self> {
        let paths = match fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok(Self { paths, file: Some(file) })
    }

    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.paths.iter().any(|p| is_within(path, p) && is_within(p, path))
    }

    /// Whether removing `path` would remove something kept.
    pub fn protects(&self, path: &Path) -> bool {
        self.paths.iter().any(|p| is_within(path, p) || is_within(p, path))
    }

    /// Marks or unmarks a folder. If it can't be stored, the list stays as it was.
    pub fn set(&mut self, path: &Path, keep: bool) -> io::Result<()> {
        let mut paths = self.paths.clone();
        paths.retain(|p| !(is_within(path, p) && is_within(p, path)));
        if keep {
            paths.push(path.to_path_buf());
        }
        if let Some(file) = &self.file {
            if let Some(folder) = file.parent() {
                fs::create_dir_all(folder)?;
            }
            let new = file.with_extension("new");
            fs::write(&new, serde_json::to_string_pretty(&paths)?)?;
            fs::rename(new, file)?;
        }
        self.paths = paths;
        Ok(())
    }
}
