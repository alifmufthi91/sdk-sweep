//! The settings, the Keep list, the FAQ and what Sweep is.
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use glassloom::gpui::{
    AnyElement, App, ClipboardItem, Context, Div, Image, ImageFormat, PathPromptOptions, SharedString, Window, div,
    img, prelude::*, px, rgb,
};
use sweep_clean::{CAN_CLEAN, ONLY_BIN};
use sweep_scan::{Report, fixed_drives, is_within, size_label};

use crate::platform::{Os, Platform};
use crate::cleaning::Screen;
use crate::data::{self, Grouping};
use crate::extras::page_head;
use crate::projects;
use crate::settings::{Settings, Startup, add_folder};
use crate::ui::{
    self, Face, INK, Kind, LENS, LIGHT, MEDIUM, WARN, button, icon, line, mute, options, press, raised, scroller,
    sheet, short, sized_button, switch, tight, white,
};
use crate::{Fit, Sweep, grouped, store};

const MAKER: &str = "Kienz";
const CONTACT: &str = "alif.mufthi@gmail.com";
const VERSION: &str = concat!("SDK Sweep ", env!("CARGO_PKG_VERSION"));
/// Made by `assets/make_licenses.py`.
const LICENSES: &str = include_str!("../assets/licenses.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Scanning,
    Projects,
    View,
    Cleaning,
    Keep,
    Faq,
    About,
}

impl Section {
    const ALL: [Self; 7] =
        [Self::Scanning, Self::Projects, Self::View, Self::Cleaning, Self::Keep, Self::Faq, Self::About];

    fn label(self) -> &'static str {
        match self {
            Self::Scanning => "Scanning",
            Self::Projects => "Projects",
            Self::View => "View",
            Self::Cleaning => "Cleaning",
            Self::Keep => "Keep list",
            Self::Faq => "FAQ",
            Self::About => "About",
        }
    }
}

const FAQ: [(&str, &str); 9] = [
    (
        "Does scanning remove anything?",
        "No. Scanning only looks. Files are removed only after you choose them and confirm on the Review page.",
    ),
    (
        "What does “Safe to clean” mean?",
        "Caches and build output that your tools download or build again when they need them. The next install or \
         build can take longer.",
    ),
    (
        "What is the difference between “Deleted for good” and “Recycle Bin”?",
        "Deleted for good frees the space right away and cannot be undone. Items in the Recycle Bin can be restored, \
         but the space is free only after you empty the bin.",
    ),
    (
        "Can I get something back?",
        "Yes, if it went to the Recycle Bin and you have not emptied it. Open History, pick the cleaning and press \
         Restore.",
    ),
    (
        "Why can I not tick an SDK?",
        "Deleting its folder can leave settings behind that break other tools. Open the SDK and press Uninstall, so \
         its own uninstaller can do it properly.",
    ),
    (
        "Why was something not cleaned?",
        "Usually because a program is using it, or Windows denied access. Close the program and press Try again.",
    ),
    (
        "What does Keep do?",
        "SDK Sweep never suggests or cleans an item that you keep. You find them all under Settings, Keep list.",
    ),
    (
        "Why does a project count as idle?",
        "Nothing in it has changed for a while. You set how long under Settings, Projects.",
    ),
    (
        "Does SDK Sweep go online?",
        "Only for its own updates. Once a day it asks GitHub for the newest version, and it downloads one only when you \
         press Update. GitHub sees your internet address, like any website, but nothing about your files. You can turn \
         this off under Settings, About.",
    ),
];

/// The questions for macOS, where things only go to the Trash.
const FAQ_ONLY_BIN: [(&str, &str); 10] = [
    FAQ[0],
    FAQ[1],
    (
        "Where does it go?",
        "To the Trash. SDK Sweep never deletes anything for good on a Mac. The space is free once you empty the Trash.",
    ),
    (
        "Can I get something back?",
        "Yes, until you empty the Trash. Open History, pick the cleaning and press Restore. If that isn't possible, \
         open the Trash and drag the folder back to where it was.",
    ),
    (
        "Why can I not remove an SDK?",
        "Uninstalling isn't available on macOS yet. Use the tool that installed it, such as Homebrew, or its own \
         instructions.",
    ),
    (
        "Why was something not cleaned?",
        "Usually because a program is using it, or because it is synced with a cloud service or outside your home \
         folder. The Review page and the result say which. Close the program and press Try again.",
    ),
    FAQ[6],
    (
        "Why could some folders not be read?",
        "macOS asks before an app looks into places such as Documents, and keeps some to itself. You can allow more \
         in System Settings, Privacy & Security, Full Disk Access.",
    ),
    (
        "Why is the size different from what the Finder says?",
        "Files that exist under several names are counted once, and disk images count what they use instead of what \
         they could grow to. Copies that share their contents on the disk are counted in full.",
    ),
    (
        "Why does a project count as idle?",
        "Nothing in it has changed for a while. You set how long under Settings, Projects.",
    ),
];

/// Passes on what other parts need to know.
pub fn follow(settings: &Settings) {
    data::set_projects(settings.projects.clone(), settings.guess_projects);
    projects::set_idle(settings.idle_months);
}

/// Which list a chosen folder goes to.
#[derive(Clone, Copy)]
enum List {
    Skip,
    Projects,
}

impl Sweep {
    /// The places to scan. Empty means every drive, `None` that there is none.
    pub fn roots(&self) -> Option<Vec<PathBuf>> {
        if !self.only.is_empty() || self.settings.off_drives.is_empty() {
            return Some(self.only.clone());
        }
        let off = |drive: &PathBuf| self.settings.off_drives.contains(drive);
        let on: Vec<PathBuf> = fixed_drives().into_iter().filter(|d| !off(d)).collect();
        (!on.is_empty()).then_some(on)
    }

    /// Takes out what the settings leave out.
    pub fn narrow(&self, report: &mut Report) {
        let mut settings = self.settings.clone();
        if !self.only.is_empty() {
            settings.off_drives.clear();
        }
        report.items.retain(|i| !settings.leaves_out(&i.path));
        report.roots.retain(|r| !settings.leaves_out(r));
        let before = report.unread.len();
        report.unread.retain(|u| !settings.leaves_out(&u.path));
        report.unreadable = report.unreadable.saturating_sub((before - report.unread.len()) as u64);
    }

    /// Scans again if the settings include more than the last scan did.
    pub fn scan_if_stale(&mut self, cx: &mut Context<Self>) {
        if self.stale && self.report.is_some() && self.running.is_none() {
            self.start_scan(None, cx);
        }
    }

    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        if self.section.is_some() {
            return;
        }
        self.section = Some(Section::Scanning);
        self.copied = None;
        self.settings_problem = None;
        self.scrolls.details = Default::default();
        cx.notify();
    }

    pub fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.section = None;
        self.scrolls.details = Default::default();
        // Suggestions follow the settings.
        if let Some(Screen::Extra(extra)) = &self.screen
            && let Some(goal) = extra.goal()
        {
            self.set_goal(goal, cx);
        }
        self.scan_if_stale(cx);
        cx.notify();
    }

    /// Changes a setting, saves it and lets everything follow.
    fn change(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let old = self.settings.clone();
        change(&mut self.settings);
        if self.settings == old {
            return;
        }
        let saved = store::folder().map(|f| self.settings.save(&f));
        self.settings_problem = match saved {
            Some(Ok(())) => None,
            Some(Err(e)) => Some(format!("This could not be saved: {e}")),
            None => Some("This could not be saved, because there is no folder for it.".into()),
        };
        follow(&self.settings);
        self.small_shown = None;
        let new = &self.settings;
        if (&old.off_drives, &old.skip) != (&new.off_drives, &new.skip) {
            // Places that are left out now go at once. Others need a scan, and so does
            // the size of anything around a folder to skip.
            let more = old.off_drives.iter().any(|d| !new.off_drives.contains(d))
                || old.skip.iter().any(|s| !new.leaves_out(s));
            let holds = |i: &sweep_scan::Item| new.skip.iter().any(|s| is_within(s, &i.path));
            self.stale |= more || self.report.iter().flat_map(|r| &r.items).any(holds);
            if let Some(mut report) = self.report.take() {
                self.narrow(&mut report);
                self.report = Some(report);
            }
            self.changes = None;
            if self.drive.as_ref().is_some_and(|d| self.settings.leaves_out(d)) {
                self.drive = None;
            }
        }
        self.regroup();
        self.forget_missing();
        let places = |s: &Settings| (s.projects.clone(), s.guess_projects);
        if places(&old) != places(&self.settings)
            && let Some(report) = self.report.clone()
        {
            // Other folders count as projects now, so their last activity isn't known yet.
            let skip = self.settings.skip.clone();
            self.in_background(
                move || projects::last_worked(&report, &skip),
                |this, worked, _| {
                    if let Some(worked) = worked {
                        this.worked = worked;
                        this.regroup();
                    }
                },
                cx,
            );
        }
        cx.notify();
    }

    fn pick_folder(&mut self, list: List, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add folder".into()),
        };
        let picked = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update(cx, |this, cx| {
                for path in paths {
                    if path.parent().is_none() {
                        this.settings_problem = Some(match list {
                            List::Skip => "To skip a whole drive, turn it off above.".into(),
                            List::Projects => "Choose a folder on the drive, not the whole drive.".into(),
                        });
                        cx.notify();
                        continue;
                    }
                    this.change(
                        |s| match list {
                            List::Skip => add_folder(&mut s.skip, path),
                            // Folders in folders are fine here, for example for clients.
                            List::Projects if !s.projects.contains(&path) => s.projects.push(path),
                            List::Projects => {}
                        },
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    // Drawing

    pub fn settings_page(&self, section: Section, fit: Fit, cx: &mut Context<Self>) -> AnyElement {
        let kept = self.keeps.as_ref().map_or(0, |k| k.paths().len());
        let sections = Section::ALL.into_iter().filter(|s| CAN_CLEAN || *s != Section::Cleaning);
        let nav = sections.map(|s| {
            let on = s == section;
            let view = cx.weak_entity();
            let count = (s == Section::Keep && kept > 0).then(|| {
                div().relative().text_size(px(13.)).text_color(mute()).child(kept.to_string())
            });
            let look = |d: ui::Pressable| {
                d.w_full()
                    .h(px(46.))
                    .flex_none()
                    .rounded(px(16.))
                    .px(px(16.))
                    .map(|d| if on { d.child(raised(16.)) } else { d.hover(|s| s.bg(white(0.06))) })
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(15.))
                    .font_weight(MEDIUM)
                    .child(div().relative().flex_1().child(s.label()))
                    .children(count)
            };
            press(("section", s as usize), 16., look, move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.section = Some(s);
                    this.copied = None;
                    this.settings_problem = None;
                    this.scrolls.details = Default::default();
                    cx.notify();
                });
            })
        });
        let nav: Vec<_> = nav.collect();
        let content: Vec<AnyElement> = match section {
            Section::Scanning => self.scanning_settings(cx),
            Section::Projects => self.project_settings(cx),
            Section::View => self.view_settings(cx),
            Section::Cleaning => self.cleaning_settings(cx),
            Section::Keep => self.keep_list(cx),
            Section::Faq => self.faq(cx),
            Section::About => self.about(cx),
        };
        let parts = content.into_iter().enumerate().map(|(n, part)| {
            div().when(n > 0, |d| d.border_t_1().border_color(line())).child(part)
        });
        let view = cx.weak_entity();
        let back = move |_: &mut Window, cx: &mut App| drop(view.update(cx, Self::close_settings));
        let problem = self.settings_problem.clone();
        let note = if problem.is_some() { String::new() } else { "Changes are saved right away.".into() };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                page_head(Some(Box::new(back)), "Settings", note, None)
                    .children(problem.map(|p| short(p).flex_none().max_w(px(560.)).text_color(rgb(WARN)))),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mt(px(fit.pick(24., 20.)))
                    .flex()
                    .gap(px(fit.gap()))
                    .child(div().w(px(212.)).flex_none().flex().flex_col().children(nav))
                    .child(
                        sheet(Face::Sheet, 28.)
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .relative()
                                    .flex_none()
                                    .px(px(28.))
                                    .pt(px(20.))
                                    .pb(px(16.))
                                    .border_b_1()
                                    .border_color(line())
                                    .text_size(px(18.))
                                    .line_height(px(23.))
                                    .font_weight(MEDIUM)
                                    .child(section.label()),
                            )
                            .child(scroller(
                                "settings",
                                &self.scrolls.details,
                                div().px(px(28.)).pb(px(12.)).children(parts),
                            )),
                    ),
            )
            .into_any_element()
    }

    /// Turns a click into a change of the settings.
    fn setter(
        &self,
        change: impl Fn(&mut Settings) + 'static,
        cx: &mut Context<Self>,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let view = cx.weak_entity();
        move |_, cx| drop(view.update(cx, |this, cx| this.change(|s| change(s), cx)))
    }

    fn choice<T: Copy + PartialEq + 'static, const N: usize>(
        &self,
        id: &'static str,
        now: T,
        choices: [(T, &'static str); N],
        set: impl Fn(&mut Settings, T) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = choices.iter().position(|c| c.0 == now).unwrap_or(N);
        let labels = choices.map(|c| c.1);
        let view = cx.weak_entity();
        options(id, &labels, selected, move |n, _, cx| {
            let set = set.clone();
            let _ = view.update(cx, |this, cx| this.change(|s| set(s, choices[n].0), cx));
        })
        .into_any_element()
    }

    fn knob(&self, n: usize, on: bool) -> f32 {
        self.motion.go("switch", n, f32::from(u8::from(on)), 0.25, LENS)
    }

    fn scanning_settings(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let drives = fixed_drives();
        let on = drives.iter().filter(|d| !self.settings.off_drives.contains(d)).count();
        let rows: Vec<AnyElement> = drives
            .iter()
            .enumerate()
            .map(|(n, drive)| {
                let active = !self.settings.off_drives.contains(drive);
                let name = data::folder_name(drive);
                let space = Os::space(drive).map(|(free, total)| {
                    let gb = |bytes: u64| grouped((bytes + (1 << 29)) >> 30);
                    format!("{} GB free of {} GB", gb(free), gb(total))
                });
                let own = drive.clone();
                let flip = self.setter(
                    move |s| {
                        if s.off_drives.contains(&own) {
                            s.off_drives.retain(|d| *d != own);
                        } else {
                            s.off_drives.push(own.clone());
                        }
                    },
                    cx,
                );
                let last = active && on == 1;
                let knob = switch(("drive-on", n), active, self.knob(n, active), flip).enabled(!last);
                let knob = if last { knob.tip("At least one drive has to be on") } else { knob };
                listed(52.)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .gap(px(12.))
                            .child(div().font_weight(MEDIUM).child(name))
                            .child(short(space.unwrap_or_default()).text_color(mute())),
                    )
                    .child(knob)
                    .into_any_element()
            })
            .collect();
        let startup = self.choice(
            "startup",
            self.settings.startup,
            [
                (Startup::Always, "Always"),
                (Startup::Daily, "If older than a day"),
                (Startup::Ask, "Only when I ask"),
            ],
            |s, v| s.startup = v,
            cx,
        );
        vec![
            block("Drives", "SDK Sweep looks for developer files on the drives that are on.").children(rows).into_any_element(),
            self.folders(
                block("Folders to skip", "SDK Sweep never looks inside these. Good for games, videos and backups."),
                List::Skip,
                cx,
            ),
            setting("Scan when SDK Sweep opens", "Until a new scan is done, you see the last result.", startup),
        ]
    }

    /// A list of folders that can grow and shrink.
    fn folders(&self, block: Div, list: List, cx: &mut Context<Self>) -> AnyElement {
        let paths = match list {
            List::Skip => &self.settings.skip,
            List::Projects => &self.settings.projects,
        };
        let rows: Vec<AnyElement> = paths
            .iter()
            .map(|path| {
                let own = path.clone();
                let remove = self.setter(
                    move |s| match list {
                        List::Skip => s.skip.retain(|p| *p != own),
                        List::Projects => s.projects.retain(|p| *p != own),
                    },
                    cx,
                );
                let note = match list {
                    _ if !path.is_dir() => "Not there now".to_string(),
                    List::Skip => String::new(),
                    List::Projects => self.projects_in(path),
                };
                let id = SharedString::from(format!("remove {}", path.display()));
                listed(48.)
                    .child(
                        short(path.display().to_string()).flex_1().font_family("Geist Mono").text_size(px(13.)),
                    )
                    .child(div().flex_none().text_size(px(13.)).text_color(mute()).child(note))
                    .child(sized_button(id, Kind::Bare, "Remove", 36., 13., 14., remove))
                    .into_any_element()
            })
            .collect();
        let view = cx.weak_entity();
        let id = if matches!(list, List::Skip) { "add-skip" } else { "add-projects" };
        let add = button(id, Kind::Quiet, "Add folder…", move |_, cx| {
            let _ = view.update(cx, |this, cx| this.pick_folder(list, cx));
        });
        block.children(rows).child(div().mt(px(4.)).mb(px(16.)).ml(px(-4.)).flex().child(add)).into_any_element()
    }

    fn projects_in(&self, folder: &Path) -> String {
        if self.settings.leaves_out(folder) {
            return "Not scanned, see Scanning".into();
        }
        let Some(report) = &self.report else { return "Not scanned yet".into() };
        let mut found: Vec<PathBuf> = report.items.iter().filter_map(data::project).collect();
        found.retain(|p| is_within(p, folder));
        found.sort();
        found.dedup();
        match found.len() {
            0 => "No dependencies found".into(),
            1 => "1 project".into(),
            n => format!("{n} projects"),
        }
    }

    fn project_settings(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let guess = self.settings.guess_projects;
        let flip = self.setter(|s| s.guess_projects = !s.guess_projects, cx);
        let knob = switch("guess", guess, self.knob(100, guess), flip).into_any_element();
        let idle = self.worked.values().filter(|t| projects::idle(**t)).count();
        let now = match idle {
            0 => "No project is idle now.".to_string(),
            1 => "1 project is idle now.".into(),
            n => format!("{n} projects are idle now."),
        };
        let months = self.choice(
            "idle",
            self.settings.idle_months,
            [(1, "1 month"), (3, "3 months"), (6, "6 months"), (12, "12 months")],
            |s, v| s.idle_months = v,
            cx,
        );
        vec![
            self.folders(
                block("Project folders", "Tell SDK Sweep where you keep your projects, so it does not have to guess."),
                List::Projects,
                cx,
            ),
            setting(
                "Also look for projects elsewhere",
                "SDK Sweep guesses from folder names and files on the drives it scans.",
                knob,
            ),
            setting("Call a project idle after", format!("Nothing in it changed for that long. {now}"), months),
        ]
    }

    fn view_settings(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let views = Grouping::ALL.map(|g| (g, g.label()));
        let view = self.choice("view", self.settings.view, views, |s, v| s.view = v, cx);
        let small = self.choice(
            "small",
            self.settings.small_mb,
            [(0, "Show all"), (10, "10 MB"), (50, "50 MB"), (100, "100 MB"), (500, "500 MB")],
            |s, v| s.small_mb = v,
            cx,
        );
        vec![
            setting("Open SDK Sweep with", "The group you see first.", view),
            setting(
                "Hide small items",
                "They stay in the totals, and each group says how many are hidden. Hidden items are never chosen for \
                 you.",
                small,
            ),
        ]
    }

    fn cleaning_settings(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let to_bin = self.settings.caches_to_bin;
        let place = self.choice(
            "caches",
            to_bin,
            [(false, "Deleted for good"), (true, "Recycle Bin")],
            |s, v| s.caches_to_bin = v,
            cx,
        );
        let about = if to_bin {
            "You can restore them, but the space is free only after you empty the bin."
        } else {
            "The space is free right away. Your tools download caches again when needed."
        };
        type Field = fn(&mut Settings) -> &mut bool;
        let kinds: [(&str, &str, bool, Field); 3] = [
            ("Caches", "Downloaded again when needed", self.settings.suggest_caches, |s| &mut s.suggest_caches),
            ("Build output", "The next build takes longer", self.settings.suggest_builds, |s| &mut s.suggest_builds),
            (
                "Packages of idle projects",
                "Such as node_modules and virtual envs, installed again when you need them",
                self.settings.suggest_idle,
                |s| &mut s.suggest_idle,
            ),
        ];
        let rows: Vec<AnyElement> = kinds
            .into_iter()
            .enumerate()
            .map(|(n, (name, note, on, field))| {
                let flip = self.setter(move |s| *field(s) = !*field(s), cx);
                listed(56.)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(MEDIUM).child(name))
                            .child(short(note).text_size(px(13.)).text_color(mute())),
                    )
                    .child(switch(("suggest", n), on, self.knob(200 + n, on), flip))
                    .into_any_element()
            })
            .collect();
        let suggested = block("Free up space may suggest", "You can still choose everything else yourself.")
            .children(rows)
            .into_any_element();
        // Without another place there is nothing to choose.
        (!ONLY_BIN).then(|| setting("Safe caches go to", about, place)).into_iter().chain([suggested]).collect()
    }

    fn keep_list(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let intro = div()
            .pt(px(18.))
            .pb(px(12.))
            .text_color(mute())
            .child("Items you marked as Keep. SDK Sweep still shows them, but never suggests or cleans them.")
            .into_any_element();
        let paths = match &self.keeps {
            Ok(keeps) => keeps.paths(),
            Err(e) => {
                let text = format!("Cleaning is off, because {e}");
                return vec![intro, div().py(px(18.)).text_color(rgb(WARN)).child(text).into_any_element()];
            }
        };
        let mut out = vec![intro];
        if paths.is_empty() {
            let text = "Nothing here yet. Open an item in Browse and press Keep to add it.";
            out.push(div().py(px(18.)).child(text).into_any_element());
        }
        out.extend(paths.iter().map(|path| {
            let item = self.report.iter().flat_map(|r| &r.items).find(|i| i.path == *path);
            let (name, kind, size) = match item {
                Some(item) => {
                    (data::names(item).0, item.category.label().to_string(), size_label(item.bytes))
                }
                None => (data::folder_name(path), "Not in the last scan".into(), String::new()),
            };
            let (view, own) = (cx.weak_entity(), path.clone());
            let remove = move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.keep(own.clone(), false, cx));
            };
            let id = SharedString::from(format!("unkeep {}", path.display()));
            div()
                .min_h(px(56.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(short(name).font_weight(MEDIUM))
                        .child(
                            short(path.display().to_string())
                                .text_size(px(12.5))
                                .line_height(px(17.))
                                .text_color(mute()),
                        ),
                )
                .child(div().w(px(150.)).flex_none().text_size(px(13.)).text_color(mute()).child(kind))
                .child(div().w(px(76.)).flex_none().flex().justify_end().child(size))
                .child(sized_button(id, Kind::Bare, "Remove", 36., 13., 14., remove))
                .into_any_element()
        }));
        out
    }

    fn faq(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let questions = if ONLY_BIN { &FAQ_ONLY_BIN[..] } else { &FAQ[..] };
        questions
            .iter()
            .enumerate()
            .map(|(n, (question, answer))| {
                let open = self.question == Some(n);
                let view = cx.weak_entity();
                let look = |d: ui::Pressable| {
                    d.w_full()
                        .min_h(px(54.))
                        .flex()
                        .items_center()
                        .gap(px(16.))
                        .text_size(px(15.))
                        .font_weight(MEDIUM)
                        .child(div().flex_1().min_w_0().child(*question))
                        .child(icon(if open { "up" } else { "down" }, 14., mute()))
                };
                let flip = press(("question", n), 8., look, move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.question = (!open).then_some(n);
                        cx.notify();
                    });
                });
                div()
                    .child(flip)
                    .when(open, |d| {
                        d.child(
                            div()
                                .mt(px(-2.))
                                .mb(px(18.))
                                .max_w(px(620.))
                                .line_height(px(21.))
                                .text_color(mute())
                                .child(*answer),
                        )
                    })
                    .into_any_element()
            })
            .collect()
    }

    fn copier(&self, id: &'static str, label: &'static str, text: &'static str, cx: &mut Context<Self>) -> ui::Press {
        let view = cx.weak_entity();
        let label = if self.copied == Some(id) { "Copied" } else { label };
        sized_button(id, Kind::Quiet, label, 44., 14., 20., move |_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
            let _ = view.update(cx, |this, cx| {
                this.copied = Some(id);
                cx.notify();
            });
        })
    }

    fn about(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        static ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
            let bytes = include_bytes!("../assets/icon.png").to_vec();
            Arc::new(Image::from_bytes(ImageFormat::Png, bytes))
        });
        let view = cx.weak_entity();
        let licenses = button("licenses", Kind::Quiet, "Show all licenses", move |_, cx| {
            let written = store::folder().ok_or_else(|| "there is no folder for it".to_string()).and_then(|folder| {
                let file = folder.join("licenses.txt");
                let write = std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&file, LICENSES));
                write.map(|()| file).map_err(|e| e.to_string())
            });
            match written {
                Ok(file) => cx.open_with_system(&file),
                Err(e) => {
                    let _ = view.update(cx, |this, cx| {
                        this.settings_problem = Some(format!("The licenses can't be shown: {e}"));
                        cx.notify();
                    });
                }
            }
        });
        let fact = |name: &'static str, value: AnyElement| {
            div()
                .py(px(14.))
                .flex()
                .when(name != "Licenses", |d| d.items_center())
                .gap(px(24.))
                .child(div().w(px(170.)).flex_none().text_color(mute()).child(name))
                .child(div().flex_1().min_w_0().child(value))
                .into_any_element()
        };
        let head = div()
            .pt(px(26.))
            .pb(px(24.))
            .flex()
            .items_center()
            .gap(px(22.))
            .child(img(ICON.clone()).size(px(88.)).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(tight("SDK Sweep", 34., LIGHT, -0.03))
                    .child(div().mt(px(4.)).text_color(mute()).child(concat!("Version ", env!("CARGO_PKG_VERSION")))),
            )
            .child(self.copier("copy-version", "Copy version", VERSION, cx));
        let text = "Finds the SDKs, caches and project dependencies your tools leave behind, and cleans what you choose.";
        let mut parts = vec![
            div()
                .child(head)
                .child(div().mb(px(22.)).max_w(px(560.)).text_size(px(15.)).line_height(px(22.)).child(text))
                .into_any_element(),
        ];
        if Os::CAN_UPDATE {
            parts.extend(self.update_settings(cx));
        }
        parts.extend([
            fact("Made by", div().child(MAKER).into_any_element()),
            fact(
                "Contact",
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(CONTACT)
                    .child(self.copier("copy-contact", "Copy", CONTACT, cx))
                    .into_any_element(),
            ),
            fact(
                "Licenses",
                div()
                    .child("SDK Sweep, Apache License 2.0")
                    .child(div().child("Geist and Geist Mono, SIL Open Font License"))
                    .child(div().child("GPUI, Apache License 2.0"))
                    .child(div().child("glassloom, MIT License"))
                    .child(div().mt(px(10.)).flex().child(licenses))
                    .into_any_element(),
            ),
        ]);
        parts
    }

    fn update_settings(&self, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let view = cx.weak_entity();
        let check = move |_: &mut Window, cx: &mut App| drop(view.update(cx, |this, cx| this.check_updates(true, cx)));
        let act = self.update_button("update-here", 44., cx).unwrap_or_else(|| {
            sized_button("check-now", Kind::Quiet, "Check now", 44., 14., 20., check).enabled(self.updates.resting())
        });
        let on = self.settings.check_updates;
        let flip = self.setter(|s| s.check_updates = !s.check_updates, cx);
        [
            setting("Updates", self.updates.status(), act.into_any_element()),
            setting(
                "Look for updates",
                "Asks GitHub once a day and tells nothing about you or this PC. You decide when to install one.",
                switch("check-updates", on, self.knob(300, on), flip).into_any_element(),
            ),
        ]
    }
}

/// A line in a list of a setting.
fn listed(height: f32) -> Div {
    div().min_h(px(height)).flex().items_center().gap(px(16.)).border_t_1().border_color(line())
}

fn heading(name: &'static str, note: impl Into<SharedString>) -> Div {
    div()
        .child(div().text_size(px(15.)).line_height(px(20.)).font_weight(MEDIUM).text_color(rgb(INK)).child(name))
        .child(div().mt(px(3.)).max_w(px(560.)).text_color(mute()).child(note.into()))
}

/// A setting with a list below it.
fn block(name: &'static str, note: &'static str) -> Div {
    div().pb(px(12.)).child(heading(name, note).pt(px(18.)).pb(px(14.)))
}

/// A setting with its control next to it, or below it if there is little space.
fn setting(name: &'static str, note: impl Into<SharedString>, control: AnyElement) -> AnyElement {
    div()
        .py(px(18.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(28.))
        .gap_y(px(12.))
        .child(heading(name, note).flex_grow().flex_shrink().flex_basis(px(260.)).min_w_0())
        .child(control)
        .into_any_element()
}
