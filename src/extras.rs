//! Screens around the cleaning: a space goal, the history and official uninstallers.
use std::ops::Range;
use std::path::PathBuf;

use glassloom::gpui::{
    AnyElement, App, Context, FontWeight, Hsla, Rgba, SharedString, Window, div, prelude::*, px, uniform_list,
};
use sweep_clean::{
    History, How, Installed, Outcome, Past, Uninstaller, can_restore, copy_refusal, history, local_time, notes, restore,
    uninstall, uninstallers,
};
use sweep_scan::{Item, size_label};

use crate::cleaning::{Screen, items};
use crate::data;
use crate::glass::Glass;
use crate::projects::idle;
use crate::suggest::{Pick, freed, suggest};
use crate::{MARGIN, SMALL, Sweep, TEXT, big, heading, map, rule, small, store};

const GOALS: [u64; 4] = [5, 10, 20, 50];
const GB: u64 = 1024 * 1024 * 1024;

// Always boxed, and there is only ever one.
#[allow(clippy::large_enum_variant)]
pub enum Extra {
    /// A position in `GOALS` and what would reach it.
    Goal { goal: usize, picks: Vec<Pick> },
    History(Result<History, String>),
    Uninstall(Removal),
}

pub struct Removal {
    item: Item,
    installed: Installed,
    options: Result<Vec<Uninstaller>, String>,
    /// Without an uninstaller: why it can't go to the Recycle Bin either, or `None` if it can.
    stays: Option<String>,
    state: State,
}

pub enum State {
    Asking,
    Running,
    Ended(Result<Outcome, String>),
}

impl Extra {
    /// Whether something is running that the screen has to wait for.
    pub fn busy(&self) -> bool {
        matches!(self, Self::Uninstall(Removal { state: State::Running, .. }))
    }
}

/// A line in the lists of these screens.
struct Line {
    title: String,
    path: String,
    note: String,
    size: String,
    result: String,
    strong: bool,
    /// Set if it can be put back from the Recycle Bin.
    restore: Option<Past>,
}

type Parts = (Vec<AnyElement>, Vec<AnyElement>);

impl Sweep {
    fn show(&mut self, extra: Extra, cx: &mut Context<Self>) {
        self.screen = Some(Screen::Extra(Box::new(extra)));
        self.hover = None;
        self.scroll_to_top();
        cx.notify();
    }

    fn removal(&mut self) -> Option<&mut Removal> {
        match &mut self.screen {
            Some(Screen::Extra(extra)) => match &mut **extra {
                Extra::Uninstall(removal) => Some(removal),
                _ => None,
            },
            _ => None,
        }
    }

    fn set_goal(&mut self, goal: usize, cx: &mut Context<Self>) {
        let (Some(limits), Some(report)) = (self.limits(), &self.report) else { return };
        let picks = suggest(report, &self.worked, &limits, GOALS[goal] * GB);
        self.show(Extra::Goal { goal, picks }, cx);
    }

    fn show_history(&mut self, cx: &mut Context<Self>) {
        let read = match store::folder() {
            Some(folder) => history(&folder.join("history.jsonl")).map_err(|e| e.to_string()),
            None => Err("there is no folder for it".into()),
        };
        self.show(Extra::History(read), cx);
    }

    /// Only the buttons in the history call this.
    fn restore(&mut self, past: &Past, cx: &mut Context<Self>) {
        let (Some(limits), Some(folder)) = (self.limits(), store::folder()) else { return };
        if let Err(e) = restore(past, &limits, &folder.join("history.jsonl")) {
            let text = format!("Nothing was restored, because it can't be written to: {e}");
            self.show(Extra::History(Err(text)), cx);
            return;
        }
        // Shows the result as the newest entry.
        self.show_history(cx);
        self.start_scan(Some(("what was restored".into(), vec![past.path.clone()])), cx);
    }

    fn ask_uninstall(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let item = self.report.iter().flat_map(|r| &r.items).find(|i| i.path == path).cloned();
        let (Some(item), Some(limits)) = (item, self.limits()) else { return };
        let items = self.report.as_ref().map_or(&[][..], |r| &r.items);
        let installed = Installed::read().protect(items, &limits.keeps);
        let options = uninstallers(&item, &installed, &limits);
        let stays = copy_refusal(&item, &installed, &limits);
        let removal = Removal { item, installed, options, stays, state: State::Asking };
        self.show(Extra::Uninstall(removal), cx);
    }

    /// Only the buttons on the Uninstall screen call this.
    fn start_uninstall(&mut self, chosen: Uninstaller, cx: &mut Context<Self>) {
        let (Some(limits), Some(folder)) = (self.limits(), store::folder()) else { return };
        let Some(Removal { item, installed, state, .. }) = self.removal() else { return };
        if !matches!(state, State::Asking) {
            return;
        }
        *state = State::Running;
        let (item, installed) = (item.clone(), installed.clone());
        let path = item.path.clone();
        let log = folder.join("history.jsonl");
        let everywhere = matches!(chosen.how(), How::Chocolatey { .. });
        self.in_background(
            move || uninstall(&item, &chosen, &installed, &limits, &log),
            move |this, result, cx| {
                let result = match result {
                    Some(Ok(outcome)) => Ok(outcome),
                    Some(Err(e)) => Err(format!("Nothing was started. The log can't be written: {e}")),
                    None => Err("It stopped because of an error.".into()),
                };
                if let Some(removal) = this.removal() {
                    removal.state = State::Ended(result);
                }
                // Chocolatey removes folders elsewhere, so only a full scan shows the result.
                let part = (!everywhere).then(|| ("what was uninstalled".into(), vec![path]));
                this.start_scan(part, cx);
            },
            cx,
        );
    }

    // Buttons in the side panel

    pub fn extra_buttons(&self, glass: Glass, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        let goal = {
            let view = view.clone();
            move |_: &mut Window, cx: &mut App| drop(view.update(cx, |this, cx| this.set_goal(2, cx)))
        };
        let settings = {
            let view = view.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.settings_open = true;
                    cx.notify();
                });
            }
        };
        let past = move |_: &mut Window, cx: &mut App| drop(view.update(cx, Self::show_history));
        let ready = self.report.is_some() && self.running.is_none() && self.keeps.is_ok();
        div()
            .flex()
            .justify_between()
            .mx(px(-8.))
            .child(glass.button("goal", "Free up space…", 128., 30., goal).disabled(!ready))
            .child(glass.button("history", "History", 72., 30., past))
            .child(glass.button("settings", "Settings", 78., 30., settings))
            .into_any_element()
    }

    /// Chooses everything that can be cleaned in idle projects.
    pub fn choose_idle(&self, glass: Glass, cx: &mut Context<Self>) -> Option<AnyElement> {
        let report = self.report.as_ref()?;
        let old = |g: &&data::Group| {
            g.folders.first().and_then(|f| self.worked.get(f)).is_some_and(|t| idle(*t))
        };
        let mut projects = 0;
        let mut paths = Vec::new();
        for group in self.groups.iter().filter(old) {
            let before = paths.len();
            let items = group.items.iter().map(|i| &report.items[*i]);
            paths.extend(
                items
                    .filter(|i| self.can_choose(i) && !self.chosen.contains(&i.path))
                    .map(|i| i.path.clone()),
            );
            projects += usize::from(paths.len() > before);
        }
        if projects == 0 {
            return None;
        }
        let label = format!("Choose from {projects} idle projects");
        let label = if projects == 1 { "Choose from 1 idle project".into() } else { label };
        let view = cx.weak_entity();
        let press = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.chosen.extend(paths.iter().cloned());
                cx.notify();
            });
        };
        let button = glass.button("choose-idle", label, 230., 28., press);
        Some(div().mx(px(-8.)).child(button).into_any_element())
    }

    pub fn uninstall_buttons(&self, item: &Item, glass: Glass, cx: &mut Context<Self>) -> AnyElement {
        let (view, path) = (cx.weak_entity(), item.path.clone());
        let ask = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.ask_uninstall(path.clone(), cx));
        };
        let (view, path) = (cx.weak_entity(), item.path.clone());
        let keep = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.keep(path.clone(), true, cx));
        };
        let busy = self.running.is_some();
        let many = item.name == "Chocolatey packages";
        let label = if many { "Show apps…" } else { "Uninstall…" };
        div()
            .flex()
            .justify_between()
            .mx(px(-8.))
            .child(glass.button("uninstall", label, 110., 30., ask).disabled(busy))
            .child(glass.button("keep", "Keep", 64., 30., keep))
            .into_any_element()
    }

    // Screens

    pub fn extra_screen(
        &self,
        extra: &Extra,
        glass: Glass,
        ink: Rgba,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Parts {
        let view = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| drop(view.update(cx, Self::close_cleaning));
        match extra {
            Extra::Goal { goal, picks } => self.goal_screen(*goal, picks, close, glass, ink, window, cx),
            Extra::History(read) => {
                let mut content = vec![big("History".into())];
                match read {
                    Err(e) => content.push(small(format!("The history can't be read: {e}"))),
                    Ok(h) => {
                        let (gone, bin) = h.runs.iter().map(|r| r.bytes()).fold((0, 0), |a, b| {
                            (a.0 + b.0, a.1 + b.1)
                        });
                        content.push(small(if h.runs.is_empty() {
                            "Nothing was cleaned yet.".into()
                        } else {
                            format!(
                                "{} deleted and {} moved to the Recycle Bin so far",
                                size_label(gone),
                                size_label(bin)
                            )
                        }));
                        if h.damaged > 0 {
                            content.push(small(format!("Lines of the log that can't be read: {}", h.damaged)));
                        }
                    }
                }
                content.push(rule(ink));
                let count = read.as_ref().map_or(0, |h| h.runs.iter().map(|r| r.items.len() + 1).sum());
                content.push(self.lines(count, ink, window, cx));
                (content, vec![glass.action("done", "Close", 100., close).into_any_element()])
            }
            Extra::Uninstall(removal) => {
                self.uninstall_screen(removal, close, glass, ink, cx)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn goal_screen(
        &self,
        goal: usize,
        picks: &[Pick],
        close: impl Fn(&mut Window, &mut App) + 'static,
        glass: Glass,
        ink: Rgba,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Parts {
        let total = self.report.as_ref().map_or(0, |r| freed(r, picks));
        let view = cx.weak_entity();
        let picker = glass.picker("goal", "Space to free", GOALS_TEXT, goal, {
            let view = view.clone();
            move |n, _, cx| drop(view.update(cx, |this, cx| this.set_goal(n, cx)))
        });
        let text = if picks.is_empty() {
            "Nothing suitable was found.".into()
        } else if total < GOALS[goal] * GB {
            format!("Only {} can be suggested. The rest needs your own choice.", size_label(total))
        } else {
            format!("These {} free about {}.", items(picks.len()), size_label(total))
        };
        let content = vec![
            big("Free up space".into()),
            div().py(px(6.)).child(picker).into_any_element(),
            div().child(text).into_any_element(),
            small("What you will miss least comes first. Nothing is removed before you review it."),
            rule(ink),
            self.lines(picks.len(), ink, window, cx),
        ];
        let paths: Vec<PathBuf> = picks.iter().map(|p| p.path.clone()).collect();
        let review = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.screen = None;
                this.chosen = paths.iter().cloned().collect();
                this.forget_missing();
                this.start_review(cx);
            });
        };
        let label = format!("Review {}…", items(picks.len()));
        let buttons = vec![
            glass.button("cancel", "Cancel", 100., 34., close).into_any_element(),
            glass.action("review", label, 180., review).disabled(picks.is_empty()).into_any_element(),
        ];
        (content, buttons)
    }

    #[allow(clippy::too_many_arguments)]
    fn uninstall_screen(
        &self,
        removal: &Removal,
        close: impl Fn(&mut Window, &mut App) + 'static,
        glass: Glass,
        ink: Rgba,
        cx: &mut Context<Self>,
    ) -> Parts {
        let Removal { item, installed, options, stays, state } = removal;
        let notes = notes(item, installed);
        let mut content = vec![
            big(if item.name == "Chocolatey packages" {
                "Apps from Chocolatey".into()
            } else {
                format!("Uninstall {}", item.name)
            }),
            small(format!("{}  {}", item.version, item.path.display()).trim().to_string()),
            rule(ink),
        ];
        match (state, options) {
            (State::Ended(result), _) => content.push(
                div()
                    .child(match result {
                        Err(e) => e.clone(),
                        Ok(Outcome::Uninstalled { bytes }) => {
                            format!("Uninstalled. {} freed.", size_label(*bytes))
                        }
                        Ok(Outcome::Skipped { why } | Outcome::Partly { why, .. }) => why.clone(),
                        Ok(_) => "Finished.".into(),
                    })
                    .into_any_element(),
            ),
            (State::Running, _) => content.push(
                div().child("Waiting for the uninstaller to finish…").into_any_element(),
            ),
            (State::Asking, Err(why)) => {
                content.push(div().child(why.clone()).into_any_element());
                match stays {
                    // The same reason needn't be given twice.
                    Some(stays) if stays == why => {}
                    Some(stays) => {
                        content.push(small(format!("Sweep can't remove it either: {stays}")));
                    }
                    None => {
                        content.push(small(
                            "Sweep can move the whole folder to the Recycle Bin. You can restore it from \
                             the history until you empty the bin.",
                        ));
                        let (view, item) = (cx.weak_entity(), item.clone());
                        let start = move |_: &mut Window, cx: &mut App| {
                            let _ = view.update(cx, |this, cx| this.start_copy_review(item.clone(), cx));
                        };
                        content.push(
                            div()
                                .flex()
                                .pt(px(8.))
                                .child(glass.action("copy", "Review moving it…", 170., start))
                                .into_any_element(),
                        );
                    }
                }
            }
            (State::Asking, Ok(list)) => {
                let mut options = Vec::new();
                for (n, option) in list.iter().enumerate() {
                    let view = cx.weak_entity();
                    let chosen = option.clone();
                    let start = move |_: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| this.start_uninstall(chosen.clone(), cx));
                    };
                    let (label, how) = match option.how() {
                        How::Silent => {
                            ("Uninstall now", "This starts at once and asks nothing further:")
                        }
                        How::Window => {
                            ("Open its uninstaller", "Its own window opens. Follow the steps there:")
                        }
                        How::Chocolatey { admin: true } => (
                            "Uninstall now",
                            "Windows asks for administrator rights, then this runs without further questions:",
                        ),
                        How::Chocolatey { admin: false } => {
                            ("Uninstall now", "This runs without further questions:")
                        }
                    };
                    options.push(heading(option.name.clone()));
                    options.extend(option.warnings.iter().map(|w| {
                        div().child(format!("Careful: {w}")).into_any_element()
                    }));
                    options.extend(option.also.clone().map(small));
                    options.push(small(how));
                    options.push(small(option.command()));
                    let id = SharedString::from(format!("start-{n}"));
                    options.push(
                        div()
                            .flex()
                            .pt(px(4.))
                            .pb(px(12.))
                            .child(glass.action(id, label, 170., start))
                            .into_any_element(),
                    );
                }
                options.extend(notes.iter().cloned().map(small));
                content.push(
                    div()
                        .id("options")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .children(options.into_iter().map(|o| div().flex_none().child(o)))
                        .into_any_element(),
                );
            }
        }
        if !matches!((state, options), (State::Asking, Ok(_))) {
            content.push(div().flex_1().into_any_element());
        }
        let label = if matches!(state, State::Ended(_)) { "Done" } else { "Cancel" };
        let running = matches!(state, State::Running);
        let button = glass.button("cancel", label, 100., 34., close).disabled(running);
        (content, vec![button.into_any_element()])
    }

    /// The text of a line in the open screen.
    fn line(&self, n: usize) -> Option<Line> {
        let Some(Screen::Extra(extra)) = &self.screen else { return None };
        match &**extra {
            Extra::Goal { picks, .. } => {
                let pick = picks.get(n)?;
                let item = self.report.as_ref()?.items.iter().find(|i| i.path == pick.path)?;
                let (title, detail) = data::names(item);
                Some(Line {
                    title: format!("{title}  {detail}"),
                    path: item.path.display().to_string(),
                    note: pick.why.into(),
                    size: size_label(pick.freed),
                    result: String::new(),
                    strong: false,
                    restore: None,
                })
            }
            Extra::History(Ok(history)) => {
                let mut left = n;
                for run in &history.runs {
                    if left == 0 {
                        let (gone, bin) = run.bytes();
                        let restored = |p: &Past| matches!(p.outcome, Some(Outcome::Restored { .. }));
                        let restored = run.items.iter().any(restored);
                        return Some(Line {
                            title: local_time(run.started),
                            path: items(run.items.len()),
                            note: String::new(),
                            size: if gone > 0 || (bin == 0 && !restored) {
                                format!("{} deleted", size_label(gone))
                            } else {
                                String::new()
                            },
                            result: if bin > 0 {
                                format!("{} to the Recycle Bin", size_label(bin))
                            } else {
                                String::new()
                            },
                            strong: true,
                            restore: None,
                        });
                    }
                    left -= 1;
                    if let Some(past) = run.items.get(left) {
                        let (size, result, note) = tell(past.outcome.as_ref());
                        return Some(Line {
                            title: past.name.clone(),
                            path: past.path.display().to_string(),
                            note,
                            size,
                            result,
                            strong: false,
                            restore: self
                                .limits()
                                .is_some_and(|l| can_restore(past, &l))
                                .then(|| past.clone()),
                        });
                    }
                    left -= run.items.len();
                }
                None
            }
            _ => None,
        }
    }

    fn lines(&self, count: usize, ink: Rgba, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        const SIDE: f32 = 260.;
        const INDENT: f32 = 18.;
        let room =
            f32::from(window.viewport_size().width) - 2. * MARGIN - 2. * 28. - SIDE - INDENT - 96.;
        let rows = uniform_list(
            "lines",
            count,
            cx.processor(move |this, range: Range<usize>, window, cx| {
                range
                    .filter_map(|n| Some((n, this.line(n)?)))
                    .map(|(n, line)| {
                        let short = |text, size| map::shorten(text, room, size, window);
                        let title = map::shorten(line.title, room * 0.93, TEXT, window);
                        let restore = line.restore.map(|past| {
                            let id = SharedString::from(format!("restore {n}"));
                            let view = cx.weak_entity();
                            let press = move |_: &mut Window, cx: &mut App| {
                                let _ = view.update(cx, |this, cx| this.restore(&past, cx));
                            };
                            let glass = Glass { strength: 0., solid: this.settings.solid };
                            glass
                                .button(id, "Restore", 76., 28., press)
                                .disabled(this.running.is_some())
                        });
                        div()
                            .h(px(66.))
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .border_b_1()
                            .border_color(Hsla::from(ink).opacity(if line.strong { 0.35 } else { 0.1 }))
                            .when(!line.strong && !line.result.is_empty(), |d| d.pl(px(INDENT)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                                    .child(small(short(line.path, 12.)))
                                    .children(
                                        (!line.note.is_empty()).then(|| small(short(line.note, 12.))),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(SIDE))
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .items_end()
                                    .child(line.size)
                                    .child(div().text_size(px(SMALL)).child(line.result)),
                            )
                            .children(restore)
                    })
                    .collect::<Vec<_>>()
            }),
        );
        rows.track_scroll(self.list.clone()).flex_1().min_h_0().into_any_element()
    }
}

const GOALS_TEXT: [&str; 4] = ["5 GB", "10 GB", "20 GB", "50 GB"];

/// Size, result and note for an item in the history.
fn tell(outcome: Option<&Outcome>) -> (String, String, String) {
    let none = String::new;
    match outcome {
        None => (none(), "Cut off".into(), "Sweep ended while it was working on this.".into()),
        Some(Outcome::Deleted { bytes }) => (size_label(*bytes), "Deleted".into(), none()),
        Some(Outcome::Uninstalled { bytes }) => (size_label(*bytes), "Uninstalled".into(), none()),
        Some(Outcome::Restored { bytes }) => (size_label(*bytes), "Restored".into(), none()),
        Some(Outcome::Partly { bytes, why }) => {
            (size_label(*bytes), "Partly deleted".into(), why.clone())
        }
        Some(Outcome::Skipped { why }) => (none(), "Not cleaned".into(), why.clone()),
        Some(Outcome::Recycled { bytes, place }) => {
            let now = if place.exists() {
                "In the Recycle Bin"
            } else {
                "No longer in the Recycle Bin"
            };
            (size_label(*bytes), now.into(), none())
        }
    }
}
