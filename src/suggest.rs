//! Picks what to clean to reach a goal, starting with what is missed least.
use std::path::PathBuf;

use sweep_clean::{Limits, Status, refusal, status};
use sweep_scan::{Category, Item, Report};

use crate::data;
use crate::projects::{Worked, idle};

#[derive(Clone, Debug)]
pub struct Pick {
    pub path: PathBuf,
    pub why: &'static str,
    pub freed: u64,
}

/// How little an item would be missed, lowest first, or `None` if it isn't suggested:
/// anything that may not come back by itself, such as models and temporary files.
fn rank(item: &Item, worked: &Worked) -> Option<(u8, &'static str)> {
    let old = data::project(item).and_then(|p| worked.get(&p)).is_some_and(|t| idle(*t));
    match (status(item).0, item.category, old) {
        (Status::Safe, Category::ProjectDependencies, true) => {
            Some((0, "Build output of a project without changes for 6 months"))
        }
        (Status::Safe, Category::PackageCache, _) => Some((1, "Cache, downloaded again when needed")),
        (Status::Safe, Category::ProjectDependencies, false) => {
            Some((2, "Build output, the next build takes longer"))
        }
        (Status::Review, Category::ProjectDependencies, true) => {
            Some((3, "Packages of a project without changes for 6 months"))
        }
        _ => None,
    }
}

/// What the picks give back together, including files they share.
pub fn freed(report: &Report, picks: &[Pick]) -> u64 {
    report.freed_by(|i| picks.iter().any(|p| p.path == i.path))
}

/// Enough items to free `goal` bytes, or all suitable ones if that isn't possible.
pub fn suggest(report: &Report, worked: &Worked, limits: &Limits, goal: u64) -> Vec<Pick> {
    let mut all: Vec<(u8, Pick)> = report
        .items
        .iter()
        .filter(|i| refusal(i, limits).is_none())
        .filter_map(|i| {
            let (rank, why) = rank(i, worked)?;
            Some((rank, Pick { path: i.path.clone(), why, freed: i.freed }))
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.freed.cmp(&a.1.freed)));
    let mut picks: Vec<Pick> = Vec::new();
    for (_, pick) in all {
        if freed(report, &picks) >= goal {
            break;
        }
        picks.push(pick);
    }
    // The last ones may have made earlier small ones unnecessary. Those missed most go first.
    for i in (0..picks.len()).rev() {
        let mut fewer = picks.clone();
        fewer.remove(i);
        if freed(report, &fewer) >= goal {
            picks = fewer;
        }
    }
    picks
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};
    use sweep_clean::Keeps;

    const RUST: &str = "Rust build output (target)";

    fn report() -> Report {
        use Category::*;
        let item = |name: &str, category, freed, path: &str| Item {
            name: name.into(),
            version: String::new(),
            category,
            bytes: freed * 2,
            freed,
            inside: None,
            path: path.into(),
        };
        Report {
            items: vec![
                item("Unknown models", PackageCache, 900, r"C:\me\.cache\models"),
                item(RUST, Temporary, 800, r"C:\me\t\x\target"),
                item(RUST, ProjectDependencies, 60, r"C:\me\projects\new\target"),
                item("node_modules", ProjectDependencies, 50, r"C:\me\projects\new\node_modules"),
                item("pip cache", PackageCache, 40, r"C:\me\pip\cache"),
                item("node_modules", ProjectDependencies, 30, r"C:\me\projects\old\node_modules"),
                item(RUST, ProjectDependencies, 20, r"C:\me\projects\old\target"),
                item("npm cache", PackageCache, 10, r"C:\me\npm-cache"),
                item("JDK (Java)", Sdk, 700, r"C:\me\jdk"),
            ],
            roots: vec![r"C:\".into()],
            folders: 0,
            files: 0,
            unreadable: 0,
            unread: Vec::new(),
            took: Duration::ZERO,
            shared: Vec::new(),
        }
    }

    fn pick(goal: u64, limits: &Limits) -> Vec<u64> {
        pick_from(&report(), goal, limits)
    }

    fn pick_from(report: &Report, goal: u64, limits: &Limits) -> Vec<u64> {
        let old = SystemTime::now() - Duration::from_secs(400 * 86400);
        let worked = Worked::from([
            (r"C:\me\projects\old".into(), old),
            (r"C:\me\projects\new".into(), SystemTime::now()),
        ]);
        suggest(report, &worked, limits, goal).iter().map(|p| p.freed).collect()
    }

    #[test]
    fn what_is_missed_least_comes_first() {
        let free = Limits::default();
        assert_eq!(pick(15, &free), [20]);
        assert_eq!(pick(60, &free), [20, 40]);
        // The small npm cache is dropped once the build output is needed anyway.
        assert_eq!(pick(110, &free), [20, 40, 60]);
        assert!(pick(0, &free).is_empty());
    }

    #[test]
    fn an_impossible_goal_still_leaves_out_risky_items() {
        // No models, temporary files, SDKs or packages of a project in use.
        assert_eq!(pick(10_000, &Limits::default()), [20, 40, 10, 60, 30]);
        let keeps = Keeps::new(vec![r"C:\me\projects\old".into()]);
        assert_eq!(pick(10_000, &Limits { keeps, ..Default::default() }), [40, 10, 60]);
    }

    #[test]
    fn shared_files_help_to_reach_the_goal() {
        let mut report = report();
        let folders = vec![r"C:\me\projects\old\target".into(), r"C:\me\pip\cache".into()];
        report.shared.push(sweep_scan::Shared { folders, bytes: 100 });
        assert_eq!(pick_from(&report, 150, &Limits::default()), [20, 40]);
    }
}
