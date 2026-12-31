//! The few Windows calls the scanner needs. All of them only read.
use std::ffi::{OsString, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use super::{Entry, Platform};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetFileInformationByHandle, OPEN_EXISTING,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_REPARSE_POINT, FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic,
    FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, GetDriveTypeW, GetFileAttributesW,
    GetFileVersionInfoSizeW, GetFileVersionInfoW, GetLogicalDrives, INVALID_FILE_ATTRIBUTES,
    VerQueryValueW, WIN32_FIND_DATAW,
};

const DRIVE_FIXED: u32 = 3;
/// Set in the tag of junctions and symlinks, but not of OneDrive folders.
const NAME_SURROGATE: u32 = 0x2000_0000;

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Lifts the 260 character limit. Expects an absolute path with backslashes.
fn long(path: &Path) -> PathBuf {
    let text = path.as_os_str();
    let start: Vec<u16> = text.encode_wide().take(2).collect();
    let slash = u16::from(b'\\');
    let mut out = OsString::new();
    if start == [slash, slash] {
        let rest: Vec<u16> = text.encode_wide().skip(2).collect();
        if rest.first() == Some(&u16::from(b'?')) {
            return path.into();
        }
        out.push(r"\\?\UNC\");
        out.push(OsString::from_wide(&rest));
    } else {
        out.push(r"\\?\");
        out.push(text);
    }
    out.into()
}

/// Windows 10 and later.
pub struct Windows;

impl Platform for Windows {
    const RULES: &str = include_str!("../../signatures.json");
    const NAME: &str = "Windows";
    const INSTALL_FOLDERS: &[&str] =
        &["program files", "program files (x86)", "programdata", "appdata"];

    /// Calls `each` for every entry. Returns false if the folder can't be read.
    fn list(dir: &Path, mut each: impl FnMut(Entry)) -> std::io::Result<()> {
        struct Search(*mut c_void);
        impl Drop for Search {
            fn drop(&mut self) {
                // SAFETY: the handle came from FindFirstFileExW and is closed once.
                unsafe { FindClose(self.0) };
            }
        }
        let pattern = wide(&long(dir).join("*"));
        // SAFETY: WIN32_FIND_DATAW is plain data, for which all zeroes is valid.
        let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
        // SAFETY: `pattern` is null-terminated and `data` outlives the call.
        let handle = unsafe {
            FindFirstFileExW(
                pattern.as_ptr(),
                FindExInfoBasic,
                (&raw mut data).cast(),
                FindExSearchNameMatch,
                null(),
                FIND_FIRST_EX_LARGE_FETCH,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        let search = Search(handle);
        loop {
            let len = data.cFileName.iter().position(|c| *c == 0).unwrap_or(data.cFileName.len());
            let name = OsString::from_wide(&data.cFileName[..len]);
            if name != "." && name != ".." {
                let has = |flag| data.dwFileAttributes & flag != 0;
                let cloud_only =
                    has(FILE_ATTRIBUTE_OFFLINE) || has(FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS);
                each(Entry {
                    name,
                    is_dir: has(FILE_ATTRIBUTE_DIRECTORY),
                    is_link: has(FILE_ATTRIBUTE_REPARSE_POINT)
                        && data.dwReserved0 & NAME_SURROGATE != 0,
                    size: if cloud_only {
                        0
                    } else {
                        u64::from(data.nFileSizeHigh) << 32 | u64::from(data.nFileSizeLow)
                    },
                    cloud_only,
                });
            }
            // SAFETY: the handle is open and `data` is valid for writes.
            if unsafe { FindNextFileW(search.0, &mut data) } == 0 {
                return Ok(());
            }
        }
    }

    /// The size of a single file.
    fn size_of(info: &std::fs::Metadata) -> u64 {
        info.len()
    }

    fn cloud_only(info: &std::fs::Metadata) -> bool {
        let attributes = std::os::windows::fs::MetadataExt::file_attributes(info);
        attributes & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS) != 0
    }

    /// Places a scan of `roots` stays out of.
    fn places_to_skip(roots: &[PathBuf], include_system: bool) -> Vec<PathBuf> {
        let drives = roots.iter().filter_map(|root| root.ancestors().last());
        let mut skip: Vec<PathBuf> = drives
            .flat_map(|drive| ["$Recycle.Bin", "System Volume Information"].map(|name| drive.join(name)))
            .collect();
        if !include_system && let Some(dir) = std::env::var_os("windir") {
            skip.push(dir.into());
        }
        skip
    }

    /// Whether many tools put their commands into this folder. Windows has none like that.
    fn holds_many_tools(_: &Path) -> bool {
        false
    }

    /// The identity of a file and under how many names it exists.
    fn names_of(file: &Path) -> Option<(u64, u32)> {
        let path = wide(&long(file));
        // SAFETY: `path` ends in 0. The handle is checked, and closed once after its only use.
        unsafe {
            let handle = CreateFileW(
                path.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            );
            if handle == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
            let read = GetFileInformationByHandle(handle, &mut info) != 0;
            CloseHandle(handle);
            let id = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
            read.then_some((id, info.nNumberOfLinks))
        }
    }

    fn exists(path: &Path) -> bool {
        let path = wide(&long(path));
        // SAFETY: `path` is null-terminated.
        unsafe { GetFileAttributesW(path.as_ptr()) != INVALID_FILE_ATTRIBUTES }
    }

    fn fixed_drives() -> Vec<PathBuf> {
        // SAFETY: takes no arguments.
        let mask = unsafe { GetLogicalDrives() };
        (0..26u8)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| PathBuf::from(format!("{}:\\", char::from(b'A' + i))))
            // SAFETY: the path is null-terminated.
            .filter(|p| unsafe { GetDriveTypeW(wide(p).as_ptr()) } == DRIVE_FIXED && Self::exists(p))
            .collect()
    }

    /// The "Product version" shown in a program's Properties window.
    fn product_version(file: &Path) -> Option<String> {
        let path = wide(&long(file));
        // SAFETY: `path` is null-terminated and the second argument may be null.
        let len = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), null_mut()) };
        if len == 0 {
            return None;
        }
        // u32 elements keep the block aligned for the structures inside it.
        let mut block = vec![0u32; len.div_ceil(4) as usize];
        // SAFETY: `block` holds at least `len` bytes.
        if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, len, block.as_mut_ptr().cast()) } == 0 {
            return None;
        }
        // Returns a pointer into `block` and its length, in the unit of the value's type.
        let query = |key: &str| -> Option<(*const u16, usize)> {
            let key: Vec<u16> = key.encode_utf16().chain([0]).collect();
            let (mut value, mut len) = (null_mut(), 0u32);
            // SAFETY: `block` was filled above and `key` is null-terminated.
            let ok = unsafe {
                VerQueryValueW(block.as_ptr().cast(), key.as_ptr(), &mut value, &mut len)
            };
            (ok != 0 && !value.is_null() && len > 0).then_some((value as *const u16, len as usize))
        };
        let mut languages = Vec::new();
        if let Some((value, bytes)) = query(r"\VarFileInfo\Translation")
            && bytes >= 4
        {
            // SAFETY: the value holds at least two u16: language, then code page.
            let (language, page) = unsafe { (value.read_unaligned(), value.add(1).read_unaligned()) };
            languages.push(format!("{language:04X}{page:04X}"));
        }
        languages.extend(["040904B0", "040904E4", "04090000"].map(String::from));
        languages.iter().find_map(|language| {
            let (value, len) = query(&format!(r"\StringFileInfo\{language}\ProductVersion"))?;
            // SAFETY: for strings the length counts u16 units inside `block`.
            let text = unsafe { std::slice::from_raw_parts(value, len) };
            let end = text.iter().position(|c| *c == 0).unwrap_or(len);
            let text = String::from_utf16_lossy(&text[..end]).trim().to_string();
            (!text.is_empty()).then_some(text)
        })
    }
}
