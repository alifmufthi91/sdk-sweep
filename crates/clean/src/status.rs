//! Which items may be cleaned at all, and how sure that is.
use std::path::Path;

use sweep_scan::{Category, Item};

use crate::platform::{Os, Platform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Safe,
    Review,
    Uninstall,
    Protected,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Safe => "Safe to clean",
            Self::Review => "Review first",
            Self::Uninstall => "Uninstall instead",
            Self::Protected => "Protected",
        }
    }

    pub fn can_clean(self) -> bool {
        matches!(self, Self::Safe | Self::Review)
    }
}

/// Caches that their tool downloads or builds again by itself, each with entries
/// that one of its folders has. A cache that isn't listed here is never called safe,
/// and one without a known entry is not deleted for good.
const SAFE_CACHES: [(&str, &[&str]); 15] = [
    ("npm cache", &["_cacache"]),
    ("Yarn cache", &["v*"]),
    ("pnpm store", &["v*"]),
    ("Bun cache", &[]),
    ("pip cache", &["http*", "wheels", "selfcheck"]),
    ("uv cache", &["archive-v*", "wheels-v*", "simple-v*"]),
    ("Conda package cache", &["urls.txt"]),
    ("NuGet packages", &[]),
    ("NuGet HTTP cache", &[]),
    ("Gradle cache", &["modules-*", "jars-*", "journal-*"]),
    ("Cargo registry", &["index"]),
    ("Go module cache", &[r"cache\download"]),
    ("Go build cache", &["trim.txt"]),
    ("Electron cache", &[]),
    ("electron-builder cache", &[]),
];
pub const RUST_OUTPUT: &str = "Rust build output (target)";
/// Where a cleaning that was cut off left what it was deleting.
pub const LEFTOVER: &str = "Unfinished SDK Sweep cleaning";
const VS_PACKAGES: &str = "Visual Studio installer cache";
const ANDROID_EMULATORS: &str = "Android emulators (AVD)";

fn safe_cache(name: &str) -> Option<&'static [&'static str]> {
    SAFE_CACHES.iter().find(|c| c.0 == name).map(|c| c.1)
}

/// The status and a one-line reason for it.
pub fn status(item: &Item) -> (Status, String) {
    use Status::*;
    let name = item.name.as_str();
    let (status, why) = match item.category {
        _ if item.inside.is_some() => {
            let owner = item.inside.as_deref().unwrap_or_default();
            return (Protected, format!("Part of {owner}, so it can't be removed on its own."));
        }
        // It may hold something that was on its way to the Recycle Bin.
        _ if name == LEFTOVER => (Review, "Left over from a cleaning that was cut off."),
        Category::Bundled => (Protected, "Belongs to an app or game, which would break without it."),
        Category::Sdk | Category::Runtime | Category::DevTool | Category::Database => {
            (Uninstall, "Installed software. Remove it with its own uninstaller.")
        }
        Category::Containers if name == ANDROID_EMULATORS => {
            (Review, "Virtual devices, including anything saved on them.")
        }
        Category::Containers => (Protected, "May hold container data that exists nowhere else."),
        Category::ProjectDependencies if name == RUST_OUTPUT => {
            (Safe, "Build output. The next build creates it again.")
        }
        Category::ProjectDependencies => {
            (Review, "Can be installed again, but the project won't run until then.")
        }
        Category::Temporary => (Review, "In a temporary folder, but a program may still be using it."),
        Category::PackageCache if safe_cache(name).is_some() => {
            (Safe, "A cache. Its tool downloads or builds again what it needs.")
        }
        Category::PackageCache if Os::INSTALLED_PACKAGES.contains(&name) => {
            (Uninstall, "Tools you installed. Remove them with their package manager.")
        }
        _ if Os::IRREPLACEABLE.contains(&name) => {
            (Protected, "Can't be made again. Remove what you don't need with the app that made it.")
        }
        Category::PackageCache if name == VS_PACKAGES => {
            (Protected, "Visual Studio needs it to repair or uninstall itself.")
        }
        Category::PackageCache => {
            (Review, "Large downloads, or files that may not come back by themselves.")
        }
    };
    (status, why.to_string())
}

/// Whether the folder's contents confirm that it is what its name says, which is
/// needed to delete it for good.
pub(crate) fn confirmed(item: &Item, entries: &[String]) -> bool {
    if status(item).0 != Status::Safe {
        return false;
    }
    if item.name == RUST_OUTPUT {
        return entries.iter().any(|e| e == ".rustc_info.json");
    }
    let subfolders = |p: &Path| {
        std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).take(20).collect::<Vec<_>>()
    };
    if item.name == "NuGet packages" {
        // <package>/<version>/.nupkg.metadata
        let versions = subfolders(&item.path).into_iter().flat_map(|p| subfolders(&p));
        return versions.into_iter().any(|v| v.join(".nupkg.metadata").is_file());
    }
    if item.name == "NuGet HTTP cache" {
        // <hash>$<address of the source>
        return entries.iter().any(|e| e.split_once('$').is_some_and(|(hash, _)| hash.len() == 40));
    }
    safe_cache(&item.name).unwrap_or_default().iter().any(|mark| {
        if mark.contains('\\') {
            return item.path.join(mark).is_dir();
        }
        match mark.strip_suffix('*') {
            Some(start) => entries.iter().any(|e| {
                e.strip_prefix(start).is_some_and(|rest| {
                    start.len() > 1 || rest.starts_with(|c: char| c.is_ascii_digit())
                })
            }),
            None => entries.iter().any(|e| e == mark),
        }
    })
}

/// Top-level entries that show the folder holds more than its kind should,
/// such as someone's scripts next to a Python environment.
pub(crate) fn own_files(item: &Item, entries: &[String]) -> Vec<String> {
    const PROJECT: [&str; 9] = [
        ".git", ".hg", ".svn", "cargo.toml", "pyproject.toml", "package.json", "go.mod",
        "requirements.txt", "pubspec.yaml",
    ];
    const ENVIRONMENT: [&str; 15] = [
        "include", "lib", "lib64", "scripts", "bin", "share", "etc", "man", "doc", "tcl",
        "pyvenv.cfg", ".gitignore", "cachedir.tag", ".lock", ".ds_store",
    ];
    // Flutter and Emscripten are used as copies of their own repository.
    let usual: &[&str] = match item.name.as_str() {
        "Flutter SDK" => &[".git", "pubspec.yaml"],
        "Emscripten SDK" => &[".git"],
        _ => &[],
    };
    let environment = item.name == "Python virtual env";
    entries
        .iter()
        .filter(|e| !usual.contains(&e.as_str()))
        .filter(|e| {
            PROJECT.contains(&e.as_str())
                || Path::new(e).extension().is_some_and(|x| x == "sln")
                || (environment && !ENVIRONMENT.contains(&e.as_str()))
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sweep_scan::Rules;

    fn item(name: &str, category: Category) -> Item {
        Item {
            name: name.into(),
            version: String::new(),
            category,
            bytes: 1,
            freed: 1,
            inside: None,
            path: r"C:\x".into(),
        }
    }

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn unsure_items_are_never_called_safe() {
        use Category::*;
        let of = |name, category| status(&item(name, category)).0;
        assert_eq!(of("uv cache", PackageCache), Status::Safe);
        assert_eq!(of("A cache added later", PackageCache), Status::Review);
        assert_eq!(of("node_modules", ProjectDependencies), Status::Review);
        assert_eq!(of("node_modules", Bundled), Status::Protected);
        assert_eq!(of("Docker disk image", Containers), Status::Protected);
        assert_eq!(of("npm global packages", PackageCache), Status::Uninstall);
        let mut nested = item("uv cache", PackageCache);
        nested.inside = Some("Something".into());
        assert_eq!(status(&nested).0, Status::Protected);
    }

    #[test]
    fn names_used_here_exist_in_the_rules() {
        let rules = Rules::built_in();
        let known: Vec<&str> = rules.names().collect();
        let used = SAFE_CACHES.iter().map(|c| c.0).chain(Os::INSTALLED_PACKAGES.iter().chain(Os::IRREPLACEABLE).copied());
        let used = used.chain([RUST_OUTPUT, LEFTOVER, ANDROID_EMULATORS]).chain(cfg!(windows).then_some(VS_PACKAGES));
        for name in used.chain(["Python virtual env"]) {
            assert!(known.contains(&name), "no rule is called {name}");
        }
    }

    #[test]
    fn a_cache_must_look_like_one() {
        let of = |name, entries: &[&str]| {
            confirmed(&item(name, Category::PackageCache), &list(entries))
        };
        assert!(of("npm cache", &["_cacache", "_logs"]));
        assert!(of("Yarn cache", &["v6"]));
        assert!(!of("Yarn cache", &["videos"]));
        assert!(!of("npm cache", &["src", "readme.md"]));
        assert!(!of("Bun cache", &["anything"]));
        assert!(!of("Playwright browsers", &["chromium-1"]));
    }

    #[test]
    fn own_files_are_noticed() {
        let venv = item("Python virtual env", Category::ProjectDependencies);
        assert!(own_files(&venv, &list(&["lib", "scripts", "include", "pyvenv.cfg"])).is_empty());
        assert_eq!(own_files(&venv, &list(&["lib", "scrapers.py", "pkg"])).len(), 2);
        let target = item(RUST_OUTPUT, Category::ProjectDependencies);
        assert!(own_files(&target, &list(&["debug", ".rustc_info.json"])).is_empty());
        assert_eq!(own_files(&target, &list(&["debug", ".git"])), [".git"]);
    }
}
