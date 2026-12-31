//! What the window needs from the system it runs on.
//!
//! To support another system, implement [`Platform`] for it in a file of its own and choose it
//! below. The scanner and the cleaner each have a `platform` module that works the same way.
use std::path::{Path, PathBuf};

use glassloom::gpui::{App, Pixels, Point};

#[cfg(not(windows))]
mod macos;
#[cfg(windows)]
mod windows;

/// The system this was built for.
#[cfg(windows)]
pub type Os = windows::Windows;
#[cfg(not(windows))]
pub type Os = macos::MacOs;

/// What the user asked for in the settings of the system.
#[derive(Clone, Copy, Default)]
pub struct Comfort {
    /// Solid surfaces instead of transparent ones.
    pub solid: bool,
    /// No animations.
    pub still: bool,
}

pub trait Platform {
    const SCAN_LABEL: &str;
    const WELCOME: &str;
    const SHOW_LABEL: &str;
    /// The name of the main drive if its path says too little.
    const ROOT_NAME: Option<&str>;
    /// Where the system draws its own buttons to close and minimize the window. Without it,
    /// the title bar has buttons of its own.
    const WINDOW_BUTTONS: Option<Point<Pixels>>;

    /// Whether SDK Sweep can replace itself with a newer version.
    const CAN_UPDATE: bool;

    fn home() -> Option<PathBuf>;
    /// Where settings and the last scan are kept.
    fn data_folder() -> Option<PathBuf>;
    /// Free and total bytes of the drive a folder is on.
    fn space(folder: &Path) -> Option<(u64, u64)>;
    fn comfort() -> Comfort;

    /// Called once, before the window opens.
    fn set_up(_cx: &mut App) {}
}
