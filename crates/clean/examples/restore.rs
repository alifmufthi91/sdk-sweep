//! Puts one cleaned folder back from the Recycle Bin: `restore <folder>`. Uses Sweep's own
//! history and checks, and logs it there, like the button in the window.
use std::path::Path;

use sweep_clean::{Limits, can_restore, history, restore};

fn main() {
    let folder = std::env::args().nth(1).expect("which folder?");
    let log = format!(r"{}\Sweep\history.jsonl", std::env::var("LOCALAPPDATA").unwrap());
    let runs = history(log.as_ref()).unwrap().runs;
    let limits = Limits { only: vec![folder.clone().into()], ..Default::default() };
    let past = runs.iter().flat_map(|r| &r.items).filter(|i| i.path == Path::new(&folder));
    match past.into_iter().find(|i| can_restore(i, &limits)) {
        None => println!("nothing to restore for {folder}"),
        Some(item) => println!("{:?}", restore(item, &limits, log.as_ref()).unwrap()),
    }
}
