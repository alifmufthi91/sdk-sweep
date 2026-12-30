//! The treemap: where each block goes and how it is painted.
use glassloom::gpui::{
    App, Bounds, FontWeight, Hsla, Pixels, Rgba, ShapedLine, SharedString, TextRun, Window, fill, hsla,
    linear_color_stop, linear_gradient, point, px, rgb, size,
};
use sweep_scan::{Report, size_label};

use crate::data::{Color, Group, names};
use crate::treemap::{Rect, squarify};

pub const FONT: &str = "Segoe UI";
const HEADER: f32 = 19.;
const GAP: f32 = 3.;

/// One block as it should appear this frame.
pub struct Block {
    pub group: usize,
    /// Position in `Report::items`.
    pub item: usize,
    pub rect: Rect,
    pub alpha: f32,
}

/// A group's name above its blocks.
pub struct Header {
    pub group: usize,
    pub rect: Rect,
    pub alpha: f32,
}

/// Lays out all groups in `area`. With `zoom`, that group grows to fill the area
/// as `t` goes from 0 to 1 while the others move out and fade.
pub fn layout(
    groups: &[Group],
    report: &Report,
    area: Rect,
    zoom: Option<usize>,
    t: f32,
) -> (Vec<Block>, Vec<Header>) {
    let totals: Vec<f32> = groups.iter().map(|g| g.bytes as f32).collect();
    let areas = squarify(&totals, area);
    let camera = zoom.map(|z| area.lerp(areas[z], t));
    let (mut blocks, mut headers) = (Vec::new(), Vec::new());
    for (g, group) in groups.iter().enumerate() {
        let sizes: Vec<f32> =
            group.items.iter().map(|i| report.items[*i].bytes as f32).collect();
        let mut inner = areas[g].inset(GAP);
        if inner.w > 80. && inner.h > 60. {
            let rect = Rect { h: HEADER, ..inner };
            inner.y += HEADER;
            inner.h -= HEADER;
            let rect = camera.map_or(rect, |c| rect.through(c, area));
            if t < 1. {
                headers.push(Header { group: g, rect, alpha: 1. - t });
            }
        }
        let small = squarify(&sizes, inner);
        let large = (zoom == Some(g)).then(|| squarify(&sizes, area.inset(GAP)));
        for (i, rect) in small.into_iter().enumerate() {
            let (rect, alpha) = match (&large, camera) {
                (Some(large), _) => (rect.lerp(large[i], t), 1.),
                (None, Some(camera)) => (rect.through(camera, area), 1. - t),
                _ => (rect, 1.),
            };
            if alpha > 0. {
                blocks.push(Block { group: g, item: group.items[i], rect, alpha });
            }
        }
    }
    (blocks, headers)
}

/// What is needed to paint one block, detached from the view.
pub struct Paint {
    rect: Rect,
    /// `rect`, continued under the glass if it touches it.
    fill: Rect,
    color: Rgba,
    alpha: f32,
    lit: bool,
    title: SharedString,
    detail: SharedString,
    size: SharedString,
}

pub struct Title {
    rect: Rect,
    alpha: f32,
    text: SharedString,
}

/// Blocks at the right and bottom of `area` continue up to `full`, so the glass
/// has something to bend while every block stays readable and clickable beside it.
pub fn extend(rect: Rect, area: Rect, full: Rect) -> Rect {
    const NEAR: f32 = 2. * GAP;
    let mut out = rect;
    if rect.x + rect.w > area.x + area.w - NEAR {
        out.w = out.w.max(full.x + full.w - rect.x);
    }
    if rect.y + rect.h > area.y + area.h - NEAR {
        out.h = out.h.max(full.y + full.h - rect.y);
    }
    out
}

pub fn pick(color: Color, dark: bool) -> Rgba {
    rgb(if dark { color.dark } else { color.light })
}

/// A color between two others.
pub fn mix(from: Rgba, to: Rgba, t: f32) -> Rgba {
    let f = |a: f32, b: f32| a + (b - a) * t;
    Rgba { r: f(from.r, to.r), g: f(from.g, to.g), b: f(from.b, to.b), a: f(from.a, to.a) }
}

impl Paint {
    pub fn new(
        block: &Block,
        color: Rgba,
        report: &Report,
        fill: Rect,
        lit: bool,
        chosen: bool,
    ) -> Self {
        let item = &report.items[block.item];
        let (title, detail) = names(item);
        Self {
            rect: block.rect.inset(1.),
            fill: fill.inset(1.),
            color,
            alpha: block.alpha,
            lit: lit || chosen,
            title: if chosen { format!("✓ {title}").into() } else { title.into() },
            detail: detail.into(),
            size: size_label(item.bytes).into(),
        }
    }
}

impl Title {
    pub fn new(header: &Header, group: &Group) -> Self {
        Self {
            rect: header.rect,
            alpha: header.alpha,
            text: format!("{}  {}", group.name, size_label(group.bytes)).into(),
        }
    }
}

/// Black or white, whichever reads better. The better one always reaches 4.5:1.
fn ink_on(color: Rgba) -> Hsla {
    let linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let y = 0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b);
    if 1.05 / (y + 0.05) >= (y + 0.05) / 0.05 { hsla(0., 0., 1., 1.) } else { hsla(0., 0., 0., 1.) }
}

fn shape(
    text: SharedString,
    font_size: f32,
    weight: FontWeight,
    ink: Hsla,
    window: &Window,
) -> ShapedLine {
    let mut font = window.text_style().font();
    font.family = FONT.into();
    font.weight = weight;
    let run = TextRun {
        len: text.len(),
        font,
        color: ink,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(text, px(font_size), &[run], None)
}

/// The text, or its beginning and `…` if it is wider than `width`.
/// `None` if hardly any of it fits.
fn fitted(
    text: &SharedString,
    width: f32,
    font_size: f32,
    weight: FontWeight,
    ink: Hsla,
    window: &Window,
) -> Option<ShapedLine> {
    let line = shape(text.clone(), font_size, weight, ink, window);
    if f32::from(line.width) <= width {
        return Some(line);
    }
    let count = text.chars().count();
    let mut fits = (count as f32 * width / f32::from(line.width)) as usize;
    loop {
        fits = fits.saturating_sub(1);
        if fits < 4 {
            return None;
        }
        let short: String = text.chars().take(fits).collect();
        let line = shape(format!("{}…", short.trim_end()).into(), font_size, weight, ink, window);
        if f32::from(line.width) <= width {
            return Some(line);
        }
    }
}

/// Shortens list text. GPUI's own way measures list rows before their width is known.
pub fn shorten(text: String, width: f32, font_size: f32, window: &Window) -> SharedString {
    let text = SharedString::from(text);
    fitted(&text, width, font_size, FontWeight::NORMAL, Hsla::default(), window)
        .map_or(text, |line| line.text.clone())
}

pub fn width_of(text: &str, font_size: f32, window: &Window) -> f32 {
    let text = SharedString::from(text.to_string());
    shape(text, font_size, FontWeight::NORMAL, Hsla::default(), window).width.into()
}

/// Paints one line, shortened to `width`. Returns whether anything fitted.
fn text(
    text: &SharedString,
    (x, y, width): (f32, f32, f32),
    font_size: f32,
    weight: FontWeight,
    ink: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some(line) = fitted(text, width, font_size, weight, ink, window) else { return false };
    if let Err(e) = line.paint(point(px(x), px(y)), px(16.), window, cx) {
        log::warn!("label not drawn: {e}");
    }
    true
}

pub fn paint(blocks: Vec<Paint>, titles: Vec<Title>, ink: Hsla, window: &mut Window, cx: &mut App) {
    let bounds = |r: Rect| -> Bounds<Pixels> {
        Bounds::new(point(px(r.x), px(r.y)), size(px(r.w), px(r.h)))
    };
    for b in blocks {
        let r = b.fill;
        if r.w < 0.5 || r.h < 0.5 {
            continue;
        }
        let mut face = Hsla::from(b.color);
        face.a = b.alpha;
        let shade = |by: f32| Hsla { l: (face.l + by).clamp(0., 1.), ..face };
        let (top, bottom) = (linear_color_stop(shade(0.03), 0.), linear_color_stop(shade(-0.03), 1.));
        let label = ink_on(b.color).opacity(b.alpha);
        let mut quad = fill(bounds(r), linear_gradient(155., top, bottom))
            .corner_radii(px((r.w.min(r.h) * 0.12).min(7.)));
        if b.lit {
            // An outline, because a lighter fill could be taken for another group's color.
            quad = quad.border_widths(px(2.5)).border_color(ink);
        }
        window.paint_quad(quad);
        let r = b.rect;
        if r.w < 50. || r.h < 24. || b.alpha < 0.5 {
            continue;
        }
        let (x, w) = (r.x + 8., r.w - 14.);
        let named = text(&b.title, (x, r.y + 5., w), 13., FontWeight::SEMIBOLD, label, window, cx);
        if named && r.h >= 40. {
            text(&b.size, (x, r.y + 21., w), 11.5, FontWeight::NORMAL, label, window, cx);
        }
        if named && r.h >= 56. && !b.detail.is_empty() {
            text(&b.detail, (x, r.y + 37., w), 11.5, FontWeight::NORMAL, label, window, cx);
        }
    }
    for t in titles.iter().filter(|t| t.alpha > 0.3) {
        let at = (t.rect.x + 4., t.rect.y + 1., t.rect.w - 8.);
        text(&t.text, at, 12., FontWeight::SEMIBOLD, ink.opacity(t.alpha), window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_blocks_touching_the_glass_are_extended() {
        let area = Rect::new(8., 8., 800., 600.);
        let full = Rect::new(8., 8., 1100., 700.);
        let middle = Rect::new(100., 100., 50., 50.);
        assert_eq!(extend(middle, area, full), middle);
        let corner = extend(Rect::new(700., 500., 105., 105.), area, full);
        assert_eq!((corner.x + corner.w, corner.y + corner.h), (1108., 708.));
    }

    #[test]
    fn labels_are_readable_on_every_color() {
        assert_eq!(ink_on(rgb(0x000000)).l, 1.);
        assert_eq!(ink_on(rgb(0xfbb315)).l, 0.);
    }
}
