use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use glassloom::gpui::{self, App, KeyBinding, Menu, MenuItem, Pixels, Point, actions, point, px};
use objc::runtime::{BOOL, NO, Object};
use objc::{class, msg_send, sel, sel_impl};

use super::{Comfort, Platform};

actions!(sweep, [Quit]);

/// macOS on Apple silicon and Intel.
pub struct MacOs;

impl Platform for MacOs {
    const SCAN_LABEL: &str = "Scan this Mac";
    const WELCOME: &str = "SDK Sweep looks through this Mac for SDKs, caches and project dependencies. Scanning only \
                           looks. Nothing is moved to the Trash until you choose it and review it.";
    const SHOW_LABEL: &str = "Show in Finder";
    const ROOT_NAME: Option<&str> = Some("This Mac");
    const WINDOW_BUTTONS: Option<Point<Pixels>> = Some(point(px(16.), px(15.)));
    /// Without a certificate from Apple, macOS would block every new version.
    const CAN_UPDATE: bool = false;

    fn home() -> Option<PathBuf> {
        std::env::var_os("HOME").map(PathBuf::from)
    }

    /// `~/Library/Application Support/Sweep`.
    fn data_folder() -> Option<PathBuf> {
        Self::home().map(|home| home.join("Library/Application Support/Sweep"))
    }

    fn space(folder: &Path) -> Option<(u64, u64)> {
        let path = CString::new(folder.as_os_str().as_bytes()).ok()?;
        // SAFETY: `statfs` is plain data, for which all zeroes is valid.
        let mut info: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: `path` ends in 0 and `info` is writable.
        let read = unsafe { libc::statfs(path.as_ptr(), &mut info) };
        let block = u64::from(info.f_bsize);
        (read == 0 && info.f_blocks > 0).then(|| (info.f_bavail * block, info.f_blocks * block))
    }

    /// Reads "Reduce transparency" and "Reduce motion".
    fn comfort() -> Comfort {
        // SAFETY: both are properties of the shared workspace that return a BOOL.
        unsafe {
            let workspace: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
            let solid: BOOL = msg_send![workspace, accessibilityDisplayShouldReduceTransparency];
            let still: BOOL = msg_send![workspace, accessibilityDisplayShouldReduceMotion];
            Comfort { solid: solid != NO, still: still != NO }
        }
    }

    /// The menu bar, which also makes Command and Q work.
    fn set_up(cx: &mut App) {
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.set_menus(vec![Menu { name: "SDK Sweep".into(), items: vec![MenuItem::action("Quit SDK Sweep", Quit)] }]);
    }
}
