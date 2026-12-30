//! Keeps the last scan on disk, so the next start can show it at once and
//! report what changed since.
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fs, io};

use serde::{Deserialize, Serialize};
use sweep_scan::Report;

use crate::projects::Worked;

const FORMAT: u32 = 3;

#[derive(Serialize, Deserialize)]
pub struct Saved {
    format: u32,
    pub scanned: SystemTime,
    pub report: Report,
    pub worked: Worked,
}

/// `%LOCALAPPDATA%\Sweep`, unless SWEEP_DATA names another folder.
pub fn folder() -> Option<PathBuf> {
    std::env::var_os("SWEEP_DATA").map(PathBuf::from).or_else(|| {
        std::env::var_os("LOCALAPPDATA").map(|dir| Path::new(&dir).join("Sweep"))
    })
}

/// Free and total bytes of the drive a folder is on.
pub fn space(folder: &Path) -> Option<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: `path` ends in 0, and one number is written to each address given.
    let read = unsafe {
        GetDiskFreeSpaceExW(path.as_ptr(), std::ptr::null_mut(), &mut total, &mut free)
    };
    (read != 0 && total > 0).then_some((free, total))
}

/// `None` if there is no saved scan or it can't be used. A new scan replaces it then.
pub fn load(folder: &Path) -> Option<Saved> {
    let text = match fs::read_to_string(folder.join("last-scan.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::warn!("could not read the last scan: {e}");
            return None;
        }
    };
    match serde_json::from_str::<Saved>(&text) {
        Ok(saved) if saved.format == FORMAT => Some(saved),
        Ok(_) => None,
        Err(e) => {
            log::warn!("the last scan is not readable: {e}");
            None
        }
    }
}

pub fn save(folder: &Path, scanned: SystemTime, report: &Report, worked: &Worked) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let saved = Saved { format: FORMAT, scanned, report: report.clone(), worked: worked.clone() };
    // Written next to the old file and then swapped in, so a crash can't leave half a file.
    let new = folder.join("last-scan.new");
    fs::write(&new, serde_json::to_string(&saved)?)?;
    fs::rename(new, folder.join("last-scan.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_scan_comes_back_and_damage_is_ignored() {
        let dir = std::env::temp_dir().join(format!("sweep-store-{}", std::process::id()));
        assert!(load(&dir).is_none());
        let report = Report {
            items: Vec::new(),
            roots: vec![r"C:\ディープ".into()],
            folders: 3,
            files: 2,
            unreadable: 1,
            unread: Vec::new(),
            took: std::time::Duration::from_millis(1500),
            shared: Vec::new(),
        };
        let now = SystemTime::now();
        let worked = Worked::from([(r"C:\a".into(), now)]);
        save(&dir, now, &report, &worked).unwrap();
        save(&dir, now, &report, &worked).unwrap();
        let back = load(&dir).unwrap();
        assert_eq!((back.scanned, back.report.roots), (now, report.roots));
        assert_eq!((back.report.took, back.worked), (report.took, worked));
        fs::write(dir.join("last-scan.json"), "{ half").unwrap();
        assert!(load(&dir).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }
}
