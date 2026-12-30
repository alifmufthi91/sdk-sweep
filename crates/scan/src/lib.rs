//! Finds SDKs, runtimes, package caches and project dependencies, with their size.
//!
//! Read-only: it lists folders and reads version information. Nothing here can
//! change or delete a file.
//!
//! What to look for comes from `signatures.json`, see [`Rules`].

mod links;
mod report;
mod rules;
mod version;
mod walk;
mod win;

pub use links::{Space, may_share, measure};
pub use report::{Category, Item, Report, Total, size_label};
pub use rules::{Rules, RulesError};
pub use walk::{Progress, is_within};

use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Folders to scan. Empty means every fixed drive.
    pub roots: Vec<PathBuf>,
    /// The Windows folder is skipped unless this is set.
    pub include_windows: bool,
}

/// Scans on several threads and blocks until done. Run it off the interface
/// thread and watch or cancel it through `progress`.
/// Returns `None` if it was cancelled, because partial sizes would mislead.
pub fn scan(rules: &Rules, options: &Options, progress: &Progress) -> Option<Report> {
    let start = Instant::now();
    let roots = if options.roots.is_empty() {
        win::fixed_drives()
    } else {
        walk::clean_roots(&options.roots)
    };
    let hits = walk::walk(rules, &roots, options.include_windows, progress)?;
    let items = report::build(rules, hits, progress)?;
    Some(Report::new(items, roots, progress, start.elapsed()))
}

/// Scans only `folders` again and returns `old` with everything in them replaced.
/// A folder inside a listed item rescans that whole item, so its size stays right.
/// Never looks outside the folders `old` covered.
/// Blocks and can be cancelled like [`scan`].
pub fn rescan(
    rules: &Rules,
    old: &Report,
    folders: &[PathBuf],
    progress: &Progress,
) -> Option<Report> {
    let start = Instant::now();
    let covered = folders.iter().flat_map(|folder| {
        if old.roots.iter().any(|r| is_within(folder, r)) {
            vec![folder.clone()]
        } else {
            old.roots.iter().filter(|r| is_within(r, folder)).cloned().collect()
        }
    });
    let widest = |folder: PathBuf| {
        let around = old.items.iter().map(|i| &i.path).filter(|p| is_within(&folder, p));
        around.min_by_key(|p| p.as_os_str().len()).cloned().unwrap_or(folder)
    };
    let targets = walk::clean_roots(&covered.map(widest).collect::<Vec<_>>());
    let replaced = |path: &Path| targets.iter().any(|t| is_within(path, t));
    let (before, mut items): (Vec<_>, Vec<_>) =
        old.items.iter().cloned().partition(|i| replaced(&i.path));

    let roots: Vec<PathBuf> = targets.iter().filter(|t| t.is_dir()).cloned().collect();
    items.extend(report::build(
        rules,
        walk::walk(rules, &roots, false, progress)?,
        progress,
    )?);
    // Single files, such as disk images, only need their size read again.
    items.extend(before.into_iter().filter(|i| targets.contains(&i.path)).filter_map(|i| {
        let info = std::fs::metadata(&i.path).ok().filter(|m| m.is_file())?;
        Some(Item { bytes: info.len(), freed: info.len(), ..i })
    }));
    report::sort(&mut items);
    Some(Report { items, took: start.elapsed(), ..old.clone() })
}
