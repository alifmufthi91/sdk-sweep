//! When each project was last worked on, judged by its own files.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, SystemTime};

use sweep_scan::Report;

use crate::data;

/// Projects without a change for this long count as idle. They may still be in use:
/// running a program doesn't change its files.
static IDLE_MONTHS: AtomicU32 = AtomicU32::new(6);

/// Follows the settings.
pub fn set_idle(months: u32) {
    IDLE_MONTHS.store(months, Relaxed);
}

fn months(count: u32) -> Duration {
    // An average month has 30.4 days.
    Duration::from_secs(u64::from(count) * 2_629_746)
}

pub type Worked = HashMap<PathBuf, SystemTime>;

pub fn idle(worked: SystemTime) -> bool {
    worked.elapsed().is_ok_and(|age| age > months(IDLE_MONTHS.load(Relaxed)))
}

/// Looks at every project the report has dependencies of. Stays out of `skip` and of whatever
/// a scan stays out of.
pub fn last_worked(report: &Report, skip: &[PathBuf]) -> Worked {
    let skip = sweep_scan::places_to_skip().iter().chain(skip).map(|p| lower(p)).collect();
    let mut found = Worked::new();
    for item in &report.items {
        if let Some(project) = data::project(item)
            && !found.contains_key(&project)
            && let Some(time) = newest(&project, &skip)
        {
            found.insert(project, time);
        }
    }
    found
}

fn lower(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// The newest change to the project's own files. Leaves out whatever tools create, which
/// changes without anyone working on it. `None` if it has no files of its own.
fn newest(project: &Path, skip: &HashSet<String>) -> Option<SystemTime> {
    const CREATED_BY_TOOLS: [&str; 18] = [
        ".git", ".hg", ".svn", "node_modules", "target", "vendor", "venv", ".venv", "env", "dist",
        "build", "out", ".next", ".nuxt", ".gradle", ".dart_tool", "__pycache__", ".idea",
    ];
    // Changes with every commit and checkout, but not with a fetch.
    let git = project.join(".git");
    let here = fs::symlink_metadata(&git).is_ok_and(|info| !sweep_scan::cloud_only(&info));
    let log = here.then(|| fs::metadata(git.join("logs/HEAD")).and_then(|m| m.modified()).ok());
    let mut newest = log.flatten();
    let mut open = vec![project.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let (Ok(kind), Ok(info)) = (entry.file_type(), entry.metadata()) else { continue };
            if kind.is_dir() {
                // Even looking for a file in a folder that is only in the cloud would download
                // it, and may never return.
                if sweep_scan::cloud_only(&info) || skip.contains(&lower(&entry.path())) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_lowercase();
                let environment = entry.path().join("pyvenv.cfg").exists();
                if !CREATED_BY_TOOLS.contains(&name.as_str()) && !environment {
                    open.push(entry.path());
                }
            } else if kind.is_file() {
                // An unpacked archive keeps old dates, but was created here only now.
                newest = newest.max(info.modified().ok()).max(info.created().ok());
            }
        }
    }
    newest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_projects_own_files_count() {
        let root = std::env::temp_dir().join(format!("sweep-project-{}", std::process::id()));
        fs::create_dir_all(root.join("node_modules")).unwrap();
        fs::write(root.join("node_modules/new.js"), "x").unwrap();
        let empty = newest(&root, &HashSet::new());
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/main.js"), "x").unwrap();
        let used = newest(&root, &HashSet::new());
        let skipped = newest(&root, &HashSet::from([lower(&root.join("src"))]));
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(empty, None);
        assert_eq!(skipped, None);
        assert!(!idle(used.unwrap()));
        assert!(idle(SystemTime::now() - months(6) - Duration::from_secs(60)));
    }
}
