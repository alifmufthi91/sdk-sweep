//! The few macOS calls the scanner needs. All of them only read.
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::{Entry, Platform};

/// Whether the contents are only in the cloud. Opening it would download them.
#[cfg(target_os = "macos")]
fn cloud_only(info: &Metadata) -> bool {
    const SF_DATALESS: u32 = 0x4000_0000;
    std::os::macos::fs::MetadataExt::st_flags(info) & SF_DATALESS != 0
}

#[cfg(not(target_os = "macos"))]
fn cloud_only(_: &Metadata) -> bool {
    false
}

/// Where volumes are attached, and whether they are on a disk of this computer.
#[cfg(target_os = "macos")]
fn mounts() -> Vec<(PathBuf, bool)> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    const NOWAIT: libc::c_int = libc::MNT_NOWAIT;
    // SAFETY: without a buffer it only returns the number of volumes.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, NOWAIT) };
    // Some more, in case one is attached right now.
    let room = usize::try_from(count).unwrap_or(0) + 8;
    let mut list: Vec<libc::statfs> = Vec::with_capacity(room);
    let bytes = (room * std::mem::size_of::<libc::statfs>()) as libc::c_int;
    // SAFETY: `list` has room for `bytes` bytes.
    let count = unsafe { libc::getfsstat(list.as_mut_ptr(), bytes, NOWAIT) };
    // SAFETY: that many entries were written, and never more than there is room for.
    unsafe { list.set_len(usize::try_from(count).unwrap_or(0).min(room)) };
    list.iter()
        .map(|volume| {
            // SAFETY: the system ends the name with 0.
            let name = unsafe { CStr::from_ptr(volume.f_mntonname.as_ptr()) };
            let hidden = volume.f_flags & libc::MNT_DONTBROWSE as u32 != 0;
            let read_only = volume.f_flags & libc::MNT_RDONLY as u32 != 0;
            let local = volume.f_flags & libc::MNT_LOCAL as u32 != 0;
            (PathBuf::from(OsStr::from_bytes(name.to_bytes())), local && !hidden && !read_only)
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn mounts() -> Vec<(PathBuf, bool)> {
    Vec::new()
}

/// macOS on Apple silicon and Intel.
pub struct MacOs;

impl Platform for MacOs {
    const RULES: &str = include_str!("../../signatures-macos.json");
    const NAME: &str = "macOS";
    const INSTALL_FOLDERS: &[&str] = &["applications", "library", "cellar", "caskroom"];

    fn in_app(parents: &[String]) -> bool {
        // An app is a folder here. The app itself is not in one.
        parents.iter().any(|n| n.ends_with(".app"))
    }

    fn is_temporary(parents: &[String]) -> bool {
        // /private/var/folders/<two letters>/...
        parents.windows(2).any(|n| n == ["var", "folders"])
    }

    /// The space a file takes up. Disk images claim to be far larger than what they use.
    fn size_of(info: &Metadata) -> u64 {
        info.len().min(info.blocks() * 512)
    }

    fn cloud_only(info: &Metadata) -> bool {
        cloud_only(info)
    }

    /// Calls `each` for every entry. Fails if the folder can't be read.
    fn list(dir: &Path, mut each: impl FnMut(Entry)) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            // Doesn't follow links. The entry may be gone by now.
            let Ok(info) = entry.metadata() else { continue };
            let cloud_only = cloud_only(&info);
            // Listing a folder that is only in the cloud would download it.
            if cloud_only && info.is_dir() {
                continue;
            }
            each(Entry {
                name: entry.file_name(),
                is_dir: info.is_dir(),
                is_link: info.is_symlink(),
                size: if cloud_only || !info.is_file() { 0 } else { Self::size_of(&info) },
                cloud_only,
            });
        }
        Ok(())
    }

    /// The identity of a file and under how many names it exists.
    fn names_of(file: &Path) -> Option<(u64, u32)> {
        let info = std::fs::symlink_metadata(file).ok()?;
        // Every volume is below the same root here, so the number has to include which one it is.
        let id = info.dev().rotate_left(40) ^ info.ino();
        Some((id, u32::try_from(info.nlink()).unwrap_or(u32::MAX)))
    }

    /// Whether there is something with this name, even if it is a link that leads nowhere.
    fn exists(path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok()
    }

    /// The startup disk, and other disks people can write to. Leaves out network volumes and
    /// opened installers, which can't be written to.
    fn fixed_drives() -> Vec<PathBuf> {
        let others = mounts().into_iter().filter(|(path, own)| *own && path.starts_with("/Volumes"));
        std::iter::once(PathBuf::from("/")).chain(others.map(|(path, _)| path)).collect()
    }

    /// Places a scan of `roots` stays out of.
    fn places_to_skip(roots: &[PathBuf], include_system: bool) -> Vec<PathBuf> {
        // Every volume is scanned only on its own. This also keeps the data volume from being
        // counted twice, because its folders appear below `/` as well.
        let mut skip: Vec<PathBuf> =
            mounts().into_iter().map(|m| m.0).filter(|m| m != Path::new("/")).collect();
        for name in ["/dev", "/proc", "/sys", "/System/Volumes", "/Volumes/Recovery"] {
            skip.push(name.into());
        }
        if !include_system {
            let system = [
                "/System", "/bin", "/sbin", "/cores", "/usr/bin", "/usr/sbin", "/usr/lib", "/usr/libexec",
                "/usr/share", "/usr/standalone", "/private/var/db", "/private/var/vm", "/Library/Apple",
                "/Library/Developer/CoreSimulator/Volumes", "/Library/Developer/CoreSimulator/Cryptex",
            ];
            skip.extend(system.map(PathBuf::from));
        }
        for root in roots {
            for name in [".Trashes", ".Spotlight-V100", ".fseventsd", ".DocumentRevisions-V100"] {
                skip.push(root.join(name));
            }
        }
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            // The bin, and files of cloud services, which looking into could download.
            for name in [".Trash", "Library/Mobile Documents", "Library/CloudStorage"] {
                skip.push(home.join(name));
            }
        }
        skip
    }

    /// Folders where many tools put their commands next to each other. Whatever is in them says
    /// nothing about the folder itself.
    fn holds_many_tools(folder: &Path) -> bool {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        ["/", "/usr", "/usr/local", "/opt/local", "/opt/homebrew"].iter().any(|f| folder == Path::new(f))
            || home.is_some_and(|h| folder == h || folder == h.join(".local"))
    }

    /// The version in a `.plist` file of an app. Some are in a binary format, which has none
    /// that could be read here.
    fn product_version(file: &Path) -> Option<String> {
        let text = String::from_utf8(std::fs::read(file).ok()?).ok()?;
        let rest = text.split_once("<key>CFBundleShortVersionString</key>")?.1;
        let value = rest.trim_start().strip_prefix("<string>")?.split_once("</string>")?.0.trim();
        (!value.is_empty()).then(|| value.to_string())
    }
}
