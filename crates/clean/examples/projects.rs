//! Shows what deleting each folder in a folder of projects would lose: `projects <folder>`.
//! Changes nothing: it only calls `review_project`, which can't remove anything.
use std::sync::atomic::AtomicBool;

use sweep_clean::{Limits, Method, review_project};
use sweep_scan::size_label;

fn main() {
    let folder = std::env::args().nth(1).expect("which folder?");
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let review = review_project(&entry.path(), &Limits::default(), &AtomicBool::new(false));
        let review = review.unwrap();
        let e = &review.entries()[0];
        let name = entry.file_name().to_string_lossy().into_owned();
        match e.method() {
            Method::Blocked(why) => println!("{name}  STAYS: {why}"),
            _ if e.losses().is_empty() => println!("{name}  {}  all saved", size_label(e.bytes())),
            _ => {
                println!("{name}  {}", size_label(e.bytes()));
                e.losses().iter().for_each(|l| println!("    - {l}"));
            }
        }
    }
}
