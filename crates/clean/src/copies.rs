//! SDKs that were only unpacked or copied, so nothing can uninstall them. They can go to
//! the Recycle Bin, but are never deleted for good.
use std::path::Path;
use std::sync::atomic::AtomicBool;

use sweep_scan::{Category, Item, is_within};

use crate::review::{Kind, Limits, Review, off_limits, out_of_bounds, review_with};
use crate::status::{Status, status};
use crate::uninstall::{Installed, installed_here, uninstallers};

/// Why an SDK can't be moved to the Recycle Bin, as far as that shows without looking
/// into it. `None` if nothing speaks against it.
pub fn copy_refusal(item: &Item, installed: &Installed, limits: &Limits) -> Option<String> {
    if let Some(why) = out_of_bounds(item, limits) {
        return Some(why);
    }
    if !crate::CAN_UNINSTALL {
        return Some(crate::NO_UNINSTALLING.into());
    }
    let kind = matches!(item.category, Category::Sdk | Category::Runtime | Category::DevTool);
    if status(item).0 != Status::Uninstall || !kind || item.name.starts_with("Docker") {
        return Some("Only SDKs and tools without an uninstaller can be moved.".into());
    }
    if let Some(why) = off_limits(&item.path) {
        return Some(why.into());
    }
    let path = item.path.to_string_lossy().to_lowercase();
    for (part, manager) in [(r"\scoop\apps\", "Scoop"), (r"\winget\packages\", "winget")] {
        if path.contains(part) {
            return Some(format!("{manager} manages it. Uninstall it there."));
        }
    }
    if uninstallers(item, installed, limits).is_ok() {
        return Some("It has an uninstaller, which should be used instead.".into());
    }
    if let Some(name) = installed_here(item, installed) {
        return Some(format!("Windows lists {name}, which seems to be this. Uninstall that instead."));
    }
    // MSYS2 keeps the user's files inside itself.
    let mut home = std::fs::read_dir(item.path.join("home")).into_iter().flatten();
    if home.next().is_some() {
        return Some("It has a home folder, which may hold files of your own.".into());
    }
    None
}

/// What stops working without it.
pub(crate) fn copy_warnings(item: &Item) -> Vec<String> {
    let inside = |p: &Path| p.is_absolute() && is_within(p, &item.path);
    let mut warnings = Vec::new();
    let path = std::env::var_os("PATH").unwrap_or_default();
    if std::env::split_paths(&path).any(|p| inside(&p)) {
        warnings.push("On your PATH, so its commands stop working".into());
    }
    let mut names: Vec<String> = std::env::vars_os()
        .filter(|(name, value)| !name.eq_ignore_ascii_case("PATH") && inside(Path::new(value)))
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect();
    names.sort();
    if !names.is_empty() {
        warnings.push(format!("{} points to it", names.join(" and ")));
    }
    if item.name == "Python" {
        warnings.push("Virtual environments made with it stop working".into());
    }
    if warnings.is_empty() {
        warnings.push("Make sure that no project needs it".into());
    }
    warnings
}

/// Like [`crate::review`], for one SDK without an uninstaller.
pub fn review_copy(item: &Item, limits: &Limits, cancel: &AtomicBool) -> Option<Review> {
    review_with(std::slice::from_ref(item), limits, cancel, Kind::Copy)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::uninstall::Program;

    fn item(name: &str, version: &str, category: Category, path: &str) -> Item {
        Item {
            name: name.into(),
            version: version.into(),
            category,
            bytes: 1,
            freed: 1,
            inside: None,
            path: path.into(),
        }
    }

    #[test]
    fn only_unmanaged_sdks_may_be_moved() {
        let none = Installed::default();
        let limits = Limits::default();
        let home = std::env::var("USERPROFILE").unwrap();
        let at = |name: &str, version: &str, path: &str| {
            item(name, version, Category::Sdk, &format!(r"{home}\{path}"))
        };
        let why = |i: &Item, installed: &Installed| copy_refusal(i, installed, &limits);
        assert_eq!(why(&at("Flutter SDK", "3.38.5", r"sdks\flutter"), &none), None);
        assert_eq!(why(&at("Python", "3.12.9", r"uv\python-3.12.9"), &none), None);

        let mut nested = at("Dart SDK", "3", r"sdks\flutter\dart");
        nested.inside = Some("Flutter SDK".into());
        assert!(why(&nested, &none).is_some());
        assert!(why(&at("Node.js", "20", r"scoop\apps\nodejs"), &none).unwrap().contains("Scoop"));
        let godot = item("Godot", "4", Category::Sdk, r"C:\Program Files\Godot");
        assert!(why(&godot, &none).unwrap().contains("installed programs"));
        for category in [Category::Database, Category::PackageCache, Category::Bundled] {
            let other = item("PostgreSQL", "16", category, &format!(r"{home}\pg"));
            assert!(why(&other, &none).is_some(), "{category:?}");
        }
    }

    #[test]
    fn what_windows_lists_is_not_moved() {
        let home = std::env::var("USERPROFILE").unwrap();
        let go = item("Go", "1.24.1", Category::Sdk, &format!(r"{home}\sdks\go"));
        let msi = "MsiExec.exe /X{C88E1536-B969-551C-BD73-956329A6D5B0}";
        let listed = |name: &str, location: &str, uninstall: &str| {
            let program = Program {
                name: name.into(),
                location: location.into(),
                uninstall: uninstall.into(),
            };
            let mut installed = Installed::default();
            installed.programs.push(program);
            copy_refusal(&go, &installed, &Limits::default()).is_some()
        };
        assert!(listed("Anything", &format!(r"{home}\sdks"), msi), "installed around it");
        assert!(listed("Anything", &format!(r"{home}\sdks\go\bin"), msi), "installed inside it");
        assert!(listed("Go Programming Language 1.24.1", "", msi), "same name and version");
        assert!(!listed("Go Programming Language 1.24.1", r"C:\Go", msi), "known to be elsewhere");
        assert!(!listed("Google Chrome 1.24.1", "", msi));
        assert!(!listed("Go Programming Language 1.23.0", "", msi));
    }
}
