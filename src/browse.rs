//! Browse: the tube, the groups and what is in the selected one.
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use glassloom::gpui::{
    AnyElement, App, Context, Div, SharedString, UniformListScrollHandle, Window, div, prelude::*, px, relative, rgb,
    uniform_list,
};
use sweep_clean::{CAN_CLEAN, CAN_UNINSTALL, Keeps, Status};
use sweep_scan::{Item, size_label};

use crate::platform::{Os, Platform};
use crate::cleaning::{items, shares};
use crate::data::{self, Change, Group, Grouping};
use crate::projects::idle;
use crate::tube::Part;
use crate::ui::{
    self, Face, INK, Kind, LENS, LIGHT, MEDIUM, MUTE, WARN, amount, button, dot, glass, icon, line, mute, picker,
    press, raised, round_button, scroll_mark, scroller, sheet, short, tight, white,
};
use crate::{Fit, Sweep, ago, change_label, grouped};

/// The bar with the chosen items covers this much of the panel.
const CHOSEN: f32 = 84.;
const ITEM: f32 = 56.;

impl Sweep {
    pub fn browse_page(&mut self, fit: Fit, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let current = self.current();
        let tube = match current {
            None => self.browse_tube(fit).empty(),
            Some(_) => {
                let parts = self.groups.iter().map(|g| Part::new(g.name.clone(), g.bytes, g.color)).collect();
                let total = self.groups.iter().map(|g| g.bytes).sum();
                let view = cx.weak_entity();
                let picked = move |n: usize, _: &mut Window, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| this.show_group(n, cx));
                };
                self.browse_tube(fit).draw(parts, total, current, None, Some(Rc::new(picked)))
            }
        };
        let body = match current {
            None => self.empty_body(cx),
            Some(_) => {
                let (left, right) = fit.columns();
                div()
                    .flex_1()
                    .min_h_0()
                    .mt(px(fit.pick(30., 20.)))
                    .flex()
                    .justify_between()
                    .child(self.group_list(left, fit, cx))
                    .child(self.panel(fit, window, cx).w(px(right)))
                    .into_any_element()
            }
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.header(cx))
            .child(self.summary(fit, cx))
            .child(div().mt(px(fit.pick(24., 20.))).child(tube))
            .child(body)
            .into_any_element()
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let selected = Grouping::ALL.iter().position(|g| *g == self.grouping).unwrap_or(0);
        let at = self.motion.go("grouping", 0, selected as f32, 0.42, LENS);
        let group = {
            let view = view.clone();
            move |n: usize, _: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.group_by(Grouping::ALL[n], cx));
            }
        };
        let labels = Grouping::ALL.map(|g| g.label().to_string());
        let rescan = move |_: &mut Window, cx: &mut App| drop(view.update(cx, Self::rescan_all));
        let partly = self.running.as_ref().is_some_and(|r| r.group.is_some());
        // The field brings its own dark fill and border. The fill is evened out here and the
        // border cut off, so that only the glass below it shows.
        let search = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(52.))
            .child(glass(Face::Field, 26.))
            .child(
                div().absolute().left(px(1.)).top(px(1.)).bottom(px(1.)).w(px(41.)).rounded_l(px(25.)).bg(ui::black(0.392)),
            )
            .child(
                div().absolute().right(px(1.)).top(px(1.)).bottom(px(1.)).w(px(25.)).rounded_r(px(25.)).bg(ui::black(0.392)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(42.))
                    .right(px(26.))
                    .top(px(1.))
                    .bottom(px(1.))
                    .overflow_hidden()
                    .child(div().absolute().left(px(-7.)).right(px(-7.)).top(px(-1.)).child(self.search.clone())),
            )
            .child(div().absolute().left(px(18.)).top(px(17.)).child(icon("search", 18., rgb(INK))));
        div()
            .relative()
            .flex_none()
            .mt(px(4.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(picker("grouping", labels, selected, at, 98., group))
            .child(search)
            .child(ui::sized_button("rescan", Kind::Glass, "Rescan all", 52., 14., 20., rescan).enabled(!partly))
    }

    /// The total, what it covers and what can be done with it.
    fn summary(&self, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let total: u64 = self.groups.iter().map(|g| g.bytes).sum();
        let count: usize = self.groups.iter().map(|g| g.items.len()).sum();
        let searching = !self.query.is_empty();
        let drives = self.drives();
        let scope = match self.grouping {
            _ if searching => format!("Found {count}"),
            Grouping::Project => "Project dependencies".into(),
            Grouping::Drive => match (&self.drive, drives.len()) {
                (Some(drive), _) => format!("All developer files on {}", data::folder_name(drive)),
                (None, 0) => match self.report.as_ref().map(|r| &r.roots[..]) {
                    Some([root]) => format!("All developer files on {}", data::folder_name(root)),
                    _ => "All developer files".into(),
                },
                (None, n) => format!("All developer files on {n} drives"),
            },
            _ => "All developer files".into(),
        };
        let unread = self.unread_count();
        let (status, warns) = self.status_line();
        let view = cx.weak_entity();
        let show_unread = {
            let view = view.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.unread = true;
                    this.scrolls.page = Default::default();
                    cx.notify();
                });
            }
        };
        let goal = {
            let view = view.clone();
            move |_: &mut Window, cx: &mut App| drop(view.update(cx, |this, cx| this.set_goal(2, cx)))
        };
        let ready = self.running.is_none() && self.keeps.is_ok();
        let able = self.report.iter().flat_map(|r| &r.items).any(|i| self.can_choose(i));
        let picks_drive = (self.grouping == Grouping::Drive && !drives.is_empty() && !searching).then(|| {
            let all = std::iter::once("All".to_string()).chain(drives.iter().map(|d| data::folder_name(d)));
            let labels: Vec<String> = all.collect();
            let selected = self.drive.as_ref().and_then(|d| drives.iter().position(|x| x == d)).map_or(0, |n| n + 1);
            let at = self.motion.go("drive", 0, selected as f32, 0.42, LENS);
            picker("drive", labels, selected, at, 56., move |n, _, cx| {
                let drive = n.checked_sub(1).map(|n| drives[n].clone());
                let _ = view.update(cx, |this, cx| this.show_drive(drive, cx));
            })
        });
        let size = fit.pick(68., 46.);
        div()
            .relative()
            .flex_none()
            .mt(px(fit.pick(20., 12.)))
            .flex()
            .items_end()
            .gap(px(20.))
            .child(amount(&size_label(total), size))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pb(px(fit.pick(7., 2.)))
                    .child(short(scope).text_size(px(16.)).line_height(px(22.)).font_weight(MEDIUM))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(short(status).text_color(rgb(if warns { WARN } else { MUTE })))
                            .when(unread > 0 && !searching, |d| {
                                let folders = if unread == 1 { "folder" } else { "folders" };
                                let text = format!("{} {folders} could not be read", grouped(unread));
                                let look = |d: ui::Pressable| {
                                    d.flex_none().text_color(rgb(WARN)).hover(|s| s.underline()).child(text)
                                };
                                d.child(press("unread", 4., look, show_unread))
                            }),
                    ),
            )
            .children(picks_drive)
            .children(self.choose_idle(cx).filter(|_| self.grouping == Grouping::Project))
            .children(CAN_CLEAN.then(|| button("goal", Kind::Glass, "Free up space…", goal).enabled(ready && able)))
    }

    /// Something about the scan, and whether it is a problem.
    fn status_line(&self) -> (String, bool) {
        if let Some(problem) = &self.problem {
            return (problem.clone(), true);
        }
        if let Err(e) = &self.keeps {
            return (format!("Cleaning is off, because {e}"), true);
        }
        if let Some(running) = &self.running {
            let what = match &running.group {
                Some(group) => format!("Scanning {group} again"),
                None => "Checking for changes".into(),
            };
            return (format!("{what}, {}%", running.percent()), false);
        }
        let when = self.scanned.map_or(String::new(), |t| format!("Scanned {}", ago(t)));
        let change = self.changes.as_ref().filter(|_| self.query.is_empty()).and_then(|c| change_label(c.total));
        (change.map_or(when.clone(), |c| format!("{when}, {c} since the scan before")), false)
    }

    // The list of groups

    fn note(&self, group: &Group) -> String {
        let count = items(group.items.len());
        match self.grouping {
            Grouping::Category => count,
            Grouping::Cleanup => match group.name.as_str() {
                "Safe to clean" => "Downloaded or built again when needed",
                "Review first" => "Look at each one before you choose it",
                "Uninstall instead" => "Better removed with its own uninstaller",
                _ => "SDK Sweep does not remove these",
            }
            .into(),
            Grouping::Project => {
                let worked = group.folders.first().and_then(|f| self.worked.get(f));
                worked.map_or(count, |t| {
                    let ago = ago(*t);
                    match ago.strip_suffix(" ago") {
                        Some(time) if idle(*t) => format!("Idle for {time}"),
                        _ => format!("Changed {ago}"),
                    }
                })
            }
            Grouping::Drive => match self.space_of(group) {
                Some((free, total)) => {
                    let few = if low(free, total) { "Almost full, " } else { "" };
                    format!("{few}{} free of {}", round_size(free), round_size(total))
                }
                None => count,
            },
        }
    }

    /// Free and total bytes, if the group is a whole drive.
    fn space_of(&self, group: &Group) -> Option<(u64, u64)> {
        if self.grouping != Grouping::Drive || self.drive.is_some() || self.drives().is_empty() {
            return None;
        }
        self.space.get(group.folders.first()?).copied()
    }

    fn group_list(&self, width: f32, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.groups.len();
        let drives = self.groups.first().is_some_and(|g| self.space_of(g).is_some());
        let stacked = drives || self.grouping == Grouping::Cleanup;
        let height = match count {
            _ if drives => fit.pick(84., 60.),
            _ if stacked => fit.pick(66., 60.),
            11.. => 35.,
            9.. => fit.pick(39., 37.),
            _ => fit.pick(46., 37.),
        };
        let current = self.current();
        let list = uniform_list(
            "groups",
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|n| Some((n, this.groups.get(n)?)))
                    .map(|(n, group)| {
                        let view = cx.weak_entity();
                        let on = Some(n) == current;
                        let bar = this.space_of(group).filter(|_| !fit.compact).map(|(free, total)| {
                            let used = 1. - free as f32 / total as f32;
                            let color = if low(free, total) { ui::AMBER } else { 0xc3cedb };
                            div()
                                .w_full()
                                .h(px(5.))
                                .mt(px(7.))
                                .rounded(px(3.))
                                .bg(white(0.13))
                                .child(div().h_full().w(relative(used)).rounded(px(3.)).bg(rgb(color)))
                        });
                        let name = short(group.name.clone()).text_size(px(15.)).font_weight(MEDIUM);
                        let note = short(this.note(group)).text_size(px(13.)).text_color(mute());
                        let text = div().flex_1().min_w_0().map(|d| {
                            if stacked {
                                d.child(name).child(note).children(bar)
                            } else {
                                // The name keeps its place, the note gives way.
                                d.flex().items_baseline().gap(px(10.)).child(name.flex_shrink_0().max_w_full()).child(note)
                            }
                        });
                        let look = |d: ui::Pressable| {
                            d.w_full()
                                .h(px(height))
                                .rounded(px(16.))
                                .px(px(14.))
                                .map(|d| if on { d.child(raised(16.)) } else { d.hover(|s| s.bg(white(0.06))) })
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .child(dot(rgb(group.color)))
                                .child(text.relative())
                                .child(
                                    div().relative().flex_none().text_size(px(15.)).child(size_label(group.bytes)),
                                )
                        };
                        press(("group", n), 16., look, move |_, cx| {
                            let _ = view.update(cx, |this, cx| this.show_group(n, cx));
                        })
                    })
                    .collect::<Vec<_>>()
            }),
        );
        listed(width, list.track_scroll(self.scrolls.groups.clone()), &self.scrolls.groups)
    }

    // The panel

    fn panel(&self, fit: Fit, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let content = match self.selected_item() {
            Some(item) => self.item_view(item, cx),
            None => self.group_view(fit, window, cx),
        };
        sheet(Face::Sheet, 28.)
            .child(div().relative().flex_1().min_h_0().flex().flex_col().children(content))
            .children(self.chosen_bar(cx))
    }

    fn group_view(&self, fit: Fit, _: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(group) = self.current_group() else { return Vec::new() };
        let count = group.items.len();
        let shown = self.shown(group);
        let mut meta = format!("{}, {}", size_label(group.bytes), items(count));
        if let Some(change) = change_label(group.change) {
            meta += &format!(", {change} since the last scan");
        }
        let safe: Vec<PathBuf> = self
            .report
            .iter()
            .flat_map(|r| group.items.iter().map(|i| &r.items[*i]))
            .filter(|i| self.can_choose(i) && !self.chosen.contains(&i.path))
            .filter(|i| sweep_clean::status(i).0 == Status::Safe && i.bytes >= self.settings.least())
            .map(|i| i.path.clone())
            .collect();
        let quick = (!safe.is_empty() && self.grouping != Grouping::Project).then(|| {
            let label = format!("Choose {} safe to clean", grouped(safe.len() as u64));
            let view = cx.weak_entity();
            button("choose-safe", Kind::Quiet, label, move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.chosen.extend(safe.iter().cloned());
                    cx.notify();
                });
            })
        });
        let folders = self.space_of(group).and(group.folders.first().cloned()).map(|drive| {
            let view = cx.weak_entity();
            let label = if fit.narrow { "Folders" } else { "Show folders" };
            button("folders", Kind::Quiet, label, move |_, cx| {
                let _ = view.update(cx, |this, cx| this.show_drive(Some(drive.clone()), cx));
            })
        });
        let view = cx.weak_entity();
        let rescan = round_button("rescan-group", Kind::Bare, icon("refresh", 18., rgb(INK)), "Rescan group", {
            move |_, cx| drop(view.update(cx, Self::rescan_group))
        });
        let head = panel_head()
            .pl(px(22.))
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(short(group.name.clone()).text_size(px(18.)).line_height(px(23.)).font_weight(MEDIUM))
                    .child(short(meta).text_size(px(13.)).text_color(mute())),
            )
            .children(folders)
            .children(quick)
            .child(rescan.enabled(self.running.is_none()));
        let below = if self.chosen.is_empty() { 14. } else { CHOSEN };
        let body = if self.grouping == Grouping::Project {
            // Only a few items, and more about the project below them.
            let rows = group.items[..shown].iter().filter_map(|i| self.item_row(*i, cx));
            let rows: Vec<AnyElement> = rows.collect();
            let project = group.folders.first();
            let content = div()
                .px(px(22.))
                .pb(px(below))
                .children(rows)
                .children(self.small_row(group, shown, cx))
                .children(project.map(|p| self.project_facts(p, group, cx)));
            scroller("project", &self.scrolls.details, content).into_any_element()
        } else {
            // Lines without content keep the last items from being covered.
            let extra = if self.chosen.is_empty() { 0 } else { 2 } + usize::from(shown < count);
            let list = uniform_list(
                "items",
                shown + extra,
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range
                        .map(|n| {
                            let row = this.current_group().and_then(|g| match g.items.get(n).copied() {
                                Some(i) if n < shown => this.item_row(i, cx),
                                _ if n == shown => this.small_row(g, shown, cx),
                                _ => None,
                            });
                            div().w_full().h(px(ITEM)).px(px(22.)).children(row)
                        })
                        .collect::<Vec<_>>()
                }),
            );
            let list = list.track_scroll(self.scrolls.items.clone());
            listed(0., list, &self.scrolls.items).w_full().flex_1().min_h_0().into_any_element()
        };
        vec![head.into_any_element(), body]
    }

    /// Says how many small items are hidden.
    fn small_row(&self, group: &Group, shown: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hidden = group.items.get(shown..).filter(|h| !h.is_empty())?;
        let report = self.report.as_ref()?;
        let bytes = hidden.iter().map(|i| report.items[*i].bytes).sum();
        let text = format!(
            "{} under {} MB hidden, {}",
            items(hidden.len()),
            self.settings.small_mb,
            size_label(bytes)
        );
        let (view, key) = (cx.weak_entity(), group.key.clone());
        let show = ui::sized_button("show-small", Kind::Bare, "Show", 36., 13., 14., move |_, cx| {
            let _ = view.update(cx, |this, cx| {
                this.small_shown = Some(key.clone());
                cx.notify();
            });
        });
        let row = div().w_full().h(px(ITEM)).flex().items_center().gap(px(12.));
        Some(row.child(short(text).flex_1().text_color(mute())).child(show).into_any_element())
    }

    fn item_row(&self, i: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let item = self.report.as_ref()?.items.get(i)?;
        let nothing = Keeps::default();
        let keeps = self.keeps.as_ref().unwrap_or(&nothing);
        let (status, kept) = (data::status(item, keeps).0, keeps.contains(&item.path));
        let (name, detail) = data::names(item);
        let detail = if detail.is_empty() { item.path.display().to_string() } else { detail };
        let mut tag = match self.grouping {
            _ if kept => "Kept".to_string(),
            Grouping::Cleanup => item.category.label().to_string(),
            _ => status.label().to_string(),
        };
        match self.changes.as_ref().and_then(|c| c.of(item)) {
            Some(Change::New) => tag += ", new",
            Some(Change::By(by)) => tag.extend(change_label(by).map(|c| format!(", {c}"))),
            None => {}
        }
        let mark = match status {
            _ if kept => icon("keep", 20., mute()).into_any_element(),
            Status::Uninstall => icon("out", 20., mute()).into_any_element(),
            Status::Protected => icon("lock", 20., mute()).into_any_element(),
            _ if !CAN_CLEAN => {
                let color = rgb(data::status_color(status));
                div().flex_none().w(px(20.)).flex().justify_center().child(dot(color)).into_any_element()
            }
            _ => {
                let (view, path) = (cx.weak_entity(), item.path.clone());
                let chosen = self.chosen.contains(&item.path);
                let id = SharedString::from(format!("choose {}", path.display()));
                ui::tick(id, chosen, move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.choose(path.clone(), !chosen, cx));
                })
                .enabled(self.keeps.is_ok())
                .tip(format!("Choose {name}"))
                .into_any_element()
            }
        };
        let (view, path) = (cx.weak_entity(), item.path.clone());
        let id = SharedString::from(format!("open {}", path.display()));
        let look = |d: ui::Pressable| {
            d.group(id.clone())
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(short(name).font_weight(MEDIUM).group_hover(id.clone(), |s| s.underline()))
                        .child(short(detail).text_size(px(12.5)).line_height(px(17.)).text_color(mute())),
                )
                .child(short(tag).w(relative(0.32)).flex_none().text_size(px(13.)).text_color(mute()))
                .child(
                    div()
                        .flex_none()
                        .w(px(88.))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .child(size_label(item.bytes))
                        .child(icon("more", 12., mute())),
                )
        };
        let open = press(id.clone(), 8., look, move |_, cx| {
            let _ = view.update(cx, |this, cx| {
                this.selected = Some(path.clone());
                this.scrolls.details = Default::default();
                cx.notify();
            });
        });
        Some(
            div()
                .w_full()
                .h(px(ITEM))
                .flex()
                .items_center()
                .gap(px(16.))
                .border_b_1()
                .border_color(line())
                .child(mark)
                .child(open)
                .into_any_element(),
        )
    }

    fn project_facts(&self, project: &Path, group: &Group, cx: &mut Context<Self>) -> AnyElement {
        div()
            .child(
                div()
                    .py(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(fact("Last activity", self.note(group), 150.))
                    .child(fact("Project folder", ui::breakable(&project.display().to_string()), 150.)),
            )
            .children(CAN_CLEAN.then(|| div().flex().child(self.project_button(project.to_path_buf(), cx))))
            .into_any_element()
    }

    fn item_view(&self, item: &Item, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (title, detail) = data::names(item);
        let nothing = Keeps::default();
        let keeps = self.keeps.as_ref().unwrap_or(&nothing);
        let (status, mut why) = data::status(item, keeps);
        let kept = keeps.contains(&item.path);
        if kept {
            why = "You keep this. SDK Sweep never suggests or cleans it.".into();
        }
        let view = cx.weak_entity();
        let back = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                this.selected = None;
                cx.notify();
            });
        };
        let kind = if detail.is_empty() {
            item.category.label().to_string()
        } else {
            format!("{}, {detail}", item.category.label())
        };
        let head = panel_head()
            .pl(px(14.))
            .gap(px(12.))
            .child(round_button("back-to-group", Kind::Bare, icon("back", 18., rgb(INK)), "Back", back))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(short(title).text_size(px(18.)).line_height(px(23.)).font_weight(MEDIUM))
                    .child(short(kind).text_size(px(13.)).text_color(mute())),
            )
            .child(div().flex_none().pr(px(8.)).child(tight(&size_label(item.bytes), 26., LIGHT, -0.02)));

        let mut facts = vec![("Location", ui::breakable(&item.path.display().to_string()))];
        if CAN_CLEAN && status.can_clean() {
            facts.push(("When cleaned", self.outlook(item).0.into()));
        }
        match self.changes.as_ref().and_then(|c| c.of(item)) {
            Some(Change::New) => facts.push(("Last scan", "Not there yet".into())),
            Some(Change::By(by)) => {
                facts.extend(change_label(by).map(|c| ("Last scan", format!("{c} since then"))));
            }
            None => {}
        }
        let mut notes: Vec<String> = shares(item.freed, item.bytes).into_iter().collect();
        if let Some(report) = &self.report {
            notes.extend(data::shared_with(report, item).into_iter().take(3));
        }
        if !notes.is_empty() {
            facts.push(("Good to know", notes.join("\n")));
        }
        let others: Vec<String> = self
            .report
            .iter()
            .flat_map(|r| &r.items)
            .filter(|i| i.name == item.name && i.path != item.path && !i.version.is_empty())
            .filter(|i| i.category == item.category && i.inside.is_none())
            .map(|i| i.version.clone())
            .collect();
        if !others.is_empty() && !item.version.is_empty() {
            facts.push(("Other versions", others.join(", ")));
        }
        let inner: Vec<String> = self
            .report
            .iter()
            .flat_map(|r| data::contents(r, item))
            .map(|i| format!("{} {}, {}", i.name, i.version, size_label(i.bytes)).replace(" ,", ","))
            .take(6)
            .collect();
        if !inner.is_empty() {
            facts.push(("Includes", inner.join("\n")));
        }

        let mut buttons = Vec::new();
        let chosen = self.chosen.contains(&item.path);
        if self.keeps.is_ok() {
            if CAN_UNINSTALL && status == Status::Uninstall {
                let (view, path) = (cx.weak_entity(), item.path.clone());
                let label = if item.name == "Chocolatey packages" { "Show apps…" } else { "Uninstall…" };
                let ask = move |_: &mut Window, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| this.ask_uninstall(path.clone(), cx));
                };
                buttons.push(button("uninstall", Kind::Main, label, ask).enabled(self.running.is_none()));
            } else if CAN_CLEAN && status.can_clean() {
                let (view, path) = (cx.weak_entity(), item.path.clone());
                let (kind, label) =
                    if chosen { (Kind::Quiet, "Don't clean") } else { (Kind::Main, "Choose to clean") };
                buttons.push(button("choose", kind, label, move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.choose(path.clone(), !chosen, cx));
                }));
            }
            if kept || status != Status::Protected {
                let (view, path) = (cx.weak_entity(), item.path.clone());
                let label = if kept { "Stop keeping" } else { "Keep" };
                let keep = button("keep", Kind::Quiet, label, move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.keep(path.clone(), !kept, cx));
                });
                buttons.push(keep.tip("SDK Sweep never cleans what you keep"));
            }
        }
        let path = item.path.clone();
        buttons.push(button("show", Kind::Quiet, Os::SHOW_LABEL, move |_, cx| cx.reveal_path(&path)));

        let project = data::project(item);
        let content = div()
            .px(px(22.))
            .pt(px(20.))
            .pb(px(if self.chosen.is_empty() { 14. } else { CHOSEN }))
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(div().pt(px(5.)).child(dot(rgb(data::status_color(status)))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div().text_size(px(16.)).line_height(px(22.)).font_weight(MEDIUM).child(status.label()),
                            )
                            .child(div().text_color(mute()).child(why)),
                    ),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(line())
                    .pt(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .children(facts.into_iter().map(|(name, text)| fact(name, text, 130.))),
            )
            .child(div().mt(px(2.)).flex().flex_wrap().gap(px(8.)).children(buttons))
            .children(project.filter(|_| CAN_CLEAN).map(|p| div().flex().child(self.project_button(p, cx))));
        vec![head.into_any_element(), scroller("item", &self.scrolls.details, content).into_any_element()]
    }

    /// Shown while nothing fits.
    fn empty_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        let any = self.report.as_ref().is_some_and(|r| !r.items.is_empty());
        let (title, text, label): (String, &str, &str) = if !self.query.is_empty() {
            (format!("Nothing matches “{}”", self.query), "Try part of a name or a path.", "Clear search")
        } else if self.grouping == Grouping::Project && any {
            (
                "No project dependencies".into(),
                "SDK Sweep found no node_modules, Python virtual envs or build output in the places it scans. Other kinds \
                 are under Category.",
                "Show all categories",
            )
        } else {
            (
                "Nothing to clean".into(),
                "SDK Sweep found no SDKs, caches or project dependencies in the places it scans. They build up as you \
                 work, so scan again another time.",
                "Scan again",
            )
        };
        let go = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| {
                if !this.query.is_empty() {
                    this.clear_search(cx);
                } else if this.report.as_ref().is_some_and(|r| !r.items.is_empty()) {
                    this.drive = None;
                    this.group_by(Grouping::Category, cx);
                } else {
                    this.rescan_all(cx);
                }
            });
        };
        empty(title, text, button("empty", Kind::Main, label, go))
    }
}

pub fn empty(title: String, text: &'static str, action: ui::Press) -> AnyElement {
    div()
        .flex_1()
        .min_h_0()
        .mt(px(40.))
        .child(div().w_full().overflow_hidden().child(tight(&title, 34., LIGHT, -0.03)))
        .child(
            div()
                .mt(px(12.))
                .mb(px(22.))
                .max_w(px(480.))
                .text_size(px(15.))
                .line_height(px(22.))
                .text_color(mute())
                .child(text),
        )
        .child(div().flex().child(action))
        .into_any_element()
}

fn panel_head() -> Div {
    div()
        .flex_none()
        .min_h(px(76.))
        .pt(px(14.))
        .pb(px(12.))
        .pr(px(16.))
        .flex()
        .items_center()
        .border_b_1()
        .border_color(line())
}

/// A name and what it says. Lines in `text` stay lines.
fn fact(name: &'static str, text: String, width: f32) -> Div {
    div().flex().child(div().w(px(width)).flex_none().text_color(mute()).child(name)).child(
        div().flex_1().min_w_0().children(text.split('\n').map(|line| div().child(line.to_string()))),
    )
}

/// A list with a mark for where it is scrolled to. Without a width it takes the space there is.
fn listed(width: f32, list: impl IntoElement + Styled, handle: &UniformListScrollHandle) -> Div {
    let handle = handle.clone();
    div()
        .relative()
        .when(width > 0., |d| d.w(px(width)))
        .child(list.size_full())
        .child(scroll_mark(move || {
            let state = handle.0.borrow();
            let view = f32::from(state.base_handle.bounds().size.height);
            let more = f32::from(state.base_handle.max_offset().height);
            (view, view + more, -f32::from(state.base_handle.offset().y))
        }))
}

/// Less than a tenth is free.
fn low(free: u64, total: u64) -> bool {
    free < total / 10
}

fn round_size(bytes: u64) -> String {
    const GB: u64 = 1024 * 1024 * 1024;
    format!("{} GB", grouped((bytes + GB / 2) / GB))
}
