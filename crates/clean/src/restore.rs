//! Puts back what a cleaning moved to the Recycle Bin.
use std::path::{Path, PathBuf};
use std::{fs, io};

use sweep_scan::is_within;

use crate::history::{Log, Past};
use crate::platform::{Os, Platform};
use crate::remove::Outcome;
use crate::review::Limits;

/// The one obstacle the user can do something about.
const TAKEN: &str = "A new folder is already there. Move or rename it, then restore again.";

/// The note Windows keeps next to each folder in the bin: `$Iabc` for `$Rabc`.
fn note_of(place: &Path) -> Option<PathBuf> {
    let name = place.file_name()?.to_str()?;
    Some(place.with_file_name(format!("$I{}", name.strip_prefix("$R")?)))
}

/// Where the note says the folder came from.
fn origin(note: &Path) -> Option<PathBuf> {
    let data = fs::read(note).ok()?;
    // Version, size and date take 8 bytes each. Since Windows 10 the length of the path follows.
    let version = u64::from_le_bytes(data.get(..8)?.try_into().ok()?);
    let start = match version {
        1 => 24,
        2 => 28,
        _ => return None,
    };
    let text = data.get(start..)?.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c));
    let text: Vec<u16> = text.take_while(|c| *c != 0).collect();
    Some(String::from_utf16(&text).ok()?.into())
}

fn problem(past: &Past, limits: &Limits) -> Option<String> {
    if !crate::CAN_CLEAN {
        return Some(crate::NOT_HERE.into());
    }
    let Some(Outcome::Recycled { place, id, .. }) = &past.outcome else {
        return Some(format!("It was not moved to the {}.", Os::BIN));
    };
    if !limits.only.is_empty() && !limits.only.iter().any(|o| is_within(&past.path, o)) {
        return Some("It is outside the folders SDK Sweep was started with.".into());
    }
    if Os::ONLY_BIN {
        if !Os::still_in_bin(place, *id) {
            return Some(format!("It is no longer in the {}.", Os::BIN));
        }
        return fs::symlink_metadata(&past.path).is_ok().then(|| TAKEN.into());
    }
    let in_bin = place.components().any(|c| c.as_os_str().eq_ignore_ascii_case("$Recycle.Bin"));
    if !in_bin || !fs::symlink_metadata(place).is_ok_and(|m| m.is_dir()) {
        return Some("It is no longer in the Recycle Bin.".into());
    }
    // The bin can reuse a name, so make sure this is still the same folder.
    let from = note_of(place).and_then(|note| origin(&note));
    if !from.is_some_and(|f| is_within(&f, &past.path) && is_within(&past.path, &f)) {
        return Some("The Recycle Bin holds something else there now.".into());
    }
    if fs::symlink_metadata(&past.path).is_ok() {
        return Some(TAKEN.into());
    }
    None
}

/// Whether [`restore`] would try it.
pub fn can_restore(past: &Past, limits: &Limits) -> bool {
    problem(past, limits).is_none()
}

/// Whether only a new folder in the old place keeps [`restore`] from working, and what to
/// say then.
pub fn restore_blocked(past: &Past, limits: &Limits) -> Option<String> {
    problem(past, limits).filter(|why| why == TAKEN)
}

/// Moves an item back to where it was. Never replaces anything that is there now.
pub fn restore(past: &Past, limits: &Limits, history: &Path) -> io::Result<Outcome> {
    if !crate::CAN_CLEAN {
        return Err(crate::not_here());
    }
    let mut log = Log::open(history)?;
    let outcome = match (problem(past, limits), &past.outcome) {
        (None, Some(Outcome::Recycled { bytes, place, .. })) => {
            log.start(&past.path, &past.name)?;
            let parent = past.path.parent().unwrap_or(Path::new(""));
            match fs::create_dir_all(parent).and_then(|()| Os::put_back(place, &past.path)) {
                Ok(()) => {
                    // Without its folder the note is only an empty entry in the bin.
                    if let Some(note) = note_of(place) {
                        let _ = fs::remove_file(note);
                    }
                    Outcome::Restored { bytes: *bytes }
                }
                Err(e) => Outcome::Skipped { why: format!("It could not be restored: {e}") },
            }
        }
        (why, _) => Outcome::Skipped { why: why.unwrap_or_default() },
    };
    let _ = log.end(&past.path, &past.name, &outcome);
    Ok(outcome)
}
