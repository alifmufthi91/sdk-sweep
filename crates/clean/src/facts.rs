//! What a folder holds right now. Compared between the review and the removal.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::SystemTime;

use crate::platform::{Os, Platform};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    pub files: u64,
    pub bytes: u64,
    pub links: u64,
    /// The last time anything in it was changed.
    pub changed: SystemTime,
    pub unreadable: u64,
    /// Files and folders that exist only online, where deleting them would delete them too.
    pub online: u64,
    pub disk_image: Option<PathBuf>,
}

/// Names directly inside a folder, in lower case.
pub fn entries(folder: &Path) -> io::Result<Vec<String>> {
    fs::read_dir(folder)?
        .map(|e| Ok(e?.file_name().to_string_lossy().to_lowercase()))
        .collect()
}

#[cfg(unix)]
fn runs(file: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(file).is_ok_and(|info| info.is_file() && info.mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn runs(_: &Path) -> bool {
    false
}

/// Programs and installers someone may want to keep from a Rust build folder: those of
/// release builds and of packaging tools. Debug builds are made again all the time.
pub fn finished_programs(target: &Path) -> Vec<String> {
    const PACKAGES: [&str; 4] = ["bundle", "dist", "wix", "installer"];
    let folders = |p: &Path| -> Vec<PathBuf> {
        let list = fs::read_dir(p).into_iter().flatten().flatten();
        // False for links, so they are not followed.
        list.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
    };
    let named = |p: &Path, names: &[&str]| {
        p.file_name().is_some_and(|n| names.iter().any(|x| n.eq_ignore_ascii_case(x)))
    };
    let mut found = Vec::new();
    let mut collect = |folder: &Path, kinds: &[&str]| {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let fits = match path.extension() {
                Some(x) => kinds.iter().any(|k| x.eq_ignore_ascii_case(k)),
                // Programs have no extension there.
                None => !cfg!(windows) && kinds.contains(&"exe") && runs(&path),
            };
            if fits && entry.file_type().is_ok_and(|t| t.is_file()) {
                found.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
    };
    // target/release, or target/<platform>/release.
    let top = folders(target);
    let below: Vec<PathBuf> = top.iter().flat_map(|p| folders(p)).collect();
    let mut packages: Vec<PathBuf> = Vec::new();
    for folder in top.iter().chain(&below) {
        if folder.join(".fingerprint").is_dir() && !named(folder, &["debug"]) {
            collect(folder, &["exe"]);
        }
        if named(folder, &PACKAGES) {
            packages.push(folder.clone());
        } else if below.contains(folder) {
            packages.extend(folders(folder).into_iter().filter(|p| named(p, &PACKAGES)));
        }
    }
    while let Some(folder) = packages.pop() {
        collect(&folder, &["exe", "msi", "msix", "appx", "dmg", "pkg"]);
        packages.extend(folders(&folder));
    }
    found.sort();
    found.dedup();
    found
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
            } else if kind.is_dir() && sweep_scan::cloud_only(&info) {
                // Looking into it would download it.
                facts.online += 1;
            } else if kind.is_dir() {
                open.push(path);
            } else {
                facts.files += 1;
                facts.bytes += info.len();
                facts.online += u64::from(Os::is_online_only(&info));
                let image = path.extension().is_some_and(|x| {
                    ["vhdx", "vhd", "vmdk", "vdi", "sparseimage"].iter().any(|d| x.eq_ignore_ascii_case(d))
                });
                if image {
                    facts.disk_image = Some(path);
                }
            }
        }
    }
    Some(Ok(facts))
}
