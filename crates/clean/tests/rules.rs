//! Tries to break every safety rule, on made-up folders only.
#![cfg(windows)]
use std::fs::{self, File};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use sweep_clean::{Keeps, Limits, Method, Outcome, Outcomes, Past, Progress, Review, can_restore, clean, history, restore, restore_blocked, review, review_copy, review_project};
use sweep_scan::{Item, Options, Progress as ScanProgress, Rules, scan};

const MB: usize = 1024 * 1024;

/// Dummy folders in the build folder, next to a file that must never be harmed.
struct Dummy {
    root: PathBuf,
    limits: Limits,
}

impl Dummy {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("clean-fixture-{}-{id}", std::process::id());
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).parent().unwrap().join(name);
        fs::create_dir_all(&root).unwrap();
        // Even a broken test can't reach anything outside its own folder.
        let limits = Limits { only: vec![root.clone()], ..Default::default() };
        let dummy = Self { root, limits };
        dummy.file("precious/work.txt", MB);
        dummy
    }

    fn path(&self, path: &str) -> PathBuf {
        self.root.join(path.replace('/', "\\"))
    }

    fn file(&self, path: &str, bytes: usize) -> &Self {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x".repeat(bytes)).unwrap();
        self
    }

    /// A junction, as created by `mklink /J`.
    fn link(&self, at: &str, to: &str) -> &Self {
        let at = self.path(at);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        let (cmd, to) = (["/c", "mklink", "/J"], self.path(to));
        let made = Command::new("cmd").args(cmd).arg(at).arg(to).output().unwrap();
        assert!(made.status.success(), "{made:?}");
        self
    }

    fn items(&self) -> Vec<Item> {
        let options = Options { roots: vec![self.root.clone()], ..Default::default() };
        scan(&Rules::built_in(), &options, &ScanProgress::default()).unwrap().items
    }

    fn review(&self) -> Review {
        review(&self.items(), &self.limits, &AtomicBool::new(false)).unwrap()
    }

    fn clean(&self, review: Review) -> Outcomes {
        self.clean_with(review, false)
    }

    fn clean_with(&self, review: Review, large: bool) -> Outcomes {
        let log = self.path("history.jsonl");
        clean(review, &self.limits, large, &log, &Progress::default()).unwrap()
    }

    fn precious_is_safe(&self) {
        assert_eq!(fs::metadata(self.path("precious/work.txt")).unwrap().len(), MB as u64);
        assert!(!self.path(".sweep-cleaning").exists());
    }

    // One dummy for each way of cleaning.

    fn gradle_cache(&self) -> &Self {
        // Gradle has no cleaning command, so Sweep deletes it itself.
        self.file(".gradle/caches/modules-2/a", MB).file(".gradle/caches/deep/er/b", MB)
    }
    fn packages(&self) -> &Self {
        self.file("app/node_modules/a/index.js", 2 * MB)
    }
    fn rust(&self) -> &Self {
        self.file("rust/target/debug/a", 2 * MB).file("rust/target/.rustc_info.json", 2);
        self.file("rust/src/lib.rs", 0);
        let tag = "Signature: 8a477f597d28d172789f06886806bc55\n";
        fs::write(self.path("rust/target/CACHEDIR.TAG"), tag).unwrap();
        fs::write(self.path("rust/Cargo.toml"), "[package]\nname = \"dummy\"\nversion = \"0.1.0\"\n[workspace]\n")
            .unwrap();
        self
    }
}

impl Drop for Dummy {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn blocked(review: &Review) -> String {
    assert_eq!(review.entries().len(), 1, "{review:?}");
    match review.entries()[0].method() {
        Method::Blocked(why) => why.clone(),
        other => panic!("not blocked: {other:?}"),
    }
}

fn why(outcomes: &Outcomes) -> String {
    assert_eq!(outcomes.len(), 1, "{outcomes:?}");
    match &outcomes[0].1 {
        Outcome::Skipped { why } => why.clone(),
        other => panic!("not skipped: {other:?}"),
    }
}

/// Removes a test's own folder from the Recycle Bin: the data and the note about it.
fn empty_from_bin(place: &Path) {
    let name = place.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("$R"), "{name}");
    fs::remove_dir_all(place).unwrap();
    fs::remove_file(place.with_file_name(name.replacen("$R", "$I", 1))).unwrap();
}

#[test]
fn a_safe_cache_is_deleted_and_nothing_else() {
    let d = Dummy::new();
    d.gradle_cache().file(".gradle/daemon/log", 10);
    let r = d.review();
    assert!(matches!(r.entries()[0].method(), Method::Delete), "{r:?}");
    let done = d.clean(r);
    assert_eq!(done[0].1, Outcome::Deleted { bytes: 2 * MB as u64 });
    assert!(!d.path(".gradle/caches").exists());
    assert!(d.path(".gradle/daemon/log").exists());
    assert!(!d.path(".gradle/.sweep-cleaning").exists());
    d.precious_is_safe();
    let log = fs::read_to_string(d.path("history.jsonl")).unwrap();
    assert_eq!(log.lines().count(), 2, "{log}");
}

#[test]
fn a_review_changes_nothing() {
    let d = Dummy::new();
    d.gradle_cache().packages().rust();
    let before = d.items();
    drop(d.review());
    let list = |i: &[Item]| i.iter().map(|i| (i.path.clone(), i.bytes)).collect::<Vec<_>>();
    assert_eq!(list(&before), list(&d.items()));
}

#[test]
fn packages_go_to_the_recycle_bin_complete() {
    let d = Dummy::new();
    d.packages().link("app/node_modules/linked", "precious");
    let r = d.review();
    assert!(matches!(r.entries()[0].method(), Method::Recycle), "{r:?}");
    let done = d.clean(r);
    let Outcome::Recycled { bytes, place, .. } = &done[0].1 else { panic!("{done:?}") };
    assert_eq!(*bytes, 2 * MB as u64);
    assert!(!d.path("app/node_modules").exists());
    assert_eq!(fs::metadata(place.join(r"a\index.js")).unwrap().len(), 2 * MB as u64);
    d.precious_is_safe();
    empty_from_bin(place);
    d.precious_is_safe();
}

#[test]
fn links_are_removed_but_never_followed() {
    let d = Dummy::new();
    d.gradle_cache().link(".gradle/caches/linked", "precious").link(".gradle/caches/deep/two", "precious");
    let done = d.clean(d.review());
    assert!(matches!(done[0].1, Outcome::Deleted { .. }), "{done:?}");
    d.precious_is_safe();
}

/// Marks something as only online, the way cloud services do.
fn only_online(path: &Path) {
    let made = Command::new("attrib").arg("+O").arg(path).output().unwrap();
    assert!(made.status.success() && made.stdout.is_empty(), "{made:?}");
}

#[test]
fn what_is_only_online_is_refused() {
    for online in ["app/node_modules/a", "app/node_modules/a/index.js", "app/node_modules"] {
        let d = Dummy::new();
        // The disk can't be found without looking into the folder.
        d.packages().file("app/node_modules/a/disk.vhdx", 10).file("app/package.json", 2);
        let items = d.items();
        only_online(&d.path(online));
        let r = review(&items, &d.limits, &AtomicBool::new(false)).unwrap();
        let why = blocked(&r);
        assert!(why.contains("cloud"), "{online}: {why}");
        let whole = review_project(&d.path("app"), &d.limits, &AtomicBool::new(false)).unwrap();
        assert!(blocked(&whole).contains("cloud"), "{online}: {whole:?}");
        d.clean_with(r, true);
        d.clean_with(whole, true);
        assert!(d.path("app/node_modules/a/index.js").exists());
        d.precious_is_safe();
    }
}

#[test]
fn what_went_online_after_the_review_stays() {
    let d = Dummy::new();
    d.gradle_cache();
    let r = d.review();
    assert!(matches!(r.entries()[0].method(), Method::Delete), "{r:?}");
    only_online(&d.path(".gradle/caches/deep"));
    let why = why(&d.clean(r));
    assert!(why.contains("cloud"), "{why}");
    assert!(d.path(".gradle/caches/deep/er/b").exists());
}

#[test]
fn a_folder_reached_through_a_link_is_refused() {
    let d = Dummy::new();
    d.gradle_cache();
    let mut item = d.items().remove(0);
    d.link("other", ".gradle");
    item.path = d.path("other/caches");
    let r = review(&[item.clone()], &d.limits, &AtomicBool::new(false)).unwrap();
    assert!(blocked(&r).contains("through a link"));
    d.link("npm-cache", "precious");
    item.name = "npm cache".into();
    item.path = d.path("npm-cache");
    let r = review(&[item], &d.limits, &AtomicBool::new(false)).unwrap();
    assert!(blocked(&r).contains("link to another folder"));
    d.precious_is_safe();
}

#[test]
fn a_folder_swapped_for_a_link_after_the_review_is_left_alone() {
    let d = Dummy::new();
    d.gradle_cache();
    let r = d.review();
    fs::rename(d.path(".gradle/caches"), d.path("moved")).unwrap();
    d.link(".gradle/caches", "precious");
    assert!(why(&d.clean(r)).contains("link"));
    d.precious_is_safe();
}

#[test]
fn a_folder_replaced_after_the_review_is_left_alone() {
    let d = Dummy::new();
    d.gradle_cache();
    let r = d.review();
    fs::rename(d.path(".gradle/caches"), d.path("old")).unwrap();
    d.gradle_cache();
    assert!(why(&d.clean(r)).contains("taken its place"));
    assert!(d.path(".gradle/caches/modules-2/a").exists());
}

#[test]
fn a_folder_changed_after_the_review_is_left_alone() {
    for change in 0..3 {
        let d = Dummy::new();
        d.gradle_cache();
        let r = d.review();
        match change {
            0 => drop(d.file(".gradle/caches/new", 1)),
            1 => drop(d.file(".gradle/caches/deep/er/b", MB)),
            _ => fs::remove_file(d.path(".gradle/caches/deep/er/b")).unwrap(),
        }
        assert!(why(&d.clean(r)).contains("changed since"), "change {change}");
        assert!(d.path(".gradle/caches/modules-2/a").exists());
    }
}

#[test]
fn folders_in_use_stay_complete_whatever_the_method() {
    let d = Dummy::new();
    d.gradle_cache().packages().rust();
    let r = d.review();
    assert_eq!(r.entries().iter().filter(|e| !e.blocked()).count(), 3, "{r:?}");
    // Shared as widely as possible, the way most programs open files.
    let open = |p: &str| File::options().read(true).share_mode(7).open(d.path(p)).unwrap();
    let held =
        [".gradle/caches/deep/er/b", "app/node_modules/a/index.js", "rust/target/debug/a"].map(open);
    let done = d.clean(r);
    for (path, outcome) in &done {
        assert!(matches!(outcome, Outcome::Skipped { why } if why.contains("in use")), "{path:?} {outcome:?}");
    }
    drop(held);
    let left: u64 = d.items().iter().map(|i| i.bytes).sum();
    assert_eq!(left, 6 * MB as u64 + 46);
    for place in ["", ".gradle/", "app/", "rust/"] {
        assert!(!d.path(&format!("{place}.sweep-cleaning")).exists());
    }
}

#[test]
fn a_running_program_and_recent_changes_are_pointed_out() {
    let d = Dummy::new();
    d.gradle_cache();
    let exe = d.path(".gradle/caches/sleeper.exe");
    let system = std::env::var("windir").unwrap();
    fs::copy(format!(r"{system}\System32\ping.exe"), &exe).unwrap();
    let mut child =
        Command::new(&exe).args(["-n", "30", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
    let r = d.review();
    let warnings = r.entries()[0].warnings().join("; ");
    let bytes = r.entries()[0].bytes();
    let done = d.clean(r);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(warnings.contains("24 hours") && warnings.contains("sleeper.exe"), "{warnings}");
    assert!(why(&done).contains("in use"));
    assert_eq!(d.items()[0].bytes, bytes, "a running program's folder must stay complete");

    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86400);
    let d = Dummy::new();
    d.gradle_cache();
    let all = ["modules-2/a", "modules-2", "deep/er/b", "deep/er", "deep", ""];
    for path in all {
        let path = d.path(&format!(".gradle/caches/{path}"));
        let file = File::options().write(true).custom_flags(0x0200_0000).open(path).unwrap();
        file.set_modified(old).unwrap();
    }
    assert!(d.review().entries()[0].warnings().is_empty());
}

#[test]
fn kept_items_and_everything_around_them_stay() {
    let mut d = Dummy::new();
    d.gradle_cache();
    let r = d.review();
    for kept in [".gradle/caches", ".GRADLE", ".gradle/caches/deep"] {
        d.limits.keeps = Keeps::new(vec![d.path(kept)]);
        assert!(blocked(&d.review()).contains("Keep"), "{kept}");
        // Also if it was marked after the review.
        assert!(why(&d.clean(r.clone())).contains("Keep"), "{kept}");
    }
    assert!(d.path(".gradle/caches/deep/er/b").exists());
}

#[test]
fn the_keep_list_is_stored_and_damage_is_not_ignored() {
    let d = Dummy::new();
    let file = d.path("keep/keep.json");
    let mut keeps = Keeps::load(file.clone()).unwrap();
    keeps.set(&d.path("a"), true).unwrap();
    keeps.set(&d.path("b"), true).unwrap();
    keeps.set(&d.path("A"), false).unwrap();
    let back = Keeps::load(file.clone()).unwrap();
    assert!(!back.contains(&d.path("a")) && back.contains(&d.path("b")));
    fs::write(&file, "[ half").unwrap();
    assert!(Keeps::load(file).is_err());
}

#[test]
fn protected_and_installed_things_are_refused() {
    let d = Dummy::new();
    d.file("node/node.exe", 2 * MB).file("node/node_modules/npm/a", 1);
    assert!(blocked(&d.review()).contains("uninstaller"));

    let d = Dummy::new();
    d.file("steamapps/x/node_modules/a", 2 * MB);
    assert!(blocked(&d.review()).contains("app or game"));

    let d = Dummy::new();
    d.file("Docker/npm-cache/_cacache/a", 2 * MB);
    assert!(blocked(&d.review()).contains("Docker"));

    let d = Dummy::new();
    d.file("disk/ext4.vhdx", 2 * MB);
    assert!(blocked(&d.review()).contains("container data"));

    let d = Dummy::new();
    d.gradle_cache().file(".gradle/caches/deep/volume.vhdx", 5);
    assert!(blocked(&d.review()).contains("virtual disk"));
}

#[test]
fn folders_with_someones_own_files_are_refused() {
    let d = Dummy::new();
    d.file("scrapers/pyvenv.cfg", 1).file("scrapers/Lib/a", 2 * MB).file("scrapers/mine/util.py", 9);
    assert!(blocked(&d.review()).contains("mine"));

    let d = Dummy::new();
    d.gradle_cache().file(".gradle/caches/.git/HEAD", 5);
    assert!(blocked(&d.review()).contains(".git"));
}

#[test]
fn nothing_outside_the_given_folders_is_cleaned() {
    let mut d = Dummy::new();
    d.gradle_cache();
    let r = d.review();
    d.limits.only = vec![d.path("precious")];
    assert!(blocked(&d.review()).contains("outside"));
    assert!(why(&d.clean(r)).contains("outside"));
}

#[test]
fn a_cache_that_does_not_look_like_one_goes_to_the_bin() {
    let d = Dummy::new();
    d.file("npm-cache/notes/a", 2 * MB);
    let r = d.review();
    assert!(matches!(r.entries()[0].method(), Method::Recycle), "{r:?}");
}

#[test]
fn what_does_not_fit_in_the_bin_needs_its_own_permission() {
    let d = Dummy::new();
    d.packages();
    // Claims 4 TB but takes up no space.
    let large = d.path("app/node_modules/large");
    fs::write(&large, "x").unwrap();
    assert!(Command::new("fsutil").args(["sparse", "setflag"]).arg(&large).output().unwrap().status.success());
    File::options().write(true).open(&large).unwrap().set_len(4 << 40).unwrap();
    let r = d.review();
    assert!(matches!(r.entries()[0].method(), Method::TooBig), "{r:?}");
    assert!(why(&d.clean(r.clone())).contains("doesn't fit"));
    assert!(large.exists());
    let done = d.clean_with(r, true);
    assert!(matches!(done[0].1, Outcome::Deleted { .. }), "{done:?}");
    assert!(!d.path("app/node_modules").exists());
    d.precious_is_safe();
}

#[test]
fn without_a_log_nothing_is_cleaned() {
    let d = Dummy::new();
    d.gradle_cache();
    let blocked = d.path("precious/work.txt/history.jsonl");
    assert!(clean(d.review(), &d.limits, false, &blocked, &Progress::default()).is_err());
    assert!(d.path(".gradle/caches/deep/er/b").exists());
}

#[test]
fn stopping_leaves_the_rest() {
    let d = Dummy::new();
    d.gradle_cache();
    let progress = Progress::default();
    progress.stop();
    let done = clean(d.review(), &d.limits, false, &d.path("history.jsonl"), &progress).unwrap();
    assert!(why(&done).contains("Stopped"));
    assert!(d.path(".gradle/caches/deep/er/b").exists());
}

#[test]
fn overlapping_choices_are_cleaned_once() {
    let d = Dummy::new();
    d.gradle_cache();
    let item = d.items().remove(0);
    let r = review(&[item.clone(), item], &d.limits, &AtomicBool::new(false)).unwrap();
    assert!(!r.entries()[0].blocked() && r.entries()[1].blocked());
}

#[test]
fn read_only_files_and_very_long_paths_are_deleted_too() {
    let d = Dummy::new();
    d.gradle_cache();
    let deep = format!(r"\\?\{}\{}", d.path(".gradle/caches").display(), vec!["d".repeat(60); 5].join("\\"));
    fs::create_dir_all(&deep).unwrap();
    let file = format!(r"{deep}\locked.txt");
    fs::write(&file, "x").unwrap();
    let mut rights = fs::metadata(&file).unwrap().permissions();
    rights.set_readonly(true);
    fs::set_permissions(&file, rights).unwrap();
    let done = d.clean(d.review());
    assert!(matches!(done[0].1, Outcome::Deleted { .. }), "{done:?}");
    assert!(!d.path(".gradle/caches").exists() && !d.path(".gradle/.sweep-cleaning").exists());
}

#[test]
fn an_unfinished_cleaning_is_found_and_is_not_called_safe() {
    let d = Dummy::new();
    d.file("app/.sweep-cleaning/0-node_modules/a", 2 * MB);
    let r = d.review();
    assert_eq!(r.entries()[0].item().name, "Unfinished SDK Sweep cleaning");
    assert!(matches!(r.entries()[0].method(), Method::Recycle), "{r:?}");
}

/// The tools installed on this PC, each on its own dummy cache with a link in it.
/// Tools that aren't installed are listed, not passed silently.
#[test]
fn official_commands_clean_only_their_folder() {
    let cases: [(&str, &str, &[&str]); 6] = [
        ("cargo", "rust/target", &[]),
        (
            "dotnet",
            "NuGet/v3-cache",
            &["NuGet/v3-cache/670c1461c29885f9aa22c281d8b7da90845b38e4$x/a.dat"],
        ),
        ("npm", "npm-cache", &["npm-cache/_cacache/content-v2/a"]),
        ("yarn", "Yarn/Cache", &["Yarn/Cache/v6/a"]),
        ("pip", "pip/cache", &["pip/cache/http/a", "pip/cache/wheels/a/b-1.0-py3-none-any.whl"]),
        (
            "dotnet",
            ".nuget/packages",
            &[".nuget/packages/x/1.0.0/a", ".nuget/packages/x/1.0.0/.nupkg.metadata"],
        ),
    ];
    std::thread::scope(|s| {
        for (tool, folder, files) in cases {
            s.spawn(move || {
                let d = Dummy::new();
                for file in files {
                    d.file(file, 2 * MB);
                }
                if tool == "cargo" {
                    d.rust();
                }
                d.link(&format!("{folder}/linked"), "precious");
                let r = d.review();
                let Method::Command(command) = r.entries()[0].method() else {
                    println!("NOT TRIED {tool}: {:?}", r.entries()[0].method());
                    return;
                };
                let label = command.label;
                let done = d.clean(r.clone());
                println!("{label}: {:?}", done[0].1);
                d.precious_is_safe();
                assert!(matches!(done[0].1, Outcome::Deleted { .. }), "{tool}: {done:?}");
            });
        }
    });
}

/// A library is loaded by a program elsewhere, so no program runs from the folder.
#[test]
fn folders_with_a_loaded_library_are_left_alone() {
    let d = Dummy::new();
    d.packages();
    let library = d.path("app/node_modules/a/addon.dll");
    let system = std::env::var("windir").unwrap();
    fs::copy(format!(r"{system}\System32\version.dll"), &library).unwrap();
    let load = format!(
        "Add-Type -Name N -Namespace W -MemberDefinition '[DllImport(\"kernel32\",CharSet=CharSet.Unicode)]public static extern IntPtr LoadLibrary(string p);'; [W.N]::LoadLibrary('{}'); [Console]::Out.Flush(); Start-Sleep 60",
        library.display()
    );
    let mut child = Command::new("powershell")
        .args(["-NoProfile", "-Command", &load])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // It prints the library's address once it is loaded.
    let mut line = String::new();
    use std::io::BufRead;
    std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let r = d.review();
    let done = d.clean(r.clone());
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(line.trim().parse::<u64>().is_ok_and(|a| a != 0), "not loaded: {line}");
    assert!(why(&done).contains("addon.dll"), "{done:?}");
    assert_eq!(d.items()[0].bytes, r.entries()[0].bytes());
}

#[test]
fn sizes_say_what_is_really_given_back() {
    let d = Dummy::new();
    d.rust().file("elsewhere/shared", MB);
    let debug = d.path("rust/target/debug");
    fs::hard_link(debug.join("a"), debug.join("a-again")).unwrap();
    fs::hard_link(d.path("elsewhere/shared"), debug.join("shared")).unwrap();
    let r = d.review();
    let small = 46;
    assert_eq!(r.entries()[0].bytes(), 3 * MB as u64 + small);
    assert_eq!(r.entries()[0].freed(), 2 * MB as u64 + small);
    let done = d.clean(r);
    assert_eq!(done[0].1, Outcome::Deleted { bytes: 2 * MB as u64 + small });
    assert!(d.path("elsewhere/shared").exists());
}

#[test]
fn finished_programs_in_build_folders_are_pointed_out() {
    let d = Dummy::new();
    d.rust()
        .file("rust/target/debug/.fingerprint/a", 1)
        .file("rust/target/debug/test.exe", 1);
    assert!(!d.review().entries()[0].warnings().join(";").contains("finished"), "only a debug build");
    d.file("rust/target/release/.fingerprint/a", 1)
        .file("rust/target/release/app.exe", 1)
        .file("rust/target/release/deps/app-123.exe", 1)
        .file("rust/target/release/bundle/nsis/App-setup.exe", 1)
        .file("rust/target/x86_64-pc-windows-msvc/release/.fingerprint/a", 1)
        .file("rust/target/x86_64-pc-windows-msvc/release/tool.exe", 1)
        .file("rust/target/dist/App.msi", 1);
    let warnings = d.review().entries()[0].warnings().join(";");
    assert!(warnings.contains("App-setup.exe, App.msi, app.exe and 1 more"), "{warnings}");
}

/// Recycles a dummy package folder and returns its line in the history.
fn recycled(d: &Dummy) -> Past {
    d.packages();
    let done = d.clean(d.review());
    assert!(matches!(done[0].1, Outcome::Recycled { .. }), "{done:?}");
    history(&d.path("history.jsonl")).unwrap().runs[0].items[0].clone()
}

fn place(past: &Past) -> PathBuf {
    match &past.outcome {
        Some(Outcome::Recycled { place, .. }) => place.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_recycled_folder_comes_back_complete() {
    let d = Dummy::new();
    let past = recycled(&d);
    // Even if the project around it is gone.
    fs::remove_dir(d.path("app")).unwrap();
    assert!(can_restore(&past, &d.limits));
    let log = d.path("history.jsonl");
    let done = restore(&past, &d.limits, &log).unwrap();
    assert_eq!(done, Outcome::Restored { bytes: 2 * MB as u64 });
    assert_eq!(fs::metadata(d.path("app/node_modules/a/index.js")).unwrap().len(), 2 * MB as u64);
    let place = place(&past);
    let note = place.to_string_lossy().replace(r"\$R", r"\$I");
    assert!(!place.exists() && !Path::new(&note).exists(), "nothing stays in the bin");
    let runs = history(&log).unwrap().runs;
    assert_eq!((runs.len(), runs[0].items[0].outcome.clone()), (2, Some(done)));
    // A second time there is nothing to restore.
    assert!(!can_restore(&past, &d.limits));
    assert!(matches!(restore(&past, &d.limits, &log).unwrap(), Outcome::Skipped { .. }));
    assert!(d.path("app/node_modules/a/index.js").exists());
}

#[test]
fn restoring_never_replaces_or_mixes_up_anything() {
    let d = Dummy::new();
    let past = recycled(&d);
    let log = d.path("history.jsonl");
    let refused = |past: &Past, limits: &Limits, reason: &str| {
        assert!(!can_restore(past, limits));
        let done = restore(past, limits, &log).unwrap();
        assert!(matches!(&done, Outcome::Skipped { why } if why.contains(reason)), "{done:?}");
    };
    d.file("app/node_modules/new.js", 3);
    refused(&past, &d.limits, "new folder");
    // Something the user can solve, unlike the other reasons.
    assert!(restore_blocked(&past, &d.limits).is_some_and(|why| why.contains("rename")));
    assert_eq!(fs::metadata(d.path("app/node_modules/new.js")).unwrap().len(), 3);
    fs::remove_dir_all(d.path("app/node_modules")).unwrap();
    // The same place in the bin, but the log says another folder.
    let other = Past { path: d.path("elsewhere"), ..past.clone() };
    refused(&other, &d.limits, "something else");
    // A log pointing at an ordinary folder must not move that.
    let outcome = Some(Outcome::Recycled { bytes: 1, place: d.path("precious"), id: None });
    refused(&Past { outcome, ..other }, &d.limits, "no longer");
    let outside = Limits { only: vec![d.path("precious")], ..Default::default() };
    refused(&past, &outside, "outside");
    d.precious_is_safe();
    empty_from_bin(&place(&past));
    refused(&past, &d.limits, "no longer");
}

/// An unpacked Flutter: a copy of its own repository, with Dart inside.
fn flutter(d: &Dummy) -> Item {
    d.file("sdk/flutter/bin/flutter.bat", 10)
        .file("sdk/flutter/packages/flutter/a", 2 * MB)
        .file("sdk/flutter/.git/HEAD", 5)
        .file("sdk/flutter/pubspec.yaml", 5);
    fs::write(d.path("sdk/flutter/version"), "3.38.5").unwrap();
    let items = d.items();
    items.into_iter().find(|i| i.name == "Flutter SDK").unwrap()
}

fn review_sdk(d: &Dummy, item: &Item) -> Review {
    review_copy(item, &d.limits, &AtomicBool::new(false)).unwrap()
}

#[test]
fn an_sdk_without_an_uninstaller_can_go_to_the_bin_and_back() {
    let d = Dummy::new();
    let item = flutter(&d);
    // The normal way still refuses it.
    assert!(blocked(&d.review()).contains("uninstaller"));
    let r = review_sdk(&d, &item);
    assert!(matches!(r.entries()[0].method(), Method::Recycle), "{r:?}");
    assert!(r.entries()[0].warnings()[0].contains("no project needs it"), "{r:?}");
    // Permission to delete large things for good must not matter here.
    let done = d.clean_with(r, true);
    assert!(matches!(done[0].1, Outcome::Recycled { .. }), "{done:?}");
    assert!(!item.path.exists());
    let log = d.path("history.jsonl");
    let past = history(&log).unwrap().runs[0].items[0].clone();
    assert!(matches!(restore(&past, &d.limits, &log).unwrap(), Outcome::Restored { .. }));
    assert!(d.path("sdk/flutter/.git/HEAD").exists());
    d.precious_is_safe();
}

#[test]
fn an_sdk_is_kept_if_it_is_too_big_used_or_holds_more() {
    let mut d = Dummy::new();
    let item = flutter(&d);
    let r = review_sdk(&d, &item);

    let open = File::options().read(true).share_mode(7).open(d.path("sdk/flutter/packages/flutter/a"));
    assert!(why(&d.clean(r.clone())).contains("in use"));
    drop(open);

    d.limits.keeps = Keeps::new(vec![item.path.clone()]);
    assert!(why(&d.clean(r.clone())).contains("Keep"));
    assert!(blocked(&review_sdk(&d, &item)).contains("Keep"));
    d.limits.keeps = Keeps::default();

    d.file("sdk/flutter/package.json", 5);
    assert!(blocked(&review_sdk(&d, &item)).contains("package.json"));
    fs::remove_file(d.path("sdk/flutter/package.json")).unwrap();
    d.file("sdk/flutter/home/me/notes.txt", 5);
    assert!(blocked(&review_sdk(&d, &item)).contains("home folder"));
    fs::remove_dir_all(d.path("sdk/flutter/home")).unwrap();

    let large = d.path("sdk/flutter/large");
    fs::write(&large, "x").unwrap();
    assert!(Command::new("fsutil").args(["sparse", "setflag"]).arg(&large).output().unwrap().status.success());
    File::options().write(true).open(&large).unwrap().set_len(4 << 40).unwrap();
    let r = review_sdk(&d, &item);
    assert!(blocked(&r).contains("never deletes SDKs"));
    assert!(matches!(d.clean_with(r, true)[0].1, Outcome::Skipped { .. }));
    assert!(large.exists() && d.path("sdk/flutter/version").exists());
}

#[test]
fn shared_files_are_counted_for_everything_chosen_together() {
    let d = Dummy::new();
    d.file("uv/cache/archive-v0/shared", 4 * MB).file("uv/cache/archive-v0/own", MB);
    d.file("app/.venv/Lib/own", 2 * MB).file("app/.venv/pyvenv.cfg", 1);
    fs::hard_link(d.path("uv/cache/archive-v0/shared"), d.path("app/.venv/Lib/shared")).unwrap();
    let mb = |bytes: u64| bytes / MB as u64;
    let mut r = d.review();
    assert_eq!(r.entries().iter().map(|e| mb(e.freed())).sum::<u64>(), 3);
    assert_eq!(mb(r.freed_by(|_| true)), 7);
    // Leaving one out gives nothing of the shared files back.
    let venv = d.path("app/.venv");
    r.remove(&venv);
    assert_eq!(mb(r.freed_by(|_| true)), 1);

    // The environment first goes to the bin, which still holds its files. So deleting the
    // cache then gives back only its own.
    let done = d.clean(d.review());
    let bytes = |o: &Outcome| match o {
        Outcome::Deleted { bytes } | Outcome::Recycled { bytes, .. } => mb(*bytes),
        other => panic!("{other:?}"),
    };
    assert_eq!(done.iter().map(|o| bytes(&o.1)).sum::<u64>(), 3, "{done:?}");
    for (_, outcome) in &done {
        if let Outcome::Recycled { place, .. } = outcome {
            empty_from_bin(place);
        }
    }
}

#[test]
fn what_an_earlier_removal_released_counts_for_the_next() {
    let d = Dummy::new();
    // Two caches that are both deleted for good.
    d.file("uv/cache/archive-v0/shared", 4 * MB).rust();
    fs::hard_link(d.path("uv/cache/archive-v0/shared"), d.path("rust/target/debug/shared")).unwrap();
    let r = d.review();
    let expected = r.freed_by(|_| true);
    let done = d.clean(r);
    let given: u64 = done.iter().map(|o| match o.1 { Outcome::Deleted { bytes } => bytes, _ => 0 }).sum();
    assert_eq!((given, given / MB as u64), (expected, 6), "{done:?}");
}

/// A project in Git whose only commit is also in its remote.
fn project(d: &Dummy) -> PathBuf {
    d.file("work/shop/package.json", 2).file("work/shop/src/main.js", MB);
    d.file("work/shop/node_modules/a/x", 2 * MB).file("work/remote/keep", 1);
    let folder = d.path("work/shop");
    fs::write(folder.join(".gitignore"), "node_modules/\n").unwrap();
    let git = |folder: &Path, args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(["-c", "user.name=Dummy", "-c", "user.email=dummy@example.com"])
            .args(["-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "NUL")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&d.path("work/remote"), &["init", "-q", "--bare"]);
    git(&folder, &["init", "-q"]);
    git(&folder, &["add", "."]);
    git(&folder, &["commit", "-q", "-m", "first"]);
    git(&folder, &["remote", "add", "origin", d.path("work/remote").to_str().unwrap()]);
    git(&folder, &["push", "-q", "-u", "origin", "HEAD"]);
    folder
}

fn review_of(d: &Dummy, project: &Path) -> Review {
    review_project(project, &d.limits, &AtomicBool::new(false)).unwrap()
}

#[test]
fn a_saved_project_goes_to_the_bin_and_comes_back() {
    let d = Dummy::new();
    let folder = project(&d);
    let r = review_of(&d, &folder);
    assert!(matches!(r.entries()[0].method(), Method::Recycle), "{r:?}");
    assert!(r.entries()[0].losses().is_empty() && !r.needs_acceptance(), "{r:?}");
    let done = d.clean_with(r, true);
    assert!(matches!(done[0].1, Outcome::Recycled { .. }), "{done:?}");
    assert!(!folder.exists() && d.path("work/remote/keep").exists());
    let log = d.path("history.jsonl");
    let past = history(&log).unwrap().runs[0].items[0].clone();
    assert_eq!(past.name, "Whole project");
    assert!(matches!(restore(&past, &d.limits, &log).unwrap(), Outcome::Restored { .. }));
    assert!(review_of(&d, &folder).entries()[0].losses().is_empty(), "complete again");
    d.precious_is_safe();
}

#[test]
fn unsaved_work_needs_an_agreement() {
    let d = Dummy::new();
    let folder = project(&d);
    d.file("work/shop/src/idea.js", 5);
    let mut r = review_of(&d, &folder);
    assert!(r.entries()[0].losses()[0].contains("1 change not committed"), "{r:?}");
    assert!(r.needs_acceptance());
    assert!(why(&d.clean_with(r.clone(), true)).contains("didn't agree"));
    assert!(folder.join(r"src\idea.js").exists());
    // Agreeing doesn't cover what is added afterwards.
    r.accept_losses(true);
    d.file("work/shop/src/another.js", 5);
    assert!(why(&d.clean(r)).contains("changed since"));
    let mut r = review_of(&d, &folder);
    r.accept_losses(true);
    let done = d.clean(r);
    let Outcome::Recycled { place, .. } = &done[0].1 else { panic!("{done:?}") };
    assert!(place.join(r"src\idea.js").exists());
    empty_from_bin(place);
}

#[test]
fn folders_that_are_no_single_project_are_refused() {
    let mut d = Dummy::new();
    let folder = project(&d);
    // The folder around the projects, under its usual name.
    fs::rename(d.path("work"), d.path("projects")).unwrap();
    let folder = d.path("projects").join(folder.file_name().unwrap());
    assert!(blocked(&review_of(&d, &d.path("projects"))).contains("several projects"));
    assert!(blocked(&review_of(&d, &d.path("precious"))).contains("doesn't look like"));
    let home = PathBuf::from(std::env::var("USERPROFILE").unwrap());
    let everywhere = Limits::default();
    for place in ["Documents", "Desktop", "Downloads", ""] {
        let why = sweep_clean::project_refusal(&home.join(place), &everywhere);
        assert!(why.is_some_and(|w| w.contains("personal")), "{place}");
    }
    // Something kept inside protects the whole project.
    d.limits.keeps = Keeps::new(vec![folder.join("node_modules")]);
    assert!(blocked(&review_of(&d, &folder)).contains("Keep"));
    d.limits.keeps = Keeps::default();
    let r = review_of(&d, &folder);
    let open = File::options().read(true).share_mode(7).open(folder.join(r"src\main.js"));
    assert!(why(&d.clean(r)).contains("in use"));
    drop(open);
    d.file("projects/shop/disk.vhdx", 5);
    assert!(blocked(&review_of(&d, &folder)).contains("virtual disk"));
    d.precious_is_safe();
}

#[test]
fn caches_can_go_to_the_recycle_bin_instead() {
    let mut d = Dummy::new();
    d.gradle_cache().rust();
    let methods = |d: &Dummy| -> Vec<(String, bool)> {
        let review = d.review();
        let recycled = |e: &sweep_clean::Entry| matches!(e.method(), Method::Recycle);
        review.entries().iter().map(|e| (e.item().name.clone(), recycled(e))).collect()
    };
    assert!(methods(&d).iter().all(|m| !m.1), "{:?}", methods(&d));
    d.limits.caches_to_bin = true;
    // Build output isn't a cache, so it is still deleted.
    for (name, recycled) in methods(&d) {
        assert_eq!(recycled, name == "Gradle cache", "{name}");
    }
    let done = d.clean(d.review());
    let bin = done.iter().find_map(|o| match &o.1 {
        Outcome::Recycled { place, .. } => Some(place.clone()),
        _ => None,
    });
    let bin = bin.expect("the cache is in the bin");
    assert!(bin.join(r"modules-2\a").exists() && !d.path(".gradle/caches").exists());
    empty_from_bin(&bin);
    d.precious_is_safe();
}

#[test]
fn skipped_folders_stay_with_everything_around_them() {
    let mut d = Dummy::new();
    d.gradle_cache().packages();
    let review = d.review();
    assert!(review.entries().iter().all(|e| !e.blocked()));
    // Ruled out after the review, which is checked again right before the removal.
    d.limits.skip = vec![d.path(".gradle/caches/deep"), d.path("APP")];
    let done = d.clean(review);
    assert_eq!(done.len(), 2);
    for (path, outcome) in &done {
        assert!(matches!(outcome, Outcome::Skipped { why } if why.contains("skip")), "{outcome:?}");
        assert!(path.exists());
    }
    assert!(d.review().entries().iter().all(|e| e.blocked()));
}

#[test]
fn a_folder_of_projects_is_never_deleted_as_one() {
    let mut d = Dummy::new();
    let folder = project(&d);
    let holder = d.path("work");
    d.file("work/package.json", 2);
    assert!(!review_of(&d, &holder).entries()[0].blocked());
    d.limits.holds_projects = vec![holder.clone()];
    assert!(blocked(&review_of(&d, &holder)).contains("several projects"));
    assert!(!review_of(&d, &folder).entries()[0].blocked());
}
