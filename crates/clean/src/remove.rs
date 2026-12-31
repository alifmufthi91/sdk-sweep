//! Carries out a review.
use std::{fs, io};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sweep_scan::Rules;

use crate::history::Log;
use crate::review::{Entry, Kind, Limits, Method, Review, examine, refusal_for};
use crate::facts;
use crate::platform::{Id, Os, Platform};

/// The rule for `LEFTOVER` finds this name.
const STAGE: &str = ".sweep-cleaning";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    /// Gone for good.
    Deleted { bytes: u64 },
    /// In the Recycle Bin, so its space isn't free yet. `place` is where it is there.
    Recycled {
        bytes: u64,
        place: PathBuf,
        /// Shows later that `place` still holds the same folder, if the bin itself doesn't.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
    },
    /// Some of it is gone and some isn't.
    Partly { bytes: u64, why: String },
    /// Removed by its own uninstaller.
    Uninstalled { bytes: u64 },
    /// Back from the Recycle Bin.
    Restored { bytes: u64 },
    /// Untouched.
    Skipped { why: String },
}

pub type Outcomes = Vec<(PathBuf, Outcome)>;

/// Shared between a cleaning and whoever watches it.
#[derive(Debug, Default)]
pub struct Progress {
    stop: AtomicBool,
    current: Mutex<Option<PathBuf>>,
    done: Mutex<Outcomes>,
}

impl Progress {
    /// Stops before the next item. The current one is finished first.
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
    pub fn stopping(&self) -> bool {
        self.stop.load(Relaxed)
    }
    pub fn current(&self) -> Option<PathBuf> {
        self.current.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn done(&self) -> Outcomes {
        self.done.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// Cleans everything in the review that isn't blocked, one item after another.
///
/// `large_for_good` allows deleting items for good that don't fit in the Recycle Bin.
/// Fails before touching anything if the log can't be written.
pub fn clean(
    review: Review,
    limits: &Limits,
    large_for_good: bool,
    history: &Path,
    progress: &Progress,
) -> io::Result<Outcomes> {
    if !crate::CAN_CLEAN {
        return Err(crate::not_here());
    }
    let mut log = Log::open(history)?;
    let rules = Rules::built_in();
    for entry in &review.entries {
        *progress.current.lock().unwrap_or_else(|e| e.into_inner()) = Some(entry.item.path.clone());
        let outcome = if progress.stopping() {
            skipped("Stopped before it.")
        } else if !entry.losses.is_empty() && !review.losses_accepted {
            skipped("It holds work that exists nowhere else, and you didn't agree to lose it.")
        } else {
            match recheck(entry, limits, &rules, large_for_good) {
                Err(why) => skipped(why),
                Ok((how, gives)) => match log.start(&entry.item.path, &entry.item.name) {
                    Err(e) => skipped(format!("The log could not be written: {e}")),
                    Ok(()) => carry_out(entry, how, gives),
                },
            }
        };
        // The item is already gone or skipped, so a failure here must not hide that.
        let _ = log.end(&entry.item.path, &entry.item.name, &outcome);
        let mut done = progress.done.lock().unwrap_or_else(|e| e.into_inner());
        done.push((entry.item.path.clone(), outcome));
    }
    *progress.current.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(progress.done())
}

fn skipped(why: impl Into<String>) -> Outcome {
    Outcome::Skipped { why: why.into() }
}

enum How<'a> {
    Command(&'a crate::tools::Tool),
    Delete,
    Recycle,
}

/// Everything the review checked, once more, right before the removal. Also returns what the
/// removal gives back, which is more if something that shared its files is gone by now.
fn recheck<'a>(
    entry: &'a Entry,
    limits: &Limits,
    rules: &Rules,
    large_for_good: bool,
) -> Result<(How<'a>, u64), String> {
    let how = match &entry.method {
        Method::Blocked(why) => return Err(why.clone()),
        Method::Command(tool) => How::Command(tool),
        Method::Delete => How::Delete,
        Method::Recycle => How::Recycle,
        Method::TooBig if large_for_good => How::Delete,
        Method::TooBig => return Err("It doesn't fit in the Recycle Bin.".into()),
    };
    if Os::ONLY_BIN && !matches!(how, How::Recycle) {
        return Err("Nothing is deleted for good on this system.".into());
    }
    // Something may have been installed or marked since the review.
    let refused = refusal_for(entry.kind, &entry.item, limits);
    if let Some(why) = refused {
        return Err(why);
    }
    if entry.kind != Kind::Cleanable && !matches!(how, How::Recycle) {
        return Err("SDKs and projects are never deleted for good.".into());
    }
    let before = entry.seen.as_ref().ok_or("It was not checked.")?;
    // Not cancellable: stopping waits for the current item.
    let (now, _) = examine(&entry.item, entry.kind, rules, &AtomicBool::new(false)).ok_or("Cancelled")??;
    if now.id != before.id {
        return Err("Another folder has taken its place since the review.".into());
    }
    if now.facts != before.facts {
        return Err("It changed since the review, so something may be using it.".into());
    }
    if matches!(how, How::Recycle) {
        let drive = Os::drive_of(&entry.item.path).unwrap_or_default();
        if now.facts.bytes >= Os::bin_space(&drive) {
            return Err("It doesn't fit in the Recycle Bin any more.".into());
        }
    }
    Ok((how, now.freed))
}

fn carry_out(entry: &Entry, how: How, gives: u64) -> Outcome {
    let Some(seen) = &entry.seen else { return skipped("It was not checked.") };
    let (path, bytes) = (&entry.item.path, seen.facts.bytes);
    // Never claims more than what is really given back.
    let freed = |gone: u64| gone.min(gives);
    if Os::ONLY_BIN {
        // Here a folder can be moved while its files are open, so moving it aside proves nothing.
        if let Some(why) = Os::in_use(path) {
            return skipped(why);
        }
        if Os::id(path).ok() != Some(seen.id) {
            return skipped("Another folder took its place at the last moment.");
        }
        return recycle(path, seen.id, bytes, gives);
    }
    // Windows refuses to move a folder while a file in it is open. Moving it aside proves
    // that none is, and keeps programs from starting to use it. Running ones are checked then.
    let stage = match Stage::move_in(path, seen.id) {
        Ok(stage) => stage,
        Err(why) => return skipped(why),
    };
    if matches!(how, How::Delete) {
        return match stage.delete() {
            Ok(()) => Outcome::Deleted { bytes: gives },
            Err((left, why)) => Outcome::Partly { bytes: freed(bytes.saturating_sub(left)), why },
        };
    }
    if let Err(why) = stage.move_back() {
        return Outcome::Partly { bytes: 0, why };
    }
    match how {
        How::Recycle => recycle(path, seen.id, bytes, gives),
        How::Command(tool) => {
            let result = tool.run();
            let left = size(path);
            let gone = freed(bytes.saturating_sub(left));
            match result {
                Ok(()) if left < 1024 * 1024 => Outcome::Deleted { bytes: gone },
                Ok(()) => Outcome::Partly {
                    bytes: gone,
                    why: format!("{} keeps the rest.", tool.label),
                },
                Err(why) if gone == 0 => skipped(why),
                Err(why) => Outcome::Partly { bytes: gone, why },
            }
        }
        How::Delete => unreachable!("handled above"),
    }
}

fn recycle(path: &Path, id: Id, bytes: u64, gives: u64) -> Outcome {
    match Os::recycle(path) {
        Ok(place) => Outcome::Recycled { bytes: gives, place, id: Os::ONLY_BIN.then_some(id.1) },
        Err(why) if size(path) == bytes => skipped(why),
        Err(why) => Outcome::Partly { bytes: bytes.saturating_sub(size(path)), why },
    }
}

fn size(path: &Path) -> u64 {
    match facts::read(path, &AtomicBool::new(false)) {
        Some(Ok(facts)) => facts.bytes,
        _ => 0,
    }
}

/// A folder moved aside, next to where it was.
struct Stage {
    folder: PathBuf,
    moved: PathBuf,
    from: PathBuf,
}

impl Stage {
    fn move_in(from: &Path, id: Id) -> Result<Self, String> {
        let (parent, name) =
            from.parent().zip(from.file_name()).ok_or("It has no folder around it.")?;
        let folder = parent.join(STAGE);
        match fs::create_dir(&folder) {
            Ok(()) => {}
            // Left by an earlier cleaning. Fine, unless it is a link to somewhere else.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let info = fs::symlink_metadata(&folder).map_err(|e| e.to_string())?;
                if !info.is_dir() || info.file_type().is_symlink() {
                    return Err(format!("{STAGE} next to it is not a normal folder."));
                }
            }
            Err(e) => return Err(format!("It can't be moved aside: {e}")),
        }
        let moved = (0..1000)
            .map(|n| folder.join(format!("{n}-{}", name.to_string_lossy())))
            .find(|p| fs::symlink_metadata(p).is_err())
            .ok_or("Too many unfinished cleanings next to it.")?;
        let stage = Self { folder, moved, from: from.into() };
        if let Err(e) = fs::rename(from, &stage.moved) {
            stage.tidy();
            return Err(match e.raw_os_error() {
                Some(5 | 32 | 33) => "It is in use by a program, or it is protected.".into(),
                _ => format!("It can't be moved aside: {e}"),
            });
        }
        // What was moved must be the folder that was checked.
        if Os::id(&stage.moved).ok() != Some(id) {
            stage.move_back()?;
            return Err("Another folder took its place at the last moment.".into());
        }
        if let Some(file) = facts::loaded(&stage.moved) {
            stage.move_back()?;
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            return Err(format!("It is in use: {name} is running."));
        }
        Ok(stage)
    }

    /// Removes the staging folder if it is empty.
    fn tidy(&self) {
        let _ = fs::remove_dir(&self.folder);
    }

    fn move_back(&self) -> Result<(), String> {
        for _ in 0..30 {
            // Never on top of something that appeared there in the meantime.
            if fs::symlink_metadata(&self.from).is_err() && fs::rename(&self.moved, &self.from).is_ok()
            {
                self.tidy();
                return Ok(());
            }
            // A virus scanner may be looking at it for a moment.
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(format!("It could not be moved back and is now at {}", self.moved.display()))
    }

    /// Removes links themselves, never what they lead to.
    fn delete(self) -> Result<(), (u64, String)> {
        let result = fs::remove_dir_all(&self.moved);
        if let Err(e) = result {
            let place = self.moved.display();
            return Err((size(&self.moved), format!("The rest is at {place}: {e}")));
        }
        self.tidy();
        Ok(())
    }
}
