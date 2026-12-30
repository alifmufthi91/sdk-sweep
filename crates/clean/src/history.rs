//! The log of everything Sweep removed. Written before and after each step, one line of
//! JSON each, so that even a crash leaves a trace.
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use crate::remove::Outcome;

#[derive(Serialize, Deserialize)]
struct Line {
    /// When the cleaning began. Lines with the same value belong together.
    #[serde(default)]
    run: u64,
    seconds: u64,
    path: PathBuf,
    name: String,
    step: String,
    outcome: Option<Outcome>,
}

pub(crate) struct Log {
    file: File,
    run: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

impl Log {
    pub fn open(path: &Path) -> io::Result<Self> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        Ok(Self { file: OpenOptions::new().create(true).append(true).open(path)?, run: now() })
    }

    pub fn start(&mut self, path: &Path, name: &str) -> io::Result<()> {
        self.line(path, name, "start", None)
    }

    pub fn end(&mut self, path: &Path, name: &str, outcome: &Outcome) -> io::Result<()> {
        self.line(path, name, "end", Some(outcome.clone()))
    }

    fn line(
        &mut self,
        path: &Path,
        name: &str,
        step: &str,
        outcome: Option<Outcome>,
    ) -> io::Result<()> {
        let mut line = serde_json::to_string(&Line {
            run: self.run,
            seconds: now() / 1000,
            path: path.into(),
            name: name.into(),
            step: step.into(),
            outcome,
        })?;
        line.push('\n');
        self.file.write_all(line.as_bytes())?;
        self.file.sync_data()
    }
}

/// One item of an earlier cleaning.
#[derive(Clone, Debug)]
pub struct Past {
    pub path: PathBuf,
    pub name: String,
    /// `None` if Sweep was cut off while working on it.
    pub outcome: Option<Outcome>,
}

#[derive(Clone, Debug)]
pub struct Run {
    pub started: SystemTime,
    pub items: Vec<Past>,
}

impl Run {
    /// Bytes gone for good, and bytes moved to the Recycle Bin.
    pub fn bytes(&self) -> (u64, u64) {
        self.items.iter().fold((0, 0), |(gone, bin), item| match &item.outcome {
            Some(
                Outcome::Deleted { bytes }
                | Outcome::Partly { bytes, .. }
                | Outcome::Uninstalled { bytes },
            ) => (gone + bytes, bin),
            Some(Outcome::Recycled { bytes, .. }) => (gone, bin + bytes),
            Some(Outcome::Skipped { .. } | Outcome::Restored { .. }) | None => (gone, bin),
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct History {
    /// Newest first.
    pub runs: Vec<Run>,
    /// Lines that can't be read, for example after a crash while writing.
    pub damaged: usize,
}

/// Reads the log. A missing one is an empty history.
pub fn history(path: &Path) -> io::Result<History> {
    let text = match fs::read(path) {
        Ok(text) => String::from_utf8_lossy(&text).into_owned(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(History::default()),
        Err(e) => return Err(e),
    };
    let mut runs: BTreeMap<u64, Vec<Past>> = BTreeMap::new();
    let mut damaged = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(line) = serde_json::from_str::<Line>(line) else {
            damaged += 1;
            continue;
        };
        // Early logs had no run, so the time stands in for it.
        let run = if line.run == 0 { line.seconds * 1000 } else { line.run };
        let items = runs.entry(run).or_default();
        let open = items.iter_mut().rev().find(|i| i.path == line.path && i.outcome.is_none());
        match open {
            Some(item) => item.outcome = line.outcome,
            None => items.push(Past { path: line.path, name: line.name, outcome: line.outcome }),
        }
    }
    let runs = runs.into_iter().rev();
    let runs = runs.map(|(at, items)| Run { started: UNIX_EPOCH + Duration::from_millis(at), items });
    Ok(History { runs: runs.collect(), damaged })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_cut_off_items_and_damage_are_all_shown() {
        let file = std::env::temp_dir().join(format!("sweep-history-{}", std::process::id()));
        assert!(history(&file).unwrap().runs.is_empty());
        let line = |run: u64, path: &str, step: &str, outcome: &str| {
            format!(r#"{{"run":{run},"seconds":5,"path":"{path}","name":"n","step":"{step}","outcome":{outcome}}}"#)
        };
        let text = [
            line(1000, "a", "start", "null"),
            line(1000, "a", "end", r#"{"Deleted":{"bytes":7}}"#),
            line(1000, "b", "end", r#"{"Skipped":{"why":"in use"}}"#),
            line(2000, "a", "start", "null"),
            line(2000, "a", "end", r#"{"Recycled":{"bytes":3,"place":"x"}}"#),
            line(2000, "c", "start", "null"),
            r#"{"run":2000,"sec"#.into(),
        ]
        .join("\n");
        fs::write(&file, text).unwrap();
        let h = history(&file).unwrap();
        fs::remove_file(&file).unwrap();
        assert_eq!((h.runs.len(), h.damaged), (2, 1));
        assert_eq!(h.runs[0].bytes(), (0, 3));
        assert_eq!(h.runs[0].items.len(), 2);
        assert!(h.runs[0].items[1].outcome.is_none());
        assert_eq!(h.runs[1].bytes(), (7, 0));
        assert_eq!(h.runs[1].items.len(), 2);
    }
}
