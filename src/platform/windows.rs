use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use glassloom::gpui::{Pixels, Point};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};

use super::{Comfort, Platform};

/// Windows 10 and later.
pub struct Windows;

impl Platform for Windows {
    const SCAN_LABEL: &str = "Scan this PC";
    const WELCOME: &str = "SDK Sweep looks through this PC for SDKs, caches and project dependencies. Scanning only \
                           looks. Nothing is removed until you choose it and review it.";
    const SHOW_LABEL: &str = "Show in Explorer";
    const ROOT_NAME: Option<&str> = None;
    const WINDOW_BUTTONS: Option<Point<Pixels>> = None;
    const CAN_UPDATE: bool = true;

    fn home() -> Option<PathBuf> {
        std::env::var_os("USERPROFILE").map(PathBuf::from)
    }

    /// `%LOCALAPPDATA%\Sweep`.
    fn data_folder() -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(|dir| Path::new(&dir).join("Sweep"))
    }

    fn space(folder: &Path) -> Option<(u64, u64)> {
        let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
        let (mut free, mut total) = (0u64, 0u64);
        // SAFETY: `path` ends in 0, and one number is written to each address given.
        let read = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), null_mut(), &mut total, &mut free) };
        (read != 0 && total > 0).then_some((free, total))
    }

    /// Reads "Transparency effects" and "Animation effects".
    fn comfort() -> Comfort {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let name = wide("EnableTransparency");
        let (mut on, mut len) = (1u32, 4u32);
        // SAFETY: both names end in 0, and at most `len` bytes are written to `on`.
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                null_mut(),
                (&raw mut on).cast(),
                &mut len,
            )
        };
        let solid = read == 0 && on == 0;
        let mut on = 1i32;
        // SAFETY: this query writes one BOOL to the address given.
        let read = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
        Comfort { solid, still: read != 0 && on == 0 }
    }
}
