//! The first launch, the running scan and the folders it couldn't read.
use std::sync::Arc;
use std::time::{Duration, Instant};

use glassloom::gpui::{AnyElement, App, Context, Window, div, prelude::*, px, rgb};
use sweep_scan::{Category, Item, Progress, size_label};

use crate::cleaning::items;
use crate::extras::{Dialog, dialog};
use crate::tube::{Part, Tube};
use crate::ui::{
    self, Face, INK, Kind, LIGHT, MEDIUM, MUTE, amount, button, dot, glass, line, mute, sheet, short, spinner, stage,
    tight, white,
};
use crate::{Fit, Sweep, data, grouped};

/// How often to put together what was found so far.
const LOOK: Duration = Duration::from_millis(400);

/// A scan in progress.
pub struct Running {
    pub progress: Arc<Progress>,
    /// The name of the group being rescanned, or `None` for everything.
    pub group: Option<String>,
    /// What was found so far, last looked at `looked`. Only kept up to date while it is shown.
    pub found: Vec<Item>,
    pub looked: Option<Instant>,
}

impl Running {
    pub fn new(progress: Arc<Progress>, group: Option<String>) -> Self {
        Self { progress, group, found: Vec::new(), looked: None }
    }

    /// The share of places checked. Measuring shared files comes after that.
    pub fn percent(&self) -> u32 {
        (self.progress.share() * 100.) as u32
    }
}

/// In the order the first launch lists them. Runtimes are hardly ever found by themselves.
const KINDS: [Category; 9] = [
    Category::PackageCache,
    Category::ProjectDependencies,
    Category::Sdk,
    Category::Containers,
    Category::Temporary,
    Category::Database,
    Category::Bundled,
    Category::DevTool,
    Category::Runtime,
];

impl Sweep {
    /// The scan, if it is time to look at what it found.
    pub fn due_look(&self) -> Option<Arc<Progress>> {
        let running = self.running.as_ref().filter(|_| self.watching)?;
        let due = running.looked.is_none_or(|t| t.elapsed() >= LOOK);
        due.then(|| running.progress.clone())
    }

    pub fn welcome_page(&self, fit: Fit, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        let start = move |_: &mut Window, cx: &mut App| drop(view.update(cx, Self::rescan_all));
        let kinds = KINDS[..8].iter().map(|kind| {
            div()
                .w(px((fit.width - 72.) / 4.))
                .flex()
                .items_center()
                .gap(px(12.))
                .text_color(mute())
                .child(dot(rgb(data::category_color(*kind))))
                .child(short(kind.label()))
        });
        let tube = self.browse_tube(fit).empty();
        div()
            .flex_1()
            .min_h_0()
            .pb(px(20.))
            .flex()
            .flex_col()
            .justify_center()
            .child(tight("See what your tools left behind", 60., LIGHT, -0.045))
            .child(
                div().mt(px(16.)).w(px(560.)).text_size(px(16.)).line_height(px(24.)).text_color(mute()).child(
                    "SDK Sweep looks through this PC for SDKs, caches and project dependencies. Scanning only looks. \
                     Nothing is removed until you choose it and review it.",
                ),
            )
            .child(div().mt(px(24.)).flex().child(ui::sized_button(
                "first-scan",
                Kind::Main,
                "Scan this PC",
                52.,
                15.,
                32.,
                start,
            )))
            .children(self.problem.clone().map(|p| div().mt(px(14.)).text_color(rgb(ui::WARN)).child(p)))
            .child(div().mt(px(fit.pick(44., 28.))).child(tube))
            .child(div().mt(px(fit.pick(36., 20.))).font_weight(MEDIUM).child("What SDK Sweep looks for"))
            .child(div().mt(px(14.)).flex().flex_wrap().gap_x(px(24.)).gap_y(px(12.)).children(kinds))
            .into_any_element()
    }

    pub fn scan_page(&self, fit: Fit, cx: &mut Context<Self>) -> AnyElement {
        let Some(running) = &self.running else { return div().into_any_element() };
        let view = cx.weak_entity();
        let stop = move |_: &mut Window, cx: &mut App| drop(view.update(cx, Self::stop_scan));
        let own: Vec<&Item> = running.found.iter().filter(|i| i.inside.is_none()).collect();
        let total: u64 = own.iter().map(|i| i.bytes).sum();
        let share = running.progress.share();
        let ending = share > 0.995;
        let mut kinds: Vec<(Category, usize, u64)> = KINDS
            .iter()
            .map(|kind| {
                let of_kind = own.iter().filter(|i| i.category == *kind);
                let (count, bytes) = of_kind.fold((0, 0), |(n, sum), i| (n + 1, sum + i.bytes));
                (*kind, count, bytes)
            })
            .collect();
        let parts = kinds
            .iter()
            .filter(|k| k.2 > 0)
            .map(|k| Part::new(k.0.label(), k.2, data::category_color(k.0)))
            .collect();
        let scale = (total as f64 / f64::from(share.max(0.01))) as u64;
        let mut tube = self.browse_tube(fit);
        tube.id = "scan";
        let tube = tube.draw(parts, scale, None, None, None);
        let place = if ending {
            "Checking which folders share files…".to_string()
        } else {
            running.progress.current().display().to_string()
        };
        let note = if self.report.is_some() {
            "Your last result stays if you stop."
        } else {
            "Scanning only looks, it removes nothing."
        };
        let height = if fit.compact { 37. } else { 39. };
        // Runtimes only take up a line if there are any.
        kinds.retain(|k| k.0 != Category::Runtime || k.1 > 0);
        let list = kinds.iter().map(|(kind, count, bytes)| {
            let color = rgb(data::category_color(*kind));
            let found = *count > 0;
            div()
                .h(px(height))
                .flex_none()
                .pl(px(10.))
                .pr(px(14.))
                .flex()
                .items_center()
                .gap(px(12.))
                .when(!found, |d| d.opacity(0.6))
                .child(stage(found.then_some(color), if found { white(0.4) } else { mute().into() }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_baseline()
                        .gap(px(10.))
                        .child(short(kind.label()).text_size(px(15.)).font_weight(MEDIUM))
                        .child(short(if found { items(*count) } else { "Looking…".into() }).text_size(px(13.)).text_color(mute())),
                )
                .when(found, |d| d.child(div().text_size(px(15.)).child(size_label(*bytes))))
        });
        let feed = own.iter().rev().take(12).map(|item| {
            let (name, detail) = data::names(item);
            let name = if detail.is_empty() { name } else { format!("{name}, {detail}") };
            div()
                .h(px(56.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(14.))
                .border_b_1()
                .border_color(line())
                .child(dot(rgb(data::category_color(item.category))))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(short(name).font_weight(MEDIUM))
                        .child(short(item.path.display().to_string()).text_size(px(12.5)).line_height(px(17.)).text_color(mute())),
                )
                .child(size_label(item.bytes))
        });
        let (left, right) = fit.columns();
        let done = format!("{}% checked, {} folders", running.percent(), grouped(running.progress.folders()));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div().relative().flex_none().mt(px(4.)).h(px(52.)).child(glass(Face::Button, 26.)).child(
                    div()
                        .relative()
                        .size_full()
                        .pl(px(18.))
                        .pr(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .child(spinner())
                        .child(short(place).flex_1().font_family("Geist Mono").text_size(px(12.5)).text_color(mute()))
                        .child(button("stop-scan", Kind::Bare, "Stop", stop)),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .mt(px(fit.pick(20., 12.)))
                    .flex()
                    .items_end()
                    .gap(px(20.))
                    .child(amount(&size_label(total), fit.pick(68., 46.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pb(px(7.))
                            .child(div().text_size(px(16.)).line_height(px(22.)).font_weight(MEDIUM).child("Found so far"))
                            .child(short(format!("{}. {done}. {note}", items(own.len()))).text_color(mute())),
                    ),
            )
            .child(div().mt(px(fit.pick(24., 20.))).child(tube))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mt(px(fit.pick(30., 20.)))
                    .flex()
                    .justify_between()
                    .child(div().w(px(left)).overflow_hidden().flex().flex_col().children(list))
                    .child(
                        sheet(Face::Sheet, 28.).w(px(right)).child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .flex_none()
                                        .px(px(22.))
                                        .pt(px(18.))
                                        .pb(px(14.))
                                        .text_size(px(18.))
                                        .line_height(px(23.))
                                        .font_weight(MEDIUM)
                                        .border_b_1()
                                        .border_color(line())
                                        .child("Just found"),
                                )
                                .child(div().flex_1().min_h_0().px(px(22.)).overflow_hidden().children(feed)),
                        ),
                    ),
            )
            .into_any_element()
    }

    pub fn browse_tube(&self, fit: Fit) -> Tube<'_> {
        Tube {
            id: "browse",
            motion: &self.motion,
            width: fit.width,
            height: fit.pick(108., 76.),
            ends: 24.,
            compact: fit.compact,
        }
    }

    pub fn unread_count(&self) -> u64 {
        self.report.as_ref().map_or(0, |r| r.unreadable)
    }

    pub fn unread_dialog(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        const MOST: usize = 200;
        let folders = self.report.as_ref().map_or(&[][..], |r| &r.unread);
        let count = self.unread_count();
        let mut body: Vec<AnyElement> = folders
            .iter()
            .take(MOST)
            .map(|folder| {
                div()
                    .py(px(12.))
                    .border_b_1()
                    .border_color(line())
                    .child(
                        div()
                            .font_family("Geist Mono")
                            .text_size(px(13.))
                            .child(ui::breakable(&folder.path.display().to_string())),
                    )
                    .child(div().mt(px(3.)).text_color(rgb(MUTE)).child(folder.why.clone()))
                    .into_any_element()
            })
            .collect();
        let more = count.saturating_sub(folders.len().min(MOST) as u64);
        if more > 0 {
            let text = if folders.is_empty() {
                "Scan again to see which ones.".to_string()
            } else {
                format!("And {} more", grouped(more))
            };
            body.push(div().py(px(12.)).text_color(mute()).child(text).into_any_element());
        }
        let (view, again) = (cx.weak_entity(), cx.weak_entity());
        let close = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.unread = false;
                cx.notify();
            });
        };
        let again = move |_: &mut Window, cx: &mut App| drop(again.update(cx, Self::rescan_all));
        let folders = if count == 1 { "folder" } else { "folders" };
        dialog(
            Dialog {
                title: format!("{} {folders} could not be read", grouped(count)),
                note: "Their size is not part of the total.".into(),
                width: 560.,
                body,
                buttons: vec![
                    button("close-unread", Kind::Bare, "Close", close),
                    button("scan-again", Kind::Main, "Scan again", again),
                ],
            },
            &self.scrolls.page,
            window,
        )
        .text_color(rgb(INK))
        .into_any_element()
    }
}
