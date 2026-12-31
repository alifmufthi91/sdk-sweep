//! Turns raw matches into the list people see.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::links::{Shared, together};
use crate::platform::{Os, Platform};
use crate::rules::Rules;
use crate::version;
use crate::walk::{Hit, Progress, Unread};

/// Smaller matches are stubs and leftovers.
const SMALLEST: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Category {
    #[serde(rename = "SDK")]
    Sdk,
    Runtime,
    #[serde(rename = "Dev tool")]
    DevTool,
    Database,
    #[serde(rename = "Containers and VMs")]
    Containers,
    #[serde(rename = "Package cache")]
    PackageCache,
    #[serde(rename = "Project dependencies")]
    ProjectDependencies,
    #[serde(rename = "Temporary files")]
    Temporary,
    #[serde(rename = "Bundled inside apps")]
    Bundled,
}

impl Category {
    pub const ALL: [Self; 9] = [
        Self::Sdk,
        Self::Runtime,
        Self::DevTool,
        Self::Database,
        Self::Containers,
        Self::PackageCache,
        Self::ProjectDependencies,
        Self::Temporary,
        Self::Bundled,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sdk => "SDK",
            Self::Runtime => "Runtime",
            Self::DevTool => "Dev tool",
            Self::Database => "Database",
            Self::Containers => "Containers and VMs",
            Self::PackageCache => "Package cache",
            Self::ProjectDependencies => "Project dependencies",
            Self::Temporary => "Temporary files",
            Self::Bundled => "Bundled inside apps",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    pub name: String,
    /// Empty when unknown.
    pub version: String,
    pub category: Category,
    /// Files with several names are counted once.
    pub bytes: u64,
    /// What deleting it would give back. Less than `bytes` if other folders share its files.
    pub freed: u64,
    /// The closest listed item that contains this one, whose size already includes it.
    pub inside: Option<String>,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Serialize)]
pub struct Total {
    pub category: Category,
    pub found: usize,
    /// Leaves out items inside other items.
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    /// Largest first.
    pub items: Vec<Item>,
    pub roots: Vec<PathBuf>,
    pub folders: u64,
    pub files: u64,
    pub unreadable: u64,
    /// The first of these folders, sorted by path.
    #[serde(default)]
    pub unread: Vec<Unread>,
    pub took: Duration,
    /// Files that several items have in common, see [`Report::freed_by`].
    pub shared: Vec<Shared>,
}

impl Report {
    pub(crate) fn new(
        items: Vec<Item>,
        roots: Vec<PathBuf>,
        progress: &Progress,
        took: Duration,
        shared: Vec<Shared>,
    ) -> Self {
        Self {
            items,
            roots,
            folders: progress.folders(),
            files: progress.files(),
            unreadable: progress.unreadable(),
            unread: progress.unread(),
            took,
            shared,
        }
    }

    /// What deleting all of these items together gives back. More than the sum of
    /// `Item::freed` if they share files with each other.
    pub fn freed_by(&self, chosen: impl Fn(&Item) -> bool) -> u64 {
        let items: Vec<&Item> = self.items.iter().filter(|i| chosen(i)).collect();
        let alone: u64 = items.iter().map(|i| i.freed).sum();
        alone + together(&self.shared, |path| items.iter().any(|i| i.path == path))
    }

    /// Totals for each category that has items.
    pub fn totals(&self) -> Vec<Total> {
        Category::ALL
            .into_iter()
            .filter_map(|category| {
                let items = self.items.iter().filter(|i| i.category == category);
                let (found, bytes) = items.fold((0, 0), |(n, sum), i| {
                    (n + 1, sum + if i.inside.is_none() { i.bytes } else { 0 })
                });
                (found > 0).then_some(Total { category, found, bytes })
            })
            .collect()
    }

    pub fn bytes(&self) -> u64 {
        self.items.iter().filter(|i| i.inside.is_none()).map(|i| i.bytes).sum()
    }
}

pub fn size_label(bytes: u64) -> String {
    const MB: f64 = 1024. * 1024.;
    let bytes = bytes as f64;
    if bytes >= 1024. * MB {
        format!("{:.2} GB", bytes / 1024. / MB)
    } else if bytes >= MB {
        format!("{:.0} MB", bytes / MB)
    } else {
        format!("{:.0} KB", bytes / 1024.)
    }
}

/// Reading versions takes a moment for each item, so it can be left out.
pub(crate) fn build(rules: &Rules, hits: Vec<Hit>, versions: bool) -> Vec<Item> {
    let by_path: HashMap<&Path, usize> =
        hits.iter().map(|h| (h.path.as_path(), h.rule)).collect();
    let mut items: Vec<Item> = hits
        .iter()
        .filter_map(|hit| {
            let rule = &rules.list[hit.rule];
            let mut above = hit
                .path
                .ancestors()
                .skip(1)
                .filter_map(|p| by_path.get(p))
                .map(|id| &rules.list[*id])
                .peekable();
            let inside = above.peek().map(|r| r.name.clone());
            let in_dependencies = above.any(|r| r.category == Category::ProjectDependencies);
            let minor =
                matches!(rule.category, Category::ProjectDependencies | Category::PackageCache);
            // What's inside node_modules, or a dependency folder inside an SDK or cache, is noise.
            if hit.bytes < SMALLEST || in_dependencies || (minor && inside.is_some()) {
                return None;
            }
            Some(Item {
                name: rule.name.clone(),
                version: if versions {
                    version::detect(&rule.version, &hit.path)
                } else {
                    String::new()
                },
                category: place(rule.category, &hit.path),
                bytes: hit.bytes,
                freed: hit.bytes,
                inside,
                path: hit.path.clone(),
            })
        })
        .collect();
    if versions {
        sort(&mut items);
    }
    items
}

pub(crate) fn sort(items: &mut [Item]) {
    items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
}

/// Adjusts a rule's category for where the match was found: temporary folders,
/// and copies that belong to an app or game and must be left alone.
fn place(category: Category, path: &Path) -> Category {
    const APP_FOLDERS: [&str; 13] = [
        ".lunarclient",
        ".minecraft",
        "plugins",
        "steamapps",
        "steamlibrary",
        "xboxgames",
        "games",
        "epic games",
        "jbr",
        "extensions",
        "resources",
        "libreoffice",
        "windowsapps",
    ];
    let names: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(n) => Some(n.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect();
    let parents = &names[..names.len().saturating_sub(1)];
    let in_app = names.iter().any(|n| {
        APP_FOLDERS.contains(&n.as_str()) || n.contains("launcher")
    });
    let installed = parents.iter().any(|n| Os::INSTALL_FOLDERS.contains(&n.as_str()));
    let in_app = in_app || Os::in_app(parents);
    if Os::is_temporary(parents) || parents.iter().any(|n| n == "temp" || n == "tmp") {
        Category::Temporary
    } else if in_app || (category == Category::ProjectDependencies && installed) {
        Category::Bundled
    } else {
        category
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn location_decides_the_category() {
        use Category::*;
        for (from, path, want) in [
            (Sdk, r"C:\Python312", Sdk),
            (Sdk, r"C:\Program Files\nodejs", Sdk),
            (Sdk, r"D:\Games\Thing\python", Bundled),
            (Sdk, r"C:\Program Files\Android\Android Studio\jbr", Bundled),
            (Sdk, r"C:\Users\me\MyLauncher-1.2\java", Bundled),
            (ProjectDependencies, r"C:\Users\me\code\app\node_modules", ProjectDependencies),
            (ProjectDependencies, r"C:\Users\me\AppData\Local\App\node_modules", Bundled),
            (ProjectDependencies, r"C:\Users\me\AppData\Local\Temp\x\target", Temporary),
            // A folder merely called temp is not inside a temporary folder.
            (Sdk, r"C:\work\temp", Sdk),
        ] {
            assert_eq!(place(from, Path::new(path)), want, "{path}");
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn location_decides_the_category() {
        use Category::*;
        for (from, path, want) in [
            (Sdk, "/Users/me/.nvm/versions/node/v20", Sdk),
            (Sdk, "/Applications/Xcode.app", Sdk),
            (Sdk, "/Applications/Android Studio.app/Contents/jbr/Contents/Home", Bundled),
            (Sdk, "/Library/Java/JavaVirtualMachines/a.jdk/Contents/Home", Sdk),
            (ProjectDependencies, "/Users/me/Projects/app/node_modules", ProjectDependencies),
            (ProjectDependencies, "/Users/me/.vscode/extensions/x/node_modules", Bundled),
            (ProjectDependencies, "/Users/me/Library/Application Support/X/node_modules", Bundled),
            (PackageCache, "/Users/me/Library/Caches/pip", PackageCache),
            (ProjectDependencies, "/private/var/folders/ab/cd/T/x/target", Temporary),
            (ProjectDependencies, "/private/tmp/x/target", Temporary),
        ] {
            assert_eq!(place(from, Path::new(path)), want, "{path}");
        }
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(size_label(512 * 1024), "512 KB");
        assert_eq!(size_label(613 * 1024 * 1024), "613 MB");
        assert_eq!(size_label(3 * 1024 * 1024 * 1024 / 2), "1.50 GB");
    }
}
