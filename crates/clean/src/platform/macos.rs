//! Small questions for macOS, where things only ever go to the Trash. Uninstalling isn't
//! available there yet, so whatever only that needs is answered with nothing.
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sweep_scan::is_within;

use super::{Id, Platform};

#[cfg(target_os = "macos")]
#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {}

#[cfg(target_os = "macos")]
fn c_path(path: &Path) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    Ok(std::ffi::CString::new(path.as_os_str().as_bytes())?)
}

/// # Safety
/// The result belongs to the innermost autorelease pool.
#[cfg(target_os = "macos")]
unsafe fn file_url(path: &std::ffi::CStr) -> *mut objc::runtime::Object {
    use objc::runtime::{Object, YES};
    use objc::{class, msg_send, sel, sel_impl};
    let none: *mut Object = std::ptr::null_mut();
    // SAFETY: `path` ends in 0 and is copied.
    unsafe {
        msg_send![class!(NSURL), fileURLWithFileSystemRepresentation: path.as_ptr() isDirectory: YES relativeToURL: none]
    }
}

/// Asks macOS to move a folder to the Trash, the same way the Finder does. It fails on disks
/// that have none and never deletes instead. Returns where the folder is now.
#[cfg(target_os = "macos")]
fn trash(path: &Path) -> Result<PathBuf, String> {
    use objc::runtime::{BOOL, NO, Object};
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::{CStr, OsStr, c_char};
    use std::os::unix::ffi::OsStrExt;
    let from = c_path(path).map_err(|e| e.to_string())?;
    objc::rc::autoreleasepool(|| {
        // SAFETY: everything returned lives until the pool ends, and both texts are copied before.
        unsafe {
            let url = file_url(&from);
            let files: *mut Object = msg_send![class!(NSFileManager), defaultManager];
            let mut place: *mut Object = std::ptr::null_mut();
            let mut error: *mut Object = std::ptr::null_mut();
            let moved: BOOL =
                msg_send![files, trashItemAtURL: url resultingItemURL: &mut place error: &mut error];
            if moved == NO {
                let why: *mut Object = msg_send![error, localizedDescription];
                let why: *const c_char = msg_send![why, UTF8String];
                let why = if why.is_null() { "no reason given".into() } else { CStr::from_ptr(why).to_string_lossy() };
                return Err(format!("macOS could not move it to the Trash: {why}"));
            }
            let place: *const c_char = msg_send![place, fileSystemRepresentation];
            if place.is_null() {
                return Err("It is in the Trash, but macOS didn't say where".into());
            }
            Ok(PathBuf::from(OsStr::from_bytes(CStr::from_ptr(place).to_bytes())))
        }
    })
}

#[cfg(not(target_os = "macos"))]
fn trash(_: &Path) -> Result<PathBuf, String> {
    Err(crate::NOT_HERE.into())
}

/// The first program in the output of `lsof -Fcn` that uses something in `folder`.
fn user_of(list: &str, folder: &Path) -> Option<String> {
    let mut program = "";
    for line in list.lines() {
        match line.split_at_checked(1) {
            Some(("c", name)) => program = name,
            Some(("n", path)) if path.starts_with('/') && is_within(Path::new(path), folder) => {
                return Some(program.to_string());
            }
            _ => {}
        }
    }
    None
}

fn off_limits_from(path: &Path, home: &Path) -> Option<&'static str> {
    let same = |a: &Path, b: &Path| is_within(a, b) && is_within(b, a);
    if is_within(home, path) {
        return Some("It holds your personal folders.");
    }
    // An app is a folder here, and would break without a part of it.
    let app = |p: &Path| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("app"));
    if path.ancestors().any(app) {
        return Some("It is part of an app.");
    }
    if is_within(path, home) {
        let cloud = ["Library/Mobile Documents", "Library/CloudStorage"];
        if cloud.iter().any(|n| is_within(path, &home.join(n))) {
            return Some("It belongs to a cloud service, so it would go on your other devices too.");
        }
        let apps = ["Library/Containers", "Library/Group Containers", "Applications", ".Trash"];
        if apps.iter().any(|n| is_within(path, &home.join(n))) {
            return Some("It is in a folder that belongs to macOS or to installed apps.");
        }
        const SHARED: [&str; 18] = [
            "Desktop", "Documents", "Downloads", "Movies", "Music", "Pictures", "Public", "Library",
            "Library/Application Support", "Library/Caches", "Library/Developer", "Library/Developer/Xcode",
            "Library/Preferences", ".config", ".cache", ".local", ".local/share", ".ssh",
        ];
        if SHARED.iter().any(|n| is_within(&home.join(n), path)) {
            return Some("It holds files of many programs, or your personal files.");
        }
    } else if is_within(path, Path::new("/Volumes")) {
        if path.parent().is_some_and(|p| same(p, Path::new("/Volumes"))) {
            return Some("It is a whole disk.");
        }
    } else if !["/private/tmp", "/private/var/folders"].iter().any(|t| {
        // Below them, but not one of the folders that macOS made there for each user.
        is_within(path, Path::new(t)) && path.components().count() > if t.ends_with("tmp") { 3 } else { 7 }
    }) {
        return Some("It is outside your home folder, so it may belong to macOS or to installed software.");
    }
    let virtual_machines = ["com.docker.docker", "orbstack", ".orbstack", ".colima", ".lima", "podman"];
    let machine = |p: &std::ffi::OsStr| virtual_machines.iter().any(|v| p.eq_ignore_ascii_case(v));
    path.iter().any(machine).then_some("It belongs to containers or virtual machines and may hold data.")
}

/// macOS on Apple silicon and Intel.
pub struct MacOs;

impl Platform for MacOs {
    const CAN_CLEAN: bool = cfg!(target_os = "macos");
    const CAN_UNINSTALL: bool = false;
    const ONLY_BIN: bool = true;
    const BIN: &str = "Trash";
    const TO_BIN: &str = "To the Trash";
    const IN_BIN: &str = "In the Trash";
    const BIN_SHORT: &str = "Trash";
    /// They hold the versions of apps that were released, with what is needed to read crashes.
    const IRREPLACEABLE: &[&str] = &["Xcode archives"];
    const INSTALLED_PACKAGES: &[&str] =
        &["npm global packages", "Homebrew packages", "Homebrew apps", "vcpkg"];

    /// Checks afterwards that what is in the Trash is the folder that was meant.
    fn recycle(path: &Path) -> Result<PathBuf, String> {
        let before = Self::id(path).map_err(|e| format!("It can't be opened: {e}"))?;
        let place = trash(path)?;
        if std::fs::symlink_metadata(path).is_ok() {
            return Err("macOS did not move it to the Trash".into());
        }
        // macOS may not let the app look into the Trash. Then its word has to do.
        match Self::id(&place) {
            Ok(now) if now != before => Err(format!("Another folder was moved, to {}", place.display())),
            _ => Ok(place),
        }
    }

    fn still_in_bin(place: &Path, id: Option<u64>) -> bool {
        let in_bin = place.components().any(|c| c.as_os_str() == ".Trash" || c.as_os_str() == ".Trashes");
        let info = std::fs::symlink_metadata(place);
        in_bin && id.is_some() && info.is_ok_and(|info| info.is_dir() && Some(info.ino()) == id)
    }

    #[cfg(target_os = "macos")]
    fn put_back(place: &Path, to: &Path) -> io::Result<()> {
        let (from, to) = (c_path(place)?, c_path(to)?);
        // A plain rename would replace an empty folder.
        // SAFETY: both end in 0 and outlive the call.
        match unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }

    /// Only the user's own places are ever cleaned: their home folder, other disks and
    /// temporary folders.
    fn off_limits(path: &Path) -> Option<&'static str> {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute()) else {
            return Some("Your home folder isn't known.");
        };
        off_limits_from(path, &home)
    }

    fn in_use(folder: &Path) -> Option<String> {
        // Every open file, loaded library and current folder of this user's programs. `-b`
        // keeps it from waiting for disks that don't answer.
        let list = Command::new("/usr/sbin/lsof")
            .args(["-nPwb", "-Fcn"])
            // Otherwise it writes names with accents as numbers.
            .env("LC_ALL", "en_US.UTF-8")
            .stdin(Stdio::null())
            .output();
        // It also reports failure if it could not look at a single file.
        match list {
            Ok(list) if !list.stdout.is_empty() => user_of(&String::from_utf8_lossy(&list.stdout), folder)
                .map(|name| format!("It is in use by {name}. Close that first.")),
            _ => Some("macOS didn't say whether a program is using it.".into()),
        }
    }

    #[cfg(target_os = "macos")]
    fn is_synced(folder: &Path) -> bool {
        use objc::runtime::{BOOL, NO, Object};
        use objc::{class, msg_send, sel, sel_impl};
        let Ok(path) = c_path(folder) else { return true };
        objc::rc::autoreleasepool(|| {
            // SAFETY: `path` ends in 0 and is copied. Both classes are part of Foundation.
            unsafe {
                let url = file_url(&path);
                let files: *mut Object = msg_send![class!(NSFileManager), defaultManager];
                let synced: BOOL = msg_send![files, isUbiquitousItemAtURL: url];
                synced != NO
            }
        })
    }

    #[cfg(target_os = "macos")]
    fn is_online_only(info: &std::fs::Metadata) -> bool {
        sweep_scan::cloud_only(info)
    }

    /// The identity of a folder itself, not of what a link leads to.
    fn id(path: &Path) -> io::Result<Id> {
        let info = std::fs::symlink_metadata(path)?;
        Ok((info.dev(), info.ino()))
    }

    #[cfg(not(target_os = "macos"))]
    fn running_programs() -> Vec<PathBuf> {
        Vec::new()
    }

    /// The files of all running programs that this user can see.
    #[cfg(target_os = "macos")]
    fn running_programs() -> Vec<PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        // SAFETY: without a buffer it only returns the number of programs.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        // Some more, in case one starts right now.
        let mut ids = vec![0i32; usize::try_from(count).unwrap_or(0) + 64];
        // SAFETY: the size is that of the buffer.
        let count = unsafe { libc::proc_listallpids(ids.as_mut_ptr().cast(), size_of_val(&ids[..]) as i32) };
        ids.truncate(usize::try_from(count).unwrap_or(0));
        let mut found = Vec::new();
        for id in ids {
            let mut name = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
            // SAFETY: the size is that of the buffer.
            let len = unsafe { libc::proc_pidpath(id, name.as_mut_ptr().cast(), name.len() as u32) };
            if let Ok(len @ 1..) = usize::try_from(len) {
                name.truncate(len);
                found.push(std::ffi::OsString::from_vec(name).into());
            }
        }
        found
    }

    /// The volume a folder is on.
    fn drive_of(path: &Path) -> Option<PathBuf> {
        path.ancestors().last().filter(|r| r.has_root()).map(Path::to_path_buf)
    }

    /// The Trash has no limit. Moving something there takes no space.
    fn bin_space(_: &Path) -> u64 {
        u64::MAX
    }

    fn programs() -> Vec<crate::uninstall::Program> {
        Vec::new()
    }

    fn pythons() -> Vec<PathBuf> {
        Vec::new()
    }

    /// Documents, Desktop and the like.
    fn personal_folders() -> Vec<PathBuf> {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
        let names = ["Documents", "Desktop", "Downloads", "Pictures", "Music", "Movies", "Library"];
        names.iter().map(|n| home.join(n)).chain([home.clone()]).collect()
    }

    fn can_write(_: &Path) -> bool {
        false
    }

    fn start_and_wait(_: &Path, _: &str, _: bool) -> io::Result<()> {
        Err(crate::not_here())
    }

    /// A moment in local time, like `2026-12-30 14:05`.
    fn local_time(time: std::time::SystemTime) -> String {
        let since = time.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let Ok(seconds) = libc::time_t::try_from(since.as_secs()) else { return "an unknown time".into() };
        // SAFETY: `tm` is plain data, for which all zeroes is valid.
        let mut t: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: both are valid for the whole call.
        if unsafe { libc::localtime_r(&seconds, &mut t) }.is_null() {
            return "an unknown time".into();
        }
        let (year, month) = (t.tm_year + 1900, t.tm_mon + 1);
        format!("{year}-{month:02}-{:02} {:02}:{:02}", t.tm_mday, t.tm_hour, t.tm_min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn important_places_are_off_limits() {
        let home = Path::new("/Users/me");
        for path in [
            "/", "/Users", "/Users/me", "/Users/ME", "/Users/other/app/node_modules", "/Applications/node_modules",
            "/Library/Caches/pip", "/System/x/y", "/opt/homebrew/Cellar", "/usr/local/lib/node_modules",
            "/private/var/db/x", "/private/var/folders/ab/cd/T", "/private/tmp", "/Volumes/Work",
            "/Users/me/Library", "/Users/me/library/caches", "/Users/me/Documents", "/Users/me/.cache",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/app/node_modules",
            "/Users/me/Library/CloudStorage/OneDrive/app/node_modules", "/Users/me/.Trash/node_modules",
            "/Users/me/tools/Thing.app/Contents/node_modules", "/Users/me/Library/Containers/x/npm",
            "/Users/me/.colima/x",
        ] {
            assert!(off_limits_from(Path::new(path), home).is_some(), "{path}");
        }
        for path in [
            "/Users/me/app/node_modules", "/Users/me/Library/Caches/pip", "/Users/me/.npm",
            "/Users/me/Documents/app/node_modules", "/Volumes/Work/app/target", "/Users/me/.cache/uv",
            "/Users/me/Library/Developer/Xcode/DerivedData", "/private/var/folders/ab/cd/T/x/node_modules",
        ] {
            assert_eq!(off_limits_from(Path::new(path), home), None, "{path}");
        }
    }

    #[test]
    fn the_program_using_a_folder_is_named() {
        let list = "p1\ncFinder\nfcwd\nn/\np2\ncnode\nfcwd\nn/Users/me/app\nf3\nn/Users/me/app/node_modules/a b.node\n";
        let user = |folder: &str| user_of(list, Path::new(folder));
        assert_eq!(user("/Users/me/app/node_modules").as_deref(), Some("node"));
        assert_eq!(user("/Users/me/app/node_mod"), None);
        assert_eq!(user("/Users/me/other"), None);
    }
}
