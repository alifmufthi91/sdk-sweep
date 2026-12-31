//! Pages and dialogs around the cleaning: a space goal, the history and official uninstallers.
use std::path::PathBuf;

use glassloom::gpui::{
    AnyElement, App, Context, Div, ScrollHandle, SharedString, Window, div, prelude::*, px, relative, rgb,
};
use sweep_clean::{
    BIN, History, How, Installed, ONLY_BIN, Outcome, Past, Run, Uninstaller, can_restore, copy_refusal, history, local_time,
    notes, restore, restore_blocked, uninstall, uninstallers,
};
use sweep_scan::{Item, size_label};

use crate::browse::empty;
use crate::cleaning::{Screen, items};
use crate::projects::idle;
use crate::suggest::{Allowed, Pick, freed, suggest};
use crate::tube::Part;
use crate::ui::{
    self, Face, INK, Kind, LENS, LIGHT, MEDIUM, Press, Pressable, WARN, amount, button, dot, footer, glass, icon, line,
    mute, picker, press, raised, round_button, scroll_mark, scroller, sheet, short, tight, white,
};
use crate::{Fit, Sweep, data, store};

const GOALS: [u64; 4] = [5, 10, 20, 50];
const GB: u64 = 1024 * 1024 * 1024;

// Always boxed, and there is only ever one.
#[allow(clippy::large_enum_variant)]
pub enum Extra {
    /// A position in `GOALS` and what would reach it.
    Goal { goal: usize, picks: Vec<Pick> },
    /// The log and which of the shown cleanings is selected.
    History(Result<History, String>, usize),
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
    pub fn goal(&self) -> Option<usize> {
        match self {
            Self::Goal { goal, .. } => Some(*goal),
            _ => None,
        }
    }

    /// Whether something is running that the screen has to wait for.
    pub fn busy(&self) -> bool {
        matches!(self, Self::Uninstall(Removal { state: State::Running, .. }))
    }
}

impl Sweep {
    fn show(&mut self, extra: Extra, cx: &mut Context<Self>) {
        self.screen = Some(Screen::Extra(Box::new(extra)));
        self.unread = false;
        self.section = None;
        self.scrolls.page = Default::default();
        self.scrolls.second = Default::default();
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

    pub fn set_goal(&mut self, goal: usize, cx: &mut Context<Self>) {
        let (Some(limits), Some(report)) = (self.limits(), &self.report) else { return };
        let picks = suggest(report, &self.worked, &limits, Allowed::by(&self.settings), GOALS[goal] * GB);
        self.show(Extra::Goal { goal, picks }, cx);
    }

    pub fn show_history(&mut self, cx: &mut Context<Self>) {
        // Only one thing can be on screen, and a review would be lost.
        if matches!(self.screen, Some(Screen::Checking { .. } | Screen::Working { .. })) {
            return;
        }
        self.show(Extra::History(read_history(), 0), cx);
    }

    /// Only the buttons in the history call this. Keeps the same cleaning selected.
    fn restore(&mut self, pasts: &[Past], cx: &mut Context<Self>) {
        let (Some(limits), Some(folder)) = (self.limits(), store::folder()) else { return };
        let mut failed = None;
        for past in pasts {
            if let Err(e) = restore(past, &limits, &folder.join("history.jsonl")) {
                failed = Some(format!("Nothing was restored, because it can't be written to: {e}"));
                break;
            }
        }
        if let Some(Screen::Extra(extra)) = &mut self.screen
            && let Extra::History(read, _) = &mut **extra
        {
            *read = failed.map_or_else(read_history, Err);
        }
        let paths = pasts.iter().map(|p| p.path.clone()).collect();
        self.start_scan(Some(("what was restored".into(), paths)), cx);
        cx.notify();
    }

    pub fn ask_uninstall(&mut self, path: PathBuf, cx: &mut Context<Self>) {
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

    /// Chooses everything that can be cleaned in idle projects.
    pub fn choose_idle(&self, cx: &mut Context<Self>) -> Option<Press> {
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
                    .filter(|i| i.bytes >= self.settings.least())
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
        Some(button("choose-idle", Kind::Glass, label, press))
    }

    // Pages and dialogs

    pub fn extra_page(&self, extra: &Extra, fit: Fit, cx: &mut Context<Self>) -> Option<AnyElement> {
        match extra {
            Extra::Goal { goal, picks } => Some(self.goal_page(*goal, picks, fit, cx)),
            Extra::History(read, run) => Some(self.history_page(read, *run, fit, cx)),
            Extra::Uninstall(_) => None,
        }
    }

    pub fn extra_dialog(&self, extra: &Extra, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        match extra {
            Extra::Uninstall(removal) => Some(self.uninstall_dialog(removal, window, cx)),
            _ => None,
        }
    }

    fn goal_page(&self, goal: usize, picks: &[Pick], fit: Fit, cx: &mut Context<Self>) -> AnyElement {
        let Some(report) = &self.report else { return div().into_any_element() };
        let total = freed(report, picks);
        let able = report.freed_by(|i| i.inside.is_none() && self.can_choose(i));
        let wanted = GOALS[goal] * GB;
        let found: Vec<(&Pick, &Item)> = picks
            .iter()
            .filter_map(|p| Some((p, report.items.iter().find(|i| i.path == p.path)?)))
            .collect();
        let parts = found.iter().map(|(pick, item)| {
            Part::new(data::names(item).0, pick.freed, data::category_color(item.category))
        });
        let mark = (wanted < able).then(|| (wanted as f32 / able as f32, format!("{} GB", GOALS[goal])));
        let tube = self.task_tube("goal", fit).draw(parts.collect(), able, None, mark, None);
        let text = if picks.is_empty() {
            "Nothing suitable was found. Choose items yourself in Browse.".to_string()
        } else if total < wanted {
            format!(
                "Only {} can be suggested, {}. The rest needs your own choice.",
                size_label(total),
                items(picks.len())
            )
        } else {
            format!(
                "{}, about {}. Nothing is removed before you review it.",
                items(picks.len()),
                size_label(total)
            )
        };
        let rows = found.iter().map(|(pick, item)| {
            let (name, detail) = data::names(item);
            let name = if detail.is_empty() { name } else { format!("{name}, {detail}") };
            div()
                .h(px(56.))
                .flex()
                .items_center()
                .gap(px(16.))
                .border_b_1()
                .border_color(line())
                .child(
                    div()
                        .w(relative(0.42))
                        .flex_none()
                        .child(short(name).font_weight(MEDIUM))
                        .child(small(item.path.display().to_string())),
                )
                .child(short(pick.why).flex_1().text_size(px(13.)).text_color(mute()))
                .child(
                    div()
                        .w(px(150.))
                        .flex_none()
                        .text_size(px(13.))
                        .text_color(mute())
                        .child(self.outlook(item).0),
                )
                .child(div().w(px(76.)).flex_none().flex().justify_end().child(size_label(pick.freed)))
        });
        let view = cx.weak_entity();
        let at = self.motion.go("goal picker", 0, goal as f32, 0.42, LENS);
        let choices = GOALS.map(|n| format!("{n} GB"));
        let choose = {
            let view = view.clone();
            move |n: usize, _: &mut Window, cx: &mut App| drop(view.update(cx, |this, cx| this.set_goal(n, cx)))
        };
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
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                page_head(
                    Some(Box::new(self.closer(cx))),
                    "Free up space",
                    "What you will miss least comes first.".into(),
                    None,
                )
                .child(picker("goal", choices, goal, at, 78., choose)),
            )
            .child(div().mt(px(fit.pick(22., 14.))).child(tube))
            .child(
                sheet(Face::Sheet, 28.)
                    .flex_1()
                    .mt(px(fit.pick(26., 20.)))
                    .child(scroller(
                        "picks",
                        &self.scrolls.page,
                        div().px(px(24.)).py(px(4.)).children(rows).when(picks.is_empty(), |d| {
                            d.child(div().py(px(18.)).text_color(mute()).child(
                                "There is nothing to suggest. You decide what SDK Sweep may suggest under Settings, Cleaning.",
                            ))
                        }),
                    )),
            )
            .child(footer(
                text,
                vec![
                    button("cancel", Kind::Bare, "Cancel", self.closer(cx)),
                    button("review", Kind::Main, label, review)
                        .enabled(!picks.is_empty() && self.running.is_none()),
                ],
            ))
            .into_any_element()
    }

    fn history_page(
        &self,
        read: &Result<History, String>,
        selected: usize,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const COLORS: [u32; 3] = [0xbccadb, 0x7489a3, 0x97abc3];
        let page = div().flex_1().min_h_0().flex().flex_col();
        let back: Pressed = Box::new(self.closer(cx));
        let nothing = History::default();
        let history = read.as_ref().unwrap_or(&nothing);
        // Restoring shows where the item was cleaned, not as a cleaning of its own.
        let restoring = |r: &&Run| r.items.iter().all(|p| matches!(p.outcome, Some(Outcome::Restored { .. })));
        let runs: Vec<&Run> = history.runs.iter().filter(|r| !restoring(r)).collect();
        if runs.is_empty() {
            let (title, text): (String, _) = match read {
                Err(e) => (format!("The history can't be read: {e}"), "Cleaning still works."),
                Ok(_) => (
                    "No cleaning yet".into(),
                    EMPTY_HISTORY,
                ),
            };
            let action = button("choose-what", Kind::Main, "Choose what to clean", self.closer(cx));
            return page
                .child(page_head(Some(back), "History", String::new(), None))
                .child(div().mt(px(fit.pick(22., 14.))).child(self.task_tube("history", fit).empty()))
                .child(empty(title, text, action))
                .into_any_element();
        }
        let selected = selected.min(runs.len() - 1);
        let (deleted, binned) =
            runs.iter().map(|r| r.bytes()).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        let whole = |r: &Run| r.bytes().0 + r.bytes().1;
        let parts: Vec<Part> = runs
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, r)| whole(r) > 0)
            .map(|(n, r)| {
                let when = written(&local_time(r.started));
                // The list has the year and the time.
                let day = when.split(',').next().unwrap_or(&when);
                let day = day.rsplit_once(' ').map_or(day, |(day, _)| day);
                Part::new(day, whole(r), COLORS[n % COLORS.len()])
            })
            .collect();
        let scale = parts.iter().map(|p| p.bytes).sum();
        let tube = self.task_tube("history", fit);
        let tube = if parts.is_empty() { tube.empty() } else { tube.draw(parts, scale, None, None, None) };
        let mut note = format!("{} moved to the {BIN} so far", size_label(binned));
        if history.damaged > 0 {
            note += &format!(". Lines of the log that can't be read: {}", history.damaged);
        }
        let list = runs.iter().enumerate().map(|(n, run)| {
            let (gone, bin) = run.bytes();
            let view = cx.weak_entity();
            let on = n == selected;
            let first = if gone > 0 || bin == 0 {
                format!("{} deleted", size_label(gone))
            } else {
                format!("{} to the {BIN}", size_label(bin))
            };
            let second = (gone > 0 && bin > 0).then(|| format!("{} to the {BIN}", size_label(bin)));
            let look = |d: Pressable| {
                d.w_full()
                    .h(px(66.))
                    .flex_none()
                    .rounded(px(16.))
                    .px(px(14.))
                    .map(|d| if on { d.child(raised(16.)) } else { d.hover(|s| s.bg(white(0.06))) })
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(dot(rgb(COLORS[n % COLORS.len()])))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .child(short(written(&local_time(run.started))).text_size(px(15.)).font_weight(MEDIUM))
                            .child(short(items(run.items.len())).text_size(px(13.)).text_color(mute())),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .items_end()
                            .child(div().text_size(px(15.)).child(first))
                            .children(second.map(|s| div().text_size(px(13.)).text_color(mute()).child(s))),
                    )
            };
            press(("run", n), 16., look, move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(Screen::Extra(extra)) = &mut this.screen
                        && let Extra::History(_, selected) = &mut **extra
                    {
                        *selected = n;
                    }
                    this.scrolls.second = Default::default();
                    cx.notify();
                });
            })
        });
        let (left, right) = fit.columns();
        page.child(page_head(Some(back), "History", note, Some((size_label(deleted), "deleted so far".into()))))
            .child(div().mt(px(fit.pick(22., 14.))).child(tube))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mt(px(fit.pick(26., 20.)))
                    .flex()
                    .justify_between()
                    .child(
                        div()
                            .w(px(left))
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(scroller("runs", &self.scrolls.page, div().children(list))),
                    )
                    .child(self.run_panel(history, runs[selected], cx).w(px(right))),
            )
            .into_any_element()
    }

    /// One cleaning and what can be put back.
    fn run_panel(&self, history: &History, run: &Run, cx: &mut Context<Self>) -> Div {
        let limits = self.limits();
        let ready = self.running.is_none();
        let restorable: Vec<Past> = run
            .items
            .iter()
            .filter(|p| limits.as_ref().is_some_and(|l| can_restore(p, l)))
            .cloned()
            .collect();
        let restorer = |pasts: Vec<Past>, cx: &mut Context<Self>| {
            let view = cx.weak_entity();
            move |_: &mut Window, cx: &mut App| drop(view.update(cx, |this, cx| this.restore(&pasts, cx)))
        };
        let all = (restorable.len() > 1).then(|| {
            let label = format!("Restore {}", items(restorable.len()));
            button("restore-all", Kind::Quiet, label, restorer(restorable.clone(), cx)).enabled(ready)
        });
        let rows = run.items.iter().map(|past| {
            let (size, mut state, mut note) = tell(past.outcome.as_ref());
            let taken = limits.as_ref().and_then(|l| restore_blocked(past, l));
            let able = taken.is_some() || restorable.iter().any(|p| p.path == past.path);
            if matches!(past.outcome, Some(Outcome::Recycled { .. })) && !able && restored(history, run, past) {
                state = "Back in its place".into();
            }
            note = note.or(taken);
            let id = SharedString::from(format!("restore {}", past.path.display()));
            let back = able.then(|| {
                ui::sized_button(id, Kind::Quiet, "Restore", 36., 13., 14., restorer(vec![past.clone()], cx))
                    .enabled(ready)
            });
            div()
                .py(px(9.))
                .min_h(px(56.))
                .flex()
                .items_center()
                .gap(px(12.))
                .border_b_1()
                .border_color(line())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(short(past.name.clone()).font_weight(MEDIUM))
                        .child(small(past.path.display().to_string()))
                        .children(note.map(|n| {
                            div().text_size(px(13.)).line_height(px(18.)).text_color(rgb(WARN)).child(n)
                        })),
                )
                .child(div().w(px(130.)).flex_none().text_size(px(13.)).text_color(mute()).child(state))
                .child(div().w(px(76.)).flex_none().flex().justify_end().child(size))
                .child(div().w(px(82.)).flex_none().flex().justify_end().children(back))
        });
        let content = div().px(px(22.)).pt(px(2.)).pb(px(14.)).children(rows);
        sheet(Face::Sheet, 28.)
            .child(
                div()
                    .flex_none()
                    .min_h(px(76.))
                    .pl(px(22.))
                    .pr(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .border_b_1()
                    .border_color(line())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                short(written(&local_time(run.started)))
                                    .text_size(px(18.))
                                    .line_height(px(23.))
                                    .font_weight(MEDIUM),
                            )
                            .child(div().text_size(px(13.)).text_color(mute()).child(items(run.items.len()))),
                    )
                    .children(all),
            )
            .child(scroller("run-items", &self.scrolls.second, content))
    }

    fn uninstall_dialog(&self, removal: &Removal, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Removal { item, installed, options, stays, state } = removal;
        let many = item.name == "Chocolatey packages";
        let lead = |text: String| div().text_size(px(16.)).line_height(px(22.)).font_weight(MEDIUM).child(text);
        let quiet = |text: String| div().mt(px(6.)).text_color(mute()).child(text).into_any_element();
        let mut body: Vec<AnyElement> = Vec::new();
        let close = if matches!(state, State::Ended(_)) {
            button("cancel", Kind::Main, "Done", self.closer(cx))
        } else {
            button("cancel", Kind::Bare, if many { "Close" } else { "Cancel" }, self.closer(cx))
        };
        let mut buttons = vec![close.enabled(!matches!(state, State::Running))];
        match (state, options) {
            (State::Ended(result), _) => body.push(match result {
                Err(e) => lead(e.clone()).into_any_element(),
                Ok(Outcome::Uninstalled { bytes }) => {
                    lead(format!("Uninstalled. {} freed.", size_label(*bytes))).into_any_element()
                }
                Ok(Outcome::Skipped { why } | Outcome::Partly { why, .. }) => lead(why.clone()).into_any_element(),
                Ok(_) => lead("Finished.".into()).into_any_element(),
            }),
            (State::Running, _) => body.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(ui::spinner())
                    .child("Waiting for the uninstaller to finish…")
                    .into_any_element(),
            ),
            (State::Asking, Err(why)) => {
                body.push(lead(why.clone()).into_any_element());
                match stays {
                    // The same reason needn't be given twice.
                    Some(stays) if stays == why => {}
                    Some(stays) => body.push(quiet(format!("SDK Sweep can't remove it either: {stays}"))),
                    None => {
                        body.push(quiet(
                            "SDK Sweep can move the whole folder to the Recycle Bin. You can restore it from the history \
                             until you empty the bin."
                                .into(),
                        ));
                        let (view, item) = (cx.weak_entity(), item.clone());
                        buttons.push(button("copy", Kind::Main, "Review moving it…", move |_, cx| {
                            let _ = view.update(cx, |this, cx| this.start_copy_review(item.clone(), cx));
                        }));
                    }
                }
            }
            (State::Asking, Ok(list)) => {
                let single = list.len() == 1 && !many;
                for (n, option) in list.iter().enumerate() {
                    let view = cx.weak_entity();
                    let chosen = option.clone();
                    let start = move |_: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| this.start_uninstall(chosen.clone(), cx));
                    };
                    let (label, how) = match option.how() {
                        How::Silent => ("Uninstall now", "This starts at once and asks nothing further."),
                        How::Window => ("Open its uninstaller", "Its own window opens. Follow the steps there."),
                        How::Chocolatey { admin: true } => (
                            "Uninstall now",
                            "Windows asks for administrator rights, then this runs without further questions.",
                        ),
                        How::Chocolatey { admin: false } => {
                            ("Uninstall now", "This runs without further questions.")
                        }
                    };
                    let action = button(
                        format!("start-{n}"),
                        if single { Kind::Main } else { Kind::Quiet },
                        label,
                        start,
                    );
                    let action = if single {
                        buttons.push(action);
                        None
                    } else {
                        Some(action)
                    };
                    let command = div()
                        .mt(px(8.))
                        .px(px(14.))
                        .py(px(10.))
                        .rounded(px(14.))
                        .bg(ui::black(0.28))
                        .font_family("Geist Mono")
                        .text_size(px(12.5))
                        .child(ui::breakable(&option.command()));
                    body.push(
                        div()
                            .when(n > 0, |d| d.mt(px(14.)).pt(px(14.)).border_t_1().border_color(line()))
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(lead(option.name.clone()))
                                    .child(div().mt(px(2.)).text_color(mute()).child(how))
                                    .children(option.warnings.iter().map(|w| {
                                        div().mt(px(4.)).text_color(rgb(WARN)).child(w.clone())
                                    }))
                                    .children(option.also.clone().map(|a| {
                                        div().mt(px(4.)).text_size(px(13.)).text_color(mute()).child(a)
                                    }))
                                    .child(command),
                            )
                            .children(action)
                            .into_any_element(),
                    );
                }
                for note in notes(item, installed) {
                    body.push(
                        div().mt(px(12.)).text_size(px(13.)).text_color(mute()).child(note).into_any_element(),
                    );
                }
            }
        }
        let place = item.path.display().to_string();
        let content = Dialog {
            title: if many { "Apps from Chocolatey".into() } else { format!("Uninstall {}", item.name) },
            note: if item.version.is_empty() || many { place } else { format!("{}, {place}", item.version) },
            width: if many { 680. } else { 560. },
            body,
            buttons,
        };
        dialog(content, &self.scrolls.page, window).into_any_element()
    }
}

fn read_history() -> Result<History, String> {
    match store::folder() {
        Some(folder) => history(&folder.join("history.jsonl")).map_err(|e| e.to_string()),
        None => Err("there is no folder for it".into()),
    }
}

/// `2026-12-30 14:05` as `30 December 2026, 14:05`.
fn written(time: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
        "November", "December",
    ];
    let parts = || {
        let (date, clock) = time.split_once(' ')?;
        let mut date = date.split('-').map(|n| n.parse::<usize>().ok());
        let (year, month, day) = (date.next()??, date.next()??, date.next()??);
        Some(format!("{day} {} {year}, {clock}", MONTHS.get(month.checked_sub(1)?)?))
    };
    parts().unwrap_or_else(|| time.to_string())
}

const EMPTY_HISTORY: &str = if ONLY_BIN {
    "Each cleaning will be listed here. Items can be restored from this page until you empty the Trash."
} else {
    "Each cleaning will be listed here. Items that went to the Recycle Bin can be restored from this page until you \
     empty the bin."
};

/// Whether something that `run` moved to the bin was put back later.
fn restored(history: &History, run: &Run, past: &Past) -> bool {
    let later = history.runs.iter().take_while(|r| r.started > run.started);
    later
        .flat_map(|r| &r.items)
        .any(|p| p.path == past.path && matches!(p.outcome, Some(Outcome::Restored { .. })))
}

/// Size, result and note for an item in the history.
fn tell(outcome: Option<&Outcome>) -> (String, String, Option<String>) {
    let none = String::new;
    match outcome {
        None => (none(), "Cut off".into(), Some("SDK Sweep ended while it was working on this.".into())),
        Some(Outcome::Deleted { bytes }) => (size_label(*bytes), "Deleted for good".into(), None),
        Some(Outcome::Uninstalled { bytes }) => (size_label(*bytes), "Uninstalled".into(), None),
        Some(Outcome::Restored { bytes }) => (size_label(*bytes), "Restored".into(), None),
        Some(Outcome::Partly { bytes, why }) => {
            (size_label(*bytes), "Partly deleted".into(), Some(why.clone()))
        }
        Some(Outcome::Skipped { why }) => (none(), "Not cleaned".into(), Some(why.clone())),
        Some(Outcome::Recycled { bytes, place, .. }) => {
            let now = if place.exists() { sweep_clean::IN_BIN.into() } else { format!("No longer in the {BIN}") };
            (size_label(*bytes), now, None)
        }
    }
}

fn small(text: String) -> Div {
    short(text).text_size(px(12.5)).line_height(px(17.)).text_color(mute())
}

type Pressed = Box<dyn Fn(&mut Window, &mut App)>;

/// The top of a page: a way back, a title and a number.
pub fn page_head(back: Option<Pressed>, title: &str, note: String, right: Option<(String, String)>) -> Div {
    div()
        .relative()
        .flex_none()
        .mt(px(8.))
        .min_h(px(60.))
        .flex()
        .items_center()
        .gap(px(18.))
        .children(back.map(|back| {
            round_button("back", Kind::Glass, icon("back", 18., rgb(INK)), "Back", move |window, cx| back(window, cx))
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(tight(title, 34., LIGHT, -0.03))
                .when(!note.is_empty(), |d| d.child(short(note).mt(px(4.)).text_color(mute()))),
        )
        .children(right.map(|(size, text)| {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .items_end()
                .child(amount(&size, 46.))
                .child(div().mt(px(4.)).text_color(mute()).child(text))
        }))
}

/// Rows in two columns, read from top to bottom.
pub fn half_rows(mut rows: Vec<AnyElement>) -> Div {
    let second = rows.split_off(rows.len().div_ceil(2));
    let column = |rows: Vec<AnyElement>| div().flex_1().min_w_0().children(rows);
    div().flex().gap(px(44.)).child(column(rows)).child(column(second))
}

pub struct Dialog {
    pub title: String,
    pub note: String,
    pub width: f32,
    pub body: Vec<AnyElement>,
    pub buttons: Vec<Press>,
}

pub fn dialog(content: Dialog, handle: &ScrollHandle, window: &Window) -> Div {
    let Dialog { title, note, width, body, buttons } = content;
    let most = f32::from(window.viewport_size().height) - 44. - 48.;
    div()
        .relative()
        .w(px(width))
        .max_h(px(most))
        .flex()
        .flex_col()
        .child(glass(Face::Pop, 32.))
        .child(
            div()
                .relative()
                .flex_none()
                .px(px(28.))
                .pt(px(26.))
                .pb(px(18.))
                .child(
                    div().text_size(px(26.)).line_height(px(30.)).child(title),
                )
                .when(!note.is_empty(), |d| {
                    d.child(div().mt(px(6.)).text_color(mute()).child(ui::breakable(&note)))
                }),
        )
        .child(
            div()
                .relative()
                .min_h_0()
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(line())
                .child(
                    div()
                        .id("dialog-body")
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(handle)
                        .child(div().px(px(28.)).pt(px(18.)).pb(px(20.)).children(body)),
                )
                .child({
                    let handle = handle.clone();
                    scroll_mark(move || {
                        let view = f32::from(handle.bounds().size.height);
                        let more = f32::from(handle.max_offset().height);
                        (view, view + more, -f32::from(handle.offset().y))
                    })
                }),
        )
        .child(
            div()
                .relative()
                .flex_none()
                .px(px(14.))
                .pt(px(12.))
                .pb(px(14.))
                .flex()
                .justify_end()
                .gap(px(6.))
                .border_t_1()
                .border_color(line())
                .children(buttons),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_written_out() {
        assert_eq!(written("2026-12-03 09:05"), "3 December 2026, 09:05");
        assert_eq!(written("soon"), "soon");
    }
}
