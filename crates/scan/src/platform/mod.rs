//! What the scanner needs from the system it runs on.
//!
//! Everything else in this crate is the same everywhere. To support another system, implement
//! [`Platform`] for it in a file of its own and choose it below.
use std::ffi::OsString;
use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(not(windows))]
mod macos;
#[cfg(windows)]
mod windows;

/// The system this was built for.
#[cfg(windows)]
pub type Os = windows::Windows;
/// The system this was built for. Linux has nothing of its own yet and uses this for tests.
#[cfg(not(windows))]
pub type Os = macos::MacOs;

/// Something in a folder.
pub struct Entry {
    pub name: OsString,
    pub is_dir: bool,
    /// A symlink or junction. Its target is counted where it really is.
    pub is_link: bool,
    /// Zero for cloud-only files, which take no space here.
    pub size: u64,
    pub cloud_only: bool,
}

/// Nothing in here may change a file.
pub trait Platform {
    /// What to look for, in the `signatures.json` format.
    const RULES: &str;
    /// What people call the system.
    const NAME: &str;
    /// Lower case names of folders that installed apps are in. Dependencies in them belong to
    /// an app and not to a project.
    const INSTALL_FOLDERS: &[&str];

    /// Calls `each` for every entry. Fails if the folder can't be read.
    fn list(dir: &Path, each: impl FnMut(Entry)) -> io::Result<()>;
    /// The size of a single file, the same as [`Platform::list`] gives.
    fn size_of(info: &Metadata) -> u64;
    /// Whether the contents are only in the cloud. Opening it would download them.
    fn cloud_only(info: &Metadata) -> bool;
    /// The identity of a file and under how many names it exists.
    fn names_of(file: &Path) -> Option<(u64, u32)>;
    fn exists(path: &Path) -> bool;
    /// What a scan of everything looks through.
    fn fixed_drives() -> Vec<PathBuf>;
    /// Places a scan of `roots` stays out of, unless it starts there.
    fn places_to_skip(roots: &[PathBuf], include_system: bool) -> Vec<PathBuf>;
    /// The version an app says it has.
    fn product_version(file: &Path) -> Option<String>;

    /// Whether many tools put their commands into this folder, so that what is in it says
    /// nothing about the folder itself.
    fn holds_many_tools(_folder: &Path) -> bool {
        false
    }
    /// Whether something in these folders is part of an app, besides what is true everywhere.
    /// The names are in lower case.
    fn in_app(_parents: &[String]) -> bool {
        false
    }
    /// Whether these folders are for temporary files, besides those called `temp` or `tmp`.
    fn is_temporary(_parents: &[String]) -> bool {
        false
    }
}
