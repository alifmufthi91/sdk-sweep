//! Works out an item's version from the `version` field of its rule:
//! alternatives separated by `|`, each `kind:argument`.
use std::path::Path;

use crate::platform::{Os, Platform};

pub fn detect(spec: &str, path: &Path) -> String {
    spec.split('|').find_map(|s| one(s, path)).unwrap_or_default()
}

fn one(spec: &str, path: &Path) -> Option<String> {
    let (kind, arg) = spec.split_once(':').unwrap_or((spec, ""));
    let target = if arg.is_empty() { path.into() } else { path.join(arg.replace('/', std::path::MAIN_SEPARATOR_STR)) };
    let text = match kind {
        "dirname" => path.file_name()?.to_string_lossy().into_owned(),
        // A program on Windows, a `.plist` file on macOS.
        "exe" | "plist" => Os::product_version(&target)?,
        "dirs" => {
            let mut names = Vec::new();
            let _ = Os::list(&target, |e| {
                let name = e.name.to_string_lossy();
                if e.is_dir && name.contains(|c: char| c.is_ascii_digit()) {
                    names.push(name.into_owned());
                }
            });
            names.join(", ")
        }
        "release" => between(&read(&path.join("release"))?, "JAVA_VERSION=\"")?,
        "file" => {
            let text = read(&target)?;
            json_text(&text, "frameworkVersion")
                .or_else(|| text.trim().lines().next().map(String::from))?
        }
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn read(path: &Path) -> Option<String> {
    Some(String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned())
}

/// The text after `start`, up to the next quote.
fn between(text: &str, start: &str) -> Option<String> {
    let rest = &text[text.find(start)? + start.len()..];
    Some(rest[..rest.find('"')?].to_string())
}

fn json_text(text: &str, key: &str) -> Option<String> {
    let rest = &text[text.find(&format!("\"{key}\""))? + key.len() + 2..];
    between(rest.trim_start().strip_prefix(':')?.trim_start(), "\"")
}
