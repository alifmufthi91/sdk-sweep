//! What the window shows, worked out from a scan: groups, cleanup status,
//! search and changes. No drawing and no file access except looking for `.git`.
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sweep_clean::{HOLDS_PROJECTS, Keeps, Status, WHOLE_PROJECT};
use sweep_scan::{Category, Item, Report, is_within, size_label};

use crate::projects::{Worked, idle};

const RUST_OUTPUT: &str = "Rust build output (target)";

/// A block color for dark and light windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub dark: u32,
    pub light: u32,
}

const fn color(dark: u32, light: u32) -> Color {
    Color { dark, light }
}

const GRAY: Color = color(0x6b717d, 0x8b919c);
/// Checked for color blindness in this order. Never extended with made-up colors.
const SERIES: [Color; 8] = [
    color(0x338ced, 0x257de0),
    color(0xe76624, 0xf47230),
    color(0x00a888, 0x00b894),
    color(0xd28e05, 0xf2a600),
    color(0xe24d8b, 0xee7fac),
    color(0x0aac23, 0x008a17),
    color(0x9887ef, 0x6a4ce2),
    color(0xeb6263, 0xec4647),
];

fn category_color(category: Category) -> Color {
    match category {
        Category::ProjectDependencies => SERIES[0],
        Category::PackageCache => SERIES[1],
        Category::Sdk => SERIES[2],
        Category::Temporary => SERIES[3],
        Category::DevTool => SERIES[4],
        Category::Database => SERIES[5],
        Category::Containers => SERIES[6],
        Category::Runtime => SERIES[7],
        Category::Bundled => GRAY,
    }
}

pub fn status_color(status: Status) -> Color {
    match status {
        Status::Safe => color(0x0aac23, 0x0aac23),
        Status::Review => color(0xfbb315, 0xfbb315),
        Status::Uninstall => SERIES[0],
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

/// The top folder of the project an item belongs to. Only for project dependencies.
pub fn project(item: &Item) -> Option<PathBuf> {
    if item.category != Category::ProjectDependencies {
        return None;
    }
    let parent = item.path.parent()?;
    // From the drive down to the item's parent.
    let mut above: Vec<&Path> = parent.ancestors().collect();
    above.reverse();
    let holder = above.iter().position(|p| {
        p.file_name()
            .is_some_and(|n| HOLDS_PROJECTS.contains(&n.to_string_lossy().to_lowercase().as_str()))
    });
    let found = holder
        .and_then(|i| above.get(i + 1))
        .or_else(|| above.iter().find(|p| p.join(".git").exists()))
        .copied()
        .unwrap_or(parent);
    Some(found.to_path_buf())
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    color: Color,
    /// Rescanning this folder also finds new items. Otherwise only known items are rescanned.
    folder: Option<PathBuf>,
}

/// The group an item goes in, or `None` if this grouping leaves it out.
fn place(item: &Item, grouping: Grouping, roots: &[PathBuf], about: &About) -> Option<Place> {
    Some(match grouping {
        Grouping::Category => {
            let name = item.category.label().to_string();
            Place { key: name.clone(), name, color: category_color(item.category), folder: None }
        }
        Grouping::Drive => {
            let n = roots.iter().position(|r| is_within(&item.path, r));
            let folder = n.map_or_else(|| item.path.ancestors().last().unwrap().into(), |n| roots[n].clone());
            let name = folder.display().to_string();
            let color = n.and_then(|n| SERIES.get(n)).copied().unwrap_or(GRAY);
            Place { key: name.to_lowercase(), name, color, folder: Some(folder) }
        }
        Grouping::Project => {
            let folder = project(item)?;
            let name = folder.file_name().map_or_else(
                || folder.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            let key = folder.to_string_lossy().to_lowercase();
            // There can be any number of projects, so names tell them apart. The color shows
            // whether anything in the project changed lately.
            let old = about.worked.get(&folder).is_some_and(|t| idle(*t));
            Place { key, name, color: if old { SERIES[1] } else { SERIES[0] }, folder: Some(folder) }
        }
        Grouping::Cleanup => {
            let status = status(item, about.keeps).0;
            let name = status.label().to_string();
            Place { key: name.clone(), name, color: status_color(status), folder: None }
        }
    })
}

/// What is known about the items besides the report.
#[derive(Clone, Copy)]
pub struct About<'a> {
    pub changes: &'a Changes,
    pub keeps: &'a Keeps,
    pub worked: &'a Worked,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub key: String,
    pub name: String,
    pub color: Color,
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
                color: place.color,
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

    pub fn new_items(&self) -> usize {
        self.items.values().filter(|c| **c == Change::New).count()
    }

    pub fn resized(&self) -> usize {
        self.items.len() - self.new_items()
    }
}

#[cfg(test)]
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
        groups(r, &About { changes, keeps, worked: &Worked::new() }, by, q)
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
        assert_eq!(summary(&by(Grouping::Drive)), [(r"C:\", 240, 3), (r"Q:\", 10, 1)]);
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
