//! Lists which official uninstaller belongs to each SDK found on this PC, and which
//! folders share files with others. Starts and changes nothing.
use sweep_clean::{copy_refusal, Installed, Limits, Status, notes, status, uninstallers};
use sweep_scan::{Options, Progress, Rules, scan, size_label};

fn main() {
    let report = scan(&Rules::built_in(), &Options::default(), &Progress::default()).unwrap();
    println!("scanned in {:.1} s", report.took.as_secs_f32());
    for i in report.items.iter().filter(|i| i.freed + (1 << 20) < i.bytes) {
        println!("shares files: {} of {}  {}", size_label(i.freed), size_label(i.bytes), i.path.display());
    }
    for s in &report.shared {
        println!("{} only freed together: {:?}", size_label(s.bytes), s.folders);
    }
    let installed = Installed::read();
    for item in report.items.iter().filter(|i| status(i).0 == Status::Uninstall) {
        println!("\n{} {} ({})", item.name, item.version, item.path.display());
        for note in notes(item, &installed) {
            println!("   . {note}");
        }
        match uninstallers(item, &installed, &Limits::default()) {
            Err(why) => {
                println!("   - {why}");
                match copy_refusal(item, &installed, &Limits::default()) {
                    None => println!("   = can go to the Recycle Bin"),
                    Some(why) => println!("   = stays: {why}"),
                }
            }
            Ok(list) => {
                for u in list {
                    println!("   > {}: {} {:?}", u.name, u.command(), u.warnings);
                }
            }
        }
    }
}
