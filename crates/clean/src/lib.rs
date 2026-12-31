//! The only part of Sweep that removes anything.
//!
//! Every rule is enforced here, whatever the window does:
//! - Only a [`Review`] can be cleaned, and only [`review`] can make one.
//! - Protected, kept, installed and system folders are refused, and so are folders
//!   that hold someone's own files or a virtual disk.
//! - Each folder is checked again right before it is removed. If it changed since
//!   the review, is another folder by now, or is in use, it is left alone.
//! - Links are never followed.
//! - Folders the user told Sweep to skip stay, and so does anything that holds one.
//! - The tool a cache belongs to cleans it, if that tool is installed.
//! - Only caches that are recreated by themselves are deleted for good. Anything else
//!   goes to the Recycle Bin, or stays if it doesn't fit and permanent deletion
//!   wasn't allowed for it.
//! - Installed software is only removed by its own uninstaller. SDKs that have none can go
//!   to the Recycle Bin, one at a time, but are never deleted for good.
//! - Whole projects can go to the Recycle Bin, one at a time, but are never deleted for good.
//!   If one holds work that exists nowhere else, the user has to agree to that first.
//! - On macOS things only ever go to the Trash. Nothing is deleted for good there, no other
//!   tool is run and nothing is uninstalled, see [`ONLY_BIN`] and [`CAN_UNINSTALL`].
//! - On any other system nothing is removed at all, see [`CAN_CLEAN`].
//! - Every step is written to a log first. Without a log nothing is removed.

mod chocolatey;
mod copies;
mod facts;
mod git;
mod history;
mod keep;
mod platform;
mod project;
mod remove;
mod restore;
mod review;
mod status;
mod tools;
mod uninstall;

pub use chocolatey::{Chocolatey, Package};
pub use copies::{copy_refusal, review_copy};
pub use history::{History, Past, Run, history};
pub use keep::Keeps;
pub use project::{HOLDS_PROJECTS, WHOLE_PROJECT, project_refusal, review_project};
pub use remove::{Outcome, Outcomes, Progress, clean};
pub use restore::{can_restore, restore, restore_blocked};
pub use review::{Entry, Limits, Method, Review, refusal, review};
pub use status::{Status, status};
pub use uninstall::{How, Installed, Program, Uninstaller, notes, uninstall, uninstallers};

use platform::{Os, Platform};

/// A moment in local time, like `2026-12-30 14:05`.
pub fn local_time(time: std::time::SystemTime) -> String {
    Os::local_time(time)
}

/// Whether anything can be removed on this system. If not, every review, cleaning, uninstall
/// and restore refuses.
pub const CAN_CLEAN: bool = Os::CAN_CLEAN;
/// Whether software can be uninstalled, and SDKs without an uninstaller moved to the bin.
pub const CAN_UNINSTALL: bool = Os::CAN_CLEAN && Os::CAN_UNINSTALL;
/// Whether things only ever go to the bin.
pub const ONLY_BIN: bool = Os::ONLY_BIN;
/// What the bin is called here.
pub const BIN: &str = Os::BIN;
pub const TO_BIN: &str = Os::TO_BIN;
pub const IN_BIN: &str = Os::IN_BIN;
pub const BIN_SHORT: &str = Os::BIN_SHORT;

pub(crate) const NOT_HERE: &str = "Cleaning isn't available on this system yet.";
pub(crate) const NO_UNINSTALLING: &str = "SDK Sweep can't uninstall software on this system yet.";

pub(crate) fn not_here() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, NOT_HERE)
}
