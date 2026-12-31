//! New versions: looks for one once a day, and downloads and starts it when the user wants that.
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, SystemTime};

use glassloom::gpui::Context;
use sweep_update::{Release, Source, Version};

use crate::cleaning::Screen;
use crate::platform::{Os, Platform};
use crate::ui::{Kind, Press, sized_button};
use crate::{Sweep, ago, store};

/// The signed text of the last check. Its date is the time of that check.
const FILE: &str = "update.txt";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const RELEASES: &str = "https://github.com/alifmufthi91/sdk-sweep/releases/latest";

#[derive(Default)]
enum Step {
    #[default]
    Rest,
    Checking,
    /// Counts the bytes that are there.
    Downloading(Arc<AtomicU64>),
    /// Downloaded and checked, but something else has to end first.
    Ready(PathBuf),
}

pub struct Updates {
    source: Source,
    /// The newest version, if it is newer than this one.
    found: Option<Release>,
    checked: Option<SystemTime>,
    step: Step,
    problem: Option<String>,
}

fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("cargo checks the version")
}

fn newer(text: &str, source: &Source) -> Option<Release> {
    Release::read(text, &source.key).ok().filter(|r| r.version > current())
}

/// Debug builds can be pointed at another place with SWEEP_UPDATES, an address and a key.
fn source() -> Source {
    #[cfg(debug_assertions)]
    if let Ok(text) = std::env::var("SWEEP_UPDATES")
        && let Some((address, key)) = text.split_once(' ')
        && let Some(key) = sweep_update::unhex(key)
    {
        return Source { address: address.into(), key };
    }
    Source::official()
}

/// The folder this was installed in. Copies built from source are not replaced.
fn installed() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.to_path_buf();
    folder.join("uninstall.exe").is_file().then_some(folder)
}

impl Updates {
    pub fn load() -> Self {
        let (source, file) = (source(), store::folder().map(|f| f.join(FILE)));
        let text = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        Self {
            found: text.as_ref().and_then(|t| newer(t, &source)),
            checked: file.filter(|_| text.is_some()).and_then(|f| f.metadata().ok()?.modified().ok()),
            source,
            step: Step::Rest,
            problem: None,
        }
    }

    fn due(&self) -> bool {
        // A date in the future says nothing.
        matches!(self.step, Step::Rest) && !self.checked.is_some_and(|c| c.elapsed().is_ok_and(|age| age < DAY))
    }

    /// What is known about the newest version.
    pub fn status(&self) -> String {
        match (&self.step, &self.problem, &self.found, self.checked) {
            (Step::Checking, ..) => "Looking for a new version…".into(),
            (Step::Downloading(_), _, Some(new), _) => format!("Downloading version {}…", new.version),
            (Step::Ready(_), _, Some(new), _) => format!("Version {} is downloaded.", new.version),
            (_, Some(problem), ..) => problem.clone(),
            (_, _, Some(new), _) => format!("Version {} is available.", new.version),
            (_, _, None, Some(checked)) => format!("This is the newest version. Checked {}.", ago(checked)),
            (_, _, None, None) => "Not checked yet.".into(),
        }
    }

    pub fn resting(&self) -> bool {
        matches!(self.step, Step::Rest)
    }
}

impl Sweep {
    /// Looks for a new version now and then, for as long as the window is open.
    pub fn watch_updates(&self, cx: &mut Context<Self>) {
        if !Os::CAN_UPDATE {
            return;
        }
        cx.spawn(async move |this, cx| {
            let mut tidy = true;
            loop {
                let going = this.update(cx, |this, cx| {
                    // Broken settings may have said that it should not go online.
                    if this.settings.check_updates && this.settings_readable && this.updates.due() {
                        this.check_updates(false, cx);
                    }
                });
                if going.is_err() {
                    return;
                }
                if std::mem::take(&mut tidy) {
                    // The installer of an update may still be closing.
                    cx.background_executor().timer(Duration::from_secs(10)).await;
                    let _ = this.update(cx, |this, _| {
                        if !matches!(this.updates.step, Step::Downloading(_) | Step::Ready(_))
                            && let Some(folder) = store::folder()
                        {
                            sweep_update::tidy(&folder.join("update"));
                        }
                    });
                }
                cx.background_executor().timer(Duration::from_secs(60 * 60)).await;
            }
        })
        .detach();
    }

    /// Problems are only told if the user asked for the check.
    pub fn check_updates(&mut self, asked: bool, cx: &mut Context<Self>) {
        if !self.updates.resting() {
            return;
        }
        self.updates.step = Step::Checking;
        self.updates.problem = None;
        let source = self.updates.source.clone();
        self.in_background(
            move || sweep_update::latest(&source),
            move |this, result, _| {
                let updates = &mut this.updates;
                updates.step = Step::Rest;
                match result.unwrap_or_else(|| Err("The check stopped because of an error.".into())) {
                    Ok(text) => {
                        updates.found = newer(&text, &updates.source);
                        updates.checked = Some(SystemTime::now());
                        let saved = store::folder().map(|folder| {
                            std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(folder.join(FILE), text))
                        });
                        if let Some(Err(e)) = saved {
                            log::warn!("could not save the update check: {e}");
                        }
                    }
                    Err(e) if asked => updates.problem = Some(e),
                    Err(e) => log::warn!("no update check: {e}"),
                }
            },
            cx,
        );
    }

    /// Whether something runs that a restart would cut off.
    fn occupied(&self) -> bool {
        self.running.is_some()
            || match &self.screen {
                Some(Screen::Working { .. } | Screen::Checking { .. }) => true,
                Some(Screen::Extra(extra)) => extra.busy(),
                _ => false,
            }
    }

    pub fn update_now(&mut self, cx: &mut Context<Self>) {
        let Some(new) = self.updates.found.clone() else { return };
        match &self.updates.step {
            Step::Ready(file) => {
                let file = file.clone();
                self.install_update(&new, file, cx);
            }
            Step::Rest if installed().is_none() => cx.open_url(RELEASES),
            Step::Rest => {
                self.updates.problem = None;
                let Some(folder) = store::folder() else {
                    self.updates.problem = Some("There is no folder for the download.".into());
                    return;
                };
                let got = Arc::new(AtomicU64::new(0));
                self.updates.step = Step::Downloading(got.clone());
                let (source, wanted) = (self.updates.source.clone(), new.clone());
                self.in_background(
                    move || wanted.download(&source, &folder.join("update"), &got),
                    move |this, result, cx| {
                        this.updates.step = Step::Rest;
                        match result.unwrap_or_else(|| Err("The download stopped because of an error.".into())) {
                            // The user may have begun something else in the meantime.
                            Ok(file) if this.occupied() || this.screen.is_some() || !this.chosen.is_empty() => {
                                this.updates.step = Step::Ready(file);
                            }
                            Ok(file) => this.install_update(&new, file, cx),
                            Err(e) => {
                                this.updates.problem = Some(e);
                                // What is known may be out of date, so it isn't kept for a whole day.
                                this.updates.checked = None;
                            }
                        }
                    },
                    cx,
                );
            }
            Step::Checking | Step::Downloading(_) => {}
        }
        cx.notify();
    }

    fn install_update(&mut self, new: &Release, file: PathBuf, cx: &mut Context<Self>) {
        if self.occupied() {
            return;
        }
        let result = installed().ok_or("SDK Sweep is not where it was installed.".to_string());
        match result.and_then(|folder| new.install(&file, &folder)) {
            Ok(()) => cx.quit(),
            Err(e) => {
                self.updates.step = Step::Rest;
                self.updates.problem = Some(e);
            }
        }
    }

    /// For the title bar and the settings. `None` if there is no new version.
    pub fn update_button(&self, id: &'static str, height: f32, cx: &mut Context<Self>) -> Option<Press> {
        let updates = &self.updates;
        let new = updates.found.as_ref()?;
        let failed = updates.problem.is_some();
        let (label, tip) = match &updates.step {
            Step::Downloading(got) => {
                let share = (new.share(got.load(Relaxed)) * 100.) as u32;
                (format!("Downloading {share}%"), "SDK Sweep restarts when it is done")
            }
            Step::Ready(_) if self.occupied() => ("Restart to update".into(), "This has to finish first"),
            Step::Ready(_) => ("Restart to update".into(), "Your settings and history stay"),
            _ if failed => ("Try the update again".into(), "The update did not work"),
            _ if installed().is_some() => (format!("Update to {}", new.version), "Downloads it and restarts SDK Sweep"),
            _ => (format!("Get version {}", new.version), "Opens the download page"),
        };
        let view = cx.weak_entity();
        let able = match updates.step {
            Step::Rest => true,
            Step::Ready(_) => !self.occupied(),
            Step::Checking | Step::Downloading(_) => false,
        };
        let (text, side) = if height < 40. { (13., 14.) } else { (14., 20.) };
        let press = sized_button(id, Kind::Quiet, label, height, text, side, move |_, cx| {
            drop(view.update(cx, Self::update_now));
        });
        let tip = if failed { updates.problem.clone().unwrap_or_default() } else { tip.into() };
        Some(press.enabled(able).tip(tip))
    }
}
