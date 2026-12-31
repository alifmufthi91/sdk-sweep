//! Finds SDKs, runtimes, package caches and project dependencies, with their size.
//!
//! Read-only: it lists folders and reads version information. Nothing here can
//! change or delete a file.
//!
//! What to look for comes from `signatures.json`, see [`Rules`].

mod links;
mod platform;
mod report;
mod rules;
mod version;
mod walk;

pub use links::{Shared, Space, may_share, measure, shared_between, together};
pub use report::{Category, Item, Report, Total, size_label};
pub use rules::{Rules, RulesError};
pub use walk::{Progress, Unread, is_within};

use std::path::{Path, PathBuf};
use std::time::Instant;

use platform::{Os, Platform};

/// Every drive a scan of everything looks through.
pub fn fixed_drives() -> Vec<PathBuf> {
    Os::fixed_drives()
}

/// Places a scan of everything stays out of, such as the folders of cloud services.
pub fn places_to_skip() -> Vec<PathBuf> {
    Os::places_to_skip(&Os::fixed_drives(), false)
}

/// Whether the contents are only in the cloud. Opening it would download them.
pub fn cloud_only(info: &std::fs::Metadata) -> bool {
    Os::cloud_only(info)
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Folders to scan. Empty means every fixed drive.
    pub roots: Vec<PathBuf>,
    /// Never looked into, and left out of the size of folders around them.
    pub skip: Vec<PathBuf>,
    /// The folders of the system itself are skipped unless this is set.
    pub include_windows: bool,
}

/// Scans on several threads and blocks until done. Run it off the interface
/// thread and watch or cancel it through `progress`.
/// Returns `None` if it was cancelled, because partial sizes would mislead.
pub fn scan(rules: &Rules, options: &Options, progress: &Progress) -> Option<Report> {
    let start = Instant::now();
    let roots = if options.roots.is_empty() {
        Os::fixed_drives()
    } else {
        walk::clean_roots(&options.roots, &Os::fixed_drives())
    };
    let hits = walk::walk(rules, &roots, options, progress)?;
    let mut items = report::build(rules, hits, true);
    let shared = links::correct(&mut items, &options.skip, progress)?;
    report::sort(&mut items);
    Some(Report::new(items, roots, progress, start.elapsed(), shared))
}

/// Scans only `folders` again and returns `old` with everything in them replaced.
/// A folder inside a listed item rescans that whole item, so its size stays right.
/// Never looks outside the folders `old` covered. Only `skip` is used of the options.
/// Blocks and can be cancelled like [`scan`].
pub fn rescan(
    rules: &Rules,
    old: &Report,
    folders: &[PathBuf],
    options: &Options,
    progress: &Progress,
) -> Option<Report> {
    let start = Instant::now();
    let covered = folders.iter().flat_map(|folder| {
        if old.roots.iter().any(|r| is_within(folder, r)) {
            // Drives below it are scanned on their own.
            let below = old.roots.iter().filter(|r| is_within(r, folder) && *r != folder);
            std::iter::once(folder).chain(below).cloned().collect::<Vec<_>>()
        } else {
            old.roots.iter().filter(|r| is_within(r, folder)).cloned().collect()
        }
    });
    let widest = |folder: PathBuf| {
        let around = old.items.iter().map(|i| &i.path).filter(|p| is_within(&folder, p));
        around.min_by_key(|p| p.as_os_str().len()).cloned().unwrap_or(folder)
    };
    let targets = walk::clean_roots(&covered.map(widest).collect::<Vec<_>>(), &old.roots);
    let replaced = |path: &Path| targets.iter().any(|t| is_within(path, t));
    let (before, mut items): (Vec<_>, Vec<_>) =
        old.items.iter().cloned().partition(|i| replaced(&i.path));

    let roots: Vec<PathBuf> = targets.iter().filter(|t| t.is_dir()).cloned().collect();
    let found = report::build(rules, walk::walk(rules, &roots, options, progress)?, true);
    // Whatever shares files with these frees more or less now, even if it wasn't scanned.
    let sharing = found.iter().any(|i| links::may_share(&i.name, &i.path))
        || before.iter().any(|i| i.freed < i.bytes)
        || old.shared.iter().any(|s| s.folders.iter().any(|f| replaced(f)));
    items.extend(found);
    // Single files, such as disk images, only need their size read again.
    items.extend(before.into_iter().filter(|i| targets.contains(&i.path)).filter_map(|i| {
        let info = std::fs::metadata(&i.path).ok().filter(|m| m.is_file())?;
        let bytes = Os::size_of(&info);
        Some(Item { bytes, freed: bytes, ..i })
    }));
    let shared =
        if sharing { links::correct(&mut items, &options.skip, progress)? } else { old.shared.clone() };
    report::sort(&mut items);
    Some(Report { items, shared, took: start.elapsed(), ..old.clone() })
}
