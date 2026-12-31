//! What cleaning needs from the system it runs on.
//!
//! The rules themselves are the same everywhere. To support another system, implement
//! [`Platform`] for it in a file of its own and choose it below. Leave `CAN_CLEAN` off until
//! everything in it was tried on that system.
use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use crate::uninstall::Program;

#[cfg(not(windows))]
mod macos;
#[cfg(windows)]
mod recycle_bin;
#[cfg(windows)]
mod windows;

/// The system this was built for.
#[cfg(windows)]
pub type Os = windows::Windows;
/// The system this was built for. Linux has nothing of its own yet and uses this for tests.
#[cfg(not(windows))]
pub type Os = macos::MacOs;

/// Tells folders apart even if one took another's name: the volume and the number on it.
pub type Id = (u64, u64);

pub trait Platform {
    /// Whether anything may be removed on this system. Every review, cleaning, uninstall and
    /// restore refuses if not.
    const CAN_CLEAN: bool;
    /// Whether installed software, and SDKs that were only copied, may be removed.
    const CAN_UNINSTALL: bool = true;
    /// Whether things only ever go to the bin. Then nothing is deleted for good, and no
    /// command of another tool is run.
    const ONLY_BIN: bool = false;
    /// What the bin is called, in the ways it is used in sentences.
    const BIN: &str = "Recycle Bin";
    const TO_BIN: &str = "To the Recycle Bin";
    const IN_BIN: &str = "In the Recycle Bin";
    const BIN_SHORT: &str = "bin";
    /// Rules for things that can't be made or downloaded again.
    const IRREPLACEABLE: &[&str] = &[];
    /// Rules for packages the user installed, which their package manager has to remove.
    const INSTALLED_PACKAGES: &[&str];

    /// The identity of a folder itself, not of what a link leads to.
    fn id(path: &Path) -> io::Result<Id>;
    /// The files of all running programs that this user can see.
    fn running_programs() -> Vec<PathBuf>;
    fn drive_of(path: &Path) -> Option<PathBuf>;
    /// Bytes the bin of a drive can still take. 0 if nothing may go there.
    fn bin_space(drive: &Path) -> u64;
    /// Moves a folder to the bin or fails, but never deletes it instead. Returns where it is.
    fn recycle(path: &Path) -> Result<PathBuf, String>;
    /// Checks that a folder in the bin is the one that was moved there, by the number it had on
    /// its volume. For systems whose bin keeps no notes to tell.
    fn still_in_bin(_place: &Path, _id: Option<u64>) -> bool {
        false
    }
    /// Moves a folder out of the bin. Never replaces anything.
    fn put_back(place: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(place, to)
    }
    /// Places of this system that must stay, and why.
    fn off_limits(_path: &Path) -> Option<&'static str> {
        None
    }
    /// Why a folder can't be moved right now, where the system would move it even though a
    /// program is using it.
    fn in_use(_folder: &Path) -> Option<String> {
        None
    }
    /// Whether removing a folder here would remove it on other devices as well.
    fn is_synced(_folder: &Path) -> bool {
        false
    }
    /// Installed programs that have an uninstaller.
    fn programs() -> Vec<Program>;
    /// The folders of registered Python versions.
    fn pythons() -> Vec<PathBuf>;
    /// Documents, Desktop and the like, wherever the user moved them.
    fn personal_folders() -> Vec<PathBuf>;
    /// Whether new files can be put into a folder without administrator rights.
    fn can_write(folder: &Path) -> bool;
    /// Starts a program with its own window and waits until it closes.
    fn start_and_wait(program: &Path, args: &str, admin: bool) -> io::Result<()>;
    /// A moment in local time, like `2026-12-30 14:05`.
    fn local_time(time: SystemTime) -> String;

    /// Keeps a command from opening a console window, where that can happen.
    fn hide_window(command: &mut Command) -> &mut Command {
        command
    }
    /// Whether a file exists only online, where deleting it would delete it too.
    fn is_online_only(_info: &Metadata) -> bool {
        false
    }
}
