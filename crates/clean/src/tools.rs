//! Cleaning commands of the tools themselves. Each is pointed at one folder and
//! only listed here if it was tried on a dummy one.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sweep_scan::{Item, is_within};

use crate::platform::{Os, Platform};
use crate::status::RUST_OUTPUT;

#[derive(Clone, Debug)]
pub struct Tool {
    pub label: &'static str,
    program: PathBuf,
    args: Vec<std::ffi::OsString>,
    folder: PathBuf,
    env: Vec<(&'static str, std::ffi::OsString)>,
}

/// Looks a program up in PATH only, never in the current folder or in `avoid`.
pub(crate) fn find(name: &str, avoid: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute() && !is_within(dir, avoid))
        .flat_map(|dir| match cfg!(windows) {
            true => ["exe", "cmd", "bat"].map(|x| dir.join(format!("{name}.{x}"))).to_vec(),
            false => vec![dir.join(name)],
        })
        .find(|file| file.is_file())
}

/// The command for an item, if there is one and the tool is installed.
pub fn command(item: &Item) -> Option<Tool> {
    let path = item.path.as_os_str().to_os_string();
    let temp = std::env::temp_dir();
    let tool = |label, name, args: Vec<std::ffi::OsString>, env| {
        let program = find(name, &item.path)?;
        Some(Tool { label, program, args, folder: temp.clone(), env })
    };
    match item.name.as_str() {
        RUST_OUTPUT => {
            let project = item.path.parent()?;
            let manifest = project.join("Cargo.toml");
            // cargo refuses folders without its marker.
            if !manifest.is_file() || !item.path.join("CACHEDIR.TAG").is_file() {
                return None;
            }
            let args = vec![
                "clean".into(),
                "--offline".into(),
                "--manifest-path".into(),
                manifest.into(),
                "--target-dir".into(),
                path,
            ];
            // Without this, cleaning could download a toolchain the project asks for.
            let env = vec![("RUSTUP_AUTO_INSTALL", "0".into())];
            Some(Tool { folder: project.into(), ..tool("cargo clean", "cargo", args, env)? })
        }
        "npm cache" => {
            let args = vec!["cache".into(), "clean".into(), "--force".into(), "--cache".into(), path];
            let env = vec![("NPM_CONFIG_UPDATE_NOTIFIER", "false".into())];
            tool("npm cache clean", "npm", args, env)
        }
        "Yarn cache" => {
            let args = vec!["cache".into(), "clean".into(), "--cache-folder".into(), path];
            tool("yarn cache clean", "yarn", args, vec![])
        }
        "pip cache" => {
            let args = vec!["cache".into(), "purge".into(), "--cache-dir".into(), path];
            let env = vec![("PIP_DISABLE_PIP_VERSION_CHECK", "1".into())];
            tool("pip cache purge", "pip", args, env)
        }
        "NuGet packages" | "NuGet HTTP cache" => {
            let (label, which, variable) = if item.name == "NuGet packages" {
                ("dotnet nuget locals", "global-packages", "NUGET_PACKAGES")
            } else {
                ("dotnet nuget locals", "http-cache", "NUGET_HTTP_CACHE_PATH")
            };
            let args = vec!["nuget".into(), "locals".into(), which.into(), "--clear".into()];
            let env = vec![
                (variable, path),
                ("DOTNET_NOLOGO", "1".into()),
                ("DOTNET_CLI_TELEMETRY_OPTOUT", "1".into()),
                ("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1".into()),
            ];
            tool(label, "dotnet", args, env)
        }
        _ => None,
    }
}

impl Tool {
    pub fn run(&self) -> Result<(), String> {
        let mut command = Command::new(&self.program);
        command.args(&self.args).current_dir(&self.folder).stdin(Stdio::null());
        // Left over if Sweep itself was started by cargo.
        for name in ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR", "CARGO_MANIFEST_DIR"] {
            command.env_remove(name);
        }
        for (name, value) in &self.env {
            command.env(name, value);
        }
        let out = Os::hide_window(&mut command)
            .output()
            .map_err(|e| format!("{} could not start: {e}", self.label))?;
        if out.status.success() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&out.stderr);
        let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("no reason given");
        Err(format!("{} failed: {}", self.label, line.trim()))
    }
}
