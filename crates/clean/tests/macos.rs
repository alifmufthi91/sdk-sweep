//! Tries to break the safety rules on macOS, on made-up folders only.
#![cfg(target_os = "macos")]
use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use sweep_clean::{
    CAN_CLEAN, CAN_UNINSTALL, Installed, Keeps, Limits, Method, ONLY_BIN, Outcome, Outcomes, Past, Progress, Review,
    can_restore, clean, copy_refusal, history, restore, restore_blocked, review, review_copy, review_project,
    uninstallers,
};
use sweep_scan::{Category, Item, Options, Rules, scan};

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
        self.root.join(path)
    }

    fn file(&self, path: &str, bytes: usize) -> &Self {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x".repeat(bytes)).unwrap();
        self
    }

    fn packages(&self) -> &Self {
        self.file("app/node_modules/a/index.js", 2 * MB)
    }

    fn items(&self) -> Vec<Item> {
        let options = Options { roots: vec![self.root.clone()], ..Default::default() };
        scan(&Rules::built_in(), &options, &Default::default()).unwrap().items
    }

    fn review(&self) -> Review {
        review(&self.items(), &self.limits, &AtomicBool::new(false)).unwrap()
    }

    /// Allows deleting for good, which must make no difference here.
    fn clean(&self, review: Review) -> Outcomes {
        clean(review, &self.limits, true, &self.path("history.jsonl"), &Progress::default()).unwrap()
    }

    fn past(&self) -> Past {
        history(&self.path("history.jsonl")).unwrap().runs[0].items[0].clone()
    }

    fn restore(&self, past: &Past) -> Outcome {
        restore(past, &self.limits, &self.path("history.jsonl")).unwrap()
    }
}

impl Drop for Dummy {
    fn drop(&mut self) {
        let safe = fs::metadata(self.path("precious/work.txt")).is_ok_and(|i| i.len() == MB as u64);
        let _ = fs::remove_dir_all(&self.root);
        if !std::thread::panicking() {
            assert!(safe, "precious file harmed");
        }
    }
}

fn why_blocked(review: &Review) -> String {
    match review.entries() {
        [entry] => match entry.method() {
            Method::Blocked(why) => why.clone(),
            other => panic!("not blocked: {other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

fn why_skipped(done: &Outcomes) -> String {
    match &done[..] {
        [(_, Outcome::Skipped { why })] => why.clone(),
        other => panic!("not skipped: {other:?}"),
    }
}

#[test]
fn it_goes_to_the_trash_and_comes_back() {
    assert!(CAN_CLEAN && ONLY_BIN && !CAN_UNINSTALL);
    let d = Dummy::new();
    d.packages();
    symlink(d.path("precious"), d.path("app/node_modules/link")).unwrap();
    let done = d.clean(d.review());
    let Outcome::Recycled { place, id, .. } = &done[0].1 else { panic!("{done:?}") };
    assert!(!d.path("app/node_modules").exists());
    assert!(place.components().any(|c| c.as_os_str() == ".Trash") && id.is_some(), "{done:?}");

    let past = d.past();
    assert!(can_restore(&past, &d.limits));
    // Nothing that is there now may be replaced, not even an empty folder.
    fs::create_dir(d.path("app/node_modules")).unwrap();
    assert!(!can_restore(&past, &d.limits) && restore_blocked(&past, &d.limits).is_some());
    assert!(matches!(d.restore(&past), Outcome::Skipped { .. }));
    fs::remove_dir(d.path("app/node_modules")).unwrap();
    // Another folder in its place in the Trash must not be mistaken for it.
    let Some(Outcome::Recycled { bytes, place, id }) = past.outcome.clone() else { unreachable!() };
    let other = Past { outcome: Some(Outcome::Recycled { bytes, place: place.clone(), id: id.map(|i| i + 1) }), ..past.clone() };
    assert!(!can_restore(&other, &d.limits));
    let elsewhere = Past { outcome: Some(Outcome::Recycled { bytes, place: d.path("precious"), id }), ..past.clone() };
    assert!(!can_restore(&elsewhere, &d.limits));

    assert!(matches!(d.restore(&past), Outcome::Restored { .. }));
    assert_eq!(fs::metadata(d.path("app/node_modules/a/index.js")).unwrap().len(), 2 * MB as u64);
    assert!(!place.exists() && !can_restore(&past, &d.limits));
}

#[test]
fn safe_caches_and_build_output_are_not_deleted_for_good() {
    let d = Dummy::new();
    d.file(".gradle/caches/modules-2/a", 2 * MB);
    d.file("rust/target/debug/a", 2 * MB).file("rust/target/.rustc_info.json", 2).file("rust/Cargo.toml", 0);
    fs::write(d.path("rust/target/CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55\n").unwrap();
    let review = d.review();
    assert_eq!(review.entries().len(), 2, "{review:?}");
    assert!(review.entries().iter().all(|e| matches!(e.method(), Method::Recycle)), "{review:?}");
    let done = d.clean(review);
    let run = history(&d.path("history.jsonl")).unwrap().runs.remove(0);
    assert!(done.iter().all(|o| matches!(o.1, Outcome::Recycled { .. })), "{done:?}");
    for past in &run.items {
        assert!(matches!(d.restore(past), Outcome::Restored { .. }));
    }
}

#[test]
fn what_a_program_uses_stays() {
    let d = Dummy::new();
    d.packages();
    // An open file, also with an accent in its name.
    d.file("app/node_modules/a/é.txt", 1);
    let open = File::open(d.path("app/node_modules/a/é.txt")).unwrap();
    assert!(why_skipped(&d.clean(d.review())).contains("in use"));
    drop(open);
    // A terminal that is in the folder.
    let mut shell = Command::new("/bin/sleep")
        .arg("60")
        .current_dir(d.path("app/node_modules/a"))
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let why = why_skipped(&d.clean(d.review()));
    shell.kill().unwrap();
    shell.wait().unwrap();
    assert!(why.contains("sleep"), "{why}");
    assert!(d.path("app/node_modules/a/index.js").exists());
}

#[test]
fn what_changed_since_the_review_stays() {
    let d = Dummy::new();
    d.packages();
    let review = d.review();
    d.file("app/node_modules/new.js", 1);
    assert!(why_skipped(&d.clean(review)).contains("changed"));

    let review = d.review();
    fs::rename(d.path("app/node_modules"), d.path("app/moved")).unwrap();
    d.packages();
    why_skipped(&d.clean(review));
    assert!(d.path("app/node_modules/a/index.js").exists());
}

#[test]
fn kept_skipped_linked_and_outside_folders_stay() {
    let mut d = Dummy::new();
    d.packages();
    d.limits.keeps = Keeps::new(vec![d.path("app/node_modules/a")]);
    assert!(why_blocked(&d.review()).contains("Keep"));
    d.limits.keeps = Keeps::default();
    d.limits.skip = vec![d.path("app")];
    assert!(why_blocked(&d.review()).contains("skip"));
    d.limits.skip.clear();

    let mut item = d.items().remove(0);
    symlink(d.path("app"), d.path("linked")).unwrap();
    item.path = d.path("linked/node_modules");
    let through = review(&[item.clone()], &d.limits, &AtomicBool::new(false)).unwrap();
    assert!(why_blocked(&through).contains("link"));
    d.limits.only = vec![d.path("precious")];
    assert!(why_blocked(&d.review()).contains("outside"));

    // Even without that limit, nothing outside the home folder.
    let limits = Limits::default();
    for path in ["/usr/local/lib/node_modules", "/Applications/node_modules", "/opt/homebrew/lib/node_modules"] {
        item.path = path.into();
        why_blocked(&review(&[item.clone()], &limits, &AtomicBool::new(false)).unwrap());
    }
}

#[test]
fn own_files_and_archives_stay() {
    let d = Dummy::new();
    d.file("env/pyvenv.cfg", 1).file("env/lib/a.py", 2 * MB).file("env/my_script.py", 10);
    assert!(why_blocked(&d.review()).contains("your own"));
    fs::remove_dir_all(d.path("env")).unwrap();
    d.file("Library/Developer/Xcode/Archives/2026/App.xcarchive/a", 2 * MB);
    assert!(why_blocked(&d.review()).contains("Can't be made again"));
}

#[test]
fn software_is_neither_uninstalled_nor_moved() {
    let d = Dummy::new();
    d.packages();
    let sdk = Item { name: "Flutter SDK".into(), category: Category::Sdk, ..d.items().remove(0) };
    assert!(copy_refusal(&sdk, &Installed::default(), &d.limits).is_some());
    assert!(uninstallers(&sdk, &Installed::default(), &d.limits).is_err());
    let review = review_copy(&sdk, &d.limits, &AtomicBool::new(false)).unwrap();
    why_blocked(&review);
    why_skipped(&d.clean(review));
    assert!(sdk.path.exists());
}

#[test]
fn projects_need_consent_if_work_would_be_lost() {
    let d = Dummy::new();
    d.file("app/package.json", 2).file("app/src/main.js", MB);
    let look = || review_project(&d.path("app"), &d.limits, &AtomicBool::new(false)).unwrap();
    assert!(look().needs_acceptance() && look().entries()[0].losses()[0].contains("not in Git"));
    let git = Command::new("/usr/bin/git").args(["init", "-q"]).current_dir(d.path("app")).status().unwrap();
    assert!(git.success());
    let mut review = look();
    assert!(review.entries()[0].losses()[0].contains("not committed"), "{review:?}");
    why_skipped(&d.clean(review.clone()));
    review.accept_losses(true);
    let done = d.clean(review);
    assert!(matches!(done[0].1, Outcome::Recycled { .. }), "{done:?}");
    assert!(matches!(d.restore(&d.past()), Outcome::Restored { .. }));
    assert!(d.path("app/src/main.js").exists());
}
