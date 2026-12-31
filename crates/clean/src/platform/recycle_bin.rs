//! Moves a folder to the Recycle Bin, or fails. Never deletes instead.
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use windows::Win32::Foundation::E_ABORT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOF_ALLOWUNDO, FOF_NO_CONNECTED_ELEMENTS, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
    IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::core::{HRESULT, PCWSTR, Ref, Result, implement};

use super::windows::wide;

#[implement(IFileOperationProgressSink)]
struct Watch(Rc<RefCell<Option<PathBuf>>>);

impl IFileOperationProgressSink_Impl for Watch_Impl {
    /// Windows clears this flag when it would delete for good, for example because the
    /// folder is too large. Refusing here is what makes that impossible.
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> Result<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            return Err(E_ABORT.into());
        }
        Ok(())
    }
    fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, result: HRESULT, new: Ref<IShellItem>) -> Result<()> {
        if result.is_ok()
            && let Some(item) = new.as_ref()
        {
            // SAFETY: the returned string is freed once, after it was copied.
            unsafe {
                let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
                *self.0.borrow_mut() = name.to_string().ok().map(PathBuf::from);
                CoTaskMemFree(Some(name.0.cast()));
            }
        }
        Ok(())
    }
    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}

/// Returns where the folder is inside the Recycle Bin.
pub fn recycle(path: &Path) -> std::result::Result<PathBuf, String> {
    // A thread of its own, because this needs a certain kind of COM setup.
    std::thread::scope(|s| {
        s.spawn(|| run(path)).join().unwrap_or_else(|_| Err("Windows stopped responding".into()))
    })
}

fn run(path: &Path) -> std::result::Result<PathBuf, String> {
    // SAFETY: COM is set up for this thread and closed after everything using it is gone.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().map_err(|e| e.message())? };
    let moved = Rc::new(RefCell::new(None));
    let result = (|| -> Result<bool> {
        let name = wide(path);
        // SAFETY: `name` ends in 0 and outlives the call. The rest are plain COM calls.
        unsafe {
            let task: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            task.SetOperationFlags(
                FOF_ALLOWUNDO
                    | FOF_NOCONFIRMATION
                    | FOF_NOERRORUI
                    | FOF_SILENT
                    | FOF_NO_CONNECTED_ELEMENTS
                    | FOFX_EARLYFAILURE
                    | FOFX_RECYCLEONDELETE,
            )?;
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)?;
            let watch: IFileOperationProgressSink = Watch(moved.clone()).into();
            task.DeleteItem(&item, &watch)?;
            task.PerformOperations()?;
            Ok(task.GetAnyOperationsAborted()?.as_bool())
        }
    })();
    // SAFETY: matches the successful CoInitializeEx above.
    unsafe { CoUninitialize() };
    match (result, moved.take()) {
        (Ok(false), Some(place)) if !path.exists() => Ok(place),
        (Err(e), _) if e.code() != E_ABORT => Err(format!("Windows could not move it: {}", e.message())),
        _ => Err("Windows would not move it to the Recycle Bin".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    /// A folder too large for any Recycle Bin must come out of this untouched. The file
    /// is sparse: it claims to have 4 TB but takes up no space.
    #[test]
    fn windows_never_deletes_what_does_not_fit() {
        let dir = std::env::current_exe().unwrap().ancestors().nth(3).unwrap().join("clean-too-big");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("large");
        fs::write(&file, "x").unwrap();
        let sparse = Command::new("fsutil").args(["sparse", "setflag"]).arg(&file).output().unwrap();
        assert!(sparse.status.success(), "{sparse:?}");
        let size = 4 << 40;
        fs::OpenOptions::new().write(true).open(&file).unwrap().set_len(size).unwrap();
        let result = recycle(&dir);
        let left = fs::metadata(&file).map(|m| m.len());
        if let Ok(place) = &result {
            fs::remove_dir_all(place).unwrap();
        }
        let _ = fs::remove_dir_all(&dir);
        assert!(result.is_err(), "{result:?}");
        assert_eq!(left.unwrap(), size);
    }
}
