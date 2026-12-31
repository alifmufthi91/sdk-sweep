//! Choosing items, the Review screen and the progress of a cleaning.
//! The rules themselves are in `sweep-clean`. This only shows and asks.
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{TryRecvError, channel};
use std::time::Duration;

use glassloom::gpui::{
    AnyElement, App, Context, Div, Rgba, SharedString, Window, div, prelude::*, px, rgb,
};
use sweep_clean::{
    BIN, BIN_SHORT, CAN_CLEAN, Entry, Limits, Method, ONLY_BIN, Outcome, Outcomes, Progress, Review, Status, clean,
    review, review_copy, review_project, status,
};
use sweep_scan::{Category, Item, size_label};

use crate::extras::{Dialog, Extra, dialog, half_rows, page_head};
use crate::tube::{Part, Tube};
use crate::ui::{
    self, AMBER, FOR_GOOD, Face, INK, Kind, MEDIUM, MUTE, Press, TO_BIN, WARN, badge, button, footer, glass, line,
    mute, scroller, sheet, short, stage, white,
};
use crate::{Fit, Sweep, data, store};

/// A warning that is nothing to worry about.
const RECENT: &str = "Changed in the last 24 hours";

/// What is shown instead of or on top of Browse.
pub enum Screen {
    Checking { cancel: Arc<AtomicBool>, count: usize },
    /// `large` allows deleting for good what doesn't fit in the Recycle Bin.
    Ready { review: Review, large: bool },
    Working { review: Review, large: bool, progress: Arc<Progress> },
    Done { review: Review, large: bool, outcomes: Outcomes, problem: Option<String> },
    /// Everything that isn't part of a cleaning.
    Extra(Box<Extra>),
}

/// What will happen to an entry, in the order the screen lists them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    ForGood,
    Bin,
    Stays,
}

fn fate(entry: &Entry, large: bool) -> Fate {
    match entry.method() {
        Method::Command(_) | Method::Delete => Fate::ForGood,
        Method::TooBig if large => Fate::ForGood,
        Method::Recycle => Fate::Bin,
        Method::TooBig | Method::Blocked(_) => Fate::Stays,
    }
}

pub fn items(count: usize) -> String {
    format!("{count} {}", if count == 1 { "item" } else { "items" })
}

fn sum(review: &Review, keep: impl Fn(&Entry) -> bool) -> (usize, u64) {
    let count = review.entries().iter().filter(|e| keep(e)).count();
    (count, review.freed_by(keep))
}

impl Sweep {
    pub fn can_choose(&self, item: &Item) -> bool {
        CAN_CLEAN && self.keeps.as_ref().is_ok_and(|k| data::status(item, k).0.can_clean())
    }

    pub fn choose(&mut self, path: PathBuf, chosen: bool, cx: &mut Context<Self>) {
        if chosen {
            self.chosen.insert(path);
        } else {
            self.chosen.remove(&path);
        }
        self.forget_missing();
        cx.notify();
    }

    /// Drops choices that are gone or may not be cleaned any more.
    pub fn forget_missing(&mut self) {
        let mut chosen = std::mem::take(&mut self.chosen);
        let items = self.report.iter().flat_map(|r| &r.items);
        let valid: Vec<&Item> = items.filter(|i| self.can_choose(i)).collect();
        chosen.retain(|path| valid.iter().any(|i| i.path == *path));
        self.chosen = chosen;
    }

    fn chosen_items(&self) -> Vec<Item> {
        let items = self.report.iter().flat_map(|r| &r.items);
        items.filter(|i| self.chosen.contains(&i.path)).cloned().collect()
    }

    pub fn keep(&mut self, path: PathBuf, keep: bool, cx: &mut Context<Self>) {
        if let Ok(keeps) = &mut self.keeps
            && let Err(e) = keeps.set(&path, keep)
        {
            self.problem = Some(format!("Keep could not be saved: {e}"));
        }
        self.forget_missing();
        let selected = self.selected.clone();
        self.regroup();
        // In the cleanup view the item moves to another group. Follow it there.
        if self.selected.is_none()
            && let (Some(path), Some(report)) = (selected, &self.report)
        {
            let holds = |g: &&data::Group| g.items.iter().any(|i| report.items[*i].path == path);
            if let Some(group) = self.groups.iter().find(holds) {
                self.current.insert(self.grouping, group.key.clone());
                self.selected = Some(path);
            }
        }
        cx.notify();
    }

    /// What cleaning an item will do, as far as that shows before the review.
    pub fn outlook(&self, item: &Item) -> (&'static str, bool) {
        let to_bin = ONLY_BIN || self.settings.caches_to_bin && item.category == Category::PackageCache;
        let good = status(item).0 == Status::Safe && !to_bin;
        (if good { "Deleted for good" } else { sweep_clean::TO_BIN }, good)
    }

    pub fn limits(&self) -> Option<Limits> {
        Some(Limits {
            keeps: self.keeps.as_ref().ok()?.clone(),
            only: self.only.clone(),
            skip: self.settings.skip.clone(),
            holds_projects: self.settings.projects.clone(),
            caches_to_bin: self.settings.caches_to_bin,
        })
    }

    pub fn start_review(&mut self, cx: &mut Context<Self>) {
        let chosen = self.chosen_items();
        let count = chosen.len();
        self.check(count, move |limits, cancel| review(&chosen, limits, cancel), cx);
    }

    /// Reviews moving one SDK without an uninstaller to the Recycle Bin.
    pub fn start_copy_review(&mut self, item: Item, cx: &mut Context<Self>) {
        self.screen = None;
        let check = move |limits: &Limits, cancel: &AtomicBool| {
            review_copy(&item, limits, cancel)
        };
        self.check(1, check, cx);
    }

    /// Reviews moving a whole project to the Recycle Bin.
    pub fn start_project_review(&mut self, project: PathBuf, cx: &mut Context<Self>) {
        self.screen = None;
        let check =
            move |limits: &Limits, cancel: &AtomicBool| review_project(&project, limits, cancel);
        self.check(1, check, cx);
    }

    /// The button that starts it, below a project or something that belongs to one.
    pub fn project_button(&self, project: PathBuf, cx: &mut Context<Self>) -> Press {
        let view = cx.weak_entity();
        let start = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.start_project_review(project.clone(), cx));
        };
        button("delete-project", Kind::Quiet, "Delete whole project…", start)
            .enabled(self.running.is_none() && self.keeps.is_ok())
    }

    /// Checks things again that couldn't be cleaned. Like everything else, they are only
    /// cleaned after another look at the Review.
    fn retry(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let Some(Screen::Done { review: done, .. }) = &self.screen else { return };
        let entries = done.entries().iter().filter(|e| paths.contains(&e.item().path));
        let entries: Vec<(Item, bool)> = entries.map(|e| (e.item().clone(), e.whole_project())).collect();
        let Some((first, project)) = entries.first().cloned() else { return };
        self.screen = None;
        if project {
            self.start_project_review(first.path, cx);
        } else if status(&first).0 == Status::Uninstall {
            self.start_copy_review(first, cx);
        } else {
            let items: Vec<Item> = entries.into_iter().map(|e| e.0).collect();
            let count = items.len();
            self.check(count, move |limits, cancel| review(&items, limits, cancel), cx);
        }
    }

    /// Runs a review and shows it.
    fn check(
        &mut self,
        count: usize,
        review: impl FnOnce(&Limits, &AtomicBool) -> Option<Review> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(limits) = self.limits() else { return };
        if count == 0 || self.running.is_some() || self.screen.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.screen = Some(Screen::Checking { cancel: cancel.clone(), count });
        self.scroll_pages_to_top();
        self.in_background(
            move || review(&limits, &cancel),
            |this, result, _| {
                this.screen = match result {
                    Some(Some(review)) => Some(Screen::Ready { review, large: false }),
                    // Cancelled.
                    Some(None) => None,
                    None => {
                        this.problem = Some("The check stopped because of an error.".into());
                        None
                    }
                };
            },
            cx,
        );
    }

    /// Only the button on the Review screen calls this.
    fn start_cleaning(&mut self, cx: &mut Context<Self>) {
        let (Some(limits), Some(folder)) = (self.limits(), store::folder()) else { return };
        let Some(Screen::Ready { review, large }) = self.screen.take() else { return };
        let progress = Arc::new(Progress::default());
        self.screen = Some(Screen::Working {
            review: review.clone(),
            large,
            progress: progress.clone(),
        });
        self.scroll_pages_to_top();
        let shown = review.clone();
        let watched = progress.clone();
        self.in_background(
            move || clean(review, &limits, large, &folder.join("history.jsonl"), &progress),
            move |this, result, cx| {
                if this.closing {
                    cx.quit();
                    return;
                }
                let problem = match &result {
                    Some(Ok(_)) => None,
                    Some(Err(e)) => Some(format!("Nothing was cleaned. The log can't be written: {e}")),
                    None => Some("The cleaning stopped because of an error.".into()),
                };
                let folders: Vec<PathBuf> =
                    shown.entries().iter().map(|e| e.item().path.clone()).collect();
                let outcomes = watched.done();
                this.screen = Some(Screen::Done { review: shown, large, outcomes, problem });
                this.scroll_pages_to_top();
                this.chosen.retain(|path| !folders.contains(path));
                this.start_scan(Some(("what was cleaned".into(), folders)), cx);
            },
            cx,
        );
    }

    /// Runs `work` on its own thread and `then` here. `then` gets `None` if it crashed.
    pub fn in_background<T: Send + 'static>(
        &mut self,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Self, Option<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (send, receive) = channel();
        let work = move || drop(send.send(work()));
        // If this fails, `send` is dropped and the loop below reports it.
        let _ = std::thread::Builder::new().name("clean".into()).spawn(work);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let result = match receive.try_recv() {
                    Err(TryRecvError::Empty) => {
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                        continue;
                    }
                    Ok(result) => Some(result),
                    Err(TryRecvError::Disconnected) => None,
                };
                let _ = this.update(cx, |this, cx| {
                    then(this, result, cx);
                    cx.notify();
                });
                return;
            }
        })
        .detach();
        cx.notify();
    }

    /// Closes the screen, unless something is being removed right now.
    pub fn close_cleaning(&mut self, cx: &mut Context<Self>) {
        match &self.screen {
            Some(Screen::Checking { cancel, .. }) => cancel.store(true, Relaxed),
            Some(Screen::Working { .. }) | None => {}
            Some(Screen::Extra(extra)) if extra.busy() => {}
            Some(Screen::Ready { .. } | Screen::Done { .. } | Screen::Extra(_)) => {
                self.screen = None;
                self.scroll_pages_to_top();
            }
        }
        cx.notify();
    }

    fn scroll_pages_to_top(&mut self) {
        self.scrolls.page = Default::default();
        self.scrolls.second = Default::default();
        self.scrolls.third = Default::default();
    }

    // Drawing

    /// The bar over the panel that says what is chosen.
    pub fn chosen_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let chosen = self.chosen_items();
        if chosen.is_empty() {
            return None;
        }
        let report = self.report.as_ref();
        let bytes = report.map_or(0, |r| r.freed_by(|i| self.chosen.contains(&i.path)));
        let view = cx.weak_entity();
        let review = {
            let view = view.clone();
            move |_: &mut Window, cx: &mut App| drop(view.update(cx, Self::start_review))
        };
        let clear = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.chosen.clear();
                cx.notify();
            });
        };
        let ready = self.running.is_none();
        let text = format!("{} chosen, frees {}", items(chosen.len()), size_label(bytes));
        Some(
            div()
                .absolute()
                .left(px(12.))
                .right(px(12.))
                .bottom(px(12.))
                .h(px(60.))
                .occlude()
                .child(glass(Face::Chosen, 30.))
                .child(
                    div()
                        .relative()
                        .size_full()
                        .pl(px(22.))
                        .pr(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(short(text).flex_1().font_weight(MEDIUM))
                        .child(button("clear", Kind::Bare, "Clear", clear))
                        .child(button("review", Kind::Main, "Review…", review).enabled(ready)),
                ),
        )
    }

    /// Pages that replace Browse.
    pub fn cleaning_page(&self, fit: Fit, cx: &mut Context<Self>) -> Option<AnyElement> {
        match self.screen.as_ref()? {
            Screen::Extra(extra) => self.extra_page(extra, fit, cx),
            Screen::Checking { .. } => None,
            Screen::Ready { review, .. } if is_project(review) => None,
            Screen::Ready { review, large } => Some(self.review_page(review, *large, fit, cx)),
            Screen::Working { review, large, progress } => {
                Some(self.working_page(review, *large, progress, fit, cx))
            }
            Screen::Done { review, large, outcomes, problem } => {
                Some(self.result_page(review, *large, outcomes, problem.as_deref(), fit, cx))
            }
        }
    }

    /// Dialogs on top of Browse.
    pub fn cleaning_dialog(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        match self.screen.as_ref()? {
            Screen::Extra(extra) => self.extra_dialog(extra, window, cx),
            Screen::Checking { count, cancel } => {
                let stopping = cancel.load(Relaxed);
                let text = format!(
                    "Looking at {} again to see what can be cleaned. Nothing is changed yet.",
                    items(*count)
                );
                let close = self.closer(cx);
                let body = div().flex().items_center().gap(px(14.)).child(ui::spinner());
                let content = Dialog {
                    title: "Checking…".into(),
                    note: String::new(),
                    width: 560.,
                    body: vec![body.child(div().flex_1().min_w_0().child(text)).into_any_element()],
                    buttons: vec![button("cancel", Kind::Bare, "Cancel", close).enabled(!stopping)],
                };
                Some(dialog(content, &self.scrolls.page, window).into_any_element())
            }
            Screen::Ready { review, .. } if is_project(review) => Some(self.project_dialog(review, window, cx)),
            _ => None,
        }
    }

    pub fn closer(&self, cx: &mut Context<Self>) -> impl Fn(&mut Window, &mut App) + 'static {
        let view = cx.weak_entity();
        move |_, cx| drop(view.update(cx, Self::close_cleaning))
    }

    fn cleaner(&self, cx: &mut Context<Self>) -> impl Fn(&mut Window, &mut App) + 'static {
        let view = cx.weak_entity();
        move |_, cx| drop(view.update(cx, Self::start_cleaning))
    }

    pub fn task_tube(&self, id: &'static str, fit: Fit) -> Tube<'_> {
        Tube {
            id,
            motion: &self.motion,
            width: fit.width,
            height: fit.pick(92., 68.),
            ends: 22.,
            compact: fit.compact,
        }
    }

    fn project_dialog(&self, review: &Review, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        const MOST: usize = 8;
        let Some(entry) = review.entries().first() else { return div().into_any_element() };
        let (name, _) = data::names(entry.item());
        let size = size_label(entry.bytes());
        let mut body = Vec::new();
        if let Method::Blocked(why) = entry.method() {
            body.push(div().text_size(px(16.)).font_weight(MEDIUM).child("It stays").into_any_element());
            body.push(div().mt(px(6.)).text_color(mute()).child(why.clone()).into_any_element());
        } else {
            let text = div()
                .flex_1()
                .min_w_0()
                .child(short(format!("{name}, {size}")).text_size(px(16.)).line_height(px(22.)).font_weight(MEDIUM))
                .child(div().text_color(mute()).child(format!("{}. Empty it to get the space back.", sweep_clean::TO_BIN)));
            body.push(
                div().flex().items_center().gap(px(14.)).child(badge("bin", TO_BIN)).child(text).into_any_element(),
            );
            for warning in entry.warnings() {
                let color = rgb(if warning == RECENT { MUTE } else { WARN });
                body.push(div().mt(px(10.)).text_color(color).child(warning.clone()).into_any_element());
            }
            let losses = entry.losses();
            if losses.is_empty() {
                let text = "Everything in it is committed and pushed, as far as Git knows.";
                body.push(div().mt(px(14.)).text_color(mute()).child(text).into_any_element());
            } else {
                let more = losses.len().saturating_sub(MOST);
                let lines = losses.iter().take(MOST).cloned();
                let lines = lines.chain((more > 0).then(|| format!("And {more} more")));
                let lines = lines.map(|loss| {
                    div().flex().gap(px(10.)).child("•").child(div().flex_1().min_w_0().child(loss))
                });
                let view = cx.weak_entity();
                let accepted = review.losses_accepted();
                let change = move |_: &mut Window, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| {
                        if let Some(Screen::Ready { review, .. }) = &mut this.screen {
                            review.accept_losses(!accepted);
                        }
                        cx.notify();
                    });
                };
                body.push(
                    div()
                        .relative()
                        .mt(px(18.))
                        .px(px(18.))
                        .pt(px(16.))
                        .pb(px(8.))
                        .rounded(px(20.))
                        .bg(glassloom::gpui::rgba(0xffc44f1a))
                        .child(ui::ring(20., glassloom::gpui::rgba(0xffc44f66).into()))
                        .child(
                            div()
                                .font_weight(MEDIUM)
                                .text_color(rgb(WARN))
                                .child(format!("Exists nowhere else, once the {BIN} is emptied")),
                        )
                        .child(div().mt(px(8.)).mb(px(6.)).flex().flex_col().gap(px(2.)).children(lines))
                        .child(labeled_tick("losses", accepted, "I don't need this work any more", change))
                        .into_any_element(),
                );
            }
        }
        let clean = button("clean", Kind::Main, format!("Delete project, {size}"), self.cleaner(cx));
        let content = Dialog {
            title: "Delete the whole project?".into(),
            note: entry.item().path.display().to_string(),
            width: 560.,
            body,
            buttons: vec![
                button("cancel", Kind::Bare, "Cancel", self.closer(cx)),
                clean.enabled(!entry.blocked() && !review.needs_acceptance()),
            ],
        };
        dialog(content, &self.scrolls.page, window).into_any_element()
    }

    fn review_page(&self, review: &Review, large: bool, fit: Fit, cx: &mut Context<Self>) -> AnyElement {
        let of = |f| sum(review, move |e| fate(e, large) == f);
        let (good, mut bin, stay) = (of(Fate::ForGood), of(Fate::Bin), of(Fate::Stays));
        // Files shared between both only come back once the bin is emptied as well.
        let all = sum(review, |e| fate(e, large) != Fate::Stays);
        bin.1 = all.1 - good.1;
        let mut parts = Vec::new();
        if good.0 > 0 {
            parts.push(Part::new("Deleted for good", good.1, FOR_GOOD));
        }
        if bin.0 > 0 {
            parts.push(Part::new(sweep_clean::TO_BIN, bin.1, TO_BIN));
        }
        let tube = self.task_tube("review", fit);
        let tube = if parts.is_empty() { tube.empty() } else { tube.draw(parts, all.1, None, None, None) };
        let panel = |f: Fate, cx: &mut Context<Self>| {
            let (sign, color, title, note, sums, handle) = match f {
                Fate::ForGood => ("cross", FOR_GOOD, "Deleted for good", "cannot be restored", good, &self.scrolls.page),
                Fate::Bin => ("bin", TO_BIN, sweep_clean::TO_BIN, "can be restored", bin, &self.scrolls.second),
                Fate::Stays => ("careful", AMBER, "Stays", "can't be cleaned now", stay, &self.scrolls.third),
            };
            let rows: Vec<AnyElement> = review
                .entries()
                .iter()
                .filter(|e| fate(e, large) == f)
                .map(|e| self.review_row(e, cx).into_any_element())
                .collect();
            let size = if f == Fate::Stays { String::new() } else { size_label(sums.1) };
            (!rows.is_empty()).then(|| {
                let id = title;
                let content = div().pl(px(22.)).pr(px(10.)).children(rows);
                outcome_panel(sign, color, title, format!("{}, {note}", items(sums.0)), size)
                    .flex_grow()
                    .flex_basis(px(if f == Fate::ForGood { 620. } else { 440. }))
                    .child(scroller(id, handle, content))
            })
        };
        let panels = [panel(Fate::ForGood, cx), panel(Fate::Bin, cx), panel(Fate::Stays, cx)];
        let left_out = review.entries().is_empty();
        let big = sum(review, |e| matches!(e.method(), Method::TooBig));
        let view = cx.weak_entity();
        let too_big = (big.0 > 0).then(|| {
            let text = format!(
                "Also delete for good what doesn't fit in the {BIN}: {}, {}",
                items(big.0),
                size_label(big.1)
            );
            let change = move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(Screen::Ready { large, .. }) = &mut this.screen {
                        *large = !*large;
                    }
                    cx.notify();
                });
            };
            div().flex_none().mt(px(8.)).px(px(4.)).child(labeled_tick("large", large, &text, change))
        });
        let summary = match (good.0, bin.0) {
            (0, 0) => "Nothing chosen".into(),
            (_, 0) => format!("{} free right away", size_label(good.1)),
            (0, _) => format!("{} free once you empty the {BIN_SHORT}", size_label(bin.1)),
            _ => format!(
                "{} free right away, {} once you empty the {BIN_SHORT}",
                size_label(good.1),
                size_label(bin.1)
            ),
        };
        let clean = format!("Clean {}, {}", items(good.0 + bin.0), size_label(all.1));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(page_head(
                Some(Box::new(self.closer(cx))),
                "Review before cleaning",
                "Nothing has been removed yet.".into(),
                Some((size_label(all.1), items(good.0 + bin.0))),
            ))
            .child(div().mt(px(fit.pick(22., 14.))).child(tube))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mt(px(fit.pick(26., 20.)))
                    .flex()
                    .gap(px(20.))
                    .children(panels.into_iter().flatten())
                    .when(left_out, |d| {
                        d.child(
                            div()
                                .p(px(4.))
                                .pt(px(20.))
                                .text_color(mute())
                                .child("You left everything out. Go back to choose items."),
                        )
                    }),
            )
            .children(too_big)
            .child(footer(
                summary,
                vec![
                    button("cancel", Kind::Bare, "Cancel", self.closer(cx)),
                    button("clean", Kind::Main, clean, self.cleaner(cx))
                        .enabled(good.0 + bin.0 > 0 && !review.needs_acceptance()),
                ],
            ))
            .into_any_element()
    }

    fn review_row(&self, entry: &Entry, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let item = entry.item();
        let (name, detail) = data::names(item);
        let mut warnings: Vec<String> = entry.warnings().iter().filter(|w| *w != RECENT).cloned().collect();
        warnings.extend(shares(entry.freed(), entry.bytes()));
        let mut quiet: Vec<String> =
            entry.warnings().iter().filter(|w| *w == RECENT).cloned().collect();
        match entry.method() {
            Method::Command(tool) => quiet.push(format!("Deleted with {}", tool.label)),
            Method::TooBig => warnings.insert(0, format!("Too big for the {BIN}")),
            Method::Blocked(why) => warnings = vec![why.clone()],
            Method::Delete | Method::Recycle => {}
        }
        let (view, path) = (cx.weak_entity(), item.path.clone());
        let leave = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                if let Some(Screen::Ready { review, .. }) = &mut this.screen {
                    review.remove(&path);
                }
                this.chosen.remove(&path);
                cx.notify();
            });
        };
        let id = SharedString::from(format!("leave {}", item.path.display()));
        div()
            .py(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(line())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(titled(name, detail))
                    .child(small_path(item))
                    .children(warnings.into_iter().map(|w| {
                        div().text_size(px(13.)).line_height(px(18.)).text_color(rgb(WARN)).child(w)
                    }))
                    .when(!quiet.is_empty(), |d| {
                        d.child(div().text_size(px(12.5)).line_height(px(17.)).text_color(mute()).child(quiet.join(". ")))
                    }),
            )
            .child(div().flex_none().child(size_label(entry.bytes())))
            .child(ui::sized_button(id, Kind::Bare, "Leave out", 44., 13., 12., leave))
    }

    fn working_page(
        &self,
        review: &Review,
        large: bool,
        progress: &Progress,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (done, now) = (progress.done(), progress.current());
        let all: Vec<&Entry> = review.entries().iter().filter(|e| fate(e, large) != Fate::Stays).collect();
        let ended = |e: &Entry| done.iter().find(|o| o.0 == e.item().path).map(|o| &o.1);
        let current = |e: &Entry| now.as_ref() == Some(&e.item().path);
        let parts = all.iter().map(|e| {
            let mut part = Part::new(data::names(e.item()).0, e.bytes(), hue(fate(e, large)));
            if let Some(outcome) = ended(e) {
                let gone = matches!(outcome, Outcome::Deleted { .. } | Outcome::Recycled { .. });
                (part.level, part.ink) = if gone { (0., MUTE) } else { (1., part.ink) };
            } else if current(e) {
                (part.level, part.labeled) = (0.46, false);
            }
            part
        });
        let scale = all.iter().map(|e| e.bytes()).sum();
        let tube = self.task_tube("clean", fit).draw(parts.collect(), scale, None, None, None);
        let rows = all.iter().map(|e| {
            let (state, step) = match ended(e) {
                Some(outcome) => (said(outcome), Step::Ended(gone(outcome).then_some(fate(e, large)))),
                None if current(e) => ("Cleaning…".into(), Step::Now),
                None => ("Waiting".into(), Step::Waiting),
            };
            result_row(e, state, step, fit).into_any_element()
        });
        let freed: u64 = done
            .iter()
            .map(|(_, o)| match o {
                Outcome::Deleted { bytes } | Outcome::Partly { bytes, .. } => *bytes,
                _ => 0,
            })
            .sum();
        let finished = all.iter().filter(|e| ended(e).is_some()).count();
        let note = if progress.stopping() {
            "Stopping after the current item.".to_string()
        } else {
            format!("{} of {}", (finished + 1).min(all.len()), items(all.len()))
        };
        let current = all.iter().find(|e| current(e));
        let current = current.map_or(String::new(), |e| format!("Now: {}", data::names(e.item()).0));
        let view = cx.weak_entity();
        let stop = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                if let Some(Screen::Working { progress, .. }) = &this.screen {
                    progress.stop();
                }
                cx.notify();
            });
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(page_head(None, "Cleaning…", note, Some((size_label(freed), "deleted so far".into()))))
            .child(div().mt(px(fit.pick(22., 14.))).child(tube))
            .child(self.two_columns("cleaning", rows.collect(), fit))
            .child(footer(current, vec![button("stop", Kind::Bare, "Stop", stop).enabled(!progress.stopping())]))
            .into_any_element()
    }

    fn two_columns(&self, id: &'static str, rows: Vec<AnyElement>, fit: Fit) -> AnyElement {
        sheet(Face::Sheet, 28.)
            .flex_1()
            .mt(px(fit.pick(26., 20.)))
            .child(scroller(id, &self.scrolls.page, half_rows(rows).px(px(24.)).py(px(6.))))
            .into_any_element()
    }

    fn result_page(
        &self,
        review: &Review,
        large: bool,
        outcomes: &Outcomes,
        problem: Option<&str>,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ended = |e: &Entry| outcomes.iter().find(|o| o.0 == e.item().path).map(|o| &o.1);
        let (mut freed, mut binned) = (0, 0);
        for (_, outcome) in outcomes {
            match outcome {
                Outcome::Deleted { bytes }
                | Outcome::Uninstalled { bytes }
                | Outcome::Partly { bytes, .. } => freed += bytes,
                Outcome::Recycled { bytes, .. } => binned += bytes,
                Outcome::Skipped { .. } | Outcome::Restored { .. } => {}
            }
        }
        // What the removed folders shared with each other counts once the bin is emptied.
        if binned > 0 {
            let deleted = review.freed_by(|e| matches!(ended(e), Some(Outcome::Deleted { .. })));
            let both = review.freed_by(|e| ended(e).is_some_and(gone));
            binned = binned.max(both - deleted);
        }
        let (cleaned, failed): (Vec<&Entry>, Vec<&Entry>) =
            review.entries().iter().partition(|e| ended(e).is_some_and(gone));

        // What is left in the last scan, which may still hold what was just removed.
        let here = |i: &&Item| i.inside.is_none() && !review.entries().iter().any(|e| e.item().path == i.path);
        let items_left: Vec<&Item> = self.report.iter().flat_map(|r| &r.items).filter(here).collect();
        let mut parts: Vec<Part> = Category::ALL
            .into_iter()
            .map(|kind| {
                let bytes = items_left.iter().filter(|i| i.category == kind).map(|i| i.bytes).sum();
                Part::new(kind.label(), bytes, data::category_color(kind))
            })
            .filter(|p| p.bytes > 0)
            .collect();
        parts.sort_by_key(|p| std::cmp::Reverse(p.bytes));
        let failed_bytes: u64 = failed.iter().filter(|e| !e.whole_project()).map(|e| e.bytes()).sum();
        if failed_bytes > 0 {
            parts.push(Part::new("Not cleaned", failed_bytes, AMBER));
        }
        let left: u64 = parts.iter().map(|p| p.bytes).sum();
        if binned > 0 {
            parts.push(Part::new(BIN, binned, TO_BIN));
        }
        if freed > 0 {
            parts.push(Part { color: None, level: 0., ink: INK, ..Part::new("Free again", freed, 0) });
        }
        let scale = parts.iter().map(|p| p.bytes).sum();
        let tube = self.task_tube("result", fit);
        let tube = if parts.is_empty() { tube.empty() } else { tube.draw(parts, scale, None, None, None) };

        let title = match (freed, binned) {
            (0, 0) => "Nothing was cleaned".into(),
            (0, _) => format!("{} moved", size_label(binned)),
            _ => format!("{} deleted", size_label(freed)),
        };
        let mut note = Vec::new();
        if let Some(problem) = problem {
            note.push(problem.to_string());
        }
        if !failed.is_empty() {
            note.push(format!("{} could not be cleaned.", items(failed.len())));
        }
        if binned > 0 && freed > 0 {
            note.push(format!("{} moved to the {BIN}.", size_label(binned)));
        }
        if binned > 0 {
            let place = if freed > 0 { String::new() } else { format!("It is in the {BIN}. ") };
            note.push(format!("{place}Empty it to get the space back."));
        } else if freed > 0 && failed.is_empty() {
            note.push("The space is free again.".into());
        }
        let done = button("done", Kind::Main, "Done", self.closer(cx));
        let row = |e: &&Entry| {
            let state = ended(e).map_or("Not cleaned".into(), said);
            result_row(e, state, Step::Ended(Some(fate(e, large))), fit).into_any_element()
        };
        let (body, foot) = if failed.is_empty() {
            let rows = cleaned.iter().map(row).collect();
            (self.two_columns("result", rows, fit), footer(format!("{} cleaned", items(cleaned.len())), vec![done]))
        } else {
            let ready = self.running.is_none();
            let retry = |id: String, label: &'static str, paths: Vec<PathBuf>, cx: &mut Context<Self>| {
                let view = cx.weak_entity();
                button(id, if label == "Try again" { Kind::Quiet } else { Kind::Bare }, label, move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.retry(&paths, cx));
                })
            };
            let rows: Vec<AnyElement> = failed
                .iter()
                .map(|e| {
                    let item = e.item();
                    let (name, _) = data::names(item);
                    let why = match ended(e) {
                        Some(Outcome::Skipped { why } | Outcome::Partly { why, .. }) => why.clone(),
                        _ => "SDK Sweep didn't get to it.".into(),
                    };
                    let partly = match ended(e) {
                        Some(Outcome::Partly { bytes, .. }) => {
                            Some(format!("{} of it is deleted, the rest stays.", size_label(*bytes)))
                        }
                        _ => None,
                    };
                    let again = retry(format!("again {}", item.path.display()), "Try again", vec![item.path.clone()], cx);
                    div()
                        .py(px(14.))
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .border_b_1()
                        .border_color(line())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(titled(name, size_label(e.bytes())))
                                .child(small_path(item))
                                .child(div().mt(px(6.)).text_color(rgb(WARN)).child(why))
                                .children(partly.map(|p| div().text_size(px(13.)).text_color(mute()).child(p))),
                        )
                        .child(again.enabled(ready))
                        .into_any_element()
                })
                .collect();
            let bytes = failed.iter().map(|e| e.bytes()).sum();
            let stays = outcome_panel(
                "careful",
                AMBER,
                "Not cleaned",
                format!("{}, still where {}", items(failed.len()), if failed.len() == 1 { "it was" } else { "they were" }),
                size_label(bytes),
            )
            .flex_grow()
            .flex_basis(px(620.))
            .child(scroller("failed", &self.scrolls.page, div().pl(px(22.)).pr(px(16.)).children(rows)));
            let gone = sheet(Face::Sheet, 28.)
                .min_w_0()
                .flex_grow()
                .flex_basis(px(440.))
                .child(panel_title(None, "Cleaned", items(cleaned.len()), size_label(freed + binned)))
                .child(scroller(
                    "cleaned",
                    &self.scrolls.second,
                    div().pl(px(22.)).pr(px(14.)).children(cleaned.iter().map(row)),
                ));
            let body = div()
                .flex_1()
                .min_h_0()
                .mt(px(fit.pick(26., 20.)))
                .flex()
                .gap(px(20.))
                .child(stays)
                .child(gone)
                .into_any_element();
            let simple = |e: &&Entry| !e.whole_project() && status(e.item()).0.can_clean();
            let paths: Vec<PathBuf> = failed.iter().copied().filter(simple).map(|e| e.item().path.clone()).collect();
            let several = paths.len() > 1;
            let mut buttons = Vec::new();
            if several {
                buttons.push(retry("again-all".into(), "Try all again", paths, cx).enabled(ready));
            }
            buttons.push(done);
            (body, footer("Nothing else changed. You can also try later.", buttons))
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(page_head(None, &title, note.join(" "), Some((size_label(left), "left in developer files".into()))))
            .child(div().mt(px(fit.pick(22., 14.))).child(tube))
            .child(body)
            .child(foot)
            .into_any_element()
    }
}

fn is_project(review: &Review) -> bool {
    review.entries().iter().any(Entry::whole_project)
}

fn hue(fate: Fate) -> u32 {
    match fate {
        Fate::ForGood => FOR_GOOD,
        Fate::Bin => TO_BIN,
        Fate::Stays => AMBER,
    }
}

/// Whether an item is gone from where it was.
fn gone(outcome: &Outcome) -> bool {
    matches!(outcome, Outcome::Deleted { .. } | Outcome::Recycled { .. } | Outcome::Uninstalled { .. })
}

fn said(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Deleted { .. } => "Deleted".into(),
        Outcome::Recycled { .. } => sweep_clean::IN_BIN.into(),
        Outcome::Partly { .. } => "Partly deleted".into(),
        Outcome::Restored { .. } => "Restored".into(),
        Outcome::Uninstalled { .. } => "Uninstalled".into(),
        Outcome::Skipped { .. } => "Not cleaned".into(),
    }
}

/// A note for folders whose files partly exist elsewhere as well.
pub fn shares(freed: u64, bytes: u64) -> Option<String> {
    (freed + 1024 * 1024 < bytes)
        .then(|| format!("By itself frees only {}, other folders share the rest", size_label(freed)))
}

/// Where an item is in a cleaning. Ended ones show what happened, unless nothing did.
enum Step {
    Waiting,
    Now,
    Ended(Option<Fate>),
}

fn result_row(entry: &Entry, state: String, step: Step, fit: Fit) -> impl IntoElement {
    let (name, detail) = data::names(entry.item());
    let name = if detail.is_empty() { name } else { format!("{name}, {detail}") };
    let (color, ring): (Option<Rgba>, _) = match step {
        Step::Waiting => (None, mute().into()),
        Step::Now => (None, rgb(INK).into()),
        Step::Ended(fate) => (Some(rgb(hue(fate.unwrap_or(Fate::Stays)))), white(0.4)),
    };
    div()
        .h(px(fit.pick(56., 48.)))
        .flex()
        .items_center()
        .gap(px(14.))
        .border_b_1()
        .border_color(line())
        .when(matches!(step, Step::Waiting), |d| d.opacity(0.62))
        .child(stage(color, ring))
        .child(div().flex_1().min_w_0().child(short(name).font_weight(MEDIUM)).child(small_path(entry.item())))
        .child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .items_end()
                .child(size_label(entry.bytes()))
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(17.))
                        .text_color(rgb(if matches!(step, Step::Now) { INK } else { MUTE }))
                        .child(state),
                ),
        )
}

fn small_path(item: &Item) -> Div {
    short(item.path.display().to_string()).text_size(px(12.5)).line_height(px(17.)).text_color(mute())
}

fn titled(name: String, detail: String) -> Div {
    div()
        .flex()
        .gap(px(6.))
        .child(short(name).font_weight(MEDIUM))
        .child(short(detail).flex_shrink_0().text_color(mute()))
}

fn panel_title(sign: Option<(&'static str, u32)>, title: &'static str, note: String, size: String) -> Div {
    div()
        .flex_none()
        .min_h(px(71.))
        .pl(px(if sign.is_some() { 16. } else { 22. }))
        .pr(px(22.))
        .flex()
        .items_center()
        .gap(px(14.))
        .border_b_1()
        .border_color(line())
        .children(sign.map(|(sign, color)| badge(sign, color)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(short(title).text_size(px(18.)).line_height(px(23.)).font_weight(MEDIUM))
                .child(short(note).text_size(px(13.)).text_color(mute())),
        )
        .child(div().flex_none().text_size(px(18.)).child(size))
}

/// A panel for one thing that happens to items, with its own sign and color.
fn outcome_panel(sign: &'static str, color: u32, title: &'static str, note: String, size: String) -> Div {
    sheet(Face::Sheet, 28.).min_w_0().child(panel_title(Some((sign, color)), title, note, size))
}

/// A tick box that can also be pressed on its text.
fn labeled_tick(
    id: &'static str,
    on: bool,
    text: &str,
    change: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> Div {
    let press = change.clone();
    let text = text.to_string();
    div()
        .min_h(px(44.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(ui::tick(id, on, change))
        .child(
            div()
                .id(SharedString::from(format!("{id} text")))
                .cursor_pointer()
                .on_click(move |_, window, cx| press(window, cx))
                .child(text),
        )
}
