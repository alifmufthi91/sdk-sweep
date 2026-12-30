//! Shows how everything found on this PC would be cleaned. Changes nothing: it only
//! calls `review`, which can't remove anything.
use std::sync::atomic::AtomicBool;

use sweep_clean::{Limits, Method, review, status};
use sweep_scan::{Options, Progress, Rules, scan, size_label};

fn main() {
    let report = scan(&Rules::built_in(), &Options::default(), &Progress::default()).unwrap();
    let items: Vec<_> = report.items.into_iter().filter(|i| status(i).0.can_clean()).collect();
    let review = review(&items, &Limits::default(), &AtomicBool::new(false)).unwrap();
    for e in review.entries() {
        let how = match e.method() {
            Method::Command(tool) => tool.label.to_string(),
            Method::Blocked(why) => format!("STAYS: {why}"),
            other => format!("{other:?}"),
        };
        println!("{:>9}  {how}  |  {}  |  {}", size_label(e.bytes()), e.item().path.display(), e.warnings().join(", "));
    }
}
