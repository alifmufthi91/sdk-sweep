//! Runs real scans over small made-up folders. They look like those on Windows, see `macos.rs`
//! for the others.
#![cfg(windows)]
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use sweep_scan::{Category, Item, Options, Progress, Report, Rules, rescan, scan};

const MB: usize = 1024 * 1024;

/// A folder that is removed when the test ends. It lives in the build folder,
/// because everything below the system's Temp counts as temporary.
struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .parent()
            .unwrap()
            .join(format!("scan-fixture-{}-{id}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, path: &str, bytes: usize) -> &Self {
        self.text(path, &"x".repeat(bytes))
    }

    fn text(&self, path: &str, text: &str) -> &Self {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        self
    }

    fn scan(&self) -> Report {
        let options = Options { roots: vec![self.0.clone()], ..Default::default() };
        scan(&Rules::built_in(), &options, &Progress::default()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn names(report: &Report) -> Vec<&str> {
    report.items.iter().map(|i| i.name.as_str()).collect()
}

fn find<'a>(report: &'a Report, name: &str) -> &'a Item {
    report
        .items
        .iter()
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("no {name} in {:?}", names(report)))
}

#[test]
fn sizes_versions_and_nesting() {
    let f = Fixture::new();
    f.file("flutter/bin/flutter.bat", 10)
        .file("flutter/packages/flutter/a", 2 * MB)
        .text("flutter/version", "3.38.5\n")
        .file("flutter/bin/cache/dart-sdk/bin/dart.exe", 3 * MB)
        .file("flutter/bin/cache/dart-sdk/lib/core/b", 5)
        .text("flutter/bin/cache/dart-sdk/version", "3.10.4");
    let report = f.scan();
    let flutter = find(&report, "Flutter SDK");
    let dart = find(&report, "Dart SDK");
    assert_eq!(flutter.version, "3.38.5");
    assert_eq!(flutter.bytes, (5 * MB + 10 + 7 + 5 + 6) as u64);
    assert_eq!(flutter.inside, None);
    assert_eq!(dart.version, "3.10.4");
    assert_eq!(dart.inside.as_deref(), Some("Flutter SDK"));
    assert_eq!(report.bytes(), flutter.bytes, "nested items must not count twice");
}

#[test]
fn versions_from_release_files_json_and_folders() {
    let f = Fixture::new();
    f.file("jdk/bin/javac.exe", 2 * MB)
        .text("jdk/release", "IMPLEMENTOR=\"x\"\nJAVA_VERSION=\"22.0.1\"\n")
        .file("fl/bin/flutter.bat", 2 * MB)
        .file("fl/packages/flutter/a", 1)
        .text("fl/bin/cache/flutter.version.json", "{ \"frameworkVersion\": \"3.40.0\" }")
        .file("net/dotnet.exe", 2 * MB)
        .file("net/sdk/8.0.428/a", 1)
        .file("net/sdk/9.0.100/a", 1);
    let report = f.scan();
    assert_eq!(find(&report, "JDK (Java)").version, "22.0.1");
    assert_eq!(find(&report, "Flutter SDK").version, "3.40.0");
    assert_eq!(find(&report, ".NET SDK").version, "8.0.428, 9.0.100");
}

#[test]
fn excluded_contents_pick_the_right_rule() {
    let f = Fixture::new();
    f.file("jre/bin/java.exe", 2 * MB)
        .file("jre/lib/a", 1)
        .file("app/.venv/pyvenv.cfg", 1)
        .file("app/.venv/python.exe", 2 * MB)
        .file("app/.venv/Lib/site-packages/a", 1);
    let report = f.scan();
    let mut names = names(&report);
    names.sort();
    assert_eq!(names, ["JRE (Java runtime)", "Python virtual env"]);
}

#[test]
fn contents_of_dependency_folders_are_not_listed() {
    let f = Fixture::new();
    f.file("app/node_modules/a/node_modules/b", 2 * MB)
        .file("app/node_modules/bun/bun.exe", 2 * MB)
        .file("small/node_modules/a", 10);
    let report = f.scan();
    assert_eq!(names(&report), ["node_modules"]);
    assert_eq!(report.items[0].category, Category::ProjectDependencies);
    assert_eq!(report.items[0].bytes, 4 * MB as u64);
}

#[test]
fn links_are_not_followed_or_counted_twice() {
    let f = Fixture::new();
    f.file("v20/node.exe", 2 * MB).file("v20/node_modules/npm/a", 1);
    let made = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(f.0.join("current"))
        .arg(f.0.join("v20"))
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let report = f.scan();
    // Remove the link itself first, so cleaning up can't reach through it.
    fs::remove_dir(f.0.join("current")).unwrap();
    assert_eq!(names(&report), ["Node.js"]);
    assert_eq!(report.files, 2);
}

#[test]
fn unusual_and_long_names_are_handled() {
    let f = Fixture::new();
    let deep = format!("{}/ディープ", vec!["d".repeat(60); 5].join("/"));
    let dir = PathBuf::from(format!(r"\\?\{}", f.0.display())).join(deep.replace('/', "\\"));
    fs::create_dir_all(dir.join("bin")).unwrap();
    fs::write(dir.join(r"bin\javac.exe"), "x".repeat(2 * MB)).unwrap();
    let report = f.scan();
    let _ = fs::remove_dir_all(format!(r"\\?\{}", f.0.display()));
    let jdk = find(&report, "JDK (Java)");
    assert!(jdk.path.ends_with("ディープ") && jdk.path.as_os_str().len() > 300);
}

#[test]
fn a_cancelled_scan_has_no_result() {
    let f = Fixture::new();
    f.file("a/node_modules/b", 2 * MB);
    let progress = Progress::default();
    progress.cancel();
    let options = Options { roots: vec![f.0.clone()], ..Default::default() };
    assert!(scan(&Rules::built_in(), &options, &progress).is_none());
}

#[test]
fn overlapping_folders_are_scanned_once() {
    let f = Fixture::new();
    f.file("a/node_modules/b", 2 * MB);
    let options =
        Options { roots: vec![f.0.join("a"), f.0.clone(), f.0.clone()], ..Default::default() };
    let report = scan(&Rules::built_in(), &options, &Progress::default()).unwrap();
    assert_eq!((report.items.len(), report.files), (1, 1));
}

#[test]
fn a_partial_rescan_matches_a_full_one() {
    let f = Fixture::new();
    f.file("app/node_modules/a", 2 * MB)
        .file("other/node_modules/a", 3 * MB)
        .file("gone/node_modules/a", 4 * MB)
        .file("disk/ext4.vhdx", 2 * MB)
        .file("flutter/bin/flutter.bat", 10)
        .file("flutter/packages/flutter/a", 2 * MB)
        .file("flutter/bin/cache/dart-sdk/bin/dart.exe", 3 * MB)
        .file("flutter/bin/cache/dart-sdk/lib/core/b", 5);
    let old = f.scan();
    f.file("app/node_modules/b", MB)
        .file("disk/ext4.vhdx", 5 * MB)
        .file("flutter/bin/cache/dart-sdk/c", MB);
    fs::remove_dir_all(f.0.join("gone")).unwrap();
    // Dart is inside Flutter, so Flutter has to be measured again as well.
    let folders = ["APP/node_modules", "gone/node_modules", "disk/ext4.vhdx", "flutter/bin/cache/dart-sdk"]
        .map(|p| f.0.join(p));
    let part = rescan(&Rules::built_in(), &old, &folders, &Options::default(), &Progress::default()).unwrap();
    let list = |r: &Report| -> Vec<_> {
        let mut all: Vec<_> = r
            .items
            .iter()
            .map(|i| (i.path.to_string_lossy().to_lowercase(), i.bytes, i.inside.clone()))
            .collect();
        all.sort();
        all
    };
    assert_eq!(list(&part), list(&f.scan()));
    assert_ne!(list(&part), list(&old));

    // A folder above the items also finds new ones, and the rest stays untouched.
    f.file("app/web/node_modules/a", 2 * MB).file("other/node_modules/b", MB);
    let app = rescan(&Rules::built_in(), &part, &[f.0.join("app")], &Options::default(), &Progress::default()).unwrap();
    assert_eq!(app.items.len(), part.items.len() + 1);
    let other = f.0.join("other");
    let size = |r: &Report| r.items.iter().find(|i| i.path.starts_with(&other)).unwrap().bytes;
    assert_eq!(size(&app), size(&part));
}

#[test]
fn a_rescan_stays_inside_the_scanned_folders() {
    let f = Fixture::new();
    f.file("work/a/node_modules/a", 2 * MB).file("outside/node_modules/a", 2 * MB);
    let options = Options { roots: vec![f.0.join("work")], ..Default::default() };
    let rules = Rules::built_in();
    let old = scan(&rules, &options, &Progress::default()).unwrap();
    f.file("work/b/node_modules/a", 2 * MB);
    let again = |folder: PathBuf| rescan(&rules, &old, &[folder], &Options::default(), &Progress::default()).unwrap();
    assert_eq!(again(f.0.clone()).items.len(), 2);
    assert_eq!(again(f.0.join("outside")).items.len(), 1);
}

#[test]
fn files_with_several_names_are_counted_once() {
    let f = Fixture::new();
    f.file("app/target/debug/deps/app.exe", 4 * MB)
        .file("app/target/debug/own", MB)
        .text("app/target/.rustc_info.json", "{}")
        .file("outside/shared", 2 * MB);
    let target = f.0.join(r"app\target\debug");
    fs::hard_link(target.join(r"deps\app.exe"), target.join("app.exe")).unwrap();
    fs::hard_link(f.0.join(r"outside\shared"), target.join("shared")).unwrap();
    let report = f.scan();
    let item = find(&report, "Rust build output (target)");
    assert_eq!(item.bytes, 7 * MB as u64 + 2);
    assert_eq!(item.freed, 5 * MB as u64 + 2, "the shared file stays outside");
}

#[test]
fn folders_that_share_files_free_more_together() {
    let f = Fixture::new();
    f.file("uv/cache/archive-v0/shared", 4 * MB)
        .file("uv/cache/archive-v0/own", MB)
        .file("a/.venv/own", 2 * MB)
        .text("a/.venv/pyvenv.cfg", "x")
        .file("b/.venv/own", 3 * MB)
        .text("b/.venv/pyvenv.cfg", "x")
        .file("elsewhere/kept", 2 * MB);
    let link = |from: &str, to: &str| fs::hard_link(f.0.join(from), f.0.join(to)).unwrap();
    link("uv/cache/archive-v0/shared", "a/.venv/shared");
    // Also has a name that no item holds, so it is never given back.
    link("elsewhere/kept", "a/.venv/kept");
    link("elsewhere/kept", "b/.venv/kept");
    let report = f.scan();
    let of = |r: &Report, end: &str| r.items.iter().find(|i| i.path.ends_with(end)).unwrap().clone();
    let (cache, a, b) = (r"uv\cache", r"a\.venv", r"b\.venv");
    let mb = |bytes: u64| bytes / MB as u64;
    assert_eq!((mb(of(&report, cache).freed), mb(of(&report, a).freed)), (1, 2));
    let freed = |r: &Report, ends: &[&str]| {
        mb(r.freed_by(|i| ends.iter().any(|end| i.path.ends_with(end))))
    };
    assert_eq!(freed(&report, &[cache]), 1);
    assert_eq!(freed(&report, &[cache, a]), 7);
    assert_eq!(freed(&report, &[cache, b]), 4);
    assert_eq!(freed(&report, &[cache, a, b]), 10);

    // Once the cache is gone, rescanning just that must correct the environment as well.
    fs::remove_dir_all(f.0.join("uv")).unwrap();
    let folders = [f.0.join(r"uv\cache")];
    let after = rescan(&Rules::built_in(), &report, &folders, &Options::default(), &Progress::default()).unwrap();
    assert_eq!(mb(of(&after, a).freed), 6);
    assert_eq!(after.freed_by(|_| true), f.scan().freed_by(|_| true));
}

#[test]
fn a_scan_can_be_watched() {
    let f = Fixture::new();
    f.file("app/node_modules/a", 2 * MB).text("app/package.json", "{}").file("b/c/d", 10);
    let progress = Progress::default();
    assert_eq!(progress.share(), 0.);
    let options = Options { roots: vec![f.0.clone()], ..Default::default() };
    let report = scan(&Rules::built_in(), &options, &progress).unwrap();
    assert!((progress.share() - 1.).abs() < 0.001, "{}", progress.share());
    assert!(progress.current().starts_with(&f.0));
    // Once the scan ended, what was found so far is what the report holds.
    let so_far = progress.so_far(&Rules::built_in());
    assert_eq!(so_far.len(), report.items.len());
    assert_eq!((&so_far[0].path, so_far[0].bytes), (&report.items[0].path, report.items[0].bytes));
    assert!(report.unread.is_empty() && report.unreadable == 0);
}

#[test]
fn folders_that_cannot_be_read_are_listed() {
    let f = Fixture::new();
    let gone = f.0.join("not there");
    let options = Options { roots: vec![gone.clone()], ..Default::default() };
    let report = scan(&Rules::built_in(), &options, &Progress::default()).unwrap();
    assert_eq!((report.unreadable, report.unread.len()), (1, 1));
    assert_eq!(report.unread[0].path, gone);
    assert!(report.unread[0].why.contains("gone"));
}

#[test]
fn skipped_folders_are_never_looked_into() {
    let f = Fixture::new();
    f.file("app/node_modules/a", 2 * MB).text("app/package.json", "{}");
    f.file("games/tool/node_modules/a", 3 * MB).text("games/tool/package.json", "{}");
    f.file("app/node_modules/own/b", 5 * MB);
    let skip = vec![f.0.join("GAMES"), f.0.join(r"app\node_modules\own")];
    let options = Options { roots: vec![f.0.clone()], skip, ..Default::default() };
    let progress = Progress::default();
    let report = scan(&Rules::built_in(), &options, &progress).unwrap();
    assert_eq!(report.items.len(), 1, "{:?}", names(&report));
    assert_eq!(report.items[0].bytes, 2 * MB as u64);
    assert_eq!(report.unreadable, 0);
    // Scanning part of it again keeps to that as well.
    let again = rescan(&Rules::built_in(), &report, std::slice::from_ref(&f.0), &options, &Progress::default()).unwrap();
    assert_eq!((again.items.len(), again.items[0].bytes), (1, 2 * MB as u64));
}
