//! Looks at what is about to be cleaned and decides how. Changes nothing.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, SystemTime};

use sweep_scan::{
    Category, Item, Options, Progress as ScanProgress, Rules, Shared, is_within, may_share, measure, scan,
    shared_between, together,
};

use crate::copies::{copy_refusal, copy_warnings};
use crate::facts::{self, Facts};
use crate::git;
use crate::keep::Keeps;
use crate::project::project_refusal;
use crate::status::{RUST_OUTPUT, confirmed, own_files, status};
use crate::tools::{self, Tool};
use crate::uninstall::Installed;
use crate::platform::{Id, Os, Platform};

/// What a cleaning may touch.
#[derive(Clone, Debug, Default)]
pub struct Limits {
    pub keeps: Keeps,
    /// If not empty, nothing outside these folders is ever cleaned.
    pub only: Vec<PathBuf>,
    /// Folders the user wants to be left alone. Nothing in or around them is cleaned.
    pub skip: Vec<PathBuf>,
    /// Folders that hold projects and are none themselves, besides `HOLDS_PROJECTS`.
    pub holds_projects: Vec<PathBuf>,
    /// Moves caches to the Recycle Bin that would be deleted for good otherwise.
    pub caches_to_bin: bool,
}

#[derive(Clone, Debug)]
pub enum Method {
    /// The tool's own command.
    Command(Tool),
    Delete,
    Recycle,
    /// Meant for the Recycle Bin, but there isn't enough room in it.
    TooBig,
    /// Will not be cleaned, for this reason.
    Blocked(String),
}

/// One item of a review. Read-only, so a review can't be altered after the checks.
#[derive(Clone, Debug)]
pub struct Entry {
    pub(crate) item: Item,
    pub(crate) method: Method,
    pub(crate) warnings: Vec<String>,
    pub(crate) seen: Option<Seen>,
    pub(crate) kind: Kind,
    /// Work that exists nowhere else.
    pub(crate) losses: Vec<String>,
}

/// What an entry is, which decides the rules for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A cache, build output or dependencies.
    Cleanable,
    /// An SDK without an uninstaller, see `copies`.
    Copy,
    /// A whole project, see `project`.
    Project,
}

/// What was there at the time of the review.
#[derive(Clone, Debug)]
pub(crate) struct Seen {
    pub facts: Facts,
    pub id: Id,
    /// Its size with every file counted once. `facts.bytes` counts each name.
    pub bytes: u64,
    /// What removing it gives back.
    pub freed: u64,
}

impl Entry {
    pub fn item(&self) -> &Item {
        &self.item
    }
    pub fn method(&self) -> &Method {
        &self.method
    }
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
    pub fn bytes(&self) -> u64 {
        self.seen.as_ref().map_or(self.item.bytes, |s| s.bytes)
    }
    /// What removing it gives back, once it is out of the Recycle Bin as well.
    pub fn freed(&self) -> u64 {
        self.seen.as_ref().map_or(self.item.freed, |s| s.freed)
    }
    /// Work that exists nowhere else. If there is any, cleaning needs [`Review::accept_losses`].
    pub fn losses(&self) -> &[String] {
        &self.losses
    }
    pub fn whole_project(&self) -> bool {
        self.kind == Kind::Project
    }
    pub fn blocked(&self) -> bool {
        matches!(self.method, Method::Blocked(_))
    }
}

/// The result of [`review`], and the only thing [`crate::clean`] accepts.
#[derive(Clone, Debug)]
pub struct Review {
    pub(crate) entries: Vec<Entry>,
    pub(crate) shared: Vec<Shared>,
    pub(crate) losses_accepted: bool,
}

impl Review {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
    /// What removing all of these entries together gives back, including files that they
    /// share with each other.
    pub fn freed_by(&self, chosen: impl Fn(&Entry) -> bool) -> u64 {
        let entries: Vec<&Entry> = self.entries.iter().filter(|e| chosen(e)).collect();
        let alone: u64 = entries.iter().map(|e| e.freed()).sum();
        alone + together(&self.shared, |path| entries.iter().any(|e| e.item.path == path))
    }
    /// Records whether the user agreed to lose what [`Entry::losses`] lists.
    pub fn accept_losses(&mut self, accepted: bool) {
        self.losses_accepted = accepted;
    }
    pub fn losses_accepted(&self) -> bool {
        self.losses_accepted
    }
    /// Whether something in it still needs [`Review::accept_losses`].
    pub fn needs_acceptance(&self) -> bool {
        !self.losses_accepted && self.entries.iter().any(|e| !e.blocked() && !e.losses.is_empty())
    }
    /// Leaves an item out.
    pub fn remove(&mut self, path: &Path) {
        self.entries.retain(|e| e.item.path != path);
    }
}

/// Folders that must stay whatever a rule matched.
pub(crate) fn off_limits(path: &Path) -> Option<&'static str> {
    let folder = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    if !path.is_absolute() || path.parent().is_none_or(|p| p.parent().is_none()) {
        return Some("It is a drive or a folder directly on one.");
    }
    let system = ["windir", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData"];
    if system.iter().filter_map(|n| folder(n)).any(|f| is_within(path, &f)) {
        return Some("It is in a folder that belongs to Windows or to installed programs.");
    }
    if let Some(why) = Os::off_limits(path) {
        return Some(why);
    }
    let personal = ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "PUBLIC", "OneDrive"];
    if personal.iter().filter_map(|n| folder(n)).any(|f| is_within(&f, path)) {
        return Some("It holds your personal folders.");
    }
    if std::env::current_exe().is_ok_and(|exe| is_within(&exe, path)) {
        return Some("SDK Sweep is running from inside it.");
    }
    // Docker keeps volumes in several places, so nothing of it is touched.
    let docker = path.components().any(|c| {
        let name = c.as_os_str().to_string_lossy().to_lowercase();
        matches!(name.as_str(), "docker" | ".docker" | "dockerdesktop" | "wsl")
    });
    docker.then_some("It belongs to Docker or WSL and may hold data.")
}

/// Reasons that don't need a look at the contents.
fn refusal_of_status(item: &Item) -> Option<String> {
    let (status, why) = status(item);
    (!status.can_clean()).then_some(why)
}

/// Why an item can't be cleaned, as far as that shows without looking into it.
pub fn refusal(item: &Item, limits: &Limits) -> Option<String> {
    refusal_of_status(item).or_else(|| out_of_bounds(item, limits)).or_else(|| off_limits(&item.path).map(Into::into))
}

/// What the user ruled out.
pub(crate) fn out_of_bounds(item: &Item, limits: &Limits) -> Option<String> {
    if !crate::CAN_CLEAN {
        return Some(crate::NOT_HERE.into());
    }
    if limits.keeps.protects(&item.path) {
        return Some("You marked it, or something in it, as Keep.".into());
    }
    if limits.skip.iter().any(|s| is_within(&item.path, s) || is_within(s, &item.path)) {
        return Some("It is in, or around, a folder that SDK Sweep should skip.".into());
    }
    if !limits.only.is_empty() && !limits.only.iter().any(|o| is_within(&item.path, o)) {
        return Some("It is outside the folders SDK Sweep was started with.".into());
    }
    None
}

/// Why an item of some kind can't go, as far as that shows without looking into it.
pub(crate) fn refusal_for(kind: Kind, item: &Item, limits: &Limits) -> Option<String> {
    match kind {
        Kind::Cleanable => refusal(item, limits),
        Kind::Copy => copy_refusal(item, &Installed::read(), limits),
        Kind::Project => project_refusal(&item.path, limits),
    }
}

/// Checks the folder itself: that it is where it says, is still what the scan found
/// and holds nothing of the user's own.
pub(crate) fn examine(
    item: &Item,
    kind: Kind,
    rules: &Rules,
    cancel: &AtomicBool,
) -> Option<Result<(Seen, Vec<String>), String>> {
    let gone = || Some(Err("It is not there any more.".to_string()));
    let Ok(info) = std::fs::symlink_metadata(&item.path) else { return gone() };
    if info.file_type().is_symlink() {
        return Some(Err("It is a link to another folder.".into()));
    }
    if !info.is_dir() {
        return Some(Err("Single files are not cleaned.".into()));
    }
    // A link further up would lead somewhere else than the path says.
    let real = std::fs::canonicalize(&item.path);
    let direct = real.is_ok_and(|r| {
        let r = r.to_string_lossy().trim_start_matches(r"\\?\").to_string();
        is_within(Path::new(&r), &item.path) && is_within(&item.path, Path::new(&r))
    });
    if !direct {
        return Some(Err("Its path leads through a link.".into()));
    }
    if sweep_scan::cloud_only(&info) || Os::is_synced(&item.path) {
        return Some(Err("It is synced with a cloud service, so it would go on your other devices too.".into()));
    }
    let (Ok(entries), Ok(id)) = (facts::entries(&item.path), Os::id(&item.path)) else {
        return Some(Err("It can't be opened.".into()));
    };
    let own = own_files(item, &entries);
    // A project is nothing but the user's own files.
    if !own.is_empty() && kind != Kind::Project {
        let list = own.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        return Some(Err(format!("It also holds files that look like your own: {list}")));
    }
    let facts = match facts::read(&item.path, cancel)? {
        Ok(facts) => facts,
        Err(e) => return Some(Err(format!("It can't be read: {e}"))),
    };
    if let Some(image) = &facts.disk_image {
        let name = image.file_name().unwrap_or_default().to_string_lossy().into_owned();
        return Some(Err(format!("It holds a virtual disk: {name}")));
    }
    if facts.online > 0 && Os::ONLY_BIN {
        return Some(Err("Some of it is only in the cloud, and would be removed there too.".into()));
    }
    if facts.unreadable > 0 {
        return Some(Err("Parts of it can't be read, so it can't be checked.".into()));
    }
    if kind == Kind::Project {
        let space = measure(&item.path, &ScanProgress::default())?;
        return Some(Ok((Seen { facts, id, bytes: space.bytes, freed: space.freed }, entries)));
    }
    let options = Options { roots: vec![item.path.clone()], ..Default::default() };
    let again = scan(rules, &options, &ScanProgress::default())?;
    let Some(found) = again.items.into_iter().find(|i| {
        i.path == item.path && i.name == item.name && i.category == item.category
    }) else {
        return Some(Err(format!("It is not recognized as {} any more.", item.name)));
    };
    Some(Ok((Seen { facts, id, bytes: found.bytes, freed: found.freed }, entries)))
}

/// Checks the chosen items and says what would happen to each. `None` if cancelled.
pub fn review(items: &[Item], limits: &Limits, cancel: &AtomicBool) -> Option<Review> {
    review_with(items, limits, cancel, Kind::Cleanable)
}

/// Reviews items under the rules for their kind.
pub(crate) fn review_with(
    items: &[Item],
    limits: &Limits,
    cancel: &AtomicBool,
    kind: Kind,
) -> Option<Review> {
    let rules = Rules::built_in();
    let programs = Os::running_programs();
    let mut space: HashMap<PathBuf, u64> = HashMap::new();
    let mut entries: Vec<Entry> = Vec::new();
    for item in items {
        let mut entry = Entry {
            item: item.clone(),
            method: Method::Recycle,
            warnings: Vec::new(),
            seen: None,
            kind,
            losses: Vec::new(),
        };
        let overlaps = entries.iter().any(|e| {
            is_within(&item.path, &e.item.path) || is_within(&e.item.path, &item.path)
        });
        let refused = refusal_for(kind, item, limits);
        let checked = match refused {
            Some(why) => Err(why),
            None if overlaps => Err("It overlaps another chosen item.".into()),
            None => examine(item, kind, &rules, cancel)?,
        };
        match checked {
            Err(why) => entry.method = Method::Blocked(why),
            Ok((seen, names)) => {
                let facts = &seen.facts;
                match kind {
                    Kind::Cleanable => {}
                    Kind::Copy => entry.warnings = copy_warnings(item),
                    Kind::Project => entry.losses = git::losses(&item.path),
                }
                if item.name == RUST_OUTPUT {
                    let programs = facts::finished_programs(&item.path);
                    let shown = programs.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
                    match programs.len() {
                        0 => {}
                        1..=3 => entry.warnings.push(format!("Holds finished programs: {shown}")),
                        n => entry
                            .warnings
                            .push(format!("Holds finished programs: {shown} and {} more", n - 3)),
                    }
                }
                let day = Duration::from_secs(24 * 60 * 60);
                if facts.changed + day > SystemTime::now() {
                    entry.warnings.push("Changed in the last 24 hours".into());
                }
                if let Some(p) = programs.iter().find(|p| is_within(p, &item.path)) {
                    let name = p.file_name().unwrap_or_default().to_string_lossy();
                    entry.warnings.push(format!("In use: {name} is running from it"));
                }
                if facts.online > 0 {
                    entry.warnings.push("Has files that are only online, and deletes them there".into());
                }
                let to_bin = limits.caches_to_bin && item.category == Category::PackageCache;
                entry.method = if kind == Kind::Cleanable && !Os::ONLY_BIN && !to_bin && confirmed(item, &names) {
                    tools::command(item).map_or(Method::Delete, Method::Command)
                } else {
                    let drive = Os::drive_of(&item.path).unwrap_or_default();
                    let left =
                        space.entry(drive.clone()).or_insert_with(|| Os::bin_space(&drive));
                    if facts.bytes < *left {
                        *left -= facts.bytes;
                        Method::Recycle
                    } else {
                        match kind {
                            Kind::Cleanable => Method::TooBig,
                            Kind::Copy => Method::Blocked(
                                "It doesn't fit in the Recycle Bin, and SDK Sweep never deletes SDKs for good."
                                    .into(),
                            ),
                            Kind::Project => Method::Blocked(
                                "It doesn't fit in the Recycle Bin. Clean its dependencies first.".into(),
                            ),
                        }
                    }
                };
                entry.seen = Some(seen);
            }
        }
        entries.push(entry);
    }
    let sharing = entries.iter().filter(|e| !e.blocked() && may_share(&e.item.name, &e.item.path));
    let sharing: Vec<PathBuf> = sharing.map(|e| e.item.path.clone()).collect();
    if cancel.load(Relaxed) {
        return None;
    }
    let shared = shared_between(&sharing, &ScanProgress::default())?;
    Some(Review { entries, shared, losses_accepted: false })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn important_places_are_off_limits() {
        let home = std::env::var("USERPROFILE").unwrap();
        for path in [
            r"C:\".to_string(),
            r"C:\node_modules".into(),
            r"C:\Windows\Temp\node_modules".into(),
            r"C:\Program Files\App\npm-cache".into(),
            home.clone(),
            format!(r"{home}\AppData"),
            format!(r"{home}\AppData\Local\Docker\npm-cache"),
            r"relative\node_modules".into(),
            std::env::current_exe().unwrap().parent().unwrap().display().to_string(),
        ] {
            assert!(off_limits(Path::new(&path)).is_some(), "{path}");
        }
        assert!(off_limits(Path::new(&format!(r"{home}\projects\a\node_modules"))).is_none());
    }
}
