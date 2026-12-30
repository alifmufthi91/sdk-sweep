//! Finds and starts the official uninstaller of an installed SDK or tool.
//! Sweep never deletes these folders itself.
use std::path::{Path, PathBuf};
use std::process::Command;

use sweep_scan::{Item, is_within};

use crate::history::Log;
use crate::remove::Outcome;
use crate::review::{Limits, out_of_bounds};
use crate::status::{Status, status};
use crate::tools;
use crate::win;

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
            programs: win::programs(),
            pythons: win::pythons(),
            nvm: folder("NVM_HOME"),
            node: folder("NVM_SYMLINK").and_then(|link| std::fs::read_link(link).ok()),
            default_toolchain,
        }
    }
}

/// One way to uninstall something, ready to be shown and then started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uninstaller {
    pub name: String,
    pub warnings: Vec<String>,
    program: PathBuf,
    args: String,
    /// Without a window of its own, so Sweep's question is the only one.
    silent: bool,
}

impl Uninstaller {
    /// What will be started, for the user to read.
    pub fn command(&self) -> String {
        format!("{} {}", self.program.display(), self.args).trim().to_string()
    }
    pub fn silent(&self) -> bool {
        self.silent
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

/// The uninstallers for an item, or why there are none. Matches exactly rather than
/// generously: starting the uninstaller of something else would be worse than none.
pub fn uninstallers(
    item: &Item,
    installed: &Installed,
    limits: &Limits,
) -> Result<Vec<Uninstaller>, String> {
    if let Some(why) = out_of_bounds(item, limits) {
        return Err(why);
    }
    if status(item).0 != Status::Uninstall {
        return Err("This is not installed software.".into());
    }
    if item.name.starts_with("Docker") {
        return Err("Uninstalling Docker also deletes its containers and volumes. \
                    Do that in Windows Settings, after saving what you need."
            .into());
    }
    let mut found = Vec::new();
    let folder = item.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let parent = item.path.parent().unwrap_or(Path::new(""));

    let managed = |label: String, tool: &str, args: String, warning: Option<&str>| {
        let program = tools::find(tool, &item.path)?;
        let warnings = warning.map(String::from).into_iter().collect();
        Some(Uninstaller { name: label, warnings, program, args, silent: true })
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
        if fits || here || holds_it {
            let mut warnings = Vec::new();
            if ["Visual Studio / Build Tools", "Windows SDK"].contains(&item.name.as_str()) {
                warnings.push("Rust, Python packages and other tools may need it to build programs.".into());
            }
            if item.name == "Conda / Miniconda" {
                warnings.push("All conda environments in it are removed as well.".into());
            }
            found.push(Uninstaller {
                name: program.name.clone(),
                warnings,
                program: exe,
                args,
                silent: false,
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

/// Starts an uninstaller and waits for it. Looks for it once more first, so that nothing
/// runs that wasn't on the screen. Blocks, possibly for minutes.
pub fn uninstall(
    item: &Item,
    chosen: &Uninstaller,
    installed: &Installed,
    limits: &Limits,
    history: &Path,
) -> std::io::Result<Outcome> {
    let mut log = Log::open(history)?;
    let skipped = |why: String| Outcome::Skipped { why };
    let outcome = match uninstallers(item, installed, limits) {
        Err(why) => skipped(why),
        Ok(found) if !found.contains(chosen) => skipped("The uninstaller changed since you looked.".into()),
        Ok(_) if !item.path.exists() => skipped("It is not there any more.".into()),
        Ok(_) => {
            log.start(&item.path, &item.name)?;
            let result = if chosen.silent { run_silent(chosen) } else { run_visible(chosen) };
            match result {
                _ if !item.path.exists() => Outcome::Uninstalled { bytes: item.freed },
                Ok(()) => skipped("The uninstaller closed, but the folder is still there.".into()),
                Err(why) => skipped(why),
            }
        }
    };
    let _ = log.end(&item.path, &item.name, &outcome);
    Ok(outcome)
}

fn run_silent(chosen: &Uninstaller) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    // The arguments were checked to be plain words.
    let out = Command::new(&chosen.program)
        .args(chosen.args.split(' '))
        .stdin(std::process::Stdio::null())
        .current_dir(std::env::temp_dir())
        .creation_flags(NO_WINDOW)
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
fn run_visible(chosen: &Uninstaller) -> Result<(), String> {
    win::start_and_wait(&chosen.program, &chosen.args)
        .map_err(|e| format!("The uninstaller did not start: {e}"))
}

#[cfg(test)]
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
}
