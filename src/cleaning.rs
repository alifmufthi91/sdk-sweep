//! Choosing items, the Review screen and the progress of a cleaning.
//! The rules themselves are in `sweep-clean`. This only shows and asks.
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{TryRecvError, channel};
use std::time::Duration;

use glassloom::GlassCheckbox;
use glassloom::gpui::{
    AnyElement, App, Context, Div, FontWeight, Hsla, Rgba, SharedString, Window, div, prelude::*, px,
    relative, rgb, uniform_list,
};
use sweep_clean::{
    Entry, Limits, Method, Outcome, Outcomes, Progress, Review, clean, review, review_copy,
    review_project,
};
use sweep_scan::{Item, size_label};

use crate::extras::Extra;
use crate::glass::Glass;
use crate::{CHECK, MARGIN, SMALL, Sweep, TEXT, big, data, heading, map, rule, small, store};

/// What the screen over the treemap is doing.
pub enum Screen {
    Checking { cancel: Arc<AtomicBool>, count: usize },
    /// `large` allows deleting for good what doesn't fit in the Recycle Bin.
    Ready { review: Review, large: bool },
    Working { review: Review, large: bool, progress: Arc<Progress> },
    Done { review: Review, large: bool, outcomes: Outcomes, problem: Option<String> },
    /// Everything that isn't part of a cleaning.
    Extra(Box<Extra>),
}

impl Screen {
    fn review(&self) -> Option<(&Review, bool)> {
        match self {
            Self::Checking { .. } | Self::Extra(_) => None,
            Self::Ready { review, large }
            | Self::Working { review, large, .. }
            | Self::Done { review, large, .. } => Some((review, *large)),
        }
    }
}

/// What will happen to an entry, in the order the screen lists them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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

fn plan(entry: &Entry, large: bool) -> String {
    match entry.method() {
        Method::Command(tool) => format!("Deleted for good with {}", tool.label),
        Method::Delete => "Deleted for good".into(),
        Method::Recycle => "Moved to the Recycle Bin".into(),
        Method::TooBig if large => "Too big for the bin, deleted for good".into(),
        Method::TooBig => "Stays, too big for the Recycle Bin".into(),
        Method::Blocked(_) => "Stays".into(),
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
        self.keeps.as_ref().is_ok_and(|k| data::status(item, k).0.can_clean())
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
        let open = self.zoom;
        self.morph_from_here();
        self.regroup();
        // In the cleanup view the item moves to another group. Follow it there.
        if self.selected.is_none()
            && open.is_some()
            && let (Some(path), Some(report)) = (selected, &self.report)
        {
            let holds = |g: &data::Group| g.items.iter().any(|i| report.items[*i].path == path);
            self.zoom = self.groups.iter().position(holds);
            self.opening = self.zoom.is_some();
            self.selected = self.zoom.map(|_| path);
        }
        cx.notify();
    }

    pub fn limits(&self) -> Option<Limits> {
        Some(Limits { keeps: self.keeps.as_ref().ok()?.clone(), only: self.only.clone() })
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
    pub fn project_button(&self, project: PathBuf, glass: Glass, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        let start = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.start_project_review(project.clone(), cx));
        };
        let button = glass.button("delete-project", "Delete whole project…", 180., 30., start);
        let ready = self.running.is_none() && self.keeps.is_ok();
        div().mx(px(-8.)).flex().child(button.disabled(!ready)).into_any_element()
    }

    /// What would be lost with a project, and the box to agree to that.
    fn losses(&self, review: &Review, ink: Rgba, cx: &mut Context<Self>) -> Vec<AnyElement> {
        const MOST: usize = 5;
        let losses: Vec<String> = review.entries().iter().flat_map(|e| e.losses()).cloned().collect();
        if losses.is_empty() {
            return vec![small("Everything in it is committed and pushed, as far as Git knows.")];
        }
        let mut out = vec![heading("Exists nowhere else, once the Recycle Bin is emptied")];
        out.extend(losses.iter().take(MOST).map(|l| div().child(l.clone()).into_any_element()));
        if losses.len() > MOST {
            out.push(small(format!("And {} more", losses.len() - MOST)));
        }
        let view = cx.weak_entity();
        let change = move |on, _: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                if let Some(Screen::Ready { review, .. }) = &mut this.screen {
                    review.accept_losses(on);
                }
                cx.notify();
            });
        };
        let text = "I don't need this work any more";
        let check = GlassCheckbox::new("losses", text, review.losses_accepted(), change);
        out.push(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(8.))
                .child(outlined(ink).child(check.labels_hidden(true)))
                .child(text)
                .into_any_element(),
        );
        out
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
        self.hover = None;
        self.scroll_to_top();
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
                self.scroll_to_top();
            }
        }
        cx.notify();
    }

    // Drawing

    /// The controls for choosing, below the lists in the side panel.
    pub fn choice_bar(&self, glass: Glass, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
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
        let text = format!("{} chosen, frees {}", items(chosen.len()), size_label(bytes));
        Some(
            div().flex().flex_col().gap(px(6.)).child(heading(text)).child(
                div()
                    .flex()
                    .justify_between()
                    .child(
                        glass
                            .action("review", "Review…", 150., review)
                            .disabled(self.running.is_some()),
                    )
                    .child(glass.button("clear", "Clear", 70., 30., clear)),
            ),
        )
    }

    pub fn checkbox(&self, item: &Item, ink: Rgba, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let path = item.path.clone();
        let id = SharedString::from(format!("choose {}", path.display()));
        let label = format!("Choose {}", data::names(item).0);
        let chosen = self.chosen.contains(&item.path);
        let press = move |chosen, _: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.choose(path.clone(), chosen, cx));
        };
        div()
            .size(px(CHECK))
            .flex_none()
            // Otherwise a click would open the row as well.
            .on_mouse_down(glassloom::gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(self.can_choose(item), |d| {
                let check = GlassCheckbox::new(id, label, chosen, press).labels_hidden(true);
                d.child(outlined(ink).child(check))
            })
    }

    pub fn cleaning_screen(
        &self,
        glass: Glass,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let cleaning = self.screen.as_ref()?;
        let (surface, ink) = glass.screen(24., window);
        let view = cx.weak_entity();
        let press = |f: fn(&mut Self, &mut Context<Self>)| {
            let view = view.clone();
            move |_: &mut Window, cx: &mut App| drop(view.update(cx, f))
        };
        let mut buttons = Vec::new();
        let mut content: Vec<AnyElement> = Vec::new();
        let count = |n: usize, bytes: u64| format!("{}, {}", items(n), size_label(bytes));
        match cleaning {
            Screen::Extra(extra) => {
                (content, buttons) = self.extra_screen(extra, glass, ink, window, cx);
            }
            Screen::Checking { count, .. } => {
                content.push(big("Checking…".into()));
                content.push(small(format!(
                    "Looking at {} again to see what can be cleaned. Nothing is changed yet.",
                    items(*count)
                )));
                content.push(div().flex_1().into_any_element());
                let close = press(Self::close_cleaning);
                buttons.push(glass.button("cancel", "Cancel", 100., 34., close).into_any_element());
            }
            Screen::Ready { review, large } => {
                let of = |f| sum(review, move |e| fate(e, *large) == f);
                let (good, mut bin, stay) = (of(Fate::ForGood), of(Fate::Bin), of(Fate::Stays));
                // Files shared between both only come back once the bin is emptied as well.
                let all = sum(review, |e| fate(e, *large) != Fate::Stays);
                bin.1 = all.1 - good.1;
                let project = review.entries().iter().any(|e| e.whole_project() && !e.blocked());
                content.push(big(if project {
                    "Delete the whole project?".into()
                } else {
                    "Review before cleaning".into()
                }));
                let mut lines = Vec::new();
                if good.0 > 0 {
                    lines.push(format!("Deleted for good: {}", count(good.0, good.1)));
                }
                if bin.0 > 0 {
                    let text = count(bin.0, bin.1);
                    lines.push(format!("To the Recycle Bin: {text}. Empty it to get the space back"));
                }
                if stay.0 > 0 {
                    lines.push(format!("Stays: {}", items(stay.0)));
                }
                content.extend(lines.into_iter().map(|l| div().child(l).into_any_element()));
                content.push(rule(ink));
                let entries = self.entries(review, *large, ink, window, cx);
                if project {
                    // Only one entry, so what would be lost fits right below it.
                    content.push(
                        div().h(px(70.)).flex_none().flex().flex_col().child(entries).into_any_element(),
                    );
                    content.push(div().h(px(10.)).into_any_element());
                    content.extend(self.losses(review, ink, cx));
                    content.push(div().flex_1().into_any_element());
                } else {
                    content.push(entries);
                }
                let big_ones = sum(review, |e| matches!(e.method(), Method::TooBig));
                if big_ones.0 > 0 {
                    let text = format!(
                        "Also delete for good what doesn't fit in the Recycle Bin: {}",
                        count(big_ones.0, big_ones.1)
                    );
                    let view = view.clone();
                    let change = move |on, _: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| {
                            if let Some(Screen::Ready { large, .. }) = &mut this.screen {
                                *large = on;
                            }
                            cx.notify();
                        });
                    };
                    let check = GlassCheckbox::new("large", text.clone(), *large, change).labels_hidden(true);
                    content.push(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(outlined(ink).child(check))
                            .child(text)
                            .into_any_element(),
                    );
                }
                let total = (good.0 + bin.0, good.1 + bin.1);
                let close = press(Self::close_cleaning);
                buttons.push(glass.button("cancel", "Cancel", 100., 34., close).into_any_element());
                let label = if project {
                    format!("Delete project, {}", size_label(total.1))
                } else {
                    format!("Clean {}", count(total.0, total.1))
                };
                let start = press(Self::start_cleaning);
                buttons.push(
                    glass
                        .action("clean", label, 230., start)
                        .disabled(total.0 == 0 || review.needs_acceptance())
                        .into_any_element(),
                );
            }
            Screen::Working { review, large, progress } => {
                let all = review.entries().len();
                content.push(big("Cleaning…".into()));
                content.push(small(if progress.stopping() {
                    "Stopping after the current item.".to_string()
                } else {
                    format!("{} of {}", progress.done().len(), items(all))
                }));
                let done = progress.done().len() as f32 / all.max(1) as f32;
                content.push(
                    div()
                        .my(px(6.))
                        .h(px(6.))
                        .flex_none()
                        .rounded(px(3.))
                        .bg(Hsla::from(ink).opacity(0.18))
                        .child(div().h_full().w(relative(done)).rounded(px(3.)).bg(rgb(0x0083ff)))
                        .into_any_element(),
                );
                content.push(self.entries(review, *large, ink, window, cx));
                let stop = press(|this, cx| {
                    if let Some(Screen::Working { progress, .. }) = &this.screen {
                        progress.stop();
                    }
                    cx.notify();
                });
                let button = glass.button("stop", "Stop", 100., 34., stop);
                buttons.push(button.disabled(progress.stopping()).into_any_element());
            }
            Screen::Done { review, large, outcomes, problem } => {
                let (mut freed, mut binned, mut left) = (0, 0, 0);
                for (_, outcome) in outcomes {
                    match outcome {
                        Outcome::Deleted { bytes } | Outcome::Uninstalled { bytes } => freed += bytes,
                        Outcome::Recycled { bytes, .. } => binned += bytes,
                        Outcome::Partly { bytes, .. } => {
                            freed += bytes;
                            left += 1;
                        }
                        Outcome::Skipped { .. } => left += 1,
                        Outcome::Restored { .. } => {}
                    }
                }
                // What the removed folders shared with each other counts once the bin is emptied.
                let ended = |wanted: fn(&Outcome) -> bool| {
                    review.freed_by(|e| {
                        outcomes.iter().any(|(path, o)| *path == e.item().path && wanted(o))
                    })
                };
                if binned > 0 {
                    let deleted = ended(|o| matches!(o, Outcome::Deleted { .. }));
                    let both = ended(|o| {
                        matches!(o, Outcome::Deleted { .. } | Outcome::Recycled { .. })
                    });
                    binned = binned.max(both - deleted);
                }
                if freed == 0 && binned > 0 {
                    content.push(big(format!("{} moved to the Recycle Bin", size_label(binned))));
                    content.push(small("Empty it to get the space back."));
                } else {
                    content.push(big(format!("{} deleted", size_label(freed))));
                }
                if freed > 0 && binned > 0 {
                    content.push(small(format!(
                        "{} moved to the Recycle Bin. Empty it to get the space back.",
                        size_label(binned)
                    )));
                }
                if left > 0 {
                    content.push(small(format!("{} not cleaned completely. See why below.", items(left))));
                }
                content.extend(problem.clone().map(small));
                content.push(rule(ink));
                content.push(self.entries(review, *large, ink, window, cx));
                let close = press(Self::close_cleaning);
                buttons.push(glass.action("done", "Done", 100., close).into_any_element());
            }
        }
        // Slides up a little and fades in when it opens.
        let shown = self.screen_progress();
        Some(
            div()
                .absolute()
                .inset(px(MARGIN))
                .top(px(MARGIN + 28. * (1. - shown)))
                .occlude()
                .text_color(ink)
                .child(surface)
                .child(
                    div()
                        .relative()
                        .size_full()
                        .p(px(28.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .opacity(shown)
                        .children(content)
                        .child(rule(ink))
                        .child(div().flex().justify_between().children(buttons)),
                ),
        )
    }

    /// The list of entries with what will happen, is happening or has happened to each.
    fn entries(
        &self,
        review: &Review,
        large: bool,
        ink: Rgba,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const SIDE: f32 = 290.;
        const REMOVE: f32 = 80.;
        let mut order: Vec<usize> = (0..review.entries().len()).collect();
        // The fate as reviewed, so that rows don't jump when the large ones are allowed.
        order.sort_by_key(|i| fate(&review.entries()[*i], false));
        let width = f32::from(window.viewport_size().width) - 2. * MARGIN - 2. * 28.;
        let rows = uniform_list(
            "entries",
            order.len(),
            cx.processor(move |this, range: Range<usize>, window, cx| {
                let Some(cleaning) = &this.screen else { return Vec::new() };
                let Some((review, _)) = cleaning.review() else { return Vec::new() };
                let project = review.entries().iter().any(|e| e.whole_project());
                let choosing = matches!(cleaning, Screen::Ready { .. }) && !project;
                let room = width - SIDE - if choosing { REMOVE } else { 0. } - 30.;
                order[range]
                    .iter()
                    .filter_map(|i| review.entries().get(*i))
                    .map(|entry| {
                        let item = entry.item();
                        let (title, detail) = data::names(item);
                        let title = format!("{title}  {detail}");
                        let (result, note) = describe(cleaning, entry, large);
                        let path = item.path.display().to_string();
                        let id = SharedString::from(format!("leave {path}"));
                        let leave = {
                            let (view, path) = (cx.weak_entity(), item.path.clone());
                            move |_: &mut Window, cx: &mut App| {
                                let _ = view.update(cx, |this, cx| {
                                    if let Some(Screen::Ready { review, .. }) = &mut this.screen {
                                        review.remove(&path);
                                    }
                                    this.chosen.remove(&path);
                                    cx.notify();
                                });
                            }
                        };
                        let glass = Glass { strength: 0., solid: this.settings.solid };
                        div()
                            .h(px(66.))
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .border_b_1()
                            .border_color(Hsla::from(ink).opacity(0.10))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(map::shorten(title, room * 0.93, TEXT, window)),
                                    )
                                    .child(small(map::shorten(path, room, 12., window)))
                                    .children((!note.is_empty()).then(|| {
                                        small(map::shorten(note, room, 12., window))
                                    })),
                            )
                            .child(
                                div()
                                    .w(px(SIDE))
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .items_end()
                                    .child(size_label(entry.bytes()))
                                    .child(div().text_size(px(SMALL)).child(result)),
                            )
                            .when(choosing, |d| {
                                d.child(glass.button(id, "Leave out", REMOVE, 28., leave))
                            })
                    })
                    .collect::<Vec<_>>()
            }),
        );
        rows.track_scroll(self.list.clone()).flex_1().min_h_0().into_any_element()
    }
}

/// A note for folders whose files partly exist elsewhere as well.
pub fn shares(freed: u64, bytes: u64) -> Option<String> {
    (freed + 1024 * 1024 < bytes)
        .then(|| format!("By itself frees only {}, other folders share the rest", size_label(freed)))
}

/// A frame for a checkbox, which is nearly invisible on glass while it is empty.
pub fn outlined(ink: Rgba) -> Div {
    div()
        .size(px(CHECK))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .border_1()
        .border_color(Hsla::from(ink).opacity(0.65))
}

/// The state of an entry and a note about it.
fn describe(cleaning: &Screen, entry: &Entry, large: bool) -> (String, String) {
    let blocked = match entry.method() {
        Method::Blocked(why) => why.clone(),
        _ => {
            let mut notes = entry.warnings().to_vec();
            notes.extend(shares(entry.freed(), entry.bytes()));
            notes.join(". ")
        }
    };
    let path = &entry.item().path;
    let ended = |outcomes: &Outcomes| {
        let outcome = outcomes.iter().find(|o| o.0 == *path).map(|o| &o.1)?;
        Some(match outcome {
            Outcome::Deleted { .. } => ("Deleted".into(), String::new()),
            Outcome::Recycled { .. } => ("In the Recycle Bin".into(), String::new()),
            Outcome::Partly { bytes, why } => {
                (format!("{} deleted, the rest stays", size_label(*bytes)), why.clone())
            }
            Outcome::Restored { .. } => ("Restored".into(), String::new()),
            Outcome::Uninstalled { .. } => ("Uninstalled".into(), String::new()),
            Outcome::Skipped { why } => ("Not cleaned".into(), why.clone()),
        })
    };
    match cleaning {
        Screen::Done { outcomes, .. } => {
            ended(outcomes).unwrap_or_else(|| ("Not cleaned".into(), String::new()))
        }
        Screen::Working { progress, .. } => ended(&progress.done()).unwrap_or_else(|| {
            let now = progress.current().as_ref() == Some(path);
            (if now { "Cleaning…" } else { "Waiting" }.into(), String::new())
        }),
        // `large` can change while the list stays, so it is read from the screen.
        Screen::Ready { large, .. } => (plan(entry, *large), blocked),
        Screen::Checking { .. } | Screen::Extra(_) => (plan(entry, large), blocked),
    }
}
