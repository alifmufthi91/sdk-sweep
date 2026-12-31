//! Command line front end: prints a summary and can save the full result as JSON.
use std::path::PathBuf;
use std::process::ExitCode;

use sweep_scan::{Options, Progress, Rules, scan, size_label};

const HELP: &str = "\
Finds SDKs, caches and project dependencies. Changes nothing.

sweep-scan [options] [folder...]     no folder means every fixed drive
  --json FILE         save the full result (replaces FILE)
  --rules FILE        use these rules instead of the built-in ones
  --include-windows   also scan the folders of the system itself";

fn run() -> Result<(), String> {
    let mut options = Options::default();
    let (mut json, mut rules) = (None, None);
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let mut file = || args.next().map(PathBuf::from).ok_or("a file name is missing");
        match arg.to_str() {
            Some("--json") => json = Some(file()?),
            Some("--rules") => rules = Some(file()?),
            Some("--include-windows") => options.include_windows = true,
            Some("--help" | "-h") => {
                println!("{HELP}");
                return Ok(());
            }
            Some(a) if a.starts_with('-') => return Err(format!("unknown option {a}\n\n{HELP}")),
            _ => {
                let folder = PathBuf::from(arg);
                if !folder.is_dir() {
                    return Err(format!("not a folder: {}", folder.display()));
                }
                options.roots.push(folder);
            }
        }
    }
    let rules = match rules {
        None => Rules::built_in(),
        Some(path) => {
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("could not read {}: {e}", path.display()))?;
            Rules::parse(&text).map_err(|e| e.to_string())?
        }
    };
    let report = scan(&rules, &options, &Progress::default()).ok_or("cancelled")?;
    for total in report.totals() {
        println!("{:<22}{:>5}{:>12}", total.category.label(), total.found, size_label(total.bytes));
    }
    println!(
        "{} in total. {} folders and {} files in {:.1} s, {} folders could not be read.",
        size_label(report.bytes()),
        report.folders,
        report.files,
        report.took.as_secs_f32(),
        report.unreadable,
    );
    if let Some(path) = json {
        let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        std::fs::write(&path, text)
            .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
