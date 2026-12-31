//! Files that exist under several names at once (hard links). Some tools use them to
//! avoid copies, so adding up file sizes overstates what a folder takes up.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use serde::{Deserialize, Serialize};

use crate::report::Item;
use crate::walk::{Progress, is_within};
use crate::platform::{Os, Platform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    /// Every file counted once.
    pub bytes: u64,
    /// What deleting the folder gives back. Files that also exist elsewhere stay there.
    pub freed: u64,
}

/// Files that several folders have in common. Deleting some of the folders gives nothing of
/// this back, only deleting all of them does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shared {
    pub folders: Vec<PathBuf>,
    pub bytes: u64,
}

/// What deleting all chosen folders gives back on top of what each does by itself.
pub fn together(shared: &[Shared], chosen: impl Fn(&Path) -> bool) -> u64 {
    shared.iter().filter(|s| s.folders.iter().all(|f| chosen(f))).map(|s| s.bytes).sum()
}

/// A file that also exists outside the folder it was seen in.
struct Outside {
    id: u64,
    size: u64,
    seen: u32,
    names: u32,
}

/// Whether the tool behind a folder is known to use hard links. Checking means opening
/// every file, which would take far too long for everything.
pub fn may_share(name: &str, folder: &Path) -> bool {
    match name {
        "Rust build output (target)" | "Python virtual env" | "uv cache" | "pnpm store"
        | "Bun cache" | "Conda / Miniconda" | "Conda environment" | "Conda package cache" => true,
        "node_modules" => [".pnpm", ".bun"].iter().any(|n| Os::exists(&folder.join(n))),
        _ => false,
    }
}

/// Reads one folder without following links. `None` if cancelled.
pub fn measure(folder: &Path, progress: &Progress) -> Option<Space> {
    Some(look(folder, &[], progress)?.0)
}

fn look(folder: &Path, skip: &[PathBuf], progress: &Progress) -> Option<(Space, Vec<Outside>)> {
    let mut space = Space { bytes: 0, freed: 0 };
    // For files with several names: how many were seen so far.
    let mut seen: HashMap<u64, Outside> = HashMap::new();
    let mut open = vec![folder.to_path_buf()];
    while let Some(dir) = open.pop() {
        if progress.is_cancelled() {
            return None;
        }
        let _ = Os::list(&dir, |entry| {
            if entry.is_link {
                return;
            }
            let path = dir.join(&entry.name);
            if entry.is_dir {
                if !skip.iter().any(|s| is_within(&path, s)) {
                    open.push(path);
                }
                return;
            }
            match Os::names_of(&path).filter(|n| entry.size > 0 && n.1 > 1) {
                None => {
                    space.bytes += entry.size;
                    space.freed += entry.size;
                }
                Some((id, names)) => {
                    let new = Outside { id, size: entry.size, seen: 0, names };
                    let file = seen.entry(id).or_insert(new);
                    file.seen += 1;
                    if file.seen == 1 {
                        space.bytes += entry.size;
                    }
                    if file.seen == names {
                        space.freed += entry.size;
                    }
                }
            }
        });
    }
    let outside = seen.into_values().filter(|f| f.seen < f.names).collect();
    Some((space, outside))
}

/// Measures several folders at the same time, in the order given.
fn look_at_all(
    folders: &[PathBuf],
    skip: &[PathBuf],
    progress: &Progress,
) -> Option<Vec<(Space, Vec<Outside>)>> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(folders.iter().map(|_| None).collect::<Vec<_>>());
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(folders.len());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Relaxed);
                    let Some(folder) = folders.get(at) else { break };
                    let space = look(folder, skip, progress);
                    results.lock().unwrap_or_else(|e| e.into_inner())[at] = space;
                }
            });
        }
    });
    results.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().collect()
}

/// How many names of a file were seen, the file, and the positions of the folders they are in.
type Known<'a> = (u32, &'a Outside, Vec<usize>);

/// Adds up the files whose every name is in one of the folders. None may lie in another.
fn find_shared(looks: &[(&Path, &Vec<Outside>)]) -> Vec<Shared> {
    // Numbers of files are only unique on one drive.
    let drive = |p: &Path| p.ancestors().last().map(|d| d.to_string_lossy().to_lowercase());
    let mut files: HashMap<(Option<String>, u64), Known> = HashMap::new();
    for (at, (folder, outside)) in looks.iter().enumerate() {
        let drive = drive(folder);
        for file in *outside {
            let known = files.entry((drive.clone(), file.id)).or_insert((0, file, Vec::new()));
            known.0 += file.seen;
            known.2.push(at);
        }
    }
    let mut sums: HashMap<Vec<usize>, u64> = HashMap::new();
    for (seen, file, folders) in files.into_values() {
        if seen == file.names {
            *sums.entry(folders).or_default() += file.size;
        }
    }
    let folders = |at: Vec<usize>| at.into_iter().map(|i| looks[i].0.to_path_buf()).collect();
    let mut shared: Vec<Shared> =
        sums.into_iter().map(|(at, bytes)| Shared { folders: folders(at), bytes }).collect();
    shared.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.folders.cmp(&b.folders)));
    shared
}

/// What the folders share with each other. None may lie in another. `None` if cancelled.
pub fn shared_between(folders: &[PathBuf], progress: &Progress) -> Option<Vec<Shared>> {
    if folders.len() < 2 {
        return Some(Vec::new());
    }
    let looks = look_at_all(folders, &[], progress)?;
    let looks: Vec<_> = folders.iter().zip(&looks).map(|(f, l)| (f.as_path(), &l.1)).collect();
    Some(find_shared(&looks))
}

/// Corrects the sizes of all items whose tools use hard links, and returns what they share.
/// `None` if cancelled.
pub(crate) fn correct(
    items: &mut [Item],
    skip: &[PathBuf],
    progress: &Progress,
) -> Option<Vec<Shared>> {
    let sharing: Vec<usize> =
        (0..items.len()).filter(|i| may_share(&items[*i].name, &items[*i].path)).collect();
    let folders: Vec<PathBuf> = sharing.iter().map(|i| items[*i].path.clone()).collect();
    let looks = look_at_all(&folders, skip, progress)?;
    for (i, (space, _)) in sharing.iter().zip(&looks) {
        (items[*i].bytes, items[*i].freed) = (space.bytes, space.freed);
    }
    // Items inside others would count the same names twice.
    let outer = sharing.iter().zip(&looks).filter(|(i, _)| items[**i].inside.is_none());
    let outer: Vec<_> = outer.map(|(i, look)| (items[*i].path.as_path(), &look.1)).collect();
    Some(find_shared(&outer))
}
