//! Whole projects. They hold someone's work, so they only ever go to the Recycle Bin, one at
//! a time, and only after the user accepted what would be lost.
use std::path::Path;
use std::sync::atomic::AtomicBool;

use sweep_scan::{Category, Item, Progress, is_within, measure};

use crate::facts;
use crate::review::{Kind, Limits, Review, off_limits, out_of_bounds, review_with};
use crate::platform::{Os, Platform};

/// The name of the item that stands for a whole project.
pub const WHOLE_PROJECT: &str = "Whole project";

/// Folders with these names hold projects and are none themselves.
pub const HOLDS_PROJECTS: [&str; 7] =
    ["projects", "repos", "code", "github", "workspace", "workspaces", "git"];

/// Files that show a folder is a project.
const MARKERS: [&str; 20] = [
    ".git", "package.json", "cargo.toml", "pyproject.toml", "requirements.txt", "setup.py", "go.mod",
    "composer.json", "pubspec.yaml", "pom.xml", "build.gradle", "build.gradle.kts", "gemfile",
    "cmakelists.txt", "makefile", "mix.exs", "deno.json", "tsconfig.json", "platformio.ini",
    "project.godot",
];

fn has_marker(folder: &Path) -> bool {
    facts::entries(folder).unwrap_or_default().iter().any(|e| {
        MARKERS.contains(&e.as_str())
            || Path::new(e).extension().is_some_and(|x| x == "sln" || x == "csproj" || x == "vcxproj")
    })
}

/// Why a folder can't be deleted as a project, or `None` if nothing speaks against it.
pub fn project_refusal(project: &Path, limits: &Limits) -> Option<String> {
    let stand_in = item(project, 0, 0);
    if let Some(why) = out_of_bounds(&stand_in, limits) {
        return Some(why);
    }
    if let Some(why) = off_limits(project) {
        return Some(why.into());
    }
    if Os::personal_folders().iter().any(|f| is_within(f, project)) {
        return Some("It holds your personal folders.".into());
    }
    let name = project.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let holds_some = limits.holds_projects.iter().any(|h| is_within(h, project));
    if holds_some || HOLDS_PROJECTS.contains(&name.as_str()) {
        return Some("It holds several projects.".into());
    }
    let below = std::fs::read_dir(project).into_iter().flatten().flatten();
    // Looking into a folder that is only in the cloud would download it.
    let here = |e: &std::fs::DirEntry| e.metadata().is_ok_and(|i| i.is_dir() && !sweep_scan::cloud_only(&i));
    let mut below = below.filter(here);
    if !has_marker(project) && !below.any(|e| has_marker(&e.path())) {
        return Some("It doesn't look like a project.".into());
    }
    None
}

fn item(project: &Path, bytes: u64, freed: u64) -> Item {
    Item {
        name: WHOLE_PROJECT.into(),
        version: String::new(),
        category: Category::ProjectDependencies,
        bytes,
        freed,
        inside: None,
        path: project.into(),
    }
}

/// Like [`crate::review`], for deleting one whole project.
pub fn review_project(project: &Path, limits: &Limits, cancel: &AtomicBool) -> Option<Review> {
    let space = measure(project, &Progress::default())?;
    let item = item(project, space.bytes, space.freed);
    review_with(&[item], limits, cancel, Kind::Project)
}
