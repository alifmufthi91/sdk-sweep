#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Shows what takes up space on this PC as a treemap under glass controls.
//! Only `cleaning.rs` can start removing something, through the `sweep-clean` crate.
//!
//! `sweep [folder...]` scans and cleans only in those folders and doesn't save the scan.
//! SWEEP_BENCH=<file> zooms through the saved scan, writes frame timings there and quits.
mod cleaning;
mod data;
mod extras;
mod glass;
mod map;
mod projects;
mod settings;
mod store;
mod suggest;
mod treemap;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime};

use cleaning::{Screen, shares};
use data::{About, Change, Changes, Group, Grouping};
use glass::Glass;
use glassloom::{
    GlassButton, GlassCheckbox, GlassTextField,
    gpui::{
        AnyElement, App, Application, Bounds, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
        Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render,
        Rgba, SharedString, Stateful, Task, UniformListScrollHandle, Window, WindowAppearance, WindowBounds,
        WindowOptions, canvas, div, prelude::*, px, rgb, size, uniform_list,
    },
};
use map::{Block, pick};
use projects::{Worked, idle};
use settings::{Settings, Theme, windows_animates};
use sweep_clean::{Keeps, Status};
use sweep_scan::{Item, Options, Progress, Report, Rules, rescan, scan, size_label};
use treemap::Rect;

const ZOOM: Duration = Duration::from_millis(420);
const MORPH: Duration = Duration::from_millis(380);
const SCREEN: Duration = Duration::from_millis(220);
const BENCH: Duration = Duration::from_secs(8);
const MARGIN: f32 = 12.;
const PANEL: f32 = 310.;
const BAR: f32 = 48.;
const TEXT: f32 = 13.5;
const SMALL: f32 = 11.5;
/// Space for text in a list row, inside the padding of the panel and the row.
const ROW: f32 = PANEL - 2. * 20. - 2. * 8.;
const ROW_GAP: f32 = 9.;
const SWATCH: f32 = 12.;
const CHECK: f32 = 18.;

struct StderrLog;
impl log::Log for StderrLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("{} {}: {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

struct Bench {
    path: String,
    start: Instant,
    last: Option<Instant>,
    frames: Vec<f32>,
}

/// A scan in progress.
struct Running {
    progress: Arc<Progress>,
    /// The name of the group being rescanned, or `None` for everything.
    group: Option<String>,
}

/// How a block was painted: its own area, the one continued under the glass, and its color.
#[derive(Clone, Copy)]
struct Look {
    rect: Rect,
    fill: Rect,
    color: Rgba,
}

/// Blocks on their way from an earlier layout to the current one.
struct Morph {
    start: Instant,
    from: HashMap<PathBuf, Look>,
}

struct Sweep {
    focus: FocusHandle,
    search: Entity<GlassTextField>,
    list: UniformListScrollHandle,
    /// Folders given on the command line. Empty means every drive.
    only: Vec<PathBuf>,
    report: Option<Report>,
    /// When everything was last scanned.
    scanned: Option<SystemTime>,
    changes: Option<Changes>,
    running: Option<Running>,
    problem: Option<String>,
    /// What the user marked as Keep. If the list can't be read, cleaning is off.
    keeps: Result<Keeps, String>,
    /// Items to clean. Always empty at the start.
    chosen: HashSet<PathBuf>,
    /// What covers the treemap, such as the Review.
    screen: Option<Screen>,
    /// When projects were last worked on.
    worked: Worked,
    /// The window was closed during a cleaning and quits once that has stopped.
    closing: bool,

    grouping: Grouping,
    query: String,
    /// Worked out from the four things above. See `regroup`.
    groups: Vec<Group>,
    /// The group being shown or animated, and whether it is opening or closing.
    zoom: Option<usize>,
    opening: bool,
    zoom_start: Instant,
    selected: Option<PathBuf>,
    /// Position in `Report::items`.
    hover: Option<usize>,
    mouse: Point<Pixels>,

    settings: Settings,
    settings_open: bool,
    /// Saves the settings a moment after the last change.
    saving: Option<Task<()>>,
    morph: Option<Morph>,
    /// The blocks as last painted, by position in `Report::items`.
    painted: Vec<(usize, Look)>,
    /// When the screen over the treemap appeared.
    screen_since: Option<Instant>,
    bench: Option<Bench>,
}

impl Sweep {
    fn new(settings: Settings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_appearance(window, |_, _, cx| cx.notify()).detach();
        // Closing while something is being removed only stops after the current item.
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            view.update(cx, |this, _| {
                if this.saving.take().is_some() {
                    this.save_settings();
                }
                match &this.screen {
                Some(Screen::Working { progress, .. }) => {
                    progress.stop();
                    this.closing = true;
                    false
                }
                _ => true,
                }
            })
            .unwrap_or(true)
        });
        let focus = cx.focus_handle().tab_stop(false);
        window.focus(&focus);
        // Happens when a button disappears after it was pressed. Keys would stop working.
        cx.on_focus_lost(window, |this, window, _| window.focus(&this.focus)).detach();
        let search = cx.new(|cx| GlassTextField::new("Search", window, cx).height(px(30.)));
        cx.observe(&search, |this, field, cx| {
            let query = field.read(cx).text().trim().to_string();
            if query != this.query {
                this.query = query;
                this.morph_from_here();
                this.regroup();
                cx.notify();
            }
        })
        .detach();
        let bench = std::env::var("SWEEP_BENCH").ok().map(|path| Bench {
            path,
            start: Instant::now(),
            last: None,
            frames: Vec::new(),
        });
        let mut this = Self {
            focus,
            search,
            list: UniformListScrollHandle::new(),
            only: std::env::args_os().skip(1).map(PathBuf::from).collect(),
            report: None,
            scanned: None,
            changes: None,
            running: None,
            problem: None,
            keeps: match store::folder() {
                Some(folder) => Keeps::load(folder.join("keep.json")).map_err(|e| e.to_string()),
                None => Err("there is no folder for it".into()),
            },
            chosen: HashSet::new(),
            screen: None,
            worked: Worked::new(),
            closing: false,
            grouping: Grouping::Category,
            query: String::new(),
            groups: Vec::new(),
            zoom: None,
            opening: false,
            zoom_start: Instant::now(),
            selected: None,
            hover: None,
            mouse: Point::default(),
            settings,
            settings_open: false,
            saving: None,
            morph: None,
            painted: Vec::new(),
            screen_since: None,
            bench,
        };
        if this.only.is_empty()
            && let Some(saved) = store::folder().and_then(|f| store::load(&f))
        {
            this.report = Some(saved.report);
            this.scanned = Some(saved.scanned);
            this.worked = saved.worked;
            this.regroup();
        }
        if this.bench.is_none() || this.report.is_none() {
            this.start_scan(None, cx);
        }
        this
    }

    // Data

    /// Scans everything, or only the given folders, with a name for them.
    fn start_scan(&mut self, part: Option<(String, Vec<PathBuf>)>, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        self.problem = None;
        let progress = Arc::new(Progress::default());
        self.running = Some(Running {
            progress: progress.clone(),
            group: part.as_ref().map(|p| p.0.clone()),
        });
        let (send, receive) = channel();
        let whole = part.is_none();
        let options = Options { roots: self.only.clone(), ..Default::default() };
        let old = self.report.clone();
        let work = move || {
            let rules = Rules::built_in();
            let result = match (part, old) {
                (Some((_, folders)), Some(old)) => rescan(&rules, &old, &folders, &progress),
                _ => scan(&rules, &options, &progress),
            };
            let result = result.map(|report| {
                let worked = projects::last_worked(&report);
                (report, worked)
            });
            let _ = send.send(result);
        };
        if let Err(e) = std::thread::Builder::new().name("scan".into()).spawn(work) {
            self.running = None;
            self.problem = Some(format!("The scan could not start: {e}"));
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let result = receive.try_recv();
                let waiting = matches!(result, Err(TryRecvError::Empty));
                let updated = this.update(cx, |this, cx| {
                    match result {
                        Ok(result) => this.finish_scan(result, whole),
                        Err(TryRecvError::Empty) => {}
                        Err(TryRecvError::Disconnected) => {
                            this.running = None;
                            this.problem = Some("The scan stopped because of an error.".into());
                        }
                    }
                    cx.notify();
                });
                if updated.is_err() || !waiting {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn finish_scan(&mut self, result: Option<(Report, Worked)>, whole: bool) {
        self.running = None;
        // Nothing comes back from a cancelled scan, so the previous result stays.
        let Some((report, worked)) = result else { return };
        self.worked = worked;
        if whole {
            self.scanned = Some(SystemTime::now());
        }
        self.changes = self.report.as_ref().map(|old| Changes::between(old, &report));
        if self.only.is_empty()
            && let (Some(folder), Some(scanned)) = (store::folder(), self.scanned)
            && let Err(e) = store::save(&folder, scanned, &report, &self.worked)
        {
            self.problem = Some(format!("This scan could not be saved: {e}"));
        }
        self.morph_from_here();
        self.report = Some(report);
        self.regroup();
        self.forget_missing();
    }

    /// Works out the groups again and keeps the open one open if it still exists.
    fn regroup(&mut self) {
        let Some(report) = &self.report else { return };
        let open = self.zoom.map(|z| self.groups[z].key.clone());
        let none = Changes::default();
        let nothing = Keeps::default();
        let keeps = self.keeps.as_ref().unwrap_or(&nothing);
        let changes = self.changes.as_ref().unwrap_or(&none);
        self.groups = data::groups(
            report,
            &About { changes, keeps, worked: &self.worked },
            self.grouping,
            &self.query,
        );
        self.zoom = open.and_then(|key| self.groups.iter().position(|g| g.key == key));
        self.opening &= self.zoom.is_some();
        self.hover = None;
        if self.selected_item().is_none() {
            self.selected = None;
        }
    }

    /// The open group, unless it is closing.
    fn open_group(&self) -> Option<&Group> {
        self.zoom.filter(|_| self.opening).map(|z| &self.groups[z])
    }

    /// The selected item, if the open group shows it.
    fn selected_item(&self) -> Option<&Item> {
        let (path, report) = (self.selected.as_ref()?, self.report.as_ref()?);
        let items = self.open_group()?.items.iter().map(|i| &report.items[*i]);
        items.into_iter().find(|i| i.path == *path)
    }

    // Actions

    fn open(&mut self, group: usize, cx: &mut Context<Self>) {
        self.zoom = Some(group);
        self.opening = true;
        self.zoom_start = Instant::now();
        self.settings_open = false;
        self.hover = None;
        self.selected = None;
        self.scroll_to_top();
        cx.notify();
    }

    /// One step back: from an item to its group, then to the overview.
    fn back(&mut self, cx: &mut Context<Self>) {
        if self.selected.take().is_none() && self.zoom.is_some() && self.opening {
            self.opening = false;
            self.zoom_start = Instant::now();
            self.hover = None;
            self.scroll_to_top();
        }
        cx.notify();
    }

    fn scroll_to_top(&mut self) {
        self.list = UniformListScrollHandle::new();
    }

    fn group_by(&mut self, grouping: Grouping, cx: &mut Context<Self>) {
        self.morph_from_here();
        self.settings_open = false;
        self.grouping = grouping;
        self.zoom = None;
        self.opening = false;
        self.selected = None;
        self.scroll_to_top();
        self.regroup();
        cx.notify();
    }

    fn rescan_or_cancel(&mut self, cx: &mut Context<Self>) {
        match &self.running {
            Some(running) => running.progress.cancel(),
            None => self.start_scan(None, cx),
        }
    }

    fn rescan_group(&mut self, cx: &mut Context<Self>) {
        let (Some(open), Some(report)) = (self.open_group(), &self.report) else { return };
        // The whole group, even if a search is hiding part of it.
        let nothing = Keeps::default();
        let keeps = self.keeps.as_ref().unwrap_or(&nothing);
        let about = About { changes: &Changes::default(), keeps, worked: &self.worked };
        let all = data::groups(report, &about, self.grouping, "");
        if let Some(group) = all.into_iter().find(|g| g.key == open.key) {
            self.start_scan(Some((group.name, group.folders)), cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if self.screen.is_some() {
            if key == "escape" {
                self.close_cleaning(cx);
            } else {
                GlassButton::handle_tab(event, window, cx);
            }
        } else if key == "escape" && self.settings_open {
            self.settings_open = false;
            cx.notify();
        } else if key == "escape" {
            if self.search.focus_handle(cx).is_focused(window) || self.zoom.is_none() {
                self.search.update(cx, |field, cx| field.set_text("", cx));
                window.focus(&self.focus);
            } else {
                self.back(cx);
            }
        } else if key == "f" && event.keystroke.modifiers.control {
            window.focus(&self.search.focus_handle(cx));
        } else if key == "f5" {
            if self.running.is_none() {
                self.start_scan(None, cx);
            }
        } else {
            GlassButton::handle_tab(event, window, cx);
        }
    }

    // Treemap

    /// How far something that began at `start` is, from 0 to 1, slowing down at the end.
    fn eased(&self, start: Instant, length: Duration) -> f32 {
        if !self.motion() {
            return 1.;
        }
        let t = (start.elapsed().as_secs_f32() / length.as_secs_f32()).min(1.);
        1. - (1. - t).powi(3)
    }

    /// The timing test always animates.
    fn motion(&self) -> bool {
        self.settings.motion() || self.bench.is_some()
    }

    /// Lets the blocks move from where they are now to wherever they belong next.
    fn morph_from_here(&mut self) {
        let Some(report) = &self.report else {
            self.morph = Some(Morph { start: Instant::now(), from: HashMap::new() });
            return;
        };
        let place = |(item, look): &(usize, Look)| {
            Some((report.items.get(*item)?.path.clone(), *look))
        };
        let from = self.painted.iter().filter_map(place).collect();
        self.morph = Some(Morph { start: Instant::now(), from });
        self.painted.clear();
    }

    pub fn screen_progress(&self) -> f32 {
        self.screen_since.map_or(1., |start| self.eased(start, SCREEN))
    }

    fn progress(&self) -> f32 {
        let eased = self.eased(self.zoom_start, ZOOM);
        match (self.zoom, self.opening) {
            (None, _) => 0.,
            (_, true) => eased,
            (_, false) => 1. - eased,
        }
    }

    fn animating(&self) -> bool {
        self.zoom.is_some() && self.zoom_start.elapsed() < ZOOM && self.motion()
    }

    fn layout(&self, window: &Window) -> (Vec<Block>, Vec<map::Header>) {
        let Some(report) = &self.report else { return Default::default() };
        map::layout(&self.groups, report, areas(window).0, self.zoom, self.progress())
    }

    fn hit(&self, at: Point<Pixels>, window: &Window) -> Option<(usize, usize)> {
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        let (blocks, _) = self.layout(window);
        let (area, full) = areas(window);
        let painted = |b: &&Block| map::extend(b.rect, area, full).contains(x, y);
        let block = blocks.iter().rev().find(painted)?;
        Some((block.group, block.item))
    }

    fn click(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let hit = self.hit(at, window);
        match (hit, self.open_group().is_some()) {
            (Some((_, item)), true) => {
                self.selected = self.report.as_ref().map(|r| r.items[item].path.clone());
            }
            (Some((group, _)), false) => self.open(group, cx),
            (None, _) => self.selected = None,
        }
        cx.notify();
    }

    fn tick_bench(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let animating = self.animating();
        let Some(bench) = &mut self.bench else { return };
        let now = Instant::now();
        if self.groups.is_empty() {
            bench.start = now;
            return;
        }
        // Skip the first second: shader and glyph setup.
        if now - bench.start > Duration::from_secs(1)
            && let Some(last) = bench.last
        {
            bench.frames.push((now - last).as_secs_f32() * 1000.);
        }
        bench.last = Some(now);
        if now - bench.start > BENCH {
            let mut f = std::mem::take(&mut bench.frames);
            f.sort_by(f32::total_cmp);
            let at = |q: f32| f[((f.len() - 1) as f32 * q) as usize];
            let report = format!(
                "frames={} avg_fps={:.1} p50={:.2}ms p95={:.2}ms p99={:.2}ms max={:.2}ms over_25ms={} viewport={:?} scale={}\n",
                f.len(),
                1000. * f.len() as f32 / f.iter().sum::<f32>(),
                at(0.5),
                at(0.95),
                at(0.99),
                at(1.),
                f.iter().filter(|v| **v > 25.).count(),
                window.viewport_size(),
                window.scale_factor(),
            );
            if let Err(e) = std::fs::write(&bench.path, report) {
                eprintln!("could not write timings: {e}");
            }
            cx.quit();
            return;
        }
        if !animating {
            if self.zoom.is_some() && self.opening {
                self.opening = false;
            } else {
                self.zoom = Some(self.zoom.map_or(0, |z| (z + 1) % self.groups.len()));
                self.opening = true;
            }
            self.zoom_start = Instant::now();
        }
        window.request_animation_frame();
    }

    // Panel

    fn status_line(&self) -> String {
        if let Some(running) = &self.running {
            let what = running.group.as_deref().unwrap_or("everything");
            return format!("Scanning {what}: {} folders", grouped(running.progress.folders()));
        }
        if let Some(problem) = &self.problem {
            return problem.clone();
        }
        let when = self.scanned.map_or(String::new(), |t| format!("Scanned {}", ago(t)));
        match self.report.as_ref().map_or(0, |r| r.unreadable) {
            0 => when,
            n => format!("{when}. {} folders need administrator rights.", grouped(n)),
        }
    }

    fn change_line(&self) -> Option<String> {
        let changes = self.changes.as_ref()?;
        let counts = [
            (changes.new_items(), "new"),
            (changes.gone.len(), "gone"),
            (changes.resized(), "resized"),
        ];
        let parts: Vec<String> =
            counts.iter().filter(|c| c.0 > 0).map(|(n, what)| format!("{n} {what}")).collect();
        if parts.is_empty() {
            return Some("No changes since the last scan".into());
        }
        let total = change_label(changes.total).unwrap_or_else(|| "Same size".into());
        Some(format!("{total} since the last scan: {}", parts.join(", ")))
    }

    fn overview(
        &self,
        glass: Glass,
        ink: Rgba,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let total: u64 = self.groups.iter().map(|g| g.bytes).sum();
        let count: usize = self.groups.iter().map(|g| g.items.len()).sum();
        let title = match (self.query.is_empty(), self.grouping) {
            (false, _) => format!("Found {count}"),
            (true, Grouping::Project) => "Project dependencies".into(),
            _ => "All developer files".into(),
        };
        let mut out = vec![
            heading(title),
            big(size_label(total)),
            small(self.status_line()),
        ];
        out.extend(self.change_line().filter(|_| self.query.is_empty()).map(small));
        let projects = self.grouping == Grouping::Project;
        out.extend(self.choose_idle(glass, cx).filter(|_| projects));
        out.push(rule(ink));
        let rows = uniform_list(
            "groups",
            self.groups.len(),
            cx.processor(move |this, range: Range<usize>, window, cx| {
                range
                    .map(|g| {
                        let group = &this.groups[g];
                        let (bytes, change) = (size_label(group.bytes), change_label(group.change));
                        let room = room(&bytes, change.as_deref(), window) - SWATCH - ROW_GAP;
                        let name = map::shorten(group.name.clone(), room, TEXT, window);
                        let worked = group.folders.first().filter(|_| projects);
                        let worked = worked.and_then(|f| this.worked.get(f)).map(|t| {
                            let ago = ago(*t);
                            let text = match ago.strip_suffix(" ago") {
                                Some(time) if idle(*t) => format!("Idle for {time}"),
                                _ => format!("Changed {ago}"),
                            };
                            small(map::shorten(text, room, 12., window))
                        });
                        row(("group", g), ink)
                            .h(px(if projects { 44. } else { 30. }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if g < this.groups.len() {
                                    this.open(g, cx);
                                }
                            }))
                            .child(swatch(pick(group.color, dark)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(name))
                                    .children(worked),
                            )
                            .children(change.map(tiny))
                            .child(bytes)
                    })
                    .collect::<Vec<_>>()
            }),
        );
        out.push(rows.track_scroll(self.list.clone()).flex_1().min_h_0().into_any_element());
        out.push(self.extra_buttons(glass, cx));
        out
    }

    fn group_view(
        &self,
        group: &Group,
        glass: Glass,
        ink: Rgba,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let count = group.items.len();
        let mut line = format!("{count} {}", if count == 1 { "item" } else { "items" });
        if let Some(change) = change_label(group.change) {
            line += &format!(", {change} since the last scan");
        }
        let mut out = vec![
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(swatch(pick(group.color, dark)))
                .child(heading(group.name.clone()))
                .into_any_element(),
            big(size_label(group.bytes)),
            small(line),
        ];
        if self.running.is_some() || self.problem.is_some() {
            out.push(small(self.status_line()));
        }
        let safe: Vec<PathBuf> = self
            .report
            .iter()
            .flat_map(|r| group.items.iter().map(|i| &r.items[*i]))
            .filter(|i| self.can_choose(i) && !self.chosen.contains(&i.path))
            .filter(|i| sweep_clean::status(i).0 == Status::Safe)
            .map(|i| i.path.clone())
            .collect();
        if !safe.is_empty() {
            let label = format!("Choose {} safe to clean", safe.len());
            let view = cx.weak_entity();
            let choose = move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.chosen.extend(safe.iter().cloned());
                    cx.notify();
                });
            };
            let button = glass.button("choose-safe", label, 190., 28., choose);
            out.push(div().mx(px(-8.)).child(button).into_any_element());
        }
        out.push(rule(ink));
        let rows = uniform_list(
            "items",
            count,
            cx.processor(move |this, range: Range<usize>, window, cx| {
                let (Some(group), Some(report)) = (this.open_group(), &this.report) else {
                    return Vec::new();
                };
                range
                    .filter_map(|n| group.items.get(n))
                    .map(|&i| {
                        let item = &report.items[i];
                        let (title, detail) = data::names(item);
                        let change = this.changes.as_ref().and_then(|c| c.of(item));
                        let change = match change {
                            Some(Change::New) => Some("New".to_string()),
                            Some(Change::By(by)) => change_label(by),
                            None => None,
                        };
                        let detail =
                            if detail.is_empty() { item.path.display().to_string() } else { detail };
                        let bytes = size_label(item.bytes);
                        let room = room(&bytes, change.as_deref(), window) - CHECK - ROW_GAP;
                        let title = map::shorten(title, room, TEXT, window);
                        let detail = map::shorten(detail, room, SMALL, window);
                        let path = item.path.clone();
                        row(("item", i), ink)
                            .h(px(44.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected = Some(path.clone());
                                cx.notify();
                            }))
                            .child(this.checkbox(item, ink, cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(title))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(SMALL))
                                            .child(detail),
                                    ),
                            )
                            .children(change.map(tiny))
                            .child(bytes)
                    })
                    .collect::<Vec<_>>()
            }),
        );
        out.push(rows.track_scroll(self.list.clone()).flex_1().min_h_0().into_any_element());
        if self.grouping == Grouping::Project
            && let Some(project) = group.folders.first()
        {
            out.push(self.project_button(project.clone(), glass, cx));
        }
        out
    }

    fn item_view(
        &self,
        item: &Item,
        glass: Glass,
        ink: Rgba,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (title, detail) = data::names(item);
        let nothing = Keeps::default();
        let keeps = self.keeps.as_ref().unwrap_or(&nothing);
        let (status, why) = data::status(item, keeps);
        let kept = keeps.contains(&item.path);
        let change = match self.changes.as_ref().and_then(|c| c.of(item)) {
            Some(Change::New) => Some("New since the last scan".to_string()),
            Some(Change::By(by)) => change_label(by).map(|c| format!("{c} since the last scan")),
            None => None,
        };
        let inner: Vec<String> = self
            .report
            .iter()
            .flat_map(|r| data::contents(r, item))
            .map(|i| format!("{} {}  {}", i.name, i.version, size_label(i.bytes)))
            .collect();
        let mut out = vec![heading(title)];
        if !detail.is_empty() {
            out.push(small(detail));
        }
        out.push(big(size_label(item.bytes)));
        out.extend(change.map(small));
        out.extend(shares(item.freed, item.bytes).map(small));
        if let Some(report) = &self.report {
            out.extend(data::shared_with(report, item).into_iter().take(3).map(small));
        }
        out.push(rule(ink));
        out.push(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(swatch(pick(data::status_color(status), dark)))
                .child(heading(status.label()))
                .into_any_element(),
        );
        out.push(div().child(why).into_any_element());
        out.push(rule(ink));
        out.push(small(item.category.label()));
        out.push(div().child(breakable(&item.path.display().to_string())).into_any_element());
        let others: Vec<String> = self
            .report
            .iter()
            .flat_map(|r| &r.items)
            .filter(|i| i.name == item.name && i.path != item.path && !i.version.is_empty())
            .filter(|i| i.category == item.category && i.inside.is_none())
            .map(|i| i.version.clone())
            .collect();
        if !others.is_empty() && !item.version.is_empty() {
            out.push(small(format!("Other versions here: {}", others.join(", "))));
        }
        if !inner.is_empty() {
            out.push(rule(ink));
            out.push(heading("Includes"));
            out.extend(inner.into_iter().take(6).map(small));
        }
        out.push(div().flex_1().into_any_element());
        if let Some(project) = data::project(item) {
            out.push(self.project_button(project, glass, cx));
        }
        if let Err(e) = &self.keeps {
            out.push(small(format!("Cleaning is off, because the Keep list can't be read: {e}")));
        } else if status == Status::Uninstall {
            out.push(self.uninstall_buttons(item, glass, cx));
        } else if status.can_clean() || kept {
            let chosen = self.chosen.contains(&item.path);
            let (view, path) = (cx.weak_entity(), item.path.clone());
            let choose = move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.choose(path.clone(), !chosen, cx));
            };
            let (view, path) = (cx.weak_entity(), item.path.clone());
            let keep = move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.keep(path.clone(), !kept, cx));
            };
            let label = if chosen { "Don't clean" } else { "Choose to clean" };
            out.push(
                div()
                    .flex()
                    .justify_between()
                    .mx(px(-8.))
                    .child(glass.button("choose", label, 140., 30., choose).disabled(kept))
                    .child(glass.button(
                        "keep",
                        if kept { "Stop keeping" } else { "Keep" },
                        if kept { 110. } else { 64. },
                        30.,
                        keep,
                    ))
                    .into_any_element(),
            );
        }
        out
    }

    fn panel(&self, glass: Glass, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let dark = is_dark(window);
        let (surface, ink) = glass.panel(24., window);
        let view = cx.weak_entity();
        let press = |f: fn(&mut Self, &mut Context<Self>)| {
            let view = view.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, f);
            }
        };
        let busy = self.running.is_some();
        let mut buttons = Vec::new();
        if self.settings_open {
            let close = press(|this, cx| {
                this.settings_open = false;
                cx.notify();
            });
            buttons.push(glass.button("back", "Back", 64., 30., close));
        } else if self.open_group().is_some() {
            buttons.push(glass.button("back", "Back", 64., 30., press(Self::back)));
        }
        let content = if self.settings_open {
            self.settings_view(glass, ink, cx)
        } else if let Some(item) = self.selected_item() {
            let path = item.path.clone();
            buttons.push(glass.button("show", "Show in Explorer", 140., 30., move |_, cx| {
                cx.reveal_path(&path);
            }));
            self.item_view(item, glass, ink, dark, cx)
        } else if let Some(group) = self.open_group() {
            let button = glass.button("rescan-group", "Rescan group", 120., 30., press(Self::rescan_group));
            buttons.push(button.disabled(busy));
            self.group_view(group, glass, ink, dark, cx)
        } else {
            self.overview(glass, ink, dark, cx)
        };
        div()
            .absolute()
            .top(px(MARGIN))
            .right(px(MARGIN))
            .bottom(px(MARGIN))
            .w(px(PANEL))
            .occlude()
            .text_color(ink)
            .child(surface)
            .child(
                div()
                    .relative()
                    .size_full()
                    .p(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .when(!buttons.is_empty(), |d| {
                        d.child(div().flex().justify_between().mx(px(-8.)).children(buttons))
                    })
                    .children(content)
                    .children(self.choice_bar(glass, cx).map(|bar| {
                        div().child(rule(ink)).child(bar)
                    })),
            )
    }

    fn change_settings(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let theme = self.settings.theme;
        change(&mut self.settings);
        if self.settings.theme != theme {
            // Windows handle the change at once, which has to wait until this update is over.
            let settings = self.settings.clone();
            cx.spawn(async move |_, _| settings.apply_theme()).detach();
        }
        // Dragging the slider changes them many times a second.
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let _ = this.update(cx, |this, cx| {
                this.saving = None;
                this.save_settings();
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn save_settings(&mut self) {
        let Some(folder) = store::folder() else { return };
        if let Err(e) = self.settings.save(&folder) {
            self.problem = Some(format!("The settings could not be saved: {e}"));
        }
    }

    fn settings_view(&self, glass: Glass, ink: Rgba, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let view = cx.weak_entity();
        let theme = Theme::ALL.iter().position(|t| *t == self.settings.theme).unwrap_or(0);
        let themes = glass.picker("theme", "Theme", Theme::ALL.map(Theme::label), theme, {
            let view = view.clone();
            move |n, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.change_settings(|s| s.theme = Theme::ALL[n], cx);
                });
            }
        });
        let slider = glass.slider(self.settings.strength, {
            let view = view.clone();
            move |value, _, cx| {
                let _ = view.update(cx, |this, cx| this.change_settings(|s| s.strength = value, cx));
            }
        });
        let check = |id: &'static str, label: &'static str, on: bool, set: fn(&mut Settings, bool)| {
            let view = view.clone();
            let change = move |on, _: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.change_settings(|s| set(s, on), cx));
            };
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(3.))
                .child(
                    cleaning::outlined(ink)
                        .child(GlassCheckbox::new(id, label, on, change).labels_hidden(true)),
                )
                .child(label)
                .into_any_element()
        };
        let mut out = vec![
            big("Settings".into()),
            rule(ink),
            heading("Theme"),
            div().py(px(4.)).child(themes).into_any_element(),
            rule(ink),
            heading(format!("Glass strength  {:.0}%", self.settings.strength)),
            div().py(px(4.)).child(slider).into_any_element(),
            check("solid", "Solid panels instead of glass", self.settings.solid, |s, on| s.solid = on),
            rule(ink),
            check("animations", "Animations", self.settings.animations, |s, on| s.animations = on),
        ];
        if self.settings.animations && !windows_animates() {
            out.push(small("Animation effects are turned off in Windows, so Sweep doesn't use them."));
        }
        out.push(div().flex_1().into_any_element());
        out.push(small(concat!("Sweep ", env!("CARGO_PKG_VERSION"))));
        out
    }

    fn bar(&self, glass: Glass, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (surface, ink) = glass.bar(BAR, window);
        let view = cx.weak_entity();
        let selected = Grouping::ALL.iter().position(|g| *g == self.grouping).unwrap_or(0);
        let picker = glass.picker("grouping", "Group by", Grouping::ALL.map(Grouping::label), selected, {
            let view = view.clone();
            move |n, _, cx| {
                let _ = view.update(cx, |this, cx| this.group_by(Grouping::ALL[n], cx));
            }
        });
        let label = if self.running.is_some() { "Cancel" } else { "Rescan all" };
        let rescan = glass.button("rescan", label, 96., BAR - 8., move |_, cx| {
            let _ = view.update(cx, |this, cx| this.rescan_or_cancel(cx));
        });
        div()
            .absolute()
            .left(px(MARGIN))
            .right(px(PANEL + 2. * MARGIN))
            .bottom(px(MARGIN))
            .h(px(BAR))
            .occlude()
            .text_color(ink)
            .child(surface)
            .child(
                div()
                    .relative()
                    .size_full()
                    .pl(px(16.))
                    .pr(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(picker)
                    .child(div().flex_1().min_w_0().child(self.search.clone()))
                    .child(rescan),
            )
    }

    fn tooltip(&self, window: &Window, dark: bool) -> Option<impl IntoElement + use<>> {
        let item = &self.report.as_ref()?.items[self.hover?];
        let (title, detail) = data::names(item);
        let view = window.viewport_size();
        let at = self.mouse;
        let gap = px(16.);
        Some(
            div()
                .absolute()
                .map(|d| {
                    if at.x < view.width * 0.45 {
                        d.left(at.x + gap)
                    } else {
                        d.right(view.width - at.x + gap)
                    }
                })
                .map(|d| {
                    if at.y < view.height * 0.6 {
                        d.top(at.y + gap)
                    } else {
                        d.bottom(view.height - at.y + gap)
                    }
                })
                .max_w(px(360.))
                .px(px(12.))
                .py(px(9.))
                .rounded(px(10.))
                .bg(rgb(if dark { 0x23272f } else { 0xffffff }))
                .border_1()
                .border_color(rgb(if dark { 0x474d58 } else { 0xc2c6ce }))
                .text_color(rgb(if dark { 0xefefef } else { 0x191919 }))
                .child(heading(title))
                .child(format!("{}  {detail}", size_label(item.bytes)))
                .child(small(breakable(&item.path.display().to_string()))),
        )
    }

    fn empty_message(&self) -> Option<String> {
        if !self.groups.is_empty() {
            None
        } else if self.running.is_some() && self.report.is_none() {
            Some("Looking for developer files…".into())
        } else if !self.query.is_empty() {
            Some(format!("Nothing matches “{}”", self.query))
        } else if self.report.is_some() {
            Some("Nothing found".into())
        } else {
            Some("Not scanned yet. Choose Rescan all to start.".into())
        }
    }
}

/// The area blocks are laid out in, and the larger one they are painted in,
/// which continues under the glass.
fn areas(window: &Window) -> (Rect, Rect) {
    let s = window.viewport_size();
    let edge = MARGIN / 2.;
    let full = Rect::new(
        edge,
        edge,
        f32::from(s.width) - 2. * edge,
        f32::from(s.height) - 2. * edge,
    );
    let area = Rect {
        w: (full.w - PANEL - 1.5 * MARGIN).max(0.),
        h: (full.h - BAR - 1.5 * MARGIN).max(0.),
        ..full
    };
    (area, full)
}

fn is_dark(window: &Window) -> bool {
    matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// `+1.20 GB`, or `None` if it is too small to matter.
fn change_label(bytes: i64) -> Option<String> {
    let sign = if bytes < 0 { "−" } else { "+" };
    (bytes.unsigned_abs() >= 1024 * 1024)
        .then(|| format!("{sign}{}", size_label(bytes.unsigned_abs())))
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn ago(time: SystemTime) -> String {
    let minutes = time.elapsed().unwrap_or_default().as_secs() / 60;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes} min ago"),
        60..1440 => format!("{} h ago", minutes / 60),
        1440..2880 => "yesterday".into(),
        2880..86_400 => format!("{} days ago", minutes / 1440),
        86_400..1_051_200 => format!("{} months ago", minutes / 43_800),
        _ => format!("{} years ago", minutes / 525_600),
    }
}

/// Lets a long path wrap after each folder.
fn breakable(path: &str) -> String {
    path.replace('\\', "\\\u{200b}")
}

fn heading(text: impl Into<SharedString>) -> AnyElement {
    div().font_weight(FontWeight::SEMIBOLD).child(text.into()).into_any_element()
}

fn big(text: String) -> AnyElement {
    div().text_size(px(32.)).line_height(px(40.)).font_weight(FontWeight::BOLD).child(text).into_any_element()
}

fn small(text: impl Into<SharedString>) -> AnyElement {
    div().text_size(px(12.)).child(text.into()).into_any_element()
}

fn tiny(text: String) -> impl IntoElement {
    div().text_size(px(SMALL)).child(text)
}

fn rule(ink: Rgba) -> AnyElement {
    div().h(px(1.)).flex_none().my(px(4.)).bg(ink).opacity(0.18).into_any_element()
}

fn swatch(color: Rgba) -> impl IntoElement {
    div().size(px(SWATCH)).flex_none().rounded(px(4.)).bg(color)
}

/// What is left of a list row for its text, next to the size and the change.
fn room(bytes: &str, change: Option<&str>, window: &Window) -> f32 {
    let change = change.map_or(0., |c| map::width_of(c, SMALL, window) + ROW_GAP);
    ROW - map::width_of(bytes, TEXT, window) - ROW_GAP - change - 1.
}

/// A clickable line in a list that can also be reached and pressed with the keyboard.
fn row(id: (&'static str, usize), ink: Rgba) -> Stateful<Div> {
    let tint = |a| Hsla::from(ink).opacity(a);
    div()
        .id(id)
        .w_full()
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(ROW_GAP))
        .rounded(px(8.))
        .cursor_pointer()
        .tab_index(0)
        .hover(move |s| s.bg(tint(0.10)))
        .focus(move |s| s.bg(tint(0.16)))
}

impl Render for Sweep {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.tick_bench(window, cx);
        if self.animating() {
            window.request_animation_frame();
        } else if !self.opening && self.bench.is_none() {
            self.zoom = None;
        }

        let dark = is_dark(window);
        let glass =
            Glass { strength: (self.settings.strength / 100.) as f32, solid: self.settings.solid };
        match (&self.screen, self.screen_since) {
            (None, _) => self.screen_since = None,
            (Some(_), None) => self.screen_since = Some(Instant::now()),
            _ => {}
        }
        let morphed = self.morph.as_ref().map_or(1., |m| self.eased(m.start, MORPH));
        if morphed >= 1. {
            self.morph = None;
        }
        if morphed < 1. || self.screen_progress() < 1. {
            window.request_animation_frame();
        }
        let ink = rgb(if dark { 0xefefef } else { 0x191919 });
        let (mut blocks, mut headers) = self.layout(window);
        let areas = areas(window);
        let looks: Vec<Look> = blocks
            .iter_mut()
            .map(|b| {
                let color = pick(self.groups[b.group].color, dark);
                let fill = map::extend(b.rect, areas.0, areas.1);
                let new = Look { rect: b.rect, fill, color };
                let (Some(morph), Some(report)) = (&self.morph, &self.report) else { return new };
                let Some(old) = morph.from.get(&report.items[b.item].path) else {
                    b.alpha *= morphed;
                    return new;
                };
                b.rect = old.rect.lerp(new.rect, morphed);
                Look {
                    rect: b.rect,
                    fill: old.fill.lerp(fill, morphed),
                    color: map::mix(old.color, color, morphed),
                }
            })
            .collect();
        for header in &mut headers {
            header.alpha *= morphed;
        }
        self.painted = blocks
            .iter()
            .zip(&looks)
            .filter(|(b, _)| b.alpha > 0.5)
            .map(|(b, look)| (b.item, *look))
            .collect();
        let selected = self.selected_item().map(|i| &i.path);
        let paint = |(b, look): (&Block, &Look)| {
            let report = self.report.as_ref()?;
            let lit = self.hover == Some(b.item) || selected == Some(&report.items[b.item].path);
            let chosen = self.chosen.contains(&report.items[b.item].path);
            Some(map::Paint::new(b, look.color, report, look.fill, lit, chosen))
        };
        let paints: Vec<map::Paint> = blocks.iter().zip(&looks).filter_map(paint).collect();
        let titles: Vec<map::Title> =
            headers.iter().map(|h| map::Title::new(h, &self.groups[h.group])).collect();
        let message = self.empty_message().map(|text| {
            div()
                .absolute()
                .left(px(areas.0.x))
                .top(px(areas.0.y))
                .w(px(areas.0.w))
                .h(px(areas.0.h))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(17.))
                .child(text)
        });

        div()
            .relative()
            .size_full()
            .font_family(map::FONT)
            .text_size(px(TEXT))
            .line_height(px(18.))
            .text_color(ink)
            .bg(rgb(if dark { 0x0d1016 } else { 0xf2f4f8 }))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(
                div()
                    .id("treemap")
                    .absolute()
                    .inset_0()
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                        let hover = this.hit(e.position, window).map(|(_, item)| item);
                        if hover.is_some() || hover != this.hover {
                            this.mouse = e.position;
                            this.hover = hover;
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|this, over: &bool, _, cx| {
                        if !over && this.hover.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, window, cx| {
                            this.click(e.position, window, cx);
                        }),
                    )
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |_, _, window, cx| map::paint(paints, titles, ink.into(), window, cx),
                        )
                        .size_full(),
                    ),
            )
            .children(message)
            // Not drawn below the Review screen, so the keyboard can't reach them there.
            .when(self.screen.is_none(), |d| {
                d.child(self.panel(glass, window, cx))
                    .child(self.bar(glass, window, cx))
                    .children(self.tooltip(window, dark))
            })
            .children(self.cleaning_screen(glass, window, cx))
    }
}

fn main() {
    let _ = log::set_logger(&StderrLog).map(|_| log::set_max_level(log::LevelFilter::Warn));
    Application::new().run(|cx: &mut App| {
        let settings = store::folder().map(|f| Settings::load(&f)).unwrap_or_default();
        // Before the window opens, so that it doesn't flash in the wrong theme.
        settings.apply_theme();
        let bounds = Bounds::centered(None, size(px(1180.), px(760.)), cx);
        let options = WindowOptions {
            window_bounds: Some(if std::env::var_os("SWEEP_BENCH").is_some() {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            }),
            window_min_size: Some(size(px(960.), px(600.))),
            ..Default::default()
        };
        let opened = cx.open_window(options, |window, cx| {
            window.set_window_title("Sweep");
            cx.new(|cx| Sweep::new(settings, window, cx))
        });
        if let Err(e) = opened {
            eprintln!("could not open the window: {e}");
            cx.quit();
        }
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
