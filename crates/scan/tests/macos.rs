//! Runs real scans over small made-up folders that look like those on a Mac.
//! They also pass on Linux.
#![cfg(not(windows))]
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use sweep_scan::{Category, Item, Options, Progress, Report, Rules, rescan, scan};

const MB: usize = 1024 * 1024;

/// A folder that is removed when the test ends.
struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        // Not in the folder for temporary files, where everything counts as temporary.
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .parent()
            .unwrap()
            .join(format!("mac-fixture-{}-{id}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, path: &str, bytes: usize) -> &Self {
        self.text(path, &"x".repeat(bytes))
    }

    fn text(&self, path: &str, text: &str) -> &Self {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        // Some file systems only decide what a file takes up once it is on the disk.
        fs::File::open(&path).unwrap().sync_all().unwrap();
        self
    }

    fn options(&self) -> Options {
        Options { roots: vec![self.0.clone()], ..Default::default() }
    }

    fn scan(&self) -> Report {
        scan(&Rules::built_in(), &self.options(), &Progress::default()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn names(report: &Report) -> Vec<&str> {
    let mut names: Vec<&str> = report.items.iter().map(|i| i.name.as_str()).collect();
    names.sort();
    names
}

fn find<'a>(report: &'a Report, name: &str) -> &'a Item {
    report.items.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("no {name} in {:?}", names(report)))
}

#[test]
fn sdks_and_versions() {
    let f = Fixture::new();
    f.file("flutter/bin/flutter", 10)
        .file("flutter/packages/flutter/a", 2 * MB)
        .text("flutter/version", "3.38.5\n")
        .file("flutter/bin/cache/dart-sdk/bin/dart", 3 * MB)
        .file("flutter/bin/cache/dart-sdk/lib/core/b", 5)
        .text("flutter/bin/cache/dart-sdk/version", "3.10.4")
        .file("jdk-22.jdk/Contents/Home/bin/javac", 2 * MB)
        .text("jdk-22.jdk/Contents/Home/release", "JAVA_VERSION=\"22.0.1\"\n")
        .file(".nvm/versions/node/v20.1.0/bin/node", 2 * MB)
        .file(".nvm/versions/node/v20.1.0/lib/node_modules/npm/a", 1)
        .file(".gvm/gos/go1.25/bin/go", 2 * MB)
        .file(".gvm/gos/go1.25/src/a", 1)
        .text(".gvm/gos/go1.25/VERSION", "go1.25.1\ntime x\n")
        .file("Xcode.app/Contents/MacOS/Xcode", 2 * MB)
        .file("Xcode.app/Contents/Developer/a", 1)
        .text(
            "Xcode.app/Contents/version.plist",
            "<dict>\n<key>CFBundleShortVersionString</key>\n\t<string>26.2</string>\n</dict>",
        );
    let report = f.scan();
    for (name, version) in [
        ("Flutter SDK", "3.38.5"),
        ("Dart SDK", "3.10.4"),
        ("JDK (Java)", "22.0.1"),
        ("Node.js", "v20.1.0"),
        ("Go", "go1.25.1"),
        ("Xcode", "26.2"),
    ] {
        assert_eq!(find(&report, name).version, version, "{name}");
    }
    assert_eq!(find(&report, "Dart SDK").inside.as_deref(), Some("Flutter SDK"));
    assert_eq!(find(&report, "Xcode").category, Category::Sdk);
}

#[test]
fn caches_and_project_dependencies() {
    let f = Fixture::new();
    f.file("me/Library/Caches/pip/http-v2/a", 2 * MB)
        .file("me/.npm/_cacache/a", 2 * MB)
        .file("me/Library/Developer/Xcode/DerivedData/App/a", 2 * MB)
        .file("me/Projects/app/ios/Pods/Manifest.lock", 2 * MB)
        .file("me/Projects/app/ios/Pods/Target Support Files/a", 1)
        .file("me/Projects/app/node_modules/a/node_modules/b", 2 * MB)
        .file("me/Projects/api/.venv/pyvenv.cfg", 1)
        .file("me/Projects/api/.venv/bin/python3", 1)
        .file("me/Projects/api/.venv/bin/cmake", 1)
        .file("me/Projects/api/.venv/include/a", 1)
        .file("me/Projects/api/.venv/share/a", 1)
        .file("me/Projects/api/.venv/lib/a", 2 * MB)
        .file("me/Projects/tiny/node_modules/a", 10);
    let report = f.scan();
    let mut want = [
        "CocoaPods (Pods)",
        "Python virtual env",
        "Xcode build output (DerivedData)",
        "node_modules",
        "npm cache",
        "pip cache",
    ];
    want.sort();
    assert_eq!(names(&report), want);
    assert_eq!(find(&report, "CocoaPods (Pods)").category, Category::ProjectDependencies);
}

#[test]
fn links_are_not_followed_or_counted_twice() {
    let f = Fixture::new();
    f.file("v20/bin/node", 2 * MB).file("v20/lib/node_modules/npm/a", 1);
    symlink(f.0.join("v20"), f.0.join("current")).unwrap();
    symlink(f.0.join("missing"), f.0.join("nowhere")).unwrap();
    let report = f.scan();
    assert_eq!(names(&report), ["Node.js"]);
    assert_eq!(report.files, 2);
}

#[test]
fn disk_images_count_what_they_use() {
    let f = Fixture::new();
    f.file("vms/0/data/Docker.raw", 2 * MB);
    let image = f.0.join("vms/0/data/Docker.raw");
    fs::OpenOptions::new().write(true).open(&image).unwrap().set_len(1 << 36).unwrap();
    let report = f.scan();
    let bytes = find(&report, "Docker disk image").bytes;
    assert!((2 * MB as u64..3 * MB as u64).contains(&bytes), "{bytes}");
    // Reading the size again after a cleaning must come to the same.
    let again = rescan(&Rules::built_in(), &report, &[image], &f.options(), &Progress::default()).unwrap();
    assert_eq!(find(&again, "Docker disk image").bytes, bytes);
}

#[test]
fn shared_files_are_counted_once() {
    let f = Fixture::new();
    f.file(".cache/uv/archive-v0/a", 3 * MB).file("app/.venv/pyvenv.cfg", 1).file("app/.venv/lib/own", MB);
    fs::hard_link(f.0.join(".cache/uv/archive-v0/a"), f.0.join("app/.venv/lib/a")).unwrap();
    let report = f.scan();
    let (cache, env) = (find(&report, "uv cache"), find(&report, "Python virtual env"));
    assert_eq!((cache.bytes, cache.freed), (3 * MB as u64, 0));
    assert_eq!((env.bytes, env.freed), (4 * MB as u64 + 1, MB as u64 + 1));
    assert_eq!(report.freed_by(|_| true), 4 * MB as u64 + 1);
}

#[test]
fn skipped_folders_are_left_out() {
    let f = Fixture::new();
    f.file("a/node_modules/x", 2 * MB).file("b/node_modules/x", 2 * MB);
    let options = Options { skip: vec![f.0.join("B")], ..f.options() };
    let report = scan(&Rules::built_in(), &options, &Progress::default()).unwrap();
    assert_eq!(report.items.len(), 1);
    assert_eq!(report.items[0].path, f.0.join("a/node_modules"));
}
