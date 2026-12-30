//! Lists which items in Sweep's history could be restored now. Changes nothing.
use sweep_clean::{Limits, Outcome, can_restore, history};

fn main() {
    let folder = std::env::var("LOCALAPPDATA").unwrap();
    let history = history(format!(r"{folder}\Sweep\history.jsonl").as_ref()).unwrap();
    for item in history.runs.iter().flat_map(|r| &r.items) {
        if matches!(item.outcome, Some(Outcome::Recycled { .. })) {
            let yes = can_restore(item, &Limits::default());
            println!("{}  {}", if yes { "yes" } else { "no " }, item.path.display());
        }
    }
}
