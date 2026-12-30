//! The building blocks of the window: colors, glass, text, icons, buttons and motion.
//! The values come from the handoff pages of the design.
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use glassloom::gpui::{
    self,
    Animation, AnimationExt, App, AssetSource, Bounds, BoxShadow, ContentMask, Corners, Div, ElementId,
    Entity, FocusHandle, Font, FontFeatures, FontWeight, GlassLens, Hsla, Pixels, Result,
    Rgba, ScrollHandle, ShapedLine, SharedString, Stateful, TextRun, Transformation, Window, canvas, div, edge_light, fill, percentage,
    point, prelude::*, px, rgb, rgba, size, svg,
};

pub const GROUND: u32 = 0x0b0d11;
pub const INK: u32 = 0xf3f5f8;
pub const MUTE: u32 = 0xa6afbb;
pub const WARN: u32 = 0xffcf73;
/// Text on liquid and on the main button.
pub const DARK: u32 = 0x0a0d12;
pub const AMBER: u32 = 0xffc44f;
pub const FOR_GOOD: u32 = 0xff9385;
pub const TO_BIN: u32 = 0x8cc6ff;
const SOLID: u32 = 0x1b2028;
const SOLID_LIT: u32 = 0x2b3340;

pub fn white(alpha: f32) -> Hsla {
    glassloom::gpui::white().opacity(alpha)
}

pub fn black(alpha: f32) -> Hsla {
    glassloom::gpui::black().opacity(alpha)
}

pub fn line() -> Hsla {
    white(0.09)
}

// Windows settings

static OPAQUE: AtomicBool = AtomicBool::new(false);
static STILL: AtomicBool = AtomicBool::new(false);
/// Whether the last input came from the keyboard, which is when focus is shown.
static KEYS: AtomicBool = AtomicBool::new(false);

/// Reads "Transparency effects" and "Animation effects" from Windows.
pub fn read_windows_settings() {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = wide("EnableTransparency");
    let (mut on, mut len) = (1u32, 4u32);
    // SAFETY: both names end in 0, and at most `len` bytes are written to `on`.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut on).cast(),
            &mut len,
        )
    };
    let forced = cfg!(debug_assertions) && std::env::var_os("SWEEP_SOLID").is_some();
    OPAQUE.store(forced || (read == 0 && on == 0), Relaxed);
    let mut on = 1i32;
    // SAFETY: this query writes one BOOL to the address given.
    let read = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    STILL.store(read != 0 && on == 0, Relaxed);
}

/// Whether surfaces are solid instead of glass.
pub fn solid() -> bool {
    OPAQUE.load(Relaxed)
}

pub fn animated() -> bool {
    !STILL.load(Relaxed)
}

pub fn used_keyboard(yes: bool) {
    KEYS.store(yes, Relaxed);
}

// Fonts

pub fn fonts() -> Vec<Cow<'static, [u8]>> {
    macro_rules! font {
        ($name:literal) => {
            Cow::Borrowed(&include_bytes!(concat!("../assets/fonts/", $name, ".ttf"))[..])
        };
    }
    vec![
        font!("Geist-Light"),
        font!("Geist-Regular"),
        font!("Geist-Medium"),
        font!("Geist-SemiBold"),
        font!("GeistMono-Regular"),
    ]
}

/// Digits of the same width, so that numbers line up and don't jump while they change.
pub fn font() -> Font {
    Font {
        features: FontFeatures(vec![("tnum".into(), 1)].into()),
        ..glassloom::gpui::font("Geist")
    }
}

// Glass

#[derive(Clone, Copy, PartialEq)]
pub enum Face {
    Button,
    /// Like `Button`, for the search field, which darkens what is below it.
    Field,
    Casing,
    Sheet,
    Pop,
    Bar,
    /// The bar with the chosen items. It lies on a panel and hides it.
    Chosen,
}

impl Face {
    /// The color that lies on what shows through, with its opacity.
    fn tint(self) -> Rgba {
        rgba(match self {
            Self::Button => 0xffffff12,
            // The field on it takes away 39%.
            Self::Field => 0xffffff1d,
            Self::Casing => 0xffffff0f,
            Self::Sheet => 0x1e222980,
            Self::Pop => 0x262c35bd,
            Self::Bar => 0x343a449e,
            Self::Chosen => 0x343b45fa,
        })
    }
}

/// A surface that fills its parent, which has to be `relative`.
pub fn glass(face: Face, radius: f32) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, _, window, _| paint_glass(face, radius, bounds, window))
        .absolute()
        .inset_0()
        .size_full()
}

fn paint_glass(face: Face, radius: f32, bounds: Bounds<Pixels>, window: &mut Window) {
    let radius = px(radius).min(bounds.size.height / 2.).min(bounds.size.width / 2.);
    drop_shadow(bounds, radius, 18., 22., 0.42, window);
    let lens = GlassLens::standard_material(radius, px(26.), 0., 0., 1.7);
    // Nothing shows through the bar with the chosen items, so it needs no blur.
    let clear = !solid() && (face == Face::Chosen || window.try_paint_glass_surface(bounds, lens));
    let color = match face {
        _ if clear => face.tint(),
        Face::Field => rgb(0x2c3442),
        _ => rgb(SOLID),
    };
    window.paint_quad(fill(bounds, color).corner_radii(radius));
    edges(bounds, Corners::all(radius), 0.42, 0.12, 0.1, window);
}

/// Light on the top and bottom edge and on the sides.
pub fn edges(
    bounds: Bounds<Pixels>,
    radii: Corners<Pixels>,
    top: f32,
    bottom: f32,
    sides: f32,
    window: &mut Window,
) {
    let width = window.scale_factor().round().max(1.);
    let light = edge_light(white(top), white(bottom), white(sides), width);
    window.paint_quad(fill(bounds, light).corner_radii(radii));
}

/// A shadow around a shape, but not below it, where it would show through.
pub fn drop_shadow(
    bounds: Bounds<Pixels>,
    radius: Pixels,
    down: f32,
    sigma: f32,
    alpha: f32,
    window: &mut Window,
) {
    let shadow = BoxShadow {
        color: black(alpha),
        offset: point(px(0.), px(down)),
        blur_radius: px(sigma),
        spread_radius: px(0.),
    };
    let far = px(sigma * 3. + down);
    let (l, t, r, b) = (bounds.left(), bounds.top(), bounds.right(), bounds.bottom());
    let around = [
        Bounds::from_corners(point(l - far, b), point(r + far, b + far)),
        Bounds::from_corners(point(l - far, t), point(l, b)),
        Bounds::from_corners(point(r, t), point(r + far, b)),
    ];
    for bounds_of_strip in around {
        window.with_content_mask(Some(ContentMask { bounds: bounds_of_strip }), |window| {
            window.paint_shadows(bounds, Corners::all(radius), std::slice::from_ref(&shadow));
        });
    }
}

/// What a selected tab or row lies on.
pub fn raised(radius: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            window.paint_quad(fill(bounds, white(0.16)).corner_radii(px(radius)));
            edges(bounds, Corners::all(px(radius)), 0.42, 0.12, 0., window);
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// A panel with a glass surface behind its children.
pub fn sheet(face: Face, radius: f32) -> Div {
    div().relative().flex().flex_col().min_h_0().child(glass(face, radius))
}

/// A line of light around something flat.
pub fn ring(radius: f32, color: Hsla) -> impl IntoElement {
    div().absolute().inset_0().rounded(px(radius)).border_1().border_color(color)
}

// Text

pub const LIGHT: FontWeight = FontWeight::LIGHT;
pub const MEDIUM: FontWeight = FontWeight::MEDIUM;
pub const SEMIBOLD: FontWeight = FontWeight::SEMIBOLD;

/// One line that ends in … if it doesn't fit.
pub fn short(text: impl Into<SharedString>) -> Div {
    div().min_w_0().overflow_hidden().whitespace_nowrap().child(Fitted(text.into()))
}

/// GPUI cuts text off without … in some layouts, so this looks at the space it really got.
#[derive(IntoElement)]
struct Fitted(SharedString);

fn shape(text: SharedString, window: &Window) -> ShapedLine {
    let style = window.text_style();
    let size = style.font_size.to_pixels(window.rem_size());
    let run = style.to_run(text.len());
    window.text_system().shape_line(text, size, &[run], None)
}

impl RenderOnce for Fitted {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let text = SharedString::from(self.0.replace(['\n', '\r'], " "));
        // Rounded up, so that rounding never makes it too long for itself.
        let width = shape(text.clone(), window).width.ceil() + px(1.);
        let high = window.line_height();
        canvas(|_, _, _| (), move |bounds, _, window, cx| {
            let whole = shape(text.clone(), window);
            let room = bounds.size.width;
            let line = if whole.width <= room {
                whole
            } else {
                let end = whole.closest_index_for_x(room - shape("…".into(), window).width);
                shape(format!("{}…", text[..end].trim_end()).into(), window)
            };
            let _ = line.paint(bounds.origin, high, window, cx);
        })
        .w(width)
        .max_w_full()
        .h(high)
    }
}

pub fn mute() -> Rgba {
    rgb(MUTE)
}

/// A large line with letters closer together, which GPUI has no setting for.
#[derive(IntoElement)]
pub struct Tight {
    text: SharedString,
    size: f32,
    weight: FontWeight,
    /// In parts of the size.
    spacing: f32,
    line: f32,
}

pub fn tight(text: &str, size: f32, weight: FontWeight, spacing: f32) -> Tight {
    Tight { text: text.to_string().into(), size, weight, spacing, line: size * 1.1 }
}

impl RenderOnce for Tight {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        // Letters that are joined, such as "tt", have only one place between them.
        let features = [("tnum", 1), ("liga", 0), ("calt", 0)];
        let features = features.map(|(name, on)| (name.to_string(), on)).to_vec();
        let font = Font { weight: self.weight, features: FontFeatures(features.into()), ..font() };
        let run = TextRun {
            len: self.text.len(),
            font,
            color: window.text_style().color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        // Shaped as a whole, so that pairs of letters keep their usual distance.
        let whole = window.text_system().shape_line(self.text.clone(), px(self.size), &[run], None);
        let step = self.size * self.spacing;
        let letters = self.text.char_indices().enumerate().map(|(n, (at, letter))| {
            let left = whole.x_for_index(at) + px(n as f32 * step);
            div().absolute().left(left).top_0().child(SharedString::from(letter.to_string()))
        });
        let width = whole.width + px(self.text.chars().count() as f32 * step);
        div()
            .relative()
            .flex_none()
            .w(width)
            .h(px(self.line))
            .text_size(px(self.size))
            .line_height(px(self.line))
            .font_weight(self.weight)
            .whitespace_nowrap()
            .children(letters)
    }
}

/// A size as a big number and a smaller unit.
pub fn amount(label: &str, size: f32) -> Div {
    let (number, unit) = label.split_once(' ').unwrap_or((label, ""));
    let small = if size > 50. { 30. } else { 22. };
    div()
        .flex()
        .flex_none()
        .items_end()
        .child(Tight { line: size, ..tight(number, size, LIGHT, -0.045) })
        .child(
            div()
                .text_size(px(small))
                .line_height(px(small * 1.3))
                .font_weight(LIGHT)
                .text_color(mute())
                .ml(px(size * 0.16))
                .child(unit.to_string()),
        )
}

/// Lets a long path wrap after each folder.
pub fn breakable(path: &str) -> String {
    path.replace('\\', "\\\u{200b}")
}

pub fn dot(color: Rgba) -> impl IntoElement {
    div().relative().flex_none().size(px(12.)).rounded(px(6.)).bg(color).child(
        canvas(
            |_, _, _| (),
            |bounds, _, window, _| edges(bounds, Corners::all(px(6.)), 0.6, 0., 0., window),
        )
        .absolute()
        .inset_0()
        .size_full(),
    )
}

/// A dot for something that is waiting, being worked on or done.
pub fn stage(fill: Option<Rgba>, ring: Hsla) -> impl IntoElement {
    div()
        .flex_none()
        .size(px(12.))
        .rounded(px(6.))
        .border(px(1.5))
        .border_color(ring)
        .when_some(fill, |d, color| d.bg(color))
}

// Icons

pub struct Icons;

macro_rules! icons {
    ($($name:literal, $size:literal, $width:literal, $shape:literal;)*) => {
        fn icon_file(path: &str) -> Option<&'static str> {
            match path {
                $($name => Some(concat!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 "#, $size, " ", $size,
                    r##"" fill="none" stroke="#000" stroke-linecap="round" stroke-linejoin="round" stroke-width=""##,
                    $width, "\">", $shape, "</svg>"
                )),)*
                _ => None,
            }
        }
    };
}

icons! {
    "back", "18", "1.6", r#"<path d="M11 3.5L5.5 9l5.5 5.5"/>"#;
    "search", "18", "1.6", r#"<circle cx="8" cy="8" r="5.2"/><path d="M12 12l3.6 3.6"/>"#;
    "refresh", "18", "1.6", r#"<path d="M14.8 9a5.8 5.8 0 1 1-1.7-4.1l1.7 1.7"/><path d="M14.8 3.2v3.4h-3.4"/>"#;
    "history", "20", "1.6", r#"<path d="M3.2 10a6.8 6.8 0 1 0 2.1-4.9L3.2 7"/><path d="M3.2 3.4V7h3.6"/><path d="M10 6.4V10l2.6 1.6"/>"#;
    "settings", "20", "1.6", r#"<path d="M3 6.5h7.5M15.5 6.5H17M3 13.5h1.5M9.5 13.5H17"/><circle cx="13" cy="6.5" r="2.3"/><circle cx="7" cy="13.5" r="2.3"/>"#;
    "keep", "20", "1.6", r#"<path d="M6 4h8v12l-4-3-4 3z"/>"#;
    "down", "14", "1.6", r#"<path d="M2.5 5L7 9.5 11.5 5"/>"#;
    "up", "14", "1.6", r#"<path d="M2.5 9L7 4.5 11.5 9"/>"#;
    "minimize", "12", "1.2", r#"<path d="M1.5 6h9"/>"#;
    "maximize", "12", "1.2", r#"<rect x="1.6" y="1.6" width="8.8" height="8.8" rx="2"/>"#;
    "restore", "12", "1.2", r#"<rect x="1.2" y="3.4" width="7.4" height="7.4" rx="1.8"/><path d="M3.8 1.2h4.8a2.2 2.2 0 0 1 2.2 2.2v4.8"/>"#;
    "close", "12", "1.2", r#"<path d="M2 2l8 8M10 2l-8 8"/>"#;
    "more", "12", "1.5", r#"<path d="M4.5 2.5L8 6l-3.5 3.5"/>"#;
    "out", "20", "1.6", r#"<path d="M8.5 4.5H5.8A1.8 1.8 0 0 0 4 6.3v7.9A1.8 1.8 0 0 0 5.8 16h7.9a1.8 1.8 0 0 0 1.8-1.8v-2.7"/><path d="M12 4h4v4M16 4l-6.5 6.5"/>"#;
    "lock", "20", "1.6", r#"<rect x="4.5" y="9" width="11" height="7.5" rx="2.2"/><path d="M7 9V6.8a3 3 0 0 1 6 0V9"/>"#;
    "check", "20", "2.4", r#"<path d="M5 10.5l3.4 3.4L15 7"/>"#;
    "cross", "22", "1.7", r#"<path d="M6 6l10 10M16 6L6 16"/>"#;
    "bin", "22", "1.7", r#"<path d="M4.5 6.5h13M8.5 6.5V4.5h5v2M6 6.5l.9 11h8.2l.9-11"/>"#;
    "careful", "22", "1.7", r#"<path d="M11 6v6M11 15.6v.1"/>"#;
    "turning", "18", "2", r#"<path d="M9 2a7 7 0 0 1 7 7"/>"#;
    "circle", "18", "2", r#"<circle cx="9" cy="9" r="7"/>"#;
}

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(icon_file(path).map(|text| Cow::Borrowed(text.as_bytes())))
    }
    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

pub fn icon(name: &'static str, side: f32, color: impl Into<Hsla>) -> impl IntoElement {
    svg().path(name).flex_none().size(px(side)).text_color(color)
}

/// Turns while something runs.
pub fn spinner() -> impl IntoElement {
    let arc = svg().path("turning").absolute().inset_0().size(px(18.)).text_color(rgb(INK));
    div()
        .relative()
        .flex_none()
        .size(px(18.))
        .child(svg().path("circle").absolute().inset_0().size(px(18.)).text_color(white(0.18)))
        .child(if animated() {
            arc.with_animation("turn", Animation::new(Duration::from_secs(1)).repeat(), |arc, t| {
                arc.with_transformation(Transformation::rotate(percentage(t)))
            })
            .into_any_element()
        } else {
            arc.into_any_element()
        })
}

/// A colored square with a sign, for the two outcomes and for problems.
pub fn badge(name: &'static str, color: u32) -> impl IntoElement {
    div()
        .relative()
        .flex_none()
        .size(px(44.))
        .rounded(px(16.))
        .bg(rgb(color))
        .flex()
        .items_center()
        .justify_center()
        .child(
            canvas(
                |_, _, _| (),
                |bounds, _, window, _| edges(bounds, Corners::all(px(16.)), 0.6, 0., 0., window),
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .child(icon(name, 22., rgb(DARK)))
}

// Things to press

thread_local! {
    /// Set while drawing what lies behind a dialog, so that the keyboard can't reach it.
    static BEHIND: Cell<bool> = const { Cell::new(false) };
}

pub fn behind<T>(yes: bool, draw: impl FnOnce() -> T) -> T {
    let before = BEHIND.replace(yes);
    let drawn = draw();
    BEHIND.set(before);
    drawn
}

pub type Pressable = Stateful<Div>;
pub type Pressed = Box<dyn Fn(&mut Window, &mut App)>;

/// Anything that can be clicked or reached and pressed with the keyboard.
#[derive(IntoElement)]
pub struct Press {
    base: Stateful<Div>,
    id: ElementId,
    radius: f32,
    enabled: bool,
    reachable: bool,
    tip: Option<SharedString>,
    /// Only shows its tip and can't be pressed.
    inert: bool,
    pressed: Pressed,
}

pub fn press(
    id: impl Into<ElementId>,
    radius: f32,
    look: impl FnOnce(Stateful<Div>) -> Stateful<Div>,
    pressed: impl Fn(&mut Window, &mut App) + 'static,
) -> Press {
    let id = id.into();
    Press {
        base: look(div().id(id.clone()).relative()),
        id,
        radius,
        enabled: true,
        reachable: !BEHIND.get(),
        tip: None,
        inert: false,
        pressed: Box::new(pressed),
    }
}

impl Press {
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn only_tip(mut self, yes: bool) -> Self {
        self.inert = yes;
        self
    }
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }
}

impl RenderOnce for Press {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle: Entity<FocusHandle> = window.use_keyed_state(self.id, cx, |_, cx| cx.focus_handle());
        let handle = handle.read(cx).clone().tab_index(0).tab_stop(self.enabled && self.reachable && !self.inert);
        let focused = KEYS.load(Relaxed) && self.enabled && handle.is_focused(window);
        let pressed = self.pressed;
        self.base
            .track_focus(&handle)
            .map(|d| {
                if self.inert {
                    d
                } else if self.enabled {
                    d.cursor_pointer().on_click(move |_, window, cx| pressed(window, cx))
                } else {
                    d.opacity(0.42)
                }
            })
            .when_some(self.tip, |d, tip| {
                d.tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
            })
            .when(focused, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset(px(-4.))
                        .rounded(px(self.radius + 4.))
                        .border_2()
                        .border_color(rgb(INK)),
                )
            })
    }
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pl(px(8.)).pt(px(12.)).child(
            div()
                .max_w(px(420.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(12.))
                .bg(rgb(0x262c35))
                .border_1()
                .border_color(white(0.16))
                .font(font())
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(rgb(INK))
                .child(self.0.clone()),
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// The one thing to do next.
    Main,
    /// Lies on the window itself.
    Glass,
    /// Lies on glass.
    Quiet,
    /// Lies on glass and has no fill.
    Bare,
}

/// The fill and what changes while the pointer is over it.
fn face(d: Stateful<Div>, kind: Kind, radius: f32, group: SharedString) -> Stateful<Div> {
    let lit = move |color: Hsla| {
        let group = group.clone();
        div().absolute().inset_0().rounded(px(radius)).group_hover(group, move |s| s.bg(color))
    };
    let glow = if solid() { rgb(SOLID_LIT).into() } else { white(0.09) };
    match kind {
        Kind::Main => d.bg(rgb(INK)).text_color(rgb(GROUND)).hover(|s| s.bg(white(1.))),
        Kind::Glass => d.child(glass(Face::Button, radius)).child(lit(glow)),
        Kind::Quiet => d.bg(white(0.07)).child(lit(white(0.09))),
        Kind::Bare => d.child(lit(white(0.16))),
    }
    .rounded(px(radius))
}

pub fn button(
    id: impl Into<SharedString>,
    kind: Kind,
    label: impl Into<SharedString>,
    pressed: impl Fn(&mut Window, &mut App) + 'static,
) -> Press {
    sized_button(id, kind, label, 44., 14., if kind == Kind::Main { 26. } else { 20. }, pressed)
}

pub fn sized_button(
    id: impl Into<SharedString>,
    kind: Kind,
    label: impl Into<SharedString>,
    height: f32,
    text: f32,
    side: f32,
    pressed: impl Fn(&mut Window, &mut App) + 'static,
) -> Press {
    let id = id.into();
    press(
        id.clone(),
        height / 2.,
        |d| {
            let weight = if kind == Kind::Main { SEMIBOLD } else { MEDIUM };
            face(d.group(id.clone()), kind, height / 2., id)
                .flex_none()
                .h(px(height))
                .px(px(side))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(text))
                .font_weight(weight)
                .whitespace_nowrap()
                .child(div().relative().child(label.into()))
        },
        pressed,
    )
}

pub fn round_button(
    id: impl Into<SharedString>,
    kind: Kind,
    sign: impl IntoElement,
    tip: &'static str,
    pressed: impl Fn(&mut Window, &mut App) + 'static,
) -> Press {
    let id = id.into();
    press(
        id.clone(),
        22.,
        |d| {
            face(d.group(id.clone()), kind, 22., id)
                .flex_none()
                .size(px(44.))
                .flex()
                .items_center()
                .justify_center()
                .child(div().relative().child(sign))
        },
        pressed,
    )
    .tip(tip)
}

pub fn tick(
    id: impl Into<ElementId>,
    on: bool,
    pressed: impl Fn(&mut Window, &mut App) + 'static,
) -> Press {
    press(
        id,
        7.,
        |d| {
            d.flex_none()
                .size(px(20.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .map(|d| match on {
                    true => d.bg(rgb(INK)).child(icon("check", 16., rgb(GROUND))),
                    false => d.bg(white(0.07)).border(px(1.5)).border_color(mute()),
                })
        },
        pressed,
    )
}

/// Something that is on or off. `at` is where its knob is, from 0 to 1.
pub fn switch(
    id: impl Into<ElementId>,
    on: bool,
    at: f32,
    pressed: impl Fn(&mut Window, &mut App) + 'static,
) -> Press {
    let (back, edge, knob) = match on {
        true => (rgb(INK).into(), rgb(INK), rgb(GROUND)),
        false => (white(0.06), mute(), mute()),
    };
    press(
        id,
        13.,
        |d| {
            d.flex_none().w(px(44.)).h(px(26.)).rounded(px(13.)).bg(back).border(px(1.5)).border_color(edge).child(
                div().absolute().top(px(3.5)).left(px(3. + 18. * at)).size(px(16.)).rounded(px(8.)).bg(knob),
            )
        },
        pressed,
    )
}

/// A few choices next to each other, for the settings.
pub fn options(
    id: &'static str,
    labels: &[&'static str],
    selected: usize,
    pressed: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let choices = labels.iter().enumerate().map(|(n, label)| {
        let pressed = pressed.clone();
        let on = n == selected;
        press(
            (id, n),
            18.,
            |d| {
                d.h(px(36.))
                    .px(px(15.))
                    .rounded(px(18.))
                    .flex()
                    .items_center()
                    .font_weight(MEDIUM)
                    .whitespace_nowrap()
                    .text_color(rgb(if on { INK } else { MUTE }))
                    .map(|d| if on { d.child(raised(18.)) } else { d.hover(|s| s.text_color(rgb(INK))) })
                    .child(div().relative().child(*label))
            },
            move |window, cx| pressed(n, window, cx),
        )
    });
    div()
        .relative()
        .flex_none()
        .flex()
        .p(px(4.))
        .rounded(px(22.))
        .bg(white(0.07))
        .child(ring(22., white(0.08)))
        .children(choices.collect::<Vec<_>>())
}

/// A row of choices with a lens on the current one, `at` tabs from the left.
pub fn picker(
    id: &'static str,
    labels: impl IntoIterator<Item = String>,
    selected: usize,
    at: f32,
    width: f32,
    pressed: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let tabs = labels.into_iter().enumerate().map(move |(n, label)| {
        let pressed = pressed.clone();
        press(
            (id, n),
            22.,
            |d| {
                d.w(px(width))
                    .h(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_weight(MEDIUM)
                    .text_color(rgb(if n == selected { INK } else { MUTE }))
                    .child(label)
            },
            move |window, cx| pressed(n, window, cx),
        )
    });
    div()
        .relative()
        .flex_none()
        .p(px(4.))
        .child(glass(Face::Button, 26.))
        .child(
            div()
                .absolute()
                .left(px(4. + at * width))
                .top(px(4.))
                .w(px(width))
                .h(px(44.))
                .child(raised(22.)),
        )
        .child(div().relative().flex().children(tabs))
}

/// The bar at the bottom of a page: what it is about, then buttons.
pub fn footer(text: impl Into<SharedString>, buttons: Vec<Press>) -> Div {
    div()
        .relative()
        .flex_none()
        .h(px(60.))
        .mt(px(14.))
        .child(glass(Face::Bar, 30.))
        .child(
            div()
                .relative()
                .size_full()
                .pl(px(24.))
                .pr(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(short(text).flex_1().font_weight(MEDIUM))
                .children(buttons),
        )
}

/// Content that scrolls, with a thin mark that shows where it is.
pub fn scroller(id: &'static str, handle: &ScrollHandle, content: Div) -> Div {
    let (watched, shown) = (handle.clone(), handle.clone());
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .id(id)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(handle)
                .child(content),
        )
        .child(scroll_mark(move || {
            let (view, more) = (f32::from(watched.bounds().size.height), f32::from(watched.max_offset().height));
            (view, view + more, -f32::from(shown.offset().y))
        }))
}

/// `state` gives the visible height, the full height and the position.
pub fn scroll_mark(state: impl Fn() -> (f32, f32, f32) + 'static) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (view, full, at) = state();
            if view <= 0. || full <= view + 1. {
                return;
            }
            let track = f32::from(bounds.size.height) - 12.;
            let length = (track * view / full).max(28.);
            let top = 6. + (track - length) * (at / (full - view)).clamp(0., 1.);
            let mark = Bounds::new(bounds.origin + point(px(0.), px(top)), size(px(4.), px(length)));
            window.paint_quad(fill(mark, white(0.2)).corner_radii(px(2.)));
        },
    )
    .absolute()
    .right(px(3.))
    .top_0()
    .bottom_0()
    .w(px(4.))
}

// Motion

/// A CSS `cubic-bezier`.
#[derive(Clone, Copy)]
pub struct Curve(pub f32, pub f32, pub f32, pub f32);

pub const LENS: Curve = Curve(0.3, 1.35, 0.5, 1.);
pub const LIQUID: Curve = Curve(0.3, 1.15, 0.5, 1.);
pub const EASE: Curve = Curve(0.25, 0.1, 0.25, 1.);
pub const DRAIN: Curve = Curve(0.4, 0., 0.3, 1.);

impl Curve {
    fn at(self, x: f32) -> f32 {
        let bezier = |a: f32, b: f32, t: f32| {
            let u = 1. - t;
            3. * u * u * t * a + 3. * u * t * t * b + t * t * t
        };
        let (mut low, mut high) = (0., 1.);
        for _ in 0..16 {
            let middle = (low + high) / 2.;
            if bezier(self.0, self.2, middle) < x { low = middle } else { high = middle }
        }
        bezier(self.1, self.3, (low + high) / 2.)
    }
}

struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    frame: u64,
}

/// Values on their way to where they belong. Something new starts at its place.
#[derive(Default)]
pub struct Motion {
    tweens: RefCell<HashMap<(&'static str, usize), Tween>>,
    frame: Cell<u64>,
    moving: Cell<bool>,
}

impl Motion {
    /// Call once per frame, before asking for values.
    pub fn next_frame(&self) {
        let frame = self.frame.get();
        // What wasn't drawn last time starts over when it comes back.
        self.tweens.borrow_mut().retain(|_, t| t.frame == frame);
        self.frame.set(frame + 1);
        self.moving.set(false);
    }

    /// Whether another frame is needed.
    pub fn moving(&self) -> bool {
        self.moving.get()
    }

    /// Where the value is now, on its way to `to`.
    pub fn go(&self, name: &'static str, n: usize, to: f32, seconds: f32, curve: Curve) -> f32 {
        let mut tweens = self.tweens.borrow_mut();
        let now = Instant::now();
        let tween = tweens.entry((name, n)).or_insert(Tween { from: to, to, start: now, frame: 0 });
        tween.frame = self.frame.get();
        let value = |t: &Tween| {
            let x = (now - t.start).as_secs_f32() / seconds;
            if t.from == t.to || x >= 1. || !animated() {
                return (t.to, false);
            }
            (t.from + (t.to - t.from) * curve.at(x), true)
        };
        if tween.to != to {
            let from = value(tween).0;
            *tween = Tween { from, to, start: now, frame: tween.frame };
        }
        let (value, moving) = value(tween);
        if moving {
            self.moving.set(true);
        }
        value
    }

    pub fn color(&self, name: &'static str, n: usize, to: Rgba) -> Rgba {
        let part = |i: usize, to: f32| self.go(name, n * 4 + i, to, 0.35, EASE);
        Rgba { r: part(0, to.r), g: part(1, to.g), b: part(2, to.b), a: to.a }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_start_and_end_where_they_should() {
        for curve in [LENS, LIQUID, EASE, DRAIN] {
            assert!(curve.at(0.).abs() < 0.001 && (curve.at(1.) - 1.).abs() < 0.001);
        }
        // Goes a little too far and comes back.
        assert!(LENS.at(0.6) > 1.);
        assert!((EASE.at(0.5) - 0.802).abs() < 0.005);
    }

    #[test]
    fn every_icon_is_there() {
        for name in ["back", "history", "turning", "circle", "careful"] {
            assert!(icon_file(name).unwrap().ends_with("</svg>"));
        }
        assert!(icon_file("nothing").is_none());
    }
}
