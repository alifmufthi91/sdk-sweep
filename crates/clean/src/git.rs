//! Finds work in a project that exists nowhere else. Only asks Git, never changes anything.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::tools;

/// Folders that tools create again, so losing them loses no work.
const CREATED_BY_TOOLS: [&str; 24] = [
    "node_modules", "target", "vendor", "venv", ".venv", "env", "dist", "build", "out", "bin", "obj",
    ".next", ".nuxt", ".gradle", ".dart_tool", "__pycache__", ".pytest_cache", ".mypy_cache",
    ".cache", ".turbo", ".idea", ".vs", ".vscode", "coverage",
];

fn created_by_tools(name: &str) -> bool {
    CREATED_BY_TOOLS.iter().any(|n| name.eq_ignore_ascii_case(n))
}

/// The Git repositories in a project, and whether it has files outside all of them.
#[derive(Debug, Default)]
struct Layout {
    repositories: Vec<PathBuf>,
    loose_files: bool,
}

fn look(folder: &Path, inside: bool, depth: usize, found: &mut Layout) {
    const DEEPEST: usize = 6;
    // A file instead of a folder for submodules and worktrees.
    let repository = folder.join(".git").exists();
    if repository {
        found.repositories.push(folder.into());
    }
    let inside = inside || repository;
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !kind.is_dir() {
            found.loose_files |= !inside;
        } else if name != ".git" && !created_by_tools(&name) {
            if depth < DEEPEST {
                look(&entry.path(), inside, depth + 1, found);
            } else {
                found.loose_files |= !inside;
            }
        }
    }
}

struct Git {
    program: PathBuf,
}

impl Git {
    /// The output of a command, or `None` if Git refuses.
    fn ask(&self, repository: &Path, args: &[&str]) -> Option<String> {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        let mut command = Command::new(&self.program);
        command
            .arg("-C")
            .arg(repository)
            // Without these, asking for the status could write to the repository or start a
            // program that it names in its settings.
            .args(["--no-optional-locks", "-c", "core.fsmonitor=false"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            // A damaged repository would otherwise get the answers of one around it.
            .env("GIT_CEILING_DIRECTORIES", repository.parent().unwrap_or(repository))
            .stdin(Stdio::null())
            .creation_flags(NO_WINDOW);
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"] {
            command.env_remove(name);
        }
        let out = command.output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn losses(&self, repository: &Path) -> Vec<String> {
        let status = ["status", "--porcelain=v1", "-z", "--ignored", "--untracked-files=normal"];
        let Some(status) = self.ask(repository, &status) else {
            return vec!["Git can't read it, so unsaved work can't be ruled out".into()];
        };
        let mut losses = Vec::new();
        let (mut changed, mut ignored) = (0, Vec::new());
        let mut entries = status.split('\0').filter(|e| !e.is_empty());
        while let Some(entry) = entries.next() {
            let (kind, path) = entry.split_at_checked(3).unwrap_or((entry, ""));
            if kind.starts_with("!!") {
                let path = path.trim_end_matches('/');
                let tools = path.split('/').any(created_by_tools) || path.ends_with(".log");
                if !tools {
                    ignored.push(path.to_string());
                }
                continue;
            }
            changed += 1;
            // Renamed and copied files are followed by their old name.
            if kind.starts_with(['R', 'C']) {
                entries.next();
            }
        }
        if changed > 0 {
            losses.push(format!("{} not committed", count(changed, "change")));
        }
        if self.ask(repository, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_some() {
            match self.ask(repository, &["remote"]).as_deref().map(str::trim) {
                Some("") => losses.push("no remote, so its history exists only here".into()),
                _ => {
                    let ahead = ["rev-list", "--count", "HEAD", "--branches", "--not", "--remotes"];
                    let ahead = self.ask(repository, &ahead).and_then(|n| n.trim().parse().ok());
                    match ahead {
                        Some(0) => {}
                        Some(n) => losses.push(format!("{} not pushed", count(n, "commit"))),
                        None => losses.push("unpushed commits can't be counted".into()),
                    }
                }
            }
        }
        let stashes = self.ask(repository, &["stash", "list"]).map_or(0, |s| s.lines().count());
        if stashes > 0 {
            losses.push(format!("{} put aside", count(stashes, "stash")));
        }
        let trees = self.ask(repository, &["worktree", "list", "--porcelain"]).unwrap_or_default();
        let trees = trees.lines().filter(|l| l.starts_with("worktree ")).count();
        if repository.join(".git").is_dir() && trees > 1 {
            losses.push(format!("{} elsewhere that need it", count(trees - 1, "worktree")));
        }
        if !ignored.is_empty() {
            let shown = ignored.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            let more = if ignored.len() > 3 { " and more" } else { "" };
            losses.push(format!("files that Git ignores: {shown}{more}"));
        }
        losses
    }
}

fn count(n: usize, what: &str) -> String {
    match (n, what) {
        (1, _) => format!("1 {what}"),
        (_, "stash") => format!("{n} stashes"),
        _ => format!("{n} {what}s"),
    }
}

/// Everything that would be lost with a project because it exists nowhere else.
/// Empty if all of it is committed and pushed.
pub fn losses(project: &Path) -> Vec<String> {
    const MOST: usize = 25;
    let mut found = Layout::default();
    look(project, false, 0, &mut found);
    if found.repositories.is_empty() {
        return vec!["It is not in Git, so this may be the only copy".into()];
    }
    let mut losses = Vec::new();
    if found.loose_files {
        losses.push("Some files are outside its Git repositories".into());
    }
    let Some(program) = tools::find("git", project) else {
        losses.push("Git is not installed, so unsaved work can't be ruled out".into());
        return losses;
    };
    let git = Git { program };
    for repository in found.repositories.iter().take(MOST) {
        let lost = git.losses(repository);
        if lost.is_empty() {
            continue;
        }
        let name = repository.strip_prefix(project).unwrap_or(repository).display().to_string();
        let name = if name.is_empty() { "The repository".into() } else { name };
        losses.push(format!("{name}: {}", lost.join(", ")));
    }
    if found.repositories.len() > MOST {
        losses.push(format!("{} more repositories were not checked", found.repositories.len() - MOST));
    }
    losses
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Runs Git in a dummy repository, independent of the user's own settings.
    pub fn git(folder: &Path, args: &[&str]) {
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
    }

    /// A repository whose only commit is also in its remote, next to it.
    pub fn pushed(root: &Path, name: &str) -> PathBuf {
        let (folder, remote) = (root.join(name), root.join(format!("{name}-remote.git")));
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(&remote).unwrap();
        git(&remote, &["init", "-q", "--bare"]);
        git(&folder, &["init", "-q"]);
        fs::write(folder.join("package.json"), "{}").unwrap();
        fs::write(folder.join(".gitignore"), "node_modules/\n.env\n*.log\n").unwrap();
        git(&folder, &["add", "."]);
        git(&folder, &["commit", "-q", "-m", "first"]);
        git(&folder, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&folder, &["push", "-q", "-u", "origin", "HEAD"]);
        folder
    }

    fn root(name: &str) -> PathBuf {
        let root = std::env::current_exe().unwrap().ancestors().nth(3).unwrap().join(name);
        let _ = remove(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    /// Git marks its files read-only.
    fn remove(root: &Path) -> std::io::Result<()> {
        fs::remove_dir_all(root)
    }

    #[test]
    fn only_work_that_exists_nowhere_else_is_reported() {
        let root = root("git-losses");
        let p = pushed(&root, "app");
        fs::create_dir_all(p.join(r"node_modules\a")).unwrap();
        fs::write(p.join(r"node_modules\a\x"), "x").unwrap();
        fs::write(p.join("debug.log"), "x").unwrap();
        assert!(losses(&p).is_empty(), "{:?}", losses(&p));

        let says = |text: &str| {
            let all = losses(&p).join("; ");
            assert!(all.contains(text), "{text}: {all}");
        };
        fs::write(p.join(".env"), "x").unwrap();
        says("files that Git ignores: .env");
        fs::write(p.join("new.js"), "x").unwrap();
        fs::write(p.join("package.json"), "{ }").unwrap();
        says("2 changes not committed");
        git(&p, &["stash", "-q"]);
        says("1 stash put aside");
        git(&p, &["add", "."]);
        git(&p, &["commit", "-q", "-m", "second"]);
        says("1 commit not pushed");
        // Also on a branch that isn't checked out.
        git(&p, &["checkout", "-q", "-b", "other", "origin/main"]);
        says("1 commit not pushed");
        git(&p, &["remote", "remove", "origin"]);
        says("no remote");
        remove(&root).unwrap();
    }

    #[test]
    fn projects_without_or_with_several_repositories() {
        let root = root("git-layout");
        let plain = root.join("plain");
        fs::create_dir_all(&plain).unwrap();
        fs::write(plain.join("main.py"), "x").unwrap();
        assert!(losses(&plain)[0].contains("not in Git"));

        let group = root.join("group");
        fs::create_dir_all(&group).unwrap();
        pushed(&group, "server");
        let web = pushed(&group, "web");
        fs::remove_dir_all(group.join("server-remote.git")).unwrap();
        fs::remove_dir_all(group.join("web-remote.git")).unwrap();
        assert!(losses(&group).is_empty(), "{:?}", losses(&group));
        fs::write(web.join("new.js"), "x").unwrap();
        fs::write(group.join("notes.txt"), "x").unwrap();
        let all = losses(&group);
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(all[0].contains("outside") && all[1].starts_with("web: 1 change"), "{all:?}");

        // A damaged repository must not pass as clean.
        fs::write(web.join(r".git\HEAD"), "nonsense").unwrap();
        assert!(losses(&web)[0].contains("can't be ruled out"), "{:?}", losses(&web));
        remove(&root).unwrap();
    }

    #[test]
    fn asking_changes_nothing() {
        let root = root("git-quiet");
        let p = pushed(&root, "app");
        // Makes Git want to refresh its index.
        fs::write(p.join("package.json"), "{}").unwrap();
        let index = |p: &Path| fs::read(p.join(r".git\index")).unwrap();
        let before = (index(&p), fs::metadata(p.join(r".git\index")).unwrap().modified().unwrap());
        losses(&p);
        let after = (index(&p), fs::metadata(p.join(r".git\index")).unwrap().modified().unwrap());
        assert!(before == after);
        remove(&root).unwrap();
    }
}
