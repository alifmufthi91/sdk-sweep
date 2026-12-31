//! What the window shows, worked out from a scan: groups, cleanup status,
//! search and changes. No drawing and no file access except looking for `.git`.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use sweep_clean::{HOLDS_PROJECTS, Keeps, Status, WHOLE_PROJECT};
use sweep_scan::{Category, Item, Report, is_within, size_label};

use crate::platform::{Os, Platform};
use crate::projects::{Worked, idle};

const RUST_OUTPUT: &str = "Rust build output (target)";

const GRAY: u32 = 0xaab3c0;
/// For drives, folders and projects, by size. Names tell them apart, not colors.
const BLUES: [u32; 4] = [0x62adff, 0x8cc6ff, 0x4f9cf5, 0xa5d3ff];
const IDLE: u32 = 0xffb35c;
const OTHER: &str = "other";
/// More folders than this are put together as "Other folders".
const MOST_FOLDERS: usize = 9;

pub fn category_color(category: Category) -> u32 {
    match category {
        Category::PackageCache => 0xff9b54,
        Category::ProjectDependencies => 0x62adff,
        Category::Sdk => 0x41d3b3,
        Category::Containers => 0xb7a3ff,
        Category::Temporary => 0xf2c94c,
        Category::Database => 0x86d873,
        Category::Bundled => GRAY,
        Category::DevTool => 0xff8fb8,
        Category::Runtime => 0xd07a5a,
    }
}

pub fn status_color(status: Status) -> u32 {
    match status {
        Status::Safe => 0x5fd58c,
        Status::Review => 0xffc44f,
        Status::Uninstall => 0x62adff,
        Status::Protected => GRAY,
    }
}

/// Whether an item may be cleaned, and why, including what the user marked as Keep.
pub fn status(item: &Item, keeps: &Keeps) -> (Status, String) {
    let (status, why) = sweep_clean::status(item);
    if status != Status::Protected && keeps.protects(&item.path) {
        return (Status::Protected, "You marked it, or something in it, as Keep.".into());
    }
    (status, why)
}

/// Folders that hold projects, and whether to look for projects elsewhere as well.
static PLACES: RwLock<(Vec<PathBuf>, bool)> = RwLock::new((Vec::new(), true));

/// Follows the settings.
pub fn set_projects(folders: Vec<PathBuf>, guess: bool) {
    *PLACES.write().unwrap_or_else(|e| e.into_inner()) = (folders, guess);
}

/// The top folder of the project an item belongs to. Only for project dependencies.
pub fn project(item: &Item) -> Option<PathBuf> {
    let places = PLACES.read().unwrap_or_else(|e| e.into_inner());
    project_in(item, &places.0, places.1, Os::home().as_deref())
}

/// Never the user's whole folder or anything around it, which hold far more than one project.
fn project_in(item: &Item, folders: &[PathBuf], guess: bool, home: Option<&Path>) -> Option<PathBuf> {
    if item.category != Category::ProjectDependencies {
        return None;
    }
    let too_wide = |folder: &Path| home.is_some_and(|home| is_within(home, folder));
    let parent = item.path.parent()?;
    let around = folders.iter().filter(|f| is_within(parent, f));
    if let Some(holder) = around.max_by_key(|f| f.components().count()) {
        let depth = holder.components().count() + 1;
        // Something directly in the folder belongs to none of the projects in it.
        return (parent.components().count() >= depth)
            .then(|| parent.components().take(depth).collect())
            .filter(|found: &PathBuf| !too_wide(found));
    }
    if !guess {
        return None;
    }
    // From the drive down to the item's parent.
    let mut above: Vec<&Path> = parent.ancestors().collect();
    above.reverse();
    let holder = above.iter().position(|p| {
        p.file_name()
            .is_some_and(|n| HOLDS_PROJECTS.contains(&n.to_string_lossy().to_lowercase().as_str()))
    });
    let found = holder
        .and_then(|i| above.get(i + 1))
        .or_else(|| above.iter().find(|p| !too_wide(p) && p.join(".git").exists()))
        .copied()
        .unwrap_or(parent);
    (!too_wide(found)).then(|| found.to_path_buf())
}

/// A headline and a detail line for one item.
pub fn names(item: &Item) -> (String, String) {
    let last = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
    if item.name == WHOLE_PROJECT {
        return (last(&item.path).unwrap_or_default(), item.name.clone());
    }
    // Hundreds of folders are called node_modules, so say whose it is instead.
    let generic = item.category == Category::ProjectDependencies
        || ["node_modules", "Python virtual env", "PHP vendor", RUST_OUTPUT].contains(&&*item.name);
    if !generic {
        return (item.name.clone(), item.version.clone());
    }
    let Some(parent) = item.path.parent() else {
        return (item.name.clone(), String::new());
    };
    let owner = match project(item) {
        Some(top) => {
            let below = parent.strip_prefix(&top).unwrap_or(Path::new(""));
            last(&top).map(|t| {
                std::iter::once(t)
                    .chain(below.iter().map(|n| n.to_string_lossy().into_owned()))
                    .collect::<Vec<_>>()
                    .join(" / ")
            })
        }
        None => last(parent),
    };
    let mut owner = owner.unwrap_or_else(|| parent.display().to_string());
    // Environments and build folders can have any name, which then says more.
    const USUAL: [&str; 6] = ["node_modules", "vendor", "target", ".venv", "venv", "env"];
    if let Some(own) = last(&item.path).filter(|n| !USUAL.contains(&n.to_lowercase().as_str())) {
        owner = format!("{owner} / {own}");
    }
    (owner, item.name.clone())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Grouping {
    Category,
    Drive,
    Project,
    Cleanup,
}

impl Grouping {
    pub const ALL: [Self; 4] = [Self::Category, Self::Drive, Self::Project, Self::Cleanup];

    pub fn label(self) -> &'static str {
        match self {
            Self::Category => "Category",
            Self::Drive => "Drive",
            Self::Project => "Project",
            Self::Cleanup => "Cleanup",
        }
    }
}

struct Place {
    key: String,
    name: String,
    color: Option<u32>,
    /// Rescanning this folder also finds new items. Otherwise only known items are rescanned.
    folder: Option<PathBuf>,
}

/// `C:` for a drive, otherwise the last part of the path.
pub fn folder_name(folder: &Path) -> String {
    match folder.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => Os::ROOT_NAME
            .map_or_else(|| folder.display().to_string().trim_end_matches('\\').to_string(), String::from),
    }
}

/// The folder an item is in, one step below the drive. Nearly everything is somewhere in the
/// user's folder, so that is looked into as well.
fn top_folder(path: &Path, root: &Path) -> PathBuf {
    let home = Os::home();
    let home = home.filter(|h| is_within(h, root) && is_within(path, h) && !is_within(h, path));
    let base = home.as_deref().unwrap_or(root);
    let depth = base.components().count() + 1;
    path.components().take(depth).collect()
}

/// The group an item goes in, or `None` if this grouping leaves it out.
fn place(item: &Item, grouping: Grouping, roots: &[PathBuf], about: &About) -> Option<Place> {
    Some(match grouping {
        Grouping::Category => {
            let name = item.category.label().to_string();
            Place { key: name.clone(), name, color: Some(category_color(item.category)), folder: None }
        }
        Grouping::Drive => {
            // On macOS all other drives are below the main one, so the closest one counts.
            let around = roots.iter().filter(|r| is_within(&item.path, r));
            let root = around.max_by_key(|r| r.as_os_str().len());
            let root = root.map_or_else(|| item.path.ancestors().last().unwrap(), |r| r.as_path());
            let folder = match about.drive {
                None if roots.len() > 1 => root.to_path_buf(),
                Some(drive) if !(is_within(root, drive) && is_within(drive, root)) => return None,
                _ => top_folder(&item.path, root),
            };
            let key = folder.to_string_lossy().to_lowercase();
            Place { key, name: folder_name(&folder), color: None, folder: Some(folder) }
        }
        Grouping::Project => {
            let folder = project(item)?;
            let name = folder_name(&folder);
            let key = folder.to_string_lossy().to_lowercase();
            // The color also shows whether anything in the project changed lately.
            let old = about.worked.get(&folder).is_some_and(|t| idle(*t));
            Place { key, name, color: old.then_some(IDLE), folder: Some(folder) }
        }
        Grouping::Cleanup => {
            let status = status(item, about.keeps).0;
            let name = status.label().to_string();
            Place { key: name.clone(), name, color: Some(status_color(status)), folder: None }
        }
    })
}

/// What is known about the items besides the report.
#[derive(Clone, Copy)]
pub struct About<'a> {
    pub changes: &'a Changes,
    pub keeps: &'a Keeps,
    pub worked: &'a Worked,
    /// Shows the folders of this drive instead of all drives.
    pub drive: Option<&'a Path>,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub key: String,
    pub name: String,
    pub color: u32,
    /// Positions in `Report::items`, largest first.
    pub items: Vec<usize>,
    pub bytes: u64,
    /// Bytes gained or lost since the last scan, including items that are gone.
    pub change: i64,
    /// What to scan again for this group.
    pub folders: Vec<PathBuf>,
}

/// True if every word of `query` appears somewhere in the item's details.
fn matches(item: &Item, query: &str) -> bool {
    let text = format!(
        "{} {} {} {}",
        item.name,
        item.version,
        item.category.label(),
        item.path.display()
    )
    .to_lowercase();
    query.to_lowercase().split_whitespace().all(|word| text.contains(word))
}

/// Items to show for a search, without any that lie inside another shown item,
/// so that nothing is counted twice.
fn shown(report: &Report, query: &str) -> Vec<usize> {
    let found: Vec<usize> =
        (0..report.items.len()).filter(|i| matches(&report.items[*i], query)).collect();
    let nested = |i: usize| {
        let item = &report.items[i];
        item.inside.is_some()
            && found.iter().any(|j| *j != i && is_within(&item.path, &report.items[*j].path))
    };
    found.iter().copied().filter(|i| !nested(*i)).collect()
}

/// Groups the matching items, largest group first.
pub fn groups(
    report: &Report,
    about: &About,
    grouping: Grouping,
    query: &str,
) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    for i in shown(report, query) {
        let item = &report.items[i];
        let Some(place) = place(item, grouping, &report.roots, about) else { continue };
        let at = *by_key.entry(place.key.clone()).or_insert_with(|| {
            groups.push(Group {
                key: place.key,
                name: place.name,
                color: place.color.unwrap_or(0),
                items: Vec::new(),
                bytes: 0,
                change: 0,
                folders: place.folder.iter().cloned().collect(),
            });
            groups.len() - 1
        });
        let group = &mut groups[at];
        group.items.push(i);
        group.bytes += item.bytes;
        group.change += about.changes.of(item).map_or(0, |c| c.bytes(item));
        if place.folder.is_none() {
            group.folders.push(item.path.clone());
        }
    }
    for item in about.changes.gone.iter().filter(|i| i.inside.is_none() && matches(i, query)) {
        if let Some(place) = place(item, grouping, &report.roots, about)
            && let Some(at) = by_key.get(&place.key)
        {
            groups[*at].change -= item.bytes as i64;
        }
    }
    groups.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    if grouping == Grouping::Drive && groups.len() > MOST_FOLDERS {
        let mut other = groups.split_off(MOST_FOLDERS - 1).into_iter();
        let mut all = other.next().unwrap();
        for group in other {
            all.items.extend(group.items);
            all.bytes += group.bytes;
            all.change += group.change;
            all.folders.extend(group.folders);
        }
        all.items.sort_by(|a, b| report.items[*b].bytes.cmp(&report.items[*a].bytes));
        (all.key, all.name, all.color) = (OTHER.into(), "Other folders".into(), GRAY);
        groups.push(all);
    }
    for (n, group) in groups.iter_mut().enumerate().filter(|(_, g)| g.color == 0) {
        group.color = BLUES[n % BLUES.len()];
    }
    groups
}

/// Which items hold the same files as this one, and how much that is.
pub fn shared_with(report: &Report, item: &Item) -> Vec<String> {
    let with = report.shared.iter().filter(|s| s.folders.contains(&item.path));
    with.filter(|s| s.bytes >= 1024 * 1024)
        .map(|s| {
            let others = report.items.iter().filter(|i| i.path != item.path);
            let others: Vec<String> =
                others.filter(|i| s.folders.contains(&i.path)).map(|i| names(i).0).collect();
            let size = size_label(s.bytes);
            format!("Shares {size} with {}. Remove all of them to free it.", others.join(" and "))
        })
        .collect()
}

/// Items listed inside this one, whose sizes it already includes.
pub fn contents<'a>(report: &'a Report, item: &'a Item) -> impl Iterator<Item = &'a Item> {
    report
        .items
        .iter()
        .filter(|i| i.inside.is_some() && i.path != item.path && is_within(&i.path, &item.path))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    New,
    By(i64),
}

impl Change {
    pub fn bytes(self, item: &Item) -> i64 {
        match self {
            Self::New => item.bytes as i64,
            Self::By(bytes) => bytes,
        }
    }
}

/// How a scan differs from the one before it.
#[derive(Clone, Debug, Default)]
pub struct Changes {
    items: HashMap<PathBuf, Change>,
    pub gone: Vec<Item>,
    pub total: i64,
}

impl Changes {
    pub fn between(old: &Report, new: &Report) -> Self {
        let mut before: HashMap<&Path, &Item> =
            old.items.iter().map(|i| (i.path.as_path(), i)).collect();
        let mut items = HashMap::new();
        for item in &new.items {
            let change = match before.remove(item.path.as_path()) {
                None => Change::New,
                Some(old) if old.bytes != item.bytes => {
                    Change::By(item.bytes as i64 - old.bytes as i64)
                }
                Some(_) => continue,
            };
            items.insert(item.path.clone(), change);
        }
        let gone = before.into_values().cloned().collect();
        Self { items, gone, total: new.bytes() as i64 - old.bytes() as i64 }
    }

    pub fn of(&self, item: &Item) -> Option<Change> {
        self.items.get(&item.path).copied()
    }

    #[cfg(all(test, windows))]
    pub fn new_items(&self) -> usize {
        self.items.values().filter(|c| **c == Change::New).count()
    }

    #[cfg(all(test, windows))]
    pub fn resized(&self) -> usize {
        self.items.len() - self.new_items()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::Duration;

    fn item(name: &str, category: Category, bytes: u64, path: &str) -> Item {
        Item {
            name: name.into(),
            version: String::new(),
            category,
            bytes,
            freed: bytes,
            inside: None,
            path: path.into(),
        }
    }

    fn report(items: Vec<Item>) -> Report {
        Report {
            items,
            roots: vec![r"C:\".into(), r"Q:\".into()],
            folders: 0,
            files: 0,
            unreadable: 0,
            unread: Vec::new(),
            took: Duration::ZERO,
            shared: Vec::new(),
        }
    }

    fn sample() -> Report {
        use Category::*;
        let mut dart = item("Dart SDK", Sdk, 20, r"C:\flutter\bin\cache\dart-sdk");
        dart.inside = Some("Flutter SDK".into());
        report(vec![
            item(RUST_OUTPUT, ProjectDependencies, 100, r"C:\me\projects\shop\api\target"),
            item("Flutter SDK", Sdk, 90, r"C:\flutter"),
            item("node_modules", ProjectDependencies, 50, r"C:\me\projects\shop\web\node_modules"),
            dart,
            item("pip cache", PackageCache, 10, r"Q:\pip\cache"),
        ])
    }

    fn grouped(r: &Report, changes: &Changes, keeps: &Keeps, by: Grouping, q: &str) -> Vec<Group> {
        groups(r, &About { changes, keeps, worked: &Worked::new(), drive: None }, by, q)
    }

    fn summary(groups: &[Group]) -> Vec<(&str, u64, usize)> {
        groups.iter().map(|g| (g.name.as_str(), g.bytes, g.items.len())).collect()
    }

    #[test]
    fn every_grouping_adds_up_without_double_counting() {
        let r = sample();
        let by = |g| grouped(&r, &Changes::default(), &Keeps::default(), g, "");
        assert_eq!(
            summary(&by(Grouping::Category)),
            [("Project dependencies", 150, 2), ("SDK", 90, 1), ("Package cache", 10, 1)]
        );
        assert_eq!(summary(&by(Grouping::Drive)), [("C:", 240, 3), ("Q:", 10, 1)]);
        assert_eq!(summary(&by(Grouping::Project)), [("shop", 150, 2)]);
        assert_eq!(
            summary(&by(Grouping::Cleanup)),
            [("Safe to clean", 110, 2), ("Uninstall instead", 90, 1), ("Review first", 50, 1)]
        );
        for g in [Grouping::Category, Grouping::Drive, Grouping::Cleanup] {
            assert_eq!(by(g).iter().map(|g| g.bytes).sum::<u64>(), r.bytes());
        }
    }

    #[test]
    fn search_needs_every_word_and_counts_nested_items_once() {
        let r = sample();
        let by = |q| grouped(&r, &Changes::default(), &Keeps::default(), Grouping::Category, q);
        assert_eq!(summary(&by("SHOP node")), [("Project dependencies", 50, 1)]);
        // Both match, but Dart is already part of Flutter.
        assert_eq!(summary(&by("sdk")), [("SDK", 90, 1)]);
        // Only Dart matches, so it is shown by itself.
        assert_eq!(summary(&by("dart")), [("SDK", 20, 1)]);
        assert!(by("nothing like this").is_empty());
    }

    #[test]
    fn groups_know_what_to_rescan() {
        let r = sample();
        let by = |g| grouped(&r, &Changes::default(), &Keeps::default(), g, "").remove(0).folders;
        assert_eq!(by(Grouping::Project), [PathBuf::from(r"C:\me\projects\shop")]);
        assert_eq!(by(Grouping::Drive), [PathBuf::from(r"C:\")]);
        assert_eq!(by(Grouping::Category).len(), 2);
    }

    #[test]
    fn projects_are_where_the_user_says() {
        let at = |path: &str| item("node_modules", Category::ProjectDependencies, 1, path);
        let own = [PathBuf::from(r"D:\Work"), r"D:\Work\clients".into()];
        let find = |path: &str, guess| project_in(&at(path), &own, guess, None);
        assert_eq!(find(r"D:\work\shop\web\node_modules", false), Some(r"D:\work\shop".into()));
        assert_eq!(find(r"D:\Work\clients\a\node_modules", true), Some(r"D:\Work\clients\a".into()));
        assert_eq!(find(r"D:\Work\node_modules", true), None);
        assert_eq!(find(r"C:\me\projects\x\node_modules", true), Some(r"C:\me\projects\x".into()));
        assert_eq!(find(r"C:\me\projects\x\node_modules", false), None);
    }

    #[test]
    fn one_drive_shows_its_folders() {
        let mut r = sample();
        let (changes, keeps, worked) = (Changes::default(), Keeps::default(), Worked::new());
        let about = About { changes: &changes, keeps: &keeps, worked: &worked, drive: Some(Path::new(r"C:\")) };
        let folders = groups(&r, &about, Grouping::Drive, "");
        assert_eq!(summary(&folders), [("me", 150, 2), ("flutter", 90, 1)]);
        assert_eq!(folders[1].folders, [PathBuf::from(r"C:\flutter")]);
        // Many small ones are put together at the end, even if they are larger in sum.
        r.items.extend((0..12).map(|n| item("x", Category::Sdk, 80, &format!(r"C:\f{n}\x"))));
        let folders = groups(&r, &about, Grouping::Drive, "");
        assert_eq!(folders.len(), MOST_FOLDERS);
        assert_eq!((&*folders[8].name, folders[8].items.len(), folders[8].bytes), ("Other folders", 6, 480));
    }

    #[test]
    fn changes_cover_new_gone_and_resized() {
        let old = sample();
        let mut new = old.clone();
        new.items[0].bytes = 130;
        new.items.remove(4);
        new.items.push(item("uv cache", Category::PackageCache, 5, r"Q:\uv\cache"));
        let c = Changes::between(&old, &new);
        assert_eq!((c.new_items(), c.resized(), c.gone.len(), c.total), (1, 1, 1, 25));
        assert_eq!(c.of(&new.items[0]), Some(Change::By(30)));
        assert_eq!(c.of(&new.items[1]), None);
        let g = grouped(&new, &c, &Keeps::default(), Grouping::Category, "");
        let of = |name: &str| g.iter().find(|g| g.name == name).unwrap().change;
        assert_eq!((of("Project dependencies"), of("SDK"), of("Package cache")), (30, 0, -5));
    }

    #[test]
    fn kept_items_count_as_protected() {
        let r = sample();
        let keeps = Keeps::new(vec![r"Q:\pip\cache".into()]);
        let g = grouped(&r, &Changes::default(), &keeps, Grouping::Cleanup, "");
        let of = |name: &str| g.iter().find(|g| g.name == name).unwrap().bytes;
        assert_eq!((of("Safe to clean"), of("Protected")), (100, 10));
    }

    #[test]
    fn generic_folders_are_named_after_their_project() {
        let r = sample();
        assert_eq!(names(&r.items[2]), ("shop / web".into(), "node_modules".into()));
        assert_eq!(names(&r.items[1]).0, "Flutter SDK");
        let app = item("node_modules", Category::Bundled, 1, r"C:\Apps\Editor\node_modules");
        assert_eq!(names(&app).0, "Editor");
        let named = item("Python virtual env", Category::ProjectDependencies, 1, r"C:\code\shop\tools");
        assert_eq!(names(&named).0, "shop / tools");
    }

    #[test]
    fn items_say_what_they_share_files_with() {
        let mut r = sample();
        let folders = vec![r.items[0].path.clone(), r.items[4].path.clone()];
        r.shared.push(sweep_scan::Shared { folders, bytes: 5 << 20 });
        let text = shared_with(&r, &r.items[0]);
        assert_eq!(text, ["Shares 5 MB with pip cache. Remove all of them to free it."]);
        assert!(shared_with(&r, &r.items[1]).is_empty());
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;
    use std::time::Duration;

    fn item(name: &str, category: Category, path: &str) -> Item {
        Item { name: name.into(), version: String::new(), category, bytes: 10, freed: 10, inside: None, path: path.into() }
    }

    #[test]
    fn projects_are_found_by_the_folder_around_them() {
        let deps = item("node_modules", Category::ProjectDependencies, "/Users/me/Projects/shop/web/node_modules");
        assert_eq!(project_in(&deps, &[], true, None), Some("/Users/me/Projects/shop".into()));
        assert_eq!(project_in(&deps, &["/Users/me/projects/shop".into()], false, None), Some("/Users/me/Projects/shop/web".into()));
    }

    #[test]
    fn the_home_folder_is_not_a_project() {
        // With a repository in it, as people have who keep their settings in git.
        let home = std::env::temp_dir().join(format!("sweep-home-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".git")).unwrap();
        let find = |path: &str, folders: &[PathBuf]| {
            let deps = item("Python virtual env", Category::ProjectDependencies, home.join(path).to_str().unwrap());
            project_in(&deps, folders, true, Some(&home))
        };
        let around = [home.parent().unwrap().to_path_buf()];
        let found = [find("venv", &[]), find("venv", &around), find("shop/venv", &[])];
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(found[0], None);
        assert_eq!(found[1], None);
        assert_eq!(found[2], Some(home.join("shop")));
        // Around the home folder.
        let deps = item("node_modules", Category::ProjectDependencies, "/node_modules");
        assert_eq!(project_in(&deps, &[], true, Some(&home)), None);
    }

    #[test]
    fn other_drives_are_not_counted_as_the_main_one() {
        let report = Report {
            items: vec![
                item("uv cache", Category::PackageCache, "/Volumes/Work/.cache/uv"),
                item("npm cache", Category::PackageCache, "/opt/me/.npm"),
            ],
            roots: vec!["/".into(), "/Volumes/Work".into()],
            folders: 0,
            files: 0,
            unreadable: 0,
            unread: Vec::new(),
            took: Duration::ZERO,
            shared: Vec::new(),
        };
        let (changes, keeps, worked) = (Changes::default(), Keeps::default(), Worked::new());
        let of = |drive| {
            let about = About { changes: &changes, keeps: &keeps, worked: &worked, drive };
            let groups = groups(&report, &about, Grouping::Drive, "");
            let mut names: Vec<(String, usize)> = groups.into_iter().map(|g| (g.name, g.items.len())).collect();
            names.sort();
            names
        };
        assert_eq!(of(None), [("This Mac".to_string(), 1), ("Work".to_string(), 1)]);
        assert_eq!(of(Some(Path::new("/"))), [("opt".to_string(), 1)]);
    }
}
