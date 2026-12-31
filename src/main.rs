#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Shows what takes up space on this PC as liquid in a glass tube, and cleans what is chosen.
//! Only `cleaning.rs` can start removing something, through the `sweep-clean` crate.
//!
//! `sweep [folder...]` scans and cleans only in those folders and doesn't save the scan.
mod browse;
mod cleaning;
mod data;
mod extras;
mod platform;
mod projects;
mod scanning;
mod settings;
mod settings_page;
mod store;
mod suggest;
mod tube;
mod ui;
mod updates;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::sync::mpsc::{TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime};

use cleaning::Screen;
use data::{About, Changes, Group, Grouping};
use glassloom::{
    GlassButton, GlassTextField, GlassTextInputBorderShape,
    gpui::{
        AnyElement, App, Application, Bounds, Context, Entity, FocusHandle, Focusable, Image, ImageFormat,
        KeyDownEvent, MouseButton, Render, ScrollHandle, TitlebarOptions, UniformListScrollHandle, Window, WindowBounds,
        WindowControlArea, WindowOptions, div, img, prelude::*, px, rgb, size,
    },
};
use platform::{Os, Platform};
use projects::Worked;
use scanning::Running;
use settings::{Settings, Startup};
use settings_page::Section;
use sweep_clean::{CAN_CLEAN, Keeps};
use sweep_scan::{Item, Options, Progress, Report, Rules, rescan, scan, size_label};
use ui::{GROUND, INK, Motion, icon, press, white};
use updates::Updates;

const TITLE_BAR: f32 = 44.;
const SIDE: f32 = 28.;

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

/// Where each list is scrolled to.
#[derive(Clone, Default)]
struct Scrolls {
    groups: UniformListScrollHandle,
    items: UniformListScrollHandle,
    details: ScrollHandle,
    /// The lists of a page or dialog.
    page: ScrollHandle,
    second: ScrollHandle,
    third: ScrollHandle,
}

/// The space a page has.
#[derive(Clone, Copy)]
struct Fit {
    /// Without the margins at the sides.
    width: f32,
    /// Little height, so everything is a bit smaller.
    compact: bool,
    /// Little width, so gaps are smaller.
    narrow: bool,
}

impl Fit {
    fn of(window: &Window) -> Self {
        let size = window.viewport_size();
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        Self { width: width - 2. * SIDE, compact: height <= 680., narrow: width < 1080. }
    }

    fn gap(self) -> f32 {
        if self.narrow { 20. } else { 28. }
    }

    /// The widths of a list and the panel next to it.
    fn columns(self) -> (f32, f32) {
        let left = (self.width - self.gap()) * 5. / 12.;
        (left, self.width - self.gap() - left)
    }

    fn pick(self, normal: f32, compact: f32) -> f32 {
        if self.compact { compact } else { normal }
    }
}

struct Sweep {
    focus: FocusHandle,
    search: Entity<GlassTextField>,
    scrolls: Scrolls,
    motion: Motion,
    /// Folders given on the command line. Empty means every drive.
    only: Vec<PathBuf>,
    report: Option<Report>,
    /// When everything was last scanned.
    scanned: Option<SystemTime>,
    changes: Option<Changes>,
    running: Option<Running>,
    /// Whether the page with the running scan is shown.
    watching: bool,
    problem: Option<String>,
    /// What the user marked as Keep. If the list can't be read, cleaning is off.
    keeps: Result<Keeps, String>,
    /// Items to clean. Always empty at the start.
    chosen: HashSet<PathBuf>,
    /// What is shown instead of or on top of Browse, such as the Review.
    screen: Option<Screen>,
    /// Shows the folders that couldn't be read.
    unread: bool,
    /// When projects were last worked on.
    worked: Worked,
    /// The window was closed during a cleaning and quits once that has stopped.
    closing: bool,

    grouping: Grouping,
    query: String,
    /// The drive whose folders are shown, or `None` for all drives.
    drive: Option<PathBuf>,
    /// Free and total bytes of the scanned drives.
    space: HashMap<PathBuf, (u64, u64)>,
    /// Worked out from the things above. See `regroup`.
    groups: Vec<Group>,
    /// The key of the selected group in each grouping. The largest one if there is none.
    current: HashMap<Grouping, String>,
    /// The item whose details are shown.
    selected: Option<PathBuf>,
    /// The group whose small items are shown although they are hidden otherwise.
    small_shown: Option<String>,

    settings: Settings,
    /// The part of the settings that is shown, or `None` if they are closed.
    section: Option<Section>,
    /// The open question in the FAQ.
    question: Option<usize>,
    /// What was copied last in the settings.
    copied: Option<&'static str>,
    /// Something about the settings that went wrong.
    settings_problem: Option<String>,
    /// The settings now include places the last scan left out.
    stale: bool,
    settings_readable: bool,
    updates: Updates,
}

impl Sweep {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Closing while something is being removed only stops after the current item.
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            view.update(cx, |this, _| match &this.screen {
                Some(Screen::Working { progress, .. }) => {
                    progress.stop();
                    this.closing = true;
                    false
                }
                _ => true,
            })
            .unwrap_or(true)
        });
        // The title bar is dimmed in the background, and settings of the system may have changed.
        cx.observe_window_activation(window, |_, _, cx| {
            ui::read_system_settings();
            cx.notify();
        })
        .detach();
        let focus = cx.focus_handle().tab_stop(false);
        window.focus(&focus);
        // Happens when a button disappears after it was pressed. Keys would stop working.
        cx.on_focus_lost(window, |this, window, _| window.focus(&this.focus)).detach();
        let search = cx.new(|cx| {
            GlassTextField::new("Search", window, cx)
                .height(px(52.))
                .border_shape(GlassTextInputBorderShape::RoundedRectangle(px(6.)))
        });
        cx.observe(&search, |this, field, cx| {
            let query = field.read(cx).text().trim().to_string();
            if query != this.query {
                this.query = query;
                this.selected = None;
                this.regroup();
                this.scroll_to_top();
            }
            cx.notify();
        })
        .detach();
        let loaded = store::folder().map_or(Ok(Settings::default()), |f| Settings::load(&f));
        let settings_readable = loaded.is_ok();
        let settings = loaded.clone().unwrap_or_default();
        settings_page::follow(&settings);
        let mut this = Self {
            focus,
            search,
            scrolls: Scrolls::default(),
            motion: Motion::default(),
            only: std::env::args_os().skip(1).map(PathBuf::from).collect(),
            report: None,
            scanned: None,
            changes: None,
            running: None,
            watching: false,
            problem: None,
            keeps: match store::folder() {
                // Without the settings, nobody knows which folders have to be left alone.
                _ if loaded.is_err() => Err(format!("the settings can't be read: {}", loaded.unwrap_err())),
                Some(folder) => Keeps::load(folder.join("keep.json"))
                    .map_err(|e| format!("the Keep list can't be read: {e}")),
                None => Err("there is no folder for the Keep list".into()),
            },
            chosen: HashSet::new(),
            screen: None,
            unread: false,
            worked: Worked::new(),
            closing: false,
            grouping: settings.view,
            query: String::new(),
            drive: None,
            space: HashMap::new(),
            groups: Vec::new(),
            current: HashMap::new(),
            selected: None,
            small_shown: None,
            settings,
            section: None,
            question: Some(0),
            copied: None,
            settings_problem: None,
            stale: false,
            settings_readable,
            updates: Updates::load(),
        };
        this.watch_updates(cx);
        if this.only.is_empty()
            && let Some(saved) = store::folder().and_then(|f| store::load(&f))
        {
            let mut report = saved.report;
            this.narrow(&mut report);
            this.report = Some(report);
            this.scanned = Some(saved.scanned);
            this.worked = saved.worked;
            this.regroup();
            const DAY: Duration = Duration::from_secs(24 * 60 * 60);
            // The last result stays on screen until the new one is there.
            if match this.settings.startup {
                Startup::Always => true,
                Startup::Daily => saved.scanned.elapsed().is_ok_and(|age| age > DAY),
                Startup::Ask => false,
            } {
                this.start_scan(None, cx);
            }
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
        let Some(roots) = self.roots() else {
            self.problem = Some("None of the drives that are on in the settings is there.".into());
            self.watching = false;
            cx.notify();
            return;
        };
        let progress = Arc::new(Progress::default());
        self.running = Some(Running::new(progress.clone(), part.as_ref().map(|p| p.0.clone())));
        let (send, receive) = channel();
        let whole = part.is_none();
        let options = Options { roots, skip: self.settings.skip.clone(), ..Default::default() };
        // A scan of more or fewer places says nothing about what changed.
        let widened = whole && std::mem::take(&mut self.stale);
        let old = self.report.clone();
        let work = move || {
            let rules = Rules::built_in();
            let result = match (part, old) {
                (Some((_, folders)), Some(old)) => rescan(&rules, &old, &folders, &options, &progress),
                _ => scan(&rules, &options, &progress),
            };
            let result = result.map(|report| {
                let worked = projects::last_worked(&report, &options.skip);
                (report, worked)
            });
            let _ = send.send(result);
        };
        if let Err(e) = std::thread::Builder::new().name("scan".into()).spawn(work) {
            self.running = None;
            self.watching = false;
            self.problem = Some(format!("The scan could not start: {e}"));
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let result = receive.try_recv();
                let waiting = matches!(result, Err(TryRecvError::Empty));
                // Putting together what was found can take a while on a full drive.
                let look = this.update(cx, |this, _| this.due_look()).ok().flatten();
                let found = match look.filter(|_| waiting) {
                    Some(progress) => {
                        static RULES: LazyLock<Rules> = LazyLock::new(Rules::built_in);
                        let look = async move { progress.so_far(&RULES) };
                        Some(cx.background_executor().spawn(look).await)
                    }
                    None => None,
                };
                let updated = this.update(cx, |this, cx| {
                    if let (Some(found), Some(running)) = (found, &mut this.running) {
                        running.found = found;
                        running.looked = Some(Instant::now());
                    }
                    match result {
                        Ok(result) => {
                            let done = result.is_some();
                            this.finish_scan(result, whole, widened);
                            if done && this.section.is_none() {
                                this.scan_if_stale(cx);
                            }
                        }
                        Err(TryRecvError::Empty) => {}
                        Err(TryRecvError::Disconnected) => {
                            this.running = None;
                            this.watching = false;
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

    fn finish_scan(&mut self, result: Option<(Report, Worked)>, whole: bool, widened: bool) {
        self.running = None;
        self.watching = false;
        // Nothing comes back from a cancelled scan, so the previous result stays.
        let Some((mut report, worked)) = result else {
            self.stale |= widened;
            return;
        };
        // The settings may have changed in the meantime.
        self.narrow(&mut report);
        self.worked = worked;
        if whole {
            self.scanned = Some(SystemTime::now());
        }
        let old = self.report.as_ref().filter(|_| !widened);
        self.changes = old.map(|old| Changes::between(old, &report));
        if self.only.is_empty()
            && let (Some(folder), Some(scanned)) = (store::folder(), self.scanned)
            && let Err(e) = store::save(&folder, scanned, &report, &self.worked)
        {
            self.problem = Some(format!("This scan could not be saved: {e}"));
        }
        self.report = Some(report);
        self.regroup();
        self.forget_missing();
    }

    /// Works out the groups again.
    fn regroup(&mut self) {
        let Some(report) = &self.report else { return };
        let none = Changes::default();
        let nothing = Keeps::default();
        let about = About {
            changes: self.changes.as_ref().unwrap_or(&none),
            keeps: self.keeps.as_ref().unwrap_or(&nothing),
            worked: &self.worked,
            drive: self.drive.as_deref(),
        };
        self.groups = data::groups(report, &about, self.grouping, &self.query);
        self.space = report.roots.iter().filter_map(|r| Some((r.clone(), Os::space(r)?))).collect();
        if self.selected_item().is_none() {
            self.selected = None;
        }
    }

    /// The position of the group whose items are shown.
    fn current(&self) -> Option<usize> {
        let key = self.current.get(&self.grouping);
        let found = key.and_then(|key| self.groups.iter().position(|g| g.key == *key));
        found.or((!self.groups.is_empty()).then_some(0))
    }

    fn current_group(&self) -> Option<&Group> {
        self.groups.get(self.current()?)
    }

    /// The selected item, if the current group holds it.
    fn selected_item(&self) -> Option<&Item> {
        let (path, report) = (self.selected.as_ref()?, self.report.as_ref()?);
        let mut items = self.current_group()?.items.iter().map(|i| &report.items[*i]);
        items.find(|i| i.path == *path)
    }

    /// Drives that something was found on, if there are several.
    fn drives(&self) -> Vec<PathBuf> {
        let Some(report) = &self.report else { return Vec::new() };
        let holds = |root: &&PathBuf| report.items.iter().any(|i| sweep_scan::is_within(&i.path, root));
        let drives: Vec<PathBuf> = report.roots.iter().filter(holds).cloned().collect();
        if drives.len() > 1 { drives } else { Vec::new() }
    }

    // Actions

    fn show_group(&mut self, group: usize, cx: &mut Context<Self>) {
        if let Some(group) = self.groups.get(group) {
            self.current.insert(self.grouping, group.key.clone());
            self.selected = None;
            self.scrolls.items = UniformListScrollHandle::new();
            self.scrolls.details = ScrollHandle::new();
        }
        cx.notify();
    }

    fn scroll_to_top(&mut self) {
        self.scrolls = Scrolls::default();
    }

    /// How many items of a group are shown. The others are at its end and too small.
    fn shown(&self, group: &Group) -> usize {
        let Some(report) = &self.report else { return 0 };
        if !self.query.is_empty() || self.small_shown.as_ref() == Some(&group.key) {
            return group.items.len();
        }
        let least = self.settings.least();
        group.items.iter().take_while(|i| report.items[**i].bytes >= least).count()
    }

    fn group_by(&mut self, grouping: Grouping, cx: &mut Context<Self>) {
        self.grouping = grouping;
        self.selected = None;
        self.scroll_to_top();
        self.regroup();
        cx.notify();
    }

    fn show_drive(&mut self, drive: Option<PathBuf>, cx: &mut Context<Self>) {
        self.drive = drive;
        self.current.remove(&Grouping::Drive);
        self.group_by(Grouping::Drive, cx);
    }

    /// Shows the scan that is running, or starts one.
    fn rescan_all(&mut self, cx: &mut Context<Self>) {
        self.unread = false;
        if self.running.is_none() {
            self.start_scan(None, cx);
        }
        self.watching = self.running.as_ref().is_some_and(|r| r.group.is_none());
        cx.notify();
    }

    fn stop_scan(&mut self, cx: &mut Context<Self>) {
        if let Some(running) = &self.running {
            running.progress.cancel();
        }
        self.watching = false;
        cx.notify();
    }

    fn rescan_group(&mut self, cx: &mut Context<Self>) {
        let (Some(open), Some(report)) = (self.current_group(), &self.report) else { return };
        // The whole group, even if a search is hiding part of it.
        let nothing = Keeps::default();
        let about = About {
            changes: &Changes::default(),
            keeps: self.keeps.as_ref().unwrap_or(&nothing),
            worked: &self.worked,
            drive: self.drive.as_deref(),
        };
        let all = data::groups(report, &about, self.grouping, "");
        if let Some(group) = all.into_iter().find(|g| g.key == open.key) {
            self.start_scan(Some((group.name, group.folders)), cx);
        }
    }

    fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.search.update(cx, |field, cx| field.set_text("", cx));
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let browsing = self.section.is_none() && self.screen.is_none() && !self.unread && !self.watching && self.report.is_some();
        match key {
            "escape" if self.section.is_some() => self.close_settings(cx),
            "escape" if self.unread => {
                self.unread = false;
                cx.notify();
            }
            "escape" if self.screen.is_some() => self.close_cleaning(cx),
            "escape" if browsing => {
                if self.selected.take().is_none() {
                    self.clear_search(cx);
                    window.focus(&self.focus);
                }
                cx.notify();
            }
            "f" if browsing && event.keystroke.modifiers.secondary() => {
                window.focus(&self.search.focus_handle(cx));
            }
            "f5" if browsing => self.rescan_all(cx),
            _ => {
                ui::used_keyboard(true);
                GlassButton::handle_tab(event, window, cx);
                cx.notify();
            }
        }
    }

    // Drawing

    fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        static MARK: LazyLock<Arc<Image>> = LazyLock::new(|| {
            let bytes = include_bytes!("../assets/mark.png").to_vec();
            Arc::new(Image::from_bytes(ImageFormat::Png, bytes))
        });
        let active = window.is_window_active();
        let ink = rgb(if active { INK } else { 0x7f8996 });
        let control = move |area: WindowControlArea, sign: &'static str, lit: u32| {
            div()
                .id(sign)
                .group(sign)
                .relative()
                .occlude()
                .w(px(46.))
                .h(px(TITLE_BAR))
                .flex()
                .items_center()
                .justify_center()
                .window_control_area(area)
                .child(
                    div()
                        .absolute()
                        .top(px(6.))
                        .bottom(px(6.))
                        .left(px(3.))
                        .right(px(3.))
                        .rounded(px(16.))
                        .group_hover(sign, move |s| {
                            s.bg(if lit == 0 { white(0.16) } else { rgb(lit).into() })
                        }),
                )
                .child(div().relative().child(icon(sign, 12., ink)))
        };
        let busy = match &self.screen {
            Some(Screen::Working { .. } | Screen::Checking { .. }) => true,
            Some(Screen::Extra(extra)) => extra.busy(),
            _ => self.watching || (self.report.is_none() && self.only.is_empty()),
        };
        let update = self.update_button("update", 30., cx).map(|b| div().occlude().mr(px(8.)).child(b));
        let view = cx.weak_entity();
        let past = move |_: &mut Window, cx: &mut App| drop(view.update(cx, Self::show_history));
        let settings = {
            let view = cx.weak_entity();
            move |_: &mut Window, cx: &mut App| drop(view.update(cx, Self::open_settings))
        };
        let round = |id: &'static str, act: ui::Pressed| press(
            id,
            16.,
            |d| {
                d.group(id)
                    .occlude()
                    .w(px(40.))
                    .h(px(32.))
                    .mx(px(3.))
                    .rounded(px(16.))
                    .hover(|s| s.bg(white(0.16)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(id, 18., ink))
            },
            act,
        );
        let (settings, history) = (round("settings", Box::new(settings)), round("history", Box::new(past)));
        div()
            .relative()
            .flex_none()
            .h(px(TITLE_BAR))
            .flex()
            .items_center()
            .child(
                div()
                    .id("drag")
                    // Otherwise the window takes the click as one on itself, to get the focus, and
                    // Windows never gets to move it.
                    .occlude()
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag)
                    .pl(px(Os::WINDOW_BUTTONS.map_or(SIDE, |_| 84.)))
                    // Windows moves the window by itself, because of the control area.
                    .when(Os::WINDOW_BUTTONS.is_some(), |d| {
                        d.on_mouse_down(MouseButton::Left, |event, window, _| match event.click_count {
                            2 => window.titlebar_double_click(),
                            _ => window.start_window_move(),
                        })
                    })
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        img(MARK.clone())
                            .size(px(22.))
                            .when(!active, |d| d.grayscale(true).opacity(0.6)),
                    )
                    .child(div().font_weight(ui::MEDIUM).text_color(ink).child("SDK Sweep")),
            )
            .children(update)
            .child(settings.enabled(!busy || self.report.is_none() && !self.watching).tip("Settings"))
            .children(CAN_CLEAN.then(|| history.enabled(!busy).tip("History")))
            .map(|bar| {
                if Os::WINDOW_BUTTONS.is_some() {
                    return bar.pr(px(12.));
                }
                bar.child(div().w(px(1.)).h(px(16.)).mx(px(7.)).bg(white(0.18)))
                    .child(control(WindowControlArea::Min, "minimize", 0))
                    .child(control(
                        WindowControlArea::Max,
                        if window.is_maximized() { "restore" } else { "maximize" },
                        0,
                    ))
                    .child(control(WindowControlArea::Close, "close", 0xd13438))
            })
    }

    /// What fills the window below the title bar.
    fn page(&mut self, fit: Fit, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.watching && self.running.is_some() {
            return self.scan_page(fit, cx);
        }
        if let Some(section) = self.section {
            return self.settings_page(section, fit, cx);
        }
        if let Some(page) = self.cleaning_page(fit, cx) {
            return page;
        }
        if self.report.is_none() {
            return self.welcome_page(fit, cx);
        }
        self.browse_page(fit, window, cx)
    }

    fn dialog(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.section.is_some() || self.watching {
            None
        } else if self.unread {
            Some(self.unread_dialog(window, cx))
        } else {
            self.cleaning_dialog(window, cx)
        }
    }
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

impl Render for Sweep {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.motion.next_frame();
        let fit = Fit::of(window);
        let dialog = self.dialog(window, cx);
        let (bar, page) = ui::behind(dialog.is_some(), || {
            (self.title_bar(window, cx).into_any_element(), self.page(fit, window, cx))
        });
        if self.motion.moving() {
            window.request_animation_frame();
        }
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .font(ui::font())
            .text_size(px(14.))
            .line_height(px(19.))
            .text_color(rgb(INK))
            .bg(rgb(GROUND))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .capture_any_mouse_down(|_, _, _| ui::used_keyboard(false))
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(SIDE))
                    .pb(px(fit.pick(24., 16.)))
                    .flex()
                    .flex_col()
                    .child(page),
            )
            .children(dialog.map(|dialog| {
                div()
                    .absolute()
                    .top(px(TITLE_BAR))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .p(px(24.))
                    .occlude()
                    .bg(glassloom::gpui::rgba(0x07090c94))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(dialog)
            }))
    }
}

fn main() {
    let _ = log::set_logger(&StderrLog).map(|_| log::set_max_level(log::LevelFilter::Warn));
    ui::read_system_settings();
    Application::new().with_assets(ui::Icons).run(|cx: &mut App| {
        Os::set_up(cx);
        // Before the window opens, so that it doesn't flash in a light theme.
        glassloom::gpui::set_app_appearance(Some(glassloom::gpui::WindowAppearance::Dark));
        if let Err(e) = cx.text_system().add_fonts(ui::fonts()) {
            log::warn!("could not load the fonts: {e}");
        }
        let bounds = Bounds::centered(None, size(px(1180.), px(760.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(960.), px(600.))),
            titlebar: Some(TitlebarOptions {
                title: Some("SDK Sweep".into()),
                appears_transparent: true,
                traffic_light_position: Os::WINDOW_BUTTONS,
            }),
            ..Default::default()
        };
        let opened = cx.open_window(options, |window, cx| {
            window.set_window_title("SDK Sweep");
            cx.new(|cx| Sweep::new(window, cx))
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
