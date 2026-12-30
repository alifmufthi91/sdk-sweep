//! What a folder holds right now. Compared between the review and the removal.
use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    pub files: u64,
    pub bytes: u64,
    pub links: u64,
    /// The last time anything in it was changed.
    pub changed: SystemTime,
    pub unreadable: u64,
    /// Files that exist only online, where deleting them would delete them too.
    pub online: u64,
    pub disk_image: Option<PathBuf>,
}

/// Names directly inside a folder, in lower case.
pub fn entries(folder: &Path) -> io::Result<Vec<String>> {
    fs::read_dir(folder)?
        .map(|e| Ok(e?.file_name().to_string_lossy().to_lowercase()))
        .collect()
}

/// A program or library below `folder` that is loaded right now. Windows lets a folder be
/// moved while its programs run, but refuses to open their files for writing.
pub fn loaded(folder: &Path) -> Option<PathBuf> {
    const CODE: [&str; 9] = ["exe", "dll", "node", "pyd", "ocx", "com", "scr", "sys", "cpl"];
    const SHARING_VIOLATION: i32 = 32;
    let mut open = vec![folder.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_dir() {
                open.push(path);
            } else if kind.is_file()
                && path.extension().is_some_and(|x| CODE.iter().any(|c| x.eq_ignore_ascii_case(c)))
            {
                // Opening alone changes nothing. A virus scanner may hold it for a moment.
                let busy = || {
                    fs::OpenOptions::new().write(true).open(&path).is_err_and(|e| {
                        e.raw_os_error() == Some(SHARING_VIOLATION)
                    })
                };
                let wait = std::time::Duration::from_millis(150);
                if busy() && (0..4).all(|_| {
                    std::thread::sleep(wait);
                    busy()
                }) {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Reads everything below `folder` without following links. `None` if cancelled.
pub fn read(folder: &Path, cancel: &AtomicBool) -> Option<io::Result<Facts>> {
    const ONLINE: u32 = 0x0040_0000 | 0x0004_0000 | 0x1000;
    let mut facts = Facts {
        files: 0,
        bytes: 0,
        links: 0,
        changed: SystemTime::UNIX_EPOCH,
        unreadable: 0,
        online: 0,
        disk_image: None,
    };
    let own = match fs::symlink_metadata(folder) {
        Ok(own) => own,
        Err(e) => return Some(Err(e)),
    };
    facts.changed = own.modified().unwrap_or(facts.changed);
    let mut open = vec![folder.to_path_buf()];
    while let Some(folder) = open.pop() {
        if cancel.load(Relaxed) {
            return None;
        }
        let Ok(list) = fs::read_dir(&folder) else {
            facts.unreadable += 1;
            continue;
        };
        for entry in list {
            let Ok((kind, info, path)) =
                entry.and_then(|e| Ok((e.file_type()?, e.metadata()?, e.path())))
            else {
                facts.unreadable += 1;
                continue;
            };
            if let Ok(time) = info.modified() {
                facts.changed = facts.changed.max(time);
            }
            // True for junctions as well.
            if kind.is_symlink() {
                facts.links += 1;
            } else if kind.is_dir() {
                open.push(path);
            } else {
                facts.files += 1;
                facts.bytes += info.len();
                facts.online += u64::from(info.file_attributes() & ONLINE != 0);
                let image = path.extension().is_some_and(|x| {
                    ["vhdx", "vhd", "vmdk", "vdi"].iter().any(|d| x.eq_ignore_ascii_case(d))
                });
                if image {
                    facts.disk_image = Some(path);
                }
            }
        }
    }
    Some(Ok(facts))
}
