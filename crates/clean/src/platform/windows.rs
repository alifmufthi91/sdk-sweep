//! Small questions for Windows.
use std::fs::{Metadata, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{Id, Platform};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    GetFileInformationByHandle, GetVolumeNameForVolumeMountPointW,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, SYSTEMTIME};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    REG_SAM_FLAGS, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
    RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::System::Threading::{
    INFINITE, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    WaitForSingleObject,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Profile, FOLDERID_Videos, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath,
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHQUERYRBINFO, SHQueryRecycleBinW,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, PWSTR};

pub fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// An open registry key, only ever read.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by `Key::open` and closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn open(parent: HKEY, path: &str, view: REG_SAM_FLAGS) -> Option<Self> {
        let (path, mut key) = (wide(path), HKEY::default());
        // SAFETY: `path` ends in 0 and `key` is writable.
        let result =
            unsafe { RegOpenKeyExW(parent, PCWSTR(path.as_ptr()), None, KEY_READ | view, &mut key) };
        (result == ERROR_SUCCESS).then_some(Self(key))
    }

    fn children(&self) -> Vec<String> {
        let mut names = Vec::new();
        loop {
            // Key names are at most 255 characters.
            let (mut name, mut len) = ([0u16; 256], 256u32);
            let out = Some(PWSTR(name.as_mut_ptr()));
            // SAFETY: `len` is the size of `name`.
            let result = unsafe {
                RegEnumKeyExW(self.0, names.len() as u32, out, &mut len, None, None, None, None)
            };
            if result != ERROR_SUCCESS {
                return names;
            }
            names.push(String::from_utf16_lossy(&name[..len as usize]));
        }
    }

    /// A text value. An empty name reads the default value.
    fn text(&self, name: &str) -> String {
        let name = wide(name);
        let mut buffer = vec![0u16; 4096];
        let mut size = (buffer.len() * 2) as u32;
        // SAFETY: `size` is the size of `buffer` in bytes.
        let result = unsafe {
            RegGetValueW(
                self.0,
                PCWSTR::null(),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if result != ERROR_SUCCESS {
            return String::new();
        }
        let len = buffer.iter().position(|c| *c == 0).unwrap_or(0);
        String::from_utf16_lossy(&buffer[..len])
    }

    fn is_set(&self, name: &str) -> bool {
        let (name, mut value, mut size) = (wide(name), 0u32, 4u32);
        // SAFETY: a DWORD fits `value`, whose size is passed along.
        let result = unsafe {
            RegGetValueW(
                self.0,
                PCWSTR::null(),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut value).cast()),
                Some(&mut size),
            )
        };
        result == ERROR_SUCCESS && value != 0
    }
}

const PLACES: [(HKEY, REG_SAM_FLAGS); 3] = [
    (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
    (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
    (HKEY_CURRENT_USER, KEY_WOW64_64KEY),
];

/// Windows 10 and later.
pub struct Windows;

impl Platform for Windows {
    const CAN_CLEAN: bool = true;
    const INSTALLED_PACKAGES: &[&str] =
        &["npm global packages", "Scoop apps", "Chocolatey packages", "vcpkg"];

    fn recycle(path: &Path) -> Result<PathBuf, String> {
        super::recycle_bin::recycle(path)
    }

    fn hide_window(command: &mut Command) -> &mut Command {
        const NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(NO_WINDOW)
    }

    fn is_online_only(info: &Metadata) -> bool {
        const ONLINE: u32 = 0x0040_0000 | 0x0004_0000 | 0x1000;
        info.file_attributes() & ONLINE != 0
    }

    /// The identity of a folder itself, not of what a link leads to.
    fn id(path: &Path) -> io::Result<Id> {
        let file = OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open for the whole call and `info` is writable.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)? };
        let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
        Ok((u64::from(info.dwVolumeSerialNumber), index))
    }

    /// The files of all running programs that this user can see.
    fn running_programs() -> Vec<PathBuf> {
        let mut found = Vec::new();
        // SAFETY: every handle is checked before use and closed once. Buffers outlive the calls.
        unsafe {
            let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
            let mut entry =
                PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(list, &mut entry).is_ok();
            while more {
                let access = PROCESS_QUERY_LIMITED_INFORMATION;
                if let Ok(process) = OpenProcess(access, false, entry.th32ProcessID) {
                    let mut name = vec![0u16; 32768];
                    let mut len = name.len() as u32;
                    let out = PWSTR(name.as_mut_ptr());
                    if QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, out, &mut len).is_ok() {
                        name.truncate(len as usize);
                        found.push(std::ffi::OsString::from_wide(&name).into());
                    }
                    let _ = CloseHandle(process);
                }
                more = Process32NextW(list, &mut entry).is_ok();
            }
            let _ = CloseHandle(list);
        }
        found
    }

    fn drive_of(path: &Path) -> Option<PathBuf> {
        path.ancestors().last().filter(|r| r.has_root()).map(Path::to_path_buf)
    }

    /// Bytes the Recycle Bin of a drive can still take without dropping older things in it.
    /// 0 if it is turned off or its size isn't known.
    fn bin_space(drive: &Path) -> u64 {
        let root = wide(drive);
        let mut volume = [0u16; 64];
        let mut used = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
        // SAFETY: both strings end in 0 and the outputs are writable.
        unsafe {
            if GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut volume).is_err()
                || SHQueryRecycleBinW(PCWSTR(root.as_ptr()), &mut used).is_err()
            {
                return 0;
            }
        }
        let volume = String::from_utf16_lossy(&volume);
        let Some(guid) = volume.split_once('{').and_then(|v| v.1.split_once('}')).map(|v| v.0) else {
            return 0;
        };
        let key = wide(format!(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{{{guid}}}"
        ));
        let read = |name: &str| {
            let name = wide(name);
            let (mut value, mut size) = (0u32, 4u32);
            // SAFETY: a DWORD fits `value`, whose size is passed along.
            let result = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    PCWSTR(key.as_ptr()),
                    PCWSTR(name.as_ptr()),
                    RRF_RT_REG_DWORD,
                    None,
                    Some((&raw mut value).cast()),
                    Some(&mut size),
                )
            };
            result.is_ok().then_some(value)
        };
        if read("NukeOnDelete") != Some(0) {
            return 0;
        }
        let most = u64::from(read("MaxCapacity").unwrap_or(0)) * 1024 * 1024;
        most.saturating_sub(used.i64Size.max(0) as u64)
    }

    /// What "Installed apps" lists. Leaves out parts of other programs.
    fn programs() -> Vec<crate::uninstall::Program> {
        let path = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
        let mut found = Vec::new();
        for (root, view) in PLACES {
            let Some(list) = Key::open(root, path, view) else { continue };
            for child in list.children() {
                let Some(key) = Key::open(list.0, &child, view) else { continue };
                let name = key.text("DisplayName");
                if name.is_empty() || key.is_set("SystemComponent") || key.is_set("NoRemove") {
                    continue;
                }
                found.push(crate::uninstall::Program {
                    name,
                    location: key.text("InstallLocation"),
                    uninstall: key.text("UninstallString"),
                });
            }
        }
        found
    }

    /// The folders of registered Python versions.
    fn pythons() -> Vec<PathBuf> {
        let mut found = Vec::new();
        for (root, view) in PLACES {
            let Some(list) = Key::open(root, r"Software\Python\PythonCore", view) else { continue };
            for child in list.children() {
                let place = Key::open(list.0, &format!(r"{child}\InstallPath"), view)
                    .map(|k| k.text(""))
                    .filter(|p| !p.is_empty());
                found.extend(place.map(PathBuf::from));
            }
        }
        found
    }

    /// Documents, Desktop and the like, wherever the user moved them.
    fn personal_folders() -> Vec<PathBuf> {
        let all = [
            FOLDERID_Documents,
            FOLDERID_Desktop,
            FOLDERID_Downloads,
            FOLDERID_Pictures,
            FOLDERID_Music,
            FOLDERID_Videos,
            FOLDERID_Profile,
        ];
        all.iter()
            .filter_map(|id| {
                // SAFETY: the returned string is copied and then freed once.
                unsafe {
                    let name = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
                    let path = name.to_string().ok().map(PathBuf::from);
                    CoTaskMemFree(Some(name.0.cast()));
                    path
                }
            })
            .collect()
    }

    /// Whether new files can be put into a folder without administrator rights.
    fn can_write(folder: &Path) -> bool {
        const ADD_FILE: u32 = 2;
        let mut ask = OpenOptions::new();
        ask.access_mode(ADD_FILE).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(folder).is_ok()
    }

    /// Starts a program with its own window and waits until it closes. Windows asks for
    /// administrator rights if the program needs them, or if `admin` is set.
    fn start_and_wait(program: &Path, args: &str, admin: bool) -> io::Result<()> {
        let verb = wide("runas");
        let (file, args) = (wide(program), wide(args));
        let folder = wide(program.parent().unwrap_or(Path::new("")));
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: if admin { PCWSTR(verb.as_ptr()) } else { PCWSTR::null() },
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(args.as_ptr()),
            lpDirectory: PCWSTR(folder.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: all strings end in 0 and outlive the call. The process handle is closed once.
        unsafe {
            ShellExecuteExW(&mut info)?;
            if !info.hProcess.is_invalid() {
                WaitForSingleObject(info.hProcess, INFINITE);
                let _ = CloseHandle(info.hProcess);
            }
        }
        Ok(())
    }

    /// A moment in local time, like `2026-12-30 14:05`.
    fn local_time(time: std::time::SystemTime) -> String {
        const TO_1970: u64 = 11_644_473_600;
        let since = time.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let ticks = (since.as_secs() + TO_1970) * 10_000_000;
        let file = windows::Win32::Foundation::FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
        // SAFETY: all of them are plain values that outlive the calls.
        let converted = unsafe {
            FileTimeToSystemTime(&file, &mut utc)
                .and_then(|()| SystemTimeToTzSpecificLocalTime(None, &utc, &mut local))
        };
        if converted.is_err() {
            return "an unknown time".into();
        }
        let t = local;
        format!("{}-{:02}-{:02} {:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
    }
}
