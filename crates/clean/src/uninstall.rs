//! Finds and starts the official uninstaller of an installed SDK or tool.
//! Sweep never deletes these folders itself.
use std::path::{Path, PathBuf};
use std::process::Command;

use sweep_scan::{Item, is_within};

use crate::chocolatey::{Chocolatey, Package};
use crate::history::Log;
use crate::remove::Outcome;
use crate::keep::Keeps;
use crate::review::{Limits, out_of_bounds};
use crate::status::{Status, status};
use crate::tools;
use crate::platform::{Os, Platform};

const BUILD_TOOLS: &str = "Rust, Python packages and other tools may need it to build programs.";

/// An entry of "Installed apps" in Windows.
#[derive(Clone, Debug, Default)]
pub struct Program {
    pub name: String,
    pub location: String,
    pub uninstall: String,
}

/// What is known about the installed software of this PC.
#[derive(Clone, Debug, Default)]
pub struct Installed {
    pub programs: Vec<Program>,
    /// Where registered Python versions are.
    pub pythons: Vec<PathBuf>,
    pub nvm: Option<PathBuf>,
    /// The Node.js version nvm has switched on.
    pub node: Option<PathBuf>,
    pub default_toolchain: Option<String>,
    pub chocolatey: Option<Chocolatey>,
    /// Chocolatey packages behind something the user marked as Keep.
    kept: Vec<String>,
}

impl Installed {
    pub fn read() -> Self {
        let folder = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
        let rustup = folder("RUSTUP_HOME")
            .or_else(|| folder("USERPROFILE").map(|home| home.join(".rustup")))
            .and_then(|r| std::fs::read_to_string(r.join("settings.toml")).ok());
        let default_toolchain = rustup.and_then(|text| {
            let line = text.lines().find_map(|l| l.strip_prefix("default_toolchain"))?;
            Some(line.trim_start_matches([' ', '=']).trim().trim_matches('"').to_string())
        });
        Self {
            programs: Os::programs(),
            pythons: Os::pythons(),
            nvm: folder("NVM_HOME"),
            node: folder("NVM_SYMLINK").and_then(|link| std::fs::read_link(link).ok()),
            default_toolchain,
            chocolatey: folder("ChocolateyInstall").and_then(|f| Chocolatey::read(&f)),
            kept: Vec::new(),
        }
    }

    /// Makes sure that packages aren't removed if that would remove something kept.
    /// Their folders are elsewhere, so the packages alone don't show it.
    pub fn protect(mut self, items: &[Item], keeps: &Keeps) -> Self {
        let kept = items.iter().filter(|i| keeps.protects(&i.path));
        self.kept = kept.filter_map(|i| self.package_behind(i)).map(|p| p.id.clone()).collect();
        self
    }

    /// The Chocolatey package that installed an item.
    pub fn package_behind(&self, item: &Item) -> Option<&Package> {
        let choco = self.chocolatey.as_ref()?;
        let mut programs = self.programs.iter().filter(|p| belongs(p, item, self));
        programs.find_map(|p| choco.package_of(&p.name))
    }

    fn removal(&self, package: &Package) -> Option<Vec<String>> {
        let ids = self.chocolatey.as_ref()?.removal(package).ok()?;
        (!ids.iter().any(|id| self.kept.contains(id))).then_some(ids)
    }

    /// Uninstalls a package through Chocolatey, together with its empty wrappers.
    fn through_chocolatey(&self, package: &Package) -> Option<Uninstaller> {
        let choco = self.chocolatey.as_ref()?;
        let ids = self.removal(package)?;
        let mut warnings = Vec::new();
        let others: Vec<&str> =
            ids.iter().filter(|id| **id != package.id).map(String::as_str).collect();
        let also = (!others.is_empty())
            .then(|| format!("Also removes its empty wrappers: {}", others.join(", ")));
        if package.id.to_lowercase().starts_with("visualstudio") {
            warnings.push(BUILD_TOOLS.into());
        }
        if package.unfinished {
            warnings.push("Chocolatey never finished installing it.".into());
        }
        Some(Uninstaller {
            name: format!("{} (Chocolatey)", package.label()),
            warnings,
            also,
            program: choco.program(),
            args: format!("uninstall {} -y", ids.join(" ")),
            how: How::Chocolatey { admin: choco.admin },
            package: Some((choco.lib().join(&package.id), package.bytes)),
        })
    }
}

/// One way to uninstall something, ready to be shown and then started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uninstaller {
    pub name: String,
    pub warnings: Vec<String>,
    /// What else goes along, if anything.
    pub also: Option<String>,
    program: PathBuf,
    args: String,
    how: How,
    /// The folder and size of the Chocolatey package this removes.
    package: Option<(PathBuf, u64)>,
}

/// How an uninstaller runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// Without a window of its own, so Sweep's question is the only one.
    Silent,
    /// Its own window opens and asks what it needs.
    Window,
    /// Shows its progress in a window, but asks nothing except for administrator rights.
    Chocolatey { admin: bool },
}

impl Uninstaller {
    /// What will be started, for the user to read.
    pub fn command(&self) -> String {
        format!("{} {}", self.program.display(), self.args).trim().to_string()
    }
    pub fn how(&self) -> How {
        self.how
    }
}

fn same(a: &Path, b: &Path) -> bool {
    is_within(a, b) && is_within(b, a)
}

/// Splits an uninstall command into an existing program and its arguments.
fn split(command: &str) -> Option<(PathBuf, String)> {
    let command = command.trim();
    if let Some(rest) = command.get(..11).filter(|c| c.eq_ignore_ascii_case("msiexec.exe")).map(|_| &command[11..]) {
        // /I would offer to change the program instead of removing it.
        let args = rest.trim();
        let code = args.get(2..).unwrap_or_default().trim();
        let valid = args.get(..2).is_some_and(|a| ["/i", "/x"].contains(&&*a.to_lowercase()))
            && code.len() == 38
            && code.starts_with('{')
            && code.ends_with('}')
            && code[1..37].chars().all(|c| c.is_ascii_hexdigit() || c == '-');
        let system = PathBuf::from(std::env::var_os("windir")?).join("System32");
        return valid.then(|| (system.join("msiexec.exe"), format!("/X{code}")));
    }
    let (program, args) = match command.strip_prefix('"') {
        Some(rest) => {
            let (program, args) = rest.split_once('"')?;
            (program.to_string(), args.trim().to_string())
        }
        // Unquoted paths may hold spaces, so the end is the first ".exe" that exists.
        None => {
            let lower = command.to_ascii_lowercase();
            let ends = lower.match_indices(".exe").map(|(at, _)| at + 4);
            let end = ends.into_iter().find(|end| Path::new(&command[..*end]).is_file())?;
            (command[..end].to_string(), command[end..].trim().to_string())
        }
    };
    let program = PathBuf::from(program);
    (program.is_absolute() && program.is_file()).then_some((program, args))
}

/// Whether an entry of "Installed apps" is this very item. Matches exactly rather than
/// generously: starting the uninstaller of something else would be worse than none.
fn belongs(program: &Program, item: &Item, installed: &Installed) -> bool {
    let Some((exe, _)) = split(&program.uninstall) else { return false };
    let location = program.location.trim().trim_matches('"');
    let named = |start: &str, version: &str| {
        program.name.strip_prefix(start).is_some_and(|rest| {
            rest.strip_prefix(version).is_some_and(|r| r.is_empty() || r.starts_with(" ("))
        })
    };
    let fits = match item.name.as_str() {
        // One folder shared by all versions.
        ".NET SDK" => {
            let main = std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join("dotnet"));
            main.is_some_and(|m| same(&m, &item.path))
                && item.version.split(", ").any(|v| named("Microsoft .NET SDK ", v))
        }
        "Python" => {
            installed.pythons.iter().any(|p| same(p, &item.path)) && named("Python ", &item.version)
        }
        "Windows SDK" => {
            let builds = item.version.split(", ").filter_map(|v| v.rsplit_once('.'));
            let start = "Windows Software Development Kit - Windows ";
            item.path.ends_with(r"Windows Kits\10")
                && builds.into_iter().any(|(build, _)| {
                    program.name.strip_prefix(start).is_some_and(|rest| {
                        rest.strip_prefix(build).is_some_and(|r| r.starts_with('.'))
                    })
                })
        }
        _ => false,
    };
    let here = !location.is_empty() && same(Path::new(location), &item.path);
    let holds_it = exe.parent().is_some_and(|p| same(p, &item.path));
    fits || here || holds_it
}

/// The entry of "Installed apps" that an item may belong to, matched generously. Only for
/// deciding against something, unlike `belongs`.
pub(crate) fn installed_here(item: &Item, installed: &Installed) -> Option<String> {
    let first = item.name.split([' ', '.', '/']).next().unwrap_or_default().to_lowercase();
    let words = |name: &str| -> Vec<String> {
        name.to_lowercase().split([' ', '(', ')', '-']).map(String::from).collect()
    };
    let found = installed.programs.iter().find(|program| {
        let location = Path::new(program.location.trim().trim_matches('"'));
        let known = location.is_absolute() && location.parent().is_some();
        if known {
            return is_within(location, &item.path) || is_within(&item.path, location);
        }
        let Some((exe, _)) = split(&program.uninstall) else { return false };
        if is_within(&exe, &item.path) {
            return true;
        }
        // These uninstallers are kept apart from the program, so they say nothing about where
        // it is. The name and version have to do.
        let apart = exe.ends_with("msiexec.exe")
            || exe.components().any(|c| c.as_os_str().eq_ignore_ascii_case("Package Cache"));
        let words = words(&program.name);
        apart && words.contains(&first) && item.version.split(", ").any(|v| words.iter().any(|w| w == v))
    });
    found.map(|p| p.name.clone())
}

/// The uninstallers for an item, or why there are none.
pub fn uninstallers(
    item: &Item,
    installed: &Installed,
    limits: &Limits,
) -> Result<Vec<Uninstaller>, String> {
    if let Some(why) = out_of_bounds(item, limits) {
        return Err(why);
    }
    if !crate::CAN_UNINSTALL {
        return Err(crate::NO_UNINSTALLING.into());
    }
    if status(item).0 != Status::Uninstall {
        return Err("This is not installed software.".into());
    }
    if item.name.starts_with("Docker") {
        return Err("Uninstalling Docker also deletes its containers and volumes. \
                    Do that in Windows Settings, after saving what you need."
            .into());
    }
    if let Some(choco) = installed.chocolatey.as_ref().filter(|c| same(&c.lib(), &item.path)) {
        let found: Vec<_> = choco.apps().filter_map(|p| installed.through_chocolatey(p)).collect();
        if found.is_empty() {
            return Err("None of the apps can be uninstalled on its own.".into());
        }
        return Ok(found);
    }
    let mut found = Vec::new();
    let folder = item.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let parent = item.path.parent().unwrap_or(Path::new(""));

    let managed = |label: String, tool: &str, args: String, warning: Option<&str>| {
        let program = tools::find(tool, &item.path)?;
        let warnings = warning.map(String::from).into_iter().collect();
        Some(Uninstaller { name: label, warnings, also: None, program, args, how: How::Silent, package: None })
    };
    let plain = |text: &str| {
        !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    if item.name == "Rust toolchain" && parent.ends_with(r".rustup\toolchains") && plain(&folder) {
        let default = installed.default_toolchain.as_ref() == Some(&folder);
        let warning = default.then_some("This is your default toolchain. cargo stops working without it.");
        let args = format!("toolchain uninstall {folder}");
        found.extend(managed(format!("Rust {folder}"), "rustup", args, warning));
    }
    if item.name == "Node.js"
        && installed.nvm.as_ref().is_some_and(|nvm| same(parent, nvm))
        && let Some(version) = folder.strip_prefix('v').filter(|v| plain(v))
    {
        let active = installed.node.as_ref().is_some_and(|node| same(node, &item.path));
        let warning = active.then_some("This is the version you use now. node and npm stop working without it.");
        found.extend(managed(format!("Node.js {version}"), "nvm", format!("uninstall {version}"), warning));
    }

    for program in &installed.programs {
        let Some((exe, args)) = split(&program.uninstall) else { continue };
        if belongs(program, item, installed) {
            let mut warnings = Vec::new();
            if ["Visual Studio / Build Tools", "Windows SDK"].contains(&item.name.as_str()) {
                warnings.push(BUILD_TOOLS.into());
            }
            if item.name == "Conda / Miniconda" {
                warnings.push("All conda environments in it are removed as well.".into());
            }
            // Without Chocolatey knowing about it, its list would be wrong afterwards.
            let choco = installed.chocolatey.as_ref();
            if let Some(package) = choco.and_then(|c| c.package_of(&program.name)) {
                found.extend(installed.through_chocolatey(package).map(|mut u| {
                    let new = warnings.iter().filter(|w| !u.warnings.contains(w)).cloned();
                    let new: Vec<String> = new.collect();
                    u.warnings.extend(new);
                    u
                }));
                warnings.push(format!(
                    "Chocolatey installed it as {} and would still list it afterwards.",
                    package.id
                ));
            }
            found.push(Uninstaller {
                name: program.name.clone(),
                warnings,
                also: None,
                program: exe,
                args,
                how: How::Window,
                package: None,
            });
        }
    }
    found.dedup();
    if found.is_empty() {
        return Err("No uninstaller was found for it. It was probably copied or unpacked here, or \
                    another program manages it."
            .into());
    }
    Ok(found)
}

/// What the list of uninstallers leaves out, and why.
pub fn notes(item: &Item, installed: &Installed) -> Vec<String> {
    let Some(choco) = installed.chocolatey.as_ref().filter(|c| same(&c.lib(), &item.path)) else {
        return Vec::new();
    };
    let mut notes: Vec<String> = Vec::new();
    for app in choco.apps() {
        match choco.removal(app) {
            Err(others) => {
                let need = if others.len() == 1 { "needs" } else { "need" };
                let others = others.join(" and ");
                notes.push(format!("{} stays, because {others} {need} it.", app.label()));
            }
            Ok(_) if installed.removal(app).is_none() => {
                notes.push(format!("{} stays, because you marked it as Keep.", app.label()));
            }
            Ok(_) => {}
        }
    }
    match choco.shared_parts() {
        0 => {}
        n => notes.push(format!(
            "Not listed: {n} shared parts, such as Windows patches and runtimes that other programs may use."
        )),
    }
    notes
}

/// Starts an uninstaller and waits for it. Looks for it once more first, so that nothing
/// runs that wasn't on the screen. Blocks, possibly for minutes.
pub fn uninstall(
    item: &Item,
    chosen: &Uninstaller,
    installed: &Installed,
    limits: &Limits,
    history: &Path,
) -> std::io::Result<Outcome> {
    if !crate::CAN_UNINSTALL {
        return Err(std::io::Error::new(std::io::ErrorKind::Unsupported, crate::NO_UNINSTALLING));
    }
    let mut log = Log::open(history)?;
    let skipped = |why: String| Outcome::Skipped { why };
    // An app in Chocolatey's list is logged as itself, not as the whole list.
    let listed = chosen.package.as_ref().filter(|p| is_within(&p.0, &item.path));
    let (path, name, bytes) = match listed {
        Some((folder, bytes)) => (folder, chosen.name.as_str(), *bytes),
        None => (&item.path, item.name.as_str(), item.freed),
    };
    let outcome = match uninstallers(item, installed, limits) {
        Err(why) => skipped(why),
        Ok(found) if !found.contains(chosen) => skipped("The uninstaller changed since you looked.".into()),
        Ok(_) if !path.exists() => skipped("It is not there any more.".into()),
        Ok(_) => {
            log.start(path, name)?;
            let result = match chosen.how {
                How::Silent => run_silent(chosen),
                How::Window => run_visible(chosen, false),
                How::Chocolatey { admin } => run_visible(chosen, admin),
            };
            let removed = chosen.package.as_ref().map(|p| !p.0.exists());
            match (result, removed) {
                _ if !path.exists() => Outcome::Uninstalled { bytes },
                (Err(why), _) => skipped(why),
                (Ok(()), Some(true)) => Outcome::Partly {
                    bytes: 0,
                    why: format!("Uninstalled, but some files are still in {}", path.display()),
                },
                (Ok(()), Some(false)) => skipped(
                    "Chocolatey did not remove it. The reason is in choco.summary.log, in the \
                     logs folder of Chocolatey."
                        .into(),
                ),
                (Ok(()), None) => {
                    skipped(nothing_happened(chosen))
                }
            }
        }
    };
    let _ = log.end(path, name, &outcome);
    Ok(outcome)
}

fn is_nvm(program: &Path) -> bool {
    program.file_stem().is_some_and(|n| n.eq_ignore_ascii_case("nvm"))
}

/// What to say if an uninstaller ended normally but removed nothing.
fn nothing_happened(chosen: &Uninstaller) -> String {
    let name = chosen.program.file_stem().unwrap_or_default().to_string_lossy();
    match chosen.how {
        How::Silent => format!(
            "{name} ended, but the folder is still there. You can try it yourself in a terminal: {name} {}",
            chosen.args
        ),
        _ => "The uninstaller closed, but the folder is still there.".into(),
    }
}

fn run_silent(chosen: &Uninstaller) -> Result<(), String> {
    // nvm refuses to run, with a message of its own, if something reads what it prints. It
    // takes the null device for a terminal. What it prints is lost, but it hardly says why
    // anything failed anyway.
    let unread = is_nvm(&chosen.program);
    // The arguments were checked to be plain words.
    let mut command = Command::new(&chosen.program);
    command
        .args(chosen.args.split(' '))
        .stdout(if unread { std::process::Stdio::null() } else { std::process::Stdio::piped() })
        .stdin(std::process::Stdio::null())
        .current_dir(std::env::temp_dir());
    let out = Os::hide_window(&mut command)
        .output()
        .map_err(|e| format!("It could not start: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("no reason given");
    Err(format!("The uninstaller failed: {}", line.trim()))
}

/// Starts it the way Windows does, including the question for administrator rights.
fn run_visible(chosen: &Uninstaller, admin: bool) -> Result<(), String> {
    Os::start_and_wait(&chosen.program, &chosen.args, admin)
        .map_err(|e| format!("The uninstaller did not start: {e}"))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use sweep_scan::Category;

    fn item(name: &str, version: &str, path: &str) -> Item {
        Item {
            name: name.into(),
            version: version.into(),
            category: Category::Sdk,
            bytes: 9,
            freed: 9,
            inside: None,
            path: path.into(),
        }
    }

    fn program(name: &str, location: &str, uninstall: &str) -> Program {
        Program { name: name.into(), location: location.into(), uninstall: uninstall.into() }
    }

    const MSI: &str = "MsiExec.exe /I{C88E1536-B969-551C-BD73-956329A6D5B0}";

    fn found(item: &Item, installed: &Installed) -> Vec<String> {
        let list = uninstallers(item, installed, &Limits::default()).unwrap_or_default();
        list.into_iter().map(|u| u.name).collect()
    }

    #[test]
    fn commands_are_split_safely() {
        let (exe, args) = split(MSI).unwrap();
        assert!(exe.ends_with(r"System32\msiexec.exe"));
        assert_eq!(args, "/X{C88E1536-B969-551C-BD73-956329A6D5B0}", "removes, not changes");
        let me = std::env::current_exe().unwrap();
        let me = me.display();
        assert_eq!(split(&format!("\"{me}\" /uninstall")).unwrap().1, "/uninstall");
        assert_eq!(split(&format!("{me} --a \"b c\"")).unwrap().1, "--a \"b c\"");
        for bad in ["", "uninstall.exe", "MsiExec.exe /X{nope} & del", "\"C:\\missing.exe\" /S", "MsiExec.exe"] {
            assert!(split(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn only_exact_matches_count() {
        let installed = Installed {
            programs: vec![
                program("NVM for Windows", r"C:\nvm\", MSI),
                program("Java 22", r"C:\Java\jdk-22\", MSI),
                program("Python 3.12.5 (64-bit)", "", MSI),
                program("Python 3.12.50 (64-bit)", "", MSI),
                program("Python Launcher", "", MSI),
                program("Windows Software Development Kit - Windows 10.0.19041.685", "", MSI),
                program("Windows Software Development Kit - Windows 10.0.22621.1", "", MSI),
            ],
            pythons: vec![r"C:\Python312\".into()],
            ..Default::default()
        };
        assert_eq!(found(&item("JDK (Java)", "22", r"C:\Java\jdk-22"), &installed), ["Java 22"]);
        // Inside NVM's folder, but not NVM itself.
        assert!(found(&item("Node.js", "20.1.0", r"C:\nvm\v20.1.0"), &installed).is_empty());
        assert_eq!(
            found(&item("Python", "3.12.5", r"C:\Python312"), &installed),
            ["Python 3.12.5 (64-bit)"]
        );
        // The same version, but another copy of it.
        assert!(found(&item("Python", "3.12.5", r"C:\uv\python-3.12.5"), &installed).is_empty());
        assert_eq!(
            found(&item("Windows SDK", "10.0.19041.0", r"C:\x\Windows Kits\10"), &installed),
            ["Windows Software Development Kit - Windows 10.0.19041.685"]
        );
    }

    #[test]
    fn protected_kept_and_docker_are_refused() {
        let jdk = item("JDK (Java)", "22", r"C:\Java\jdk-22");
        let programs = vec![program("Java 22", r"C:\Java\jdk-22", MSI), program("Docker", r"C:\Docker", MSI)];
        let installed = Installed { programs, ..Default::default() };
        assert_eq!(found(&jdk, &installed).len(), 1);
        let limits = Limits { keeps: crate::Keeps::new(vec![jdk.path.clone()]), ..Default::default() };
        assert!(uninstallers(&jdk, &installed, &limits).unwrap_err().contains("Keep"));
        let limits = Limits { only: vec![r"C:\other".into()], ..Default::default() };
        assert!(uninstallers(&jdk, &installed, &limits).is_err());
        assert!(found(&item("Docker Desktop", "4", r"C:\Docker"), &installed).is_empty());
        let mut bundled = jdk.clone();
        bundled.category = Category::Bundled;
        assert!(found(&bundled, &installed).is_empty());
    }

    /// Runs a made-up uninstaller that deletes a made-up SDK.
    #[test]
    fn an_uninstaller_runs_and_is_logged() {
        let root = std::env::current_exe().unwrap().ancestors().nth(3).unwrap().join("dummy-sdk");
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("jdk 99");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("java.txt"), "x").unwrap();
        let cmd = PathBuf::from(std::env::var_os("ComSpec").unwrap());
        let jdk = item("JDK (Java)", "99", &folder.display().to_string());
        let log = root.join("history.jsonl");
        let limits = Limits { only: vec![root.clone()], ..Default::default() };
        let run = |what: &str| {
            let command = format!("\"{}\" /c {what}", cmd.display());
            let programs = vec![program("Java 99", &jdk.path.display().to_string(), &command)];
            let installed = Installed { programs, ..Default::default() };
            let chosen = uninstallers(&jdk, &installed, &limits).unwrap().remove(0);
            uninstall(&jdk, &chosen, &installed, &limits, &log).unwrap()
        };
        let kept = run("exit 0");
        let there = folder.exists();
        let gone = run(&format!("rd /s /q \"{}\"", folder.display()));
        let past = crate::history(&log).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(matches!(&kept, Outcome::Skipped { why } if why.contains("still there")), "{kept:?}");
        assert!(there);
        assert_eq!(gone, Outcome::Uninstalled { bytes: 9 });
        assert_eq!(past.runs.iter().map(|r| r.items.len()).sum::<usize>(), 2);
    }

    fn with_chocolatey(base: &Path) -> Installed {
        Installed {
            programs: vec![program("Python 3.12.5 (64-bit)", "", MSI)],
            pythons: vec![r"C:\Python312\".into()],
            chocolatey: Chocolatey::read(base),
            ..Default::default()
        }
    }

    fn package_list(base: &Path) -> Item {
        let mut list = item("Chocolatey packages", "", &base.join("lib").display().to_string());
        list.category = Category::PackageCache;
        list
    }

    #[test]
    fn a_tool_that_did_nothing_leaves_a_command_to_try() {
        let mut chosen = Uninstaller {
            name: "Node.js 16.20.2".into(),
            warnings: Vec::new(),
            also: None,
            program: r"C:\nvm\nvm.exe".into(),
            args: "uninstall 16.20.2".into(),
            how: How::Silent,
            package: None,
        };
        assert!(nothing_happened(&chosen).ends_with("in a terminal: nvm uninstall 16.20.2"));
        assert!(is_nvm(&chosen.program) && !is_nvm(Path::new(r"C:\x\rustup.exe")));
        chosen.how = How::Window;
        assert!(!nothing_happened(&chosen).contains("terminal"));
    }

    #[test]
    fn chocolatey_comes_first_for_what_it_installed() {
        let base = crate::chocolatey::tests::sample("choco-match");
        let installed = with_chocolatey(&base);
        let python = item("Python", "3.12.5", r"C:\Python312");
        let list = uninstallers(&python, &installed, &Limits::default()).unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0].command().ends_with(r"choco.exe uninstall python python3 python312 -y"));
        assert!(list[0].also.as_ref().unwrap().contains("python, python3"));
        assert!(list[1].warnings[0].contains("would still list it"));

        let packages = package_list(&base);
        let names = found(&packages, &installed);
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(!names.iter().any(|n| n.contains("buildtools") || n.contains("vcredist")));
        let left_out = notes(&packages, &installed).join(" ");
        assert!(left_out.contains("because workload needs it") && left_out.contains("2 shared parts"));

        // Keeping the Python folder protects the package that would remove it.
        let keeps = Keeps::new(vec![python.path.clone()]);
        let installed = installed.protect(&[python], &keeps);
        assert_eq!(found(&packages, &installed).len(), 2);
        assert!(notes(&packages, &installed).join(" ").contains("marked it as Keep"));
        // A folder that only looks like Chocolatey's isn't touched.
        let other = item("Chocolatey packages", "", r"C:\code\chocolatey\lib");
        assert!(found(&Item { category: Category::PackageCache, ..other }, &installed).is_empty());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_package_is_uninstalled_and_logged_as_itself() {
        let base = crate::chocolatey::tests::sample("choco-run");
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_choco.rs.txt");
        let built = Command::new("rustc")
            .args(["--edition", "2024", "--crate-name", "choco", "-o"])
            .arg(base.join("choco.exe"))
            .arg(source)
            .status()
            .unwrap();
        assert!(built.success());
        let installed = with_chocolatey(&base);
        let list = package_list(&base);
        let limits = Limits { only: vec![base.clone()], ..Default::default() };
        let log = base.join("history.jsonl");
        let run = |start: &str| {
            let options = uninstallers(&list, &installed, &limits).unwrap();
            let chosen = options.iter().find(|o| o.name.contains(start)).unwrap();
            uninstall(&list, chosen, &installed, &limits, &log).unwrap()
        };
        std::fs::write(base.join("refuse"), "").unwrap();
        let refused = run("make");
        std::fs::remove_file(base.join("refuse")).unwrap();
        let done = [run("make"), run("python312"), run("make")];
        let past = crate::history(&log).unwrap();
        let left = Chocolatey::read(&base).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
        assert!(matches!(&refused, Outcome::Skipped { why } if why.contains("did not remove")), "{refused:?}");
        assert!(matches!(done[0], Outcome::Uninstalled { .. }), "{done:?}");
        assert!(matches!(done[1], Outcome::Uninstalled { .. }), "{done:?}");
        assert!(matches!(&done[2], Outcome::Skipped { why } if why.contains("not there")), "{done:?}");
        let left: Vec<&str> = left.packages.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(left, ["buildtools", "KB123", "vcredist140", "workload"]);
        assert!(past.runs.iter().any(|r| r.items[0].path.ends_with(r"lib\python312")));
    }
}
