use crate::WindowAppearance;
use cocoa::{
    appkit::{NSAppearanceNameVibrantDark, NSAppearanceNameVibrantLight},
    base::{id, nil},
    foundation::NSString,
};
use objc::{class, msg_send, sel, sel_impl};
use std::ffi::CStr;

impl WindowAppearance {
    pub(crate) unsafe fn from_native(appearance: id) -> Self {
        let name: id = msg_send![appearance, name];
        unsafe {
            if name == NSAppearanceNameVibrantLight {
                Self::VibrantLight
            } else if name == NSAppearanceNameVibrantDark {
                Self::VibrantDark
            } else if name == NSAppearanceNameAqua {
                Self::Light
            } else if name == NSAppearanceNameDarkAqua {
                Self::Dark
            } else {
                println!(
                    "unknown appearance: {:?}",
                    CStr::from_ptr(name.UTF8String())
                );
                Self::Light
            }
        }
    }
}

/// Added for Sweep. Uses this appearance for all windows of the app instead of the one chosen in
/// System Settings. `None` follows the system again. Call it from the main thread.
pub fn set_app_appearance(appearance: Option<WindowAppearance>) {
    unsafe {
        let look: id = match appearance {
            None => nil,
            Some(appearance) => {
                let name = match appearance {
                    WindowAppearance::Light | WindowAppearance::VibrantLight => NSAppearanceNameAqua,
                    WindowAppearance::Dark | WindowAppearance::VibrantDark => NSAppearanceNameDarkAqua,
                };
                msg_send![class!(NSAppearance), appearanceNamed: name]
            }
        };
        let app: id = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, setAppearance: look];
    }
}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    pub static NSAppearanceNameAqua: id;
    pub static NSAppearanceNameDarkAqua: id;
}
