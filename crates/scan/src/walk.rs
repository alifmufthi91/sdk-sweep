//! Visits every folder once, adding up sizes and testing the rules on the way.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::Options;
use crate::report::{self, Item};
use crate::rules::{Match, Rules, SEPARATOR};
use crate::platform::{Os, Platform};

/// Live counters for a scan. Share it between the scan and whoever watches it.
#[derive(Debug, Default)]
pub struct Progress {
    folders: AtomicU64,
    files: AtomicU64,
    unreadable: AtomicU64,
    matches: AtomicU64,
    cancelled: AtomicBool,
    /// How much of the work is done, in parts of `WHOLE`.
    share: AtomicU64,
    /// A folder that is being visited, updated now and then.
    current: Mutex<PathBuf>,
    unread: Mutex<Vec<Unread>>,
    found: Mutex<Vec<Found>>,
}

const WHOLE: f64 = 1e18;
/// More than this is of no use to anyone. `unreadable` still counts all of them.
const MOST_UNREAD: usize = 500;

/// A folder that couldn't be opened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unread {
    pub path: PathBuf,
    pub why: String,
}

impl Progress {
    pub fn folders(&self) -> u64 {
        self.folders.load(Relaxed)
    }
    pub fn files(&self) -> u64 {
        self.files.load(Relaxed)
    }
    /// Folders that couldn't be opened, usually because they need administrator rights.
    pub fn unreadable(&self) -> u64 {
        self.unreadable.load(Relaxed)
    }
    pub fn matches(&self) -> u64 {
        self.matches.load(Relaxed)
    }
    /// The share of places visited, from 0 to 1. Every folder counts as much as all of the
    /// folders in it together with itself, so it never goes back.
    pub fn share(&self) -> f32 {
        (self.share.load(Relaxed) as f64 / WHOLE).min(1.) as f32
    }
    pub fn current(&self) -> PathBuf {
        lock(&self.current).clone()
    }
    pub fn unread(&self) -> Vec<Unread> {
        let mut unread = lock(&self.unread).clone();
        unread.sort_by(|a, b| a.path.cmp(&b.path));
        unread
    }
    /// What was found so far, in the order it was found, with sizes that still grow.
    /// Versions are left out.
    pub fn so_far(&self, rules: &Rules) -> Vec<Item> {
        report::build(rules, self.hits(), false)
    }
    pub(crate) fn hits(&self) -> Vec<Hit> {
        let found = lock(&self.found);
        let hit = |f: &Found| Hit {
            rule: f.rule,
            path: f.path.clone(),
            bytes: match &f.size {
                Size::Folder(folder) => folder.size.load(Relaxed),
                Size::File(bytes) => *bytes,
            },
        };
        found.iter().map(hit).collect()
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Relaxed)
    }
}

/// A visited folder. Its size includes everything below it once the walk ends.
#[derive(Debug)]
struct Folder {
    parent: Option<Arc<Folder>>,
    size: AtomicU64,
}

#[derive(Debug)]
enum Size {
    Folder(Arc<Folder>),
    File(u64),
}

#[derive(Debug)]
struct Found {
    rule: usize,
    path: PathBuf,
    size: Size,
}

pub(crate) struct Hit {
    pub rule: usize,
    pub path: PathBuf,
    pub bytes: u64,
}

type Child = (PathBuf, Arc<Folder>);

/// A folder to visit and how much of the whole scan it stands for.
type Job = (Child, f64);

/// Folders waiting for a thread, and how many are waiting or being visited.
#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    open: usize,
}

struct Walk<'a> {
    rules: &'a Rules,
    /// What the user wants to be left out.
    skip: Vec<String>,
    /// Left out as well, unless the scan starts there.
    system: Vec<String>,
    progress: &'a Progress,
    queue: Mutex<Queue>,
    changed: Condvar,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn lower(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', std::path::MAIN_SEPARATOR_STR)
        .trim_end_matches(SEPARATOR)
        .to_lowercase()
}

/// Whether `path` is `folder` or lies below it, ignoring case.
pub fn is_within(path: &Path, folder: &Path) -> bool {
    lower(path)
        .strip_prefix(&lower(folder))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(SEPARATOR))
}

/// Makes roots absolute and drops any that lie inside another, so nothing counts twice. A scan
/// never goes from one drive to another, so a drive below another one stays.
pub(crate) fn clean_roots(roots: &[PathBuf], drives: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = roots
        .iter()
        .map(|r| std::path::absolute(r).unwrap_or_else(|_| r.clone()))
        .collect();
    roots.sort_by_key(|r| lower(r).len());
    let mut kept: Vec<PathBuf> = Vec::new();
    for root in roots {
        let around = kept.iter().filter(|k| is_within(&root, k));
        if around.max_by_key(|k| k.as_os_str().len()).is_none_or(|k| drives.contains(&root) && *k != root) {
            kept.push(root);
        }
    }
    kept
}

pub(crate) fn walk(
    rules: &Rules,
    roots: &[PathBuf],
    options: &Options,
    progress: &Progress,
) -> Option<Vec<Hit>> {
    let skip: Vec<String> = options.skip.iter().map(|s| lower(s)).collect();
    let system = Os::places_to_skip(roots, options.include_windows).iter().map(|s| lower(s)).collect();
    let jobs: Vec<Job> = roots
        .iter()
        .map(|r| {
            let folder = Folder { parent: None, size: AtomicU64::new(0) };
            ((r.clone(), Arc::new(folder)), 1. / roots.len() as f64)
        })
        .collect();
    let walk = Walk {
        rules,
        skip,
        system,
        progress,
        queue: Mutex::new(Queue { open: jobs.len(), jobs }),
        changed: Condvar::new(),
    };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().max(4));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| walk.work());
        }
    });
    if progress.is_cancelled() {
        return None;
    }
    Some(progress.hits())
}

/// Without this, a thread that panics would leave the others waiting forever.
struct StopOnPanic<'a>(&'a Walk<'a>);

impl Drop for StopOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.progress.cancel();
            let _queue = lock(&self.0.queue);
            self.0.changed.notify_all();
        }
    }
}

impl Walk<'_> {
    fn work(&self) {
        let _guard = StopOnPanic(self);
        let mut children = Vec::new();
        loop {
            let (job, share) = {
                let mut queue = lock(&self.queue);
                loop {
                    if self.progress.is_cancelled() || queue.open == 0 {
                        // Wake the threads still waiting, so they stop as well.
                        self.changed.notify_all();
                        return;
                    }
                    if let Some(job) = queue.jobs.pop() {
                        break job;
                    }
                    queue = self.changed.wait(queue).unwrap_or_else(|e| e.into_inner());
                }
            };
            self.visit(&job.0, &job.1, &mut children);
            let each = share / (children.len() + 1) as f64;
            self.progress.share.fetch_add((each * WHOLE) as u64, Relaxed);
            let mut queue = lock(&self.queue);
            queue.open = queue.open + children.len() - 1;
            let wake = children.len() > 1 || queue.open == 0;
            queue.jobs.extend(children.drain(..).map(|child| (child, each)));
            drop(queue);
            if wake {
                self.changed.notify_all();
            }
        }
    }

    fn visit(&self, path: &Path, folder: &Arc<Folder>, children: &mut Vec<Child>) {
        let path_lower = lower(path);
        if self.skip.contains(&path_lower) || folder.parent.is_some() && self.system.contains(&path_lower) {
            return;
        }
        let (mut size, mut files) = (0, 0);
        let mut best: Option<usize> = None;
        let many_tools = Os::holds_many_tools(path);
        let listed = Os::list(path, |entry| {
            let name = entry.name.to_string_lossy().to_lowercase();
            for &id in self.rules.by_entry.get(&name).into_iter().flatten() {
                if !many_tools && best.is_none_or(|b| id < b) && self.contents_match(id, path) {
                    best = Some(id);
                }
            }
            if entry.is_link {
                return;
            }
            if entry.is_dir {
                let child = Folder { parent: Some(folder.clone()), size: AtomicU64::new(0) };
                children.push((path.join(&entry.name), Arc::new(child)));
                return;
            }
            files += 1;
            size += entry.size;
            if !entry.cloud_only && let Some(rule) = self.file_rule(&name) {
                self.add(Found { rule, path: path.join(&entry.name), size: Size::File(entry.size) });
            }
        });
        if let Err(e) = listed {
            self.unread(path, &e);
            return;
        }
        if let Ok(mut current) = self.progress.current.try_lock() {
            current.clone_from(&path.to_path_buf());
        }
        let rule = best.or_else(|| self.folder_rule(&path_lower));
        if let Some(rule) = rule {
            self.add(Found { rule, path: path.into(), size: Size::Folder(folder.clone()) });
        }
        self.progress.folders.fetch_add(1, Relaxed);
        self.progress.files.fetch_add(files, Relaxed);
        let mut up = Some(folder);
        while let Some(f) = up {
            f.size.fetch_add(size, Relaxed);
            up = f.parent.as_ref();
        }
    }

    fn add(&self, found: Found) {
        self.progress.matches.fetch_add(1, Relaxed);
        lock(&self.progress.found).push(found);
    }

    fn unread(&self, path: &Path, error: &std::io::Error) {
        self.progress.unreadable.fetch_add(1, Relaxed);
        let why = match error.kind() {
            std::io::ErrorKind::PermissionDenied => format!("{} denied access.", Os::NAME),
            std::io::ErrorKind::NotFound => "It was gone by the time SDK Sweep got there.".into(),
            _ => error.to_string(),
        };
        let mut unread = lock(&self.progress.unread);
        if unread.len() < MOST_UNREAD {
            unread.push(Unread { path: path.into(), why });
        }
    }

    fn contents_match(&self, id: usize, dir: &Path) -> bool {
        let Match::Contents { all, any, none } = &self.rules.list[id].matches else {
            return false;
        };
        let has = |p: &String| Os::exists(&dir.join(p));
        all.iter().all(has) && !none.iter().any(has) && (any.is_empty() || any.iter().any(has))
    }

    fn folder_rule(&self, path_lower: &str) -> Option<usize> {
        let name = path_lower.rsplit(SEPARATOR).next()?;
        self.rules.by_folder.get(name)?.iter().copied().find(|id| {
            matches!(&self.rules.list[*id].matches, Match::PathEnd(end)
                if path_lower.strip_suffix(end.as_str()).is_some_and(|rest| rest.ends_with(SEPARATOR)))
        })
    }

    fn file_rule(&self, name: &str) -> Option<usize> {
        self.rules.by_file.get(name).copied().or_else(|| {
            self.rules.patterns.iter().copied().find(|id| {
                matches!(&self.rules.list[*id].matches, Match::FilePattern(before, after)
                    if name.len() >= before.len() + after.len()
                        && name.starts_with(before.as_str())
                        && name.ends_with(after.as_str()))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn roots_inside_other_roots_are_dropped() {
        let roots = [r"C:\Work\app", r"C:\work", r"C:\Workshop", r"C:\Work\"].map(PathBuf::from);
        let kept = clean_roots(&roots, &[]);
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert!(kept.contains(&PathBuf::from(r"C:\Workshop")));
        assert_eq!(clean_roots(&[r"C:\Work".into(), r"C:\".into()], &[]), [PathBuf::from(r"C:\")]);
    }

    #[cfg(not(windows))]
    #[test]
    fn roots_inside_other_roots_are_dropped() {
        let roots = ["/Work/app", "/work", "/Workshop", "/Work/"].map(PathBuf::from);
        let kept = clean_roots(&roots, &[]);
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert!(kept.contains(&PathBuf::from("/Workshop")));
        assert_eq!(clean_roots(&["/Work".into(), "/".into()], &[]), [PathBuf::from("/")]);
        // Another drive stays, but only once and without its folders.
        let drives = ["/", "/Volumes/Work"].map(PathBuf::from);
        let roots = ["/", "/Users", "/Volumes/Work", "/Volumes/Work", "/Volumes/Work/a"].map(PathBuf::from);
        assert_eq!(clean_roots(&roots, &drives), drives);
        assert!(is_within(Path::new("/Users/me"), Path::new("/")));
        assert!(!is_within(Path::new("/"), Path::new("/Users/me")));
        // A backslash is an ordinary character here.
        assert!(!is_within(Path::new(r"/a\b"), Path::new("/a")));
    }
}
