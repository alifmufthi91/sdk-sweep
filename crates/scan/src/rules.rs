use std::collections::HashMap;
use std::fmt;

use serde::Deserialize;

use crate::platform::{Os, Platform};
use crate::report::Category;

/// What stands between folders in a path. Rules are always written with `/`.
pub(crate) const SEPARATOR: char = std::path::MAIN_SEPARATOR;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    name: String,
    category: Category,
    #[serde(default)]
    version: String,
    #[serde(default)]
    all: Vec<String>,
    #[serde(default)]
    any: Vec<String>,
    #[serde(default)]
    none: Vec<String>,
    path: Option<String>,
    file: Option<String>,
}

#[derive(Debug)]
pub(crate) enum Match {
    /// A folder holding all of `all`, at least one of `any` (if given) and none of `none`.
    Contents { all: Vec<String>, any: Vec<String>, none: Vec<String> },
    /// A folder whose path ends with these names.
    PathEnd(String),
    /// A single file, by exact name.
    File,
    /// A single file, by the text before and after one `*`.
    FilePattern(String, String),
}

#[derive(Debug)]
pub(crate) struct Rule {
    pub name: String,
    pub category: Category,
    pub version: String,
    pub matches: Match,
}

/// Detection rules, indexed so that most file names are dismissed with one lookup.
/// When several rules fit the same folder, the one listed first wins.
#[derive(Debug)]
pub struct Rules {
    pub(crate) list: Vec<Rule>,
    pub(crate) by_entry: HashMap<String, Vec<usize>>,
    pub(crate) by_folder: HashMap<String, Vec<usize>>,
    pub(crate) by_file: HashMap<String, usize>,
    pub(crate) patterns: Vec<usize>,
}

#[derive(Debug)]
pub enum RulesError {
    Json(serde_json::Error),
    /// The named rule doesn't say what to look for, or says it in two ways.
    Unclear(String),
}

impl fmt::Display for RulesError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Json(e) => write!(f, "the rules file is not valid: {e}"),
            Self::Unclear(name) => write!(
                f,
                "rule \"{name}\" needs exactly one of \"all\", \"path\" or \"file\", \
                 with at most one * in \"file\""
            ),
        }
    }
}

impl std::error::Error for RulesError {}

impl Rules {
    /// The rules shipped with the app.
    pub fn built_in() -> Self {
        Self::parse(Os::RULES).expect("the shipped rules are checked by a test")
    }

    /// The names items can have.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(|r| r.name.as_str())
    }

    /// Reads rules in the `signatures.json` format.
    pub fn parse(json: &str) -> Result<Self, RulesError> {
        let raw: Vec<RawRule> =
            serde_json::from_str(json.trim_start_matches('\u{feff}')).map_err(RulesError::Json)?;
        let mut rules = Self {
            list: Vec::with_capacity(raw.len()),
            by_entry: HashMap::new(),
            by_folder: HashMap::new(),
            by_file: HashMap::new(),
            patterns: Vec::new(),
        };
        let slashes = |v: Vec<String>| -> Vec<String> {
            v.into_iter().map(|s| s.replace('/', std::path::MAIN_SEPARATOR_STR)).collect()
        };
        for r in raw {
            let id = rules.list.len();
            let unclear = || RulesError::Unclear(r.name.clone());
            let matches = match (r.all.is_empty(), &r.path, &r.file) {
                (false, None, None) => {
                    let all = slashes(r.all);
                    let first = all[0].split(SEPARATOR).next().unwrap_or_default().to_lowercase();
                    if all.iter().any(String::is_empty) {
                        return Err(unclear());
                    }
                    rules.by_entry.entry(first).or_default().push(id);
                    Match::Contents { all, any: slashes(r.any), none: slashes(r.none) }
                }
                (true, Some(path), None) if !path.is_empty() => {
                    let path = path.replace('/', std::path::MAIN_SEPARATOR_STR).to_lowercase();
                    let last = path.rsplit(SEPARATOR).next().unwrap_or_default().to_string();
                    rules.by_folder.entry(last).or_default().push(id);
                    Match::PathEnd(path)
                }
                (true, None, Some(file)) if !file.is_empty() => {
                    let file = file.to_lowercase();
                    match file.split_once('*') {
                        None => {
                            rules.by_file.insert(file, id);
                            Match::File
                        }
                        Some((_, after)) if after.contains('*') => return Err(unclear()),
                        Some((before, after)) => {
                            rules.patterns.push(id);
                            Match::FilePattern(before.into(), after.into())
                        }
                    }
                }
                _ => return Err(unclear()),
            };
            rules.list.push(Rule {
                name: r.name,
                category: r.category,
                version: r.version,
                matches,
            });
        }
        Ok(rules)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_rules_load() {
        assert!(Rules::built_in().list.len() > 80);
    }

    #[test]
    fn unclear_rules_are_refused_by_name() {
        for body in [
            r#""version": """#,
            r#""all": ["a"], "path": "b""#,
            r#""file": "a*b*c""#,
            r#""all": [""]"#,
        ] {
            let json = format!(r#"[{{"name": "Odd", "category": "SDK", {body}}}]"#);
            let error = Rules::parse(&json).unwrap_err();
            assert!(matches!(&error, RulesError::Unclear(n) if n == "Odd"), "{body}: {error}");
        }
    }

    #[test]
    fn misspelled_fields_are_refused() {
        let json = r#"[{"name": "Odd", "category": "SDK", "all": ["a"], "non": ["b"]}]"#;
        assert!(matches!(Rules::parse(json), Err(RulesError::Json(_))));
    }
}
