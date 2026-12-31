//! What the user decided about scanning, projects, the lists and cleaning.
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::{Deserialize, Serialize};
use sweep_scan::{fixed_drives, is_within};

use crate::data::Grouping;

const FILE: &str = "settings.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Startup {
    Always,
    /// If the last scan is older than a day.
    #[default]
    Daily,
    Ask,
}

/// A missing or unknown value counts as the default, so files of other versions work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Drives that are not scanned.
    pub off_drives: Vec<PathBuf>,
    /// Folders that are never looked into or cleaned.
    pub skip: Vec<PathBuf>,
    pub startup: Startup,
    /// Folders that hold projects.
    pub projects: Vec<PathBuf>,
    /// Also finds projects by the names of folders and by their files.
    pub guess_projects: bool,
    pub idle_months: u32,
    pub view: Grouping,
    /// Items below this many MB are hidden in lists.
    pub small_mb: u64,
    pub caches_to_bin: bool,
    // What "Free up space" may suggest.
    pub suggest_caches: bool,
    pub suggest_builds: bool,
    pub suggest_idle: bool,
    /// Asks GitHub for a new version once a day.
    pub check_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            off_drives: Vec::new(),
            skip: Vec::new(),
            startup: Startup::Daily,
            projects: Vec::new(),
            guess_projects: true,
            idle_months: 6,
            view: Grouping::Category,
            small_mb: 0,
            caches_to_bin: false,
            suggest_caches: true,
            suggest_builds: true,
            suggest_idle: true,
            check_updates: true,
        }
    }
}

impl Settings {
    /// `Err` with the reason if the file is there but can't be used.
    pub fn load(folder: &Path) -> Result<Self, String> {
        match fs::read_to_string(folder.join(FILE)) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| e.to_string()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn save(&self, folder: &Path) -> io::Result<()> {
        fs::create_dir_all(folder)?;
        // Written next to the old file and then swapped in, so a crash can't leave half a file.
        let new = folder.join("settings.new");
        fs::write(&new, serde_json::to_string_pretty(self)?)?;
        fs::rename(new, folder.join(FILE))
    }

    /// Whether a place is on a drive that is off or in a folder to skip.
    pub fn leaves_out(&self, path: &Path) -> bool {
        let off = self.off_drives.iter().filter(|p| is_within(path, p)).max_by_key(|p| p.as_os_str().len());
        // A drive that is on can be below one that is off.
        let off = off.is_some_and(|off| {
            let on = fixed_drives().into_iter().filter(|d| !self.off_drives.contains(d));
            !on.into_iter().any(|on| is_within(path, &on) && is_within(&on, off))
        });
        off || self.skip.iter().any(|p| is_within(path, p))
    }

    /// Items that are smaller are hidden in lists and never chosen or suggested.
    pub fn least(&self) -> u64 {
        self.small_mb * 1024 * 1024
    }
}

/// Adds a folder unless it is there already. Drops folders inside it, which it covers.
pub fn add_folder(list: &mut Vec<PathBuf>, folder: PathBuf) {
    if !list.iter().any(|p| is_within(&folder, p)) {
        list.retain(|p| !is_within(p, &folder));
        list.push(folder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_restart_and_other_versions() {
        let dir = std::env::temp_dir().join(format!("sweep-settings-{}", std::process::id()));
        assert_eq!(Settings::load(&dir), Ok(Settings::default()));
        let own = Settings {
            off_drives: vec![r"E:\".into()],
            skip: vec![r"D:\Games".into()],
            startup: Startup::Ask,
            view: Grouping::Cleanup,
            caches_to_bin: true,
            ..Settings::default()
        };
        own.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), Ok(own.clone()));
        // Version 1 kept other settings under the same name.
        fs::write(dir.join(FILE), r#"{"theme":"Dark","strength":90,"solid":true,"animations":true}"#).unwrap();
        assert_eq!(Settings::load(&dir), Ok(Settings::default()));
        fs::write(dir.join(FILE), "{").unwrap();
        assert!(Settings::load(&dir).is_err());
        fs::remove_dir_all(&dir).unwrap();
        #[cfg(windows)]
        assert!(own.leaves_out(Path::new(r"e:\x")) && own.leaves_out(Path::new(r"D:\games")));
        assert!(!own.leaves_out(Path::new(r"D:\Games2")));
    }

    #[cfg(windows)]
    #[test]
    fn folders_are_listed_once() {
        let mut list = vec![PathBuf::from(r"D:\a\b"), r"D:\c".into()];
        add_folder(&mut list, r"D:\C\x".into());
        assert_eq!(list.len(), 2);
        add_folder(&mut list, r"D:\a".into());
        assert_eq!(list, [PathBuf::from(r"D:\c"), r"D:\a".into()]);
    }
}
