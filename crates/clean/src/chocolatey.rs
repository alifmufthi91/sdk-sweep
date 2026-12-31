//! What Chocolatey installed, and which of it can be uninstalled without breaking the rest.
use std::fs;
use std::path::{Path, PathBuf};

use crate::platform::{Os, Platform};

#[derive(Clone, Debug, Default)]
pub struct Package {
    pub id: String,
    pub version: String,
    pub title: String,
    /// The packages it can't do without.
    pub needs: Vec<String>,
    /// Holds nothing itself and only pulls in others, as `python` does with `python312`.
    pub empty: bool,
    /// Chocolatey started to install it, but never finished.
    pub unfinished: bool,
    /// Its names in "Installed apps" of Windows.
    pub programs: Vec<String>,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Chocolatey {
    pub folder: PathBuf,
    pub packages: Vec<Package>,
    /// Whether changing anything needs administrator rights, as it normally does.
    pub admin: bool,
}

/// The text of the first `<name>` element.
fn element<'a>(xml: &'a str, name: &str) -> &'a str {
    let start = xml.find(&format!("<{name}>")).map(|at| at + name.len() + 2);
    let rest = start.map_or("", |at| &xml[at..]);
    rest.find("</").map_or("", |end| rest[..end].trim())
}

/// The value of an attribute in the text of one tag.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let at = tag.find(&format!(" {name}="))? + name.len() + 2;
    let quote = tag[at..].chars().next().filter(|c| ['"', '\''].contains(c))?;
    let rest = &tag[at + 1..];
    Some(&rest[..rest.find(quote)?])
}

/// The attributes of every `<name ...>` tag, each with the text up to the next one.
fn tags<'a>(xml: &'a str, name: &str) -> Vec<(&'a str, &'a str)> {
    let start = format!("<{name} ");
    xml.match_indices(&start)
        .filter_map(|(at, _)| {
            // Keeps the space, which `attribute` looks for.
            let rest = &xml[at + start.len() - 1..];
            let (tag, after) = rest.split_at(rest.find('>')?);
            Some((tag, after.split(start.as_str()).next().unwrap_or(after)))
        })
        .collect()
}

fn plain_text(xml: &str) -> String {
    let marks = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&amp;", "&")];
    marks.iter().fold(xml.to_string(), |text, (mark, sign)| text.replace(mark, sign))
}

/// Names that are safe to pass on: they can't be mistaken for an option or hold a space.
fn is_id(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && text.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

impl Package {
    fn read(base: &Path, folder: &Path) -> Option<Self> {
        let files = files_below(folder);
        let ends = |f: &Path, x: &str| f.extension().is_some_and(|e| e.eq_ignore_ascii_case(x));
        let spec = files.iter().find(|f| f.0.parent() == Some(folder) && ends(&f.0, "nuspec"))?;
        let xml = fs::read_to_string(&spec.0).ok()?;
        let id = element(&xml, "id").to_string();
        let own = folder.file_name()?.to_str()?;
        if !is_id(&id) || !id.eq_ignore_ascii_case(own) {
            return None;
        }
        let version = element(&xml, "version").to_string();
        let record = base.join(".chocolatey").join(format!("{id}.{version}")).join(".registry");
        let record = fs::read_to_string(record).unwrap_or_default();
        let shown = tags(&record, "key").into_iter().filter(|(_, rest)| {
            element(rest, "SystemComponent").eq_ignore_ascii_case("false")
        });
        let programs = shown.filter_map(|(tag, _)| attribute(tag, "displayName")).map(plain_text);
        let needs = tags(&xml, "dependency").into_iter().filter_map(|(tag, _)| attribute(tag, "id"));
        Some(Self {
            title: plain_text(element(&xml, "title")),
            needs: needs.map(str::to_lowercase).collect(),
            empty: files.iter().all(|f| ends(&f.0, "nuspec") || ends(&f.0, "nupkg")),
            unfinished: files.iter().any(|f| f.0.ends_with(".chocolateyPending")),
            programs: programs.collect(),
            bytes: files.iter().map(|f| f.1).sum(),
            id,
            version,
        })
    }

    /// Patches, runtimes and helpers that Windows or programs outside Chocolatey may use.
    fn shared(&self) -> bool {
        let id = self.id.to_lowercase();
        let patch = id.strip_prefix("kb").is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()));
        patch
            || id.ends_with(".extension")
            || ["chocolatey", "vcredist", "dotnetfx", "dotnet-"].iter().any(|s| id.starts_with(s))
    }

    pub fn label(&self) -> String {
        let title = if self.title.is_empty() { &self.id } else { &self.title };
        // "Python 3.12" and "3.12.5" already say the same twice.
        let title = title
            .rsplit_once(' ')
            .filter(|(_, last)| self.version.starts_with(&format!("{last}.")))
            .map_or(title.as_str(), |(start, _)| start);
        format!("{title} {}", self.version)
    }
}

/// All files with their sizes. Doesn't follow links.
fn files_below(folder: &Path) -> Vec<(PathBuf, u64)> {
    let mut files = Vec::new();
    let mut open = vec![folder.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            match (entry.file_type(), entry.metadata()) {
                (Ok(kind), _) if kind.is_dir() => open.push(entry.path()),
                (Ok(kind), Ok(info)) if kind.is_file() => files.push((entry.path(), info.len())),
                _ => {}
            }
        }
    }
    files
}

impl Chocolatey {
    /// Reads the installation in `folder`, or returns `None` if there is none.
    pub fn read(folder: &Path) -> Option<Self> {
        let lib = folder.join("lib");
        if !folder.is_absolute() || !folder.join("choco.exe").is_file() {
            return None;
        }
        let list = fs::read_dir(&lib).ok()?.flatten();
        let folders = list.filter(|e| e.file_type().is_ok_and(|t| t.is_dir()));
        let mut packages: Vec<Package> =
            folders.filter_map(|e| Package::read(folder, &e.path())).collect();
        packages.sort_by_key(|p| p.id.to_lowercase());
        Some(Self { folder: folder.into(), packages, admin: !Os::can_write(&lib) })
    }

    pub fn program(&self) -> PathBuf {
        self.folder.join("choco.exe")
    }

    pub fn lib(&self) -> PathBuf {
        self.folder.join("lib")
    }

    pub fn find(&self, id: &str) -> Option<&Package> {
        self.packages.iter().find(|p| p.id.eq_ignore_ascii_case(id))
    }

    /// The package that put a program into "Installed apps".
    pub fn package_of(&self, program: &str) -> Option<&Package> {
        self.packages.iter().find(|p| p.programs.iter().any(|name| name == program))
    }

    fn needed_by(&self, package: &Package) -> impl Iterator<Item = &Package> {
        let id = package.id.to_lowercase();
        self.packages.iter().filter(move |p| p.needs.contains(&id))
    }

    /// Everything that has to go together with a package, in the order Chocolatey needs.
    /// If something real depends on it, returns the names of that instead.
    pub fn removal(&self, package: &Package) -> Result<Vec<String>, Vec<String>> {
        fn collect(all: &Chocolatey, package: &Package, seen: &mut Vec<String>, out: &mut Vec<String>) {
            if seen.contains(&package.id) {
                return;
            }
            seen.push(package.id.clone());
            for other in all.needed_by(package) {
                collect(all, other, seen, out);
            }
            out.push(package.id.clone());
        }
        let mut all = Vec::new();
        collect(self, package, &mut Vec::new(), &mut all);
        let real = |id: &&String| **id != package.id && self.find(id).is_some_and(|p| !p.empty);
        let needing: Vec<String> = all.iter().filter(real).cloned().collect();
        if needing.is_empty() { Ok(all) } else { Err(needing) }
    }

    /// The apps someone would recognize, without wrappers and shared parts.
    pub fn apps(&self) -> impl Iterator<Item = &Package> {
        self.packages.iter().filter(|p| !p.shared() && !p.empty)
    }

    pub fn shared_parts(&self) -> usize {
        self.packages.iter().filter(|p| p.shared()).count()
    }
}

#[cfg(all(test, windows))]
pub mod tests {
    use super::*;

    /// Writes a package the way Chocolatey does.
    pub fn package(base: &Path, id: &str, needs: &[&str], real: bool, program: Option<&str>) {
        let lib = base.join("lib").join(id);
        fs::create_dir_all(&lib).unwrap();
        let needs: String =
            needs.iter().map(|n| format!("<dependency id=\"{n}\" version=\"[1.0, )\" />")).collect();
        let spec = format!(
            "\u{feff}<?xml version=\"1.0\"?>\n<package xmlns=\"x\">\n<metadata>\n<id>{id}</id>\n\
             <version>1.0</version><title>The {id} &amp; more</title>\n\
             <dependencies>{needs}</dependencies></metadata></package>"
        );
        fs::write(lib.join(format!("{id}.nuspec")), spec).unwrap();
        fs::write(lib.join(format!("{id}.nupkg")), "x").unwrap();
        if real {
            fs::create_dir_all(lib.join("tools")).unwrap();
            fs::write(lib.join(r"tools\chocolateyInstall.ps1"), "x").unwrap();
        }
        if let Some(program) = program {
            let folder = base.join(".chocolatey").join(format!("{id}.1.0"));
            fs::create_dir_all(&folder).unwrap();
            let key = |name: &str, part: bool| {
                format!(
                    "<key installerType=\"Msi\" displayName=\"{name}\" displayVersion=\"1\">\
                     <SystemComponent>{part}</SystemComponent></key>"
                )
            };
            let text = format!("<keys>{}{}</keys>", key(program, false), key("A part", true));
            fs::write(folder.join(".registry"), text).unwrap();
        }
    }

    /// The same shape as a real installation: wrappers, shared parts and apps.
    pub fn sample(name: &str) -> PathBuf {
        let base = std::env::current_exe().unwrap().ancestors().nth(3).unwrap().join(name);
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("choco.exe"), "x").unwrap();
        package(&base, "python", &["python3"], false, None);
        package(&base, "python3", &["Python312"], false, None);
        package(&base, "python312", &["vcredist140"], true, Some("Python 3.12.5 (64-bit)"));
        package(&base, "vcredist140", &["KB123"], true, None);
        package(&base, "KB123", &[], true, None);
        package(&base, "make", &[], true, None);
        package(&base, "buildtools", &["vcredist140"], true, Some("Build Tools"));
        package(&base, "workload", &["buildtools"], true, None);
        base
    }

    #[test]
    fn apps_wrappers_and_shared_parts_are_told_apart() {
        let base = sample("choco-read");
        // Not a package: the name inside doesn't match the folder.
        fs::rename(base.join(r"lib\make"), base.join(r"lib\other")).unwrap();
        package(&base, "make", &[], true, None);
        fs::write(base.join(r"lib\workload\.chocolateyPending"), "").unwrap();
        let choco = Chocolatey::read(&base).unwrap();
        fs::remove_dir_all(&base).unwrap();
        let apps: Vec<&str> = choco.apps().map(|p| p.id.as_str()).collect();
        assert_eq!(apps, ["buildtools", "make", "python312", "workload"]);
        assert_eq!((choco.packages.len(), choco.shared_parts()), (8, 2));
        assert!(!choco.admin, "a folder of our own needs no administrator");
        assert!(choco.find("workload").unwrap().unfinished);
        assert_eq!(choco.find("make").unwrap().label(), "The make & more 1.0");
        assert_eq!(choco.package_of("Python 3.12.5 (64-bit)").unwrap().id, "python312");
        assert!(choco.package_of("A part").is_none());
        assert!(Chocolatey::read(&base).is_none());
    }

    #[test]
    fn wrappers_go_along_but_apps_in_use_stay() {
        let base = sample("choco-removal");
        let choco = Chocolatey::read(&base).unwrap();
        fs::remove_dir_all(&base).unwrap();
        let of = |id: &str| choco.removal(choco.find(id).unwrap());
        assert_eq!(of("python312").unwrap(), ["python", "python3", "python312"]);
        assert_eq!(of("make").unwrap(), ["make"]);
        assert_eq!(of("buildtools").unwrap_err(), ["workload"]);
        assert!(of("vcredist140").unwrap_err().contains(&"python312".to_string()));
    }

    #[test]
    fn versions_are_not_repeated() {
        let label = |title: &str, version: &str| {
            Package { title: title.into(), version: version.into(), ..Default::default() }.label()
        };
        assert_eq!(label("Python 3.12", "3.12.5"), "Python 3.12.5");
        assert_eq!(label("GNU make", "4.4.1"), "GNU make 4.4.1");
        assert_eq!(label("Tools 2019", "1.0"), "Tools 2019 1.0");
    }

    #[test]
    fn ids_cannot_become_options() {
        for bad in ["", "-y", "a b", "a&b", "a\"", "--source=x"] {
            assert!(!is_id(bad), "{bad}");
        }
        assert!(is_id("visualstudio2019-workload-vctools"));
    }
}
