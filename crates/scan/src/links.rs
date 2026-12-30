//! Files that exist under several names at once (hard links). Some tools use them to
//! avoid copies, so adding up file sizes overstates what a folder takes up.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::walk::Progress;
use crate::win;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    /// Every file counted once.
    pub bytes: u64,
    /// What deleting the folder gives back. Files that also exist elsewhere stay there.
    pub freed: u64,
}

/// Whether the tool behind a folder is known to use hard links. Checking means opening
/// every file, which would take far too long for everything.
pub fn may_share(name: &str, folder: &Path) -> bool {
    match name {
        "Rust build output (target)" | "Python virtual env" | "uv cache" | "pnpm store"
        | "Bun cache" | "Conda / Miniconda" | "Conda environment" | "Conda package cache" => true,
        "node_modules" => [".pnpm", ".bun"].iter().any(|n| win::exists(&folder.join(n))),
        _ => false,
    }
}

/// Reads one folder without following links. `None` if cancelled.
pub fn measure(folder: &Path, progress: &Progress) -> Option<Space> {
    let mut space = Space { bytes: 0, freed: 0 };
    // For files with several names: how many were seen so far.
    let mut seen: HashMap<u64, u32> = HashMap::new();
    let mut open = vec![folder.to_path_buf()];
    while let Some(dir) = open.pop() {
        if progress.is_cancelled() {
            return None;
        }
        win::list(&dir, |entry| {
            if entry.is_link {
                return;
            }
            let path = dir.join(&entry.name);
            if entry.is_dir {
                open.push(path);
                return;
            }
            match win::names_of(&path).filter(|n| entry.size > 0 && n.1 > 1) {
                None => {
                    space.bytes += entry.size;
                    space.freed += entry.size;
                }
                Some((id, names)) => {
                    let count = seen.entry(id).or_default();
                    *count += 1;
                    if *count == 1 {
                        space.bytes += entry.size;
                    }
                    if *count == names {
                        space.freed += entry.size;
                    }
                }
            }
        });
    }
    Some(space)
}

/// Measures several folders at the same time, in the order given.
pub(crate) fn measure_all(folders: &[PathBuf], progress: &Progress) -> Option<Vec<Space>> {
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Space>>> = Mutex::new(vec![None; folders.len()]);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(folders.len());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Relaxed);
                    let Some(folder) = folders.get(at) else { break };
                    let space = measure(folder, progress);
                    results.lock().unwrap_or_else(|e| e.into_inner())[at] = space;
                }
            });
        }
    });
    results.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().collect()
}
