//! The glass tube: every size as a share of one line, filled with colored liquid.
use glassloom::gpui::{
    AnyElement, App, Bounds, BoxShadow, ContentMask, Corners, Hsla, Div, Pixels, Rgba, Stateful, Window, bloom, canvas,
    div, fill, inner_glow, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, size,
};
use sweep_scan::size_label;

use crate::ui::{self, DRAIN, Face, INK, LIQUID, MEDIUM, Motion, black, glass, press, white};

const PADDING: f32 = 10.;
const GAP: f32 = 3.;
/// Nothing gets smaller than this share, so it can still be seen and clicked.
const LEAST: f32 = 0.013;

pub struct Part {
    pub name: String,
    pub bytes: u64,
    /// `None` for space that is free.
    pub color: Option<u32>,
    /// How full it is, from 0 to 1.
    pub level: f32,
    pub ink: u32,
    /// Off for something that is only partly filled.
    pub labeled: bool,
}

impl Part {
    pub fn new(name: impl Into<String>, bytes: u64, color: u32) -> Self {
        Self { name: name.into(), bytes, color: Some(color), level: 1., ink: ui::DARK, labeled: true }
    }
}

/// Where a part is, as shares of the tube.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    left: f32,
    width: f32,
}

/// Lines the parts up. The whole tube stands for `scale`, or for all parts if they need more.
fn places(bytes: &[u64], scale: u64) -> Vec<Place> {
    let raw: Vec<f32> =
        bytes.iter().map(|b| (*b as f64 / scale.max(1) as f64).max(LEAST as f64) as f32).collect();
    let all = raw.iter().sum::<f32>().max(1.);
    let mut left = 0.;
    raw.iter()
        .map(|w| {
            let place = Place { left, width: w / all };
            left += place.width;
            place
        })
        .collect()
}

/// A tube of a kind that keeps its own motion.
pub struct Tube<'a> {
    pub id: &'static str,
    pub motion: &'a Motion,
    /// Outer width and height.
    pub width: f32,
    pub height: f32,
    /// The radius of the ends of the first and last part.
    pub ends: f32,
    pub compact: bool,
}

struct Shape {
    bounds: Bounds<Pixels>,
    radii: Corners<Pixels>,
    color: Option<Rgba>,
    level: f32,
}

type Picked = std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)>;

impl Tube<'_> {
    /// `lens` is the part to raise. `mark` is a line at a share of the tube with its label.
    pub fn draw(
        self,
        parts: Vec<Part>,
        scale: u64,
        lens: Option<usize>,
        mark: Option<(f32, String)>,
        picked: Option<Picked>,
    ) -> AnyElement {
        let (inner, high) = (self.width - 2. * PADDING, self.height - 2. * PADDING);
        let bytes: Vec<u64> = parts.iter().map(|p| p.bytes).collect();
        let places = places(&bytes, scale);
        let full = places.last().is_some_and(|p| p.left + p.width > 0.995);
        let browse = picked.is_some();
        let mut shapes = Vec::new();
        let mut labels: Vec<AnyElement> = Vec::new();
        for (n, (part, place)) in parts.iter().zip(&places).enumerate() {
            let last = full && n + 1 == parts.len();
            let left = self.motion.go(self.id, n * 3, place.left * inner, 0.5, LIQUID);
            let end = place.left * inner + place.width * inner - if last { 0. } else { GAP };
            let width = (self.motion.go(self.id, n * 3 + 1, end, 0.5, LIQUID) - left).max(1.);
            let level = self.motion.go(self.id, n * 3 + 2, part.level, 0.7, DRAIN);
            let color = part.color.map(|c| self.motion.color(self.id, n + 10_000, rgb(c)));
            let bounds = Bounds::new(point(px(left), px(0.)), size(px(width), px(high)));
            let radius = |outer: bool| px((if outer { self.ends } else { 9. }).min(width / 2.));
            let (a, b) = (radius(n == 0), radius(last));
            let radii = Corners { top_left: a, bottom_left: a, top_right: b, bottom_right: b };
            shapes.push(Shape { bounds, radii, color, level });

            let shown = size_label(part.bytes);
            let room = place.width * inner;
            let named = room > part.name.chars().count() as f32 * 7.3 + 28.;
            let text = (part.labeled && room > 74.).then(|| {
                div()
                    .absolute()
                    .left(px(if browse { 18. } else { 16. }))
                    .right(px(8.))
                    .bottom(px(match (self.compact, browse) {
                        (true, _) => 6.,
                        (_, true) => 12.,
                        _ => 10.,
                    }))
                    .whitespace_nowrap()
                    .text_color(rgb(part.ink))
                    .when(named, |d| d.child(div().font_weight(MEDIUM).child(part.name.clone())))
                    .child(div().text_size(px(13.)).line_height(px(17.)).child(shown.clone()))
            });
            let spot = |d: Stateful<Div>| {
                d.absolute().top_0().left(px(left)).w(px(width)).h(px(high)).children(text)
            };
            let tip = format!("{}, {shown}", part.name);
            let picked = picked.clone();
            let pressable = picked.is_some();
            let mut area = press((self.id, n), 9., spot, move |window, cx| {
                if let Some(picked) = &picked {
                    picked(n, window, cx);
                }
            })
            .tip(tip);
            area = area.only_tip(!pressable);
            labels.push(area.into_any_element());
        }
        let lens = lens.and_then(|n| {
            let (place, color) = (places.get(n)?, parts[n].color?);
            let go = |i, to| self.motion.go("lens", i, to, 0.5, LIQUID);
            let left = go(0, place.left * inner - 7.);
            let right = go(1, (place.left + place.width) * inner + 4.);
            let above = if self.compact { 14. } else { 17. };
            let bounds = Bounds::new(
                point(px(left), px(-above)),
                size(px((right - left).max(12.)), px(high + 2. * above)),
            );
            let radius = go(2, if place.width < 0.04 { 13. } else { 28. });
            Some((bounds, px(radius), self.motion.color("lens color", 0, rgb(color))))
        });
        let mark = mark.map(|(at, label)| {
            div()
                .absolute()
                .top(px(-10.))
                .bottom(px(-10.))
                .left(px(at * inner))
                .w(px(2.))
                .bg(rgb(INK))
                .child(
                    div()
                        .absolute()
                        .left(px(14.))
                        .bottom(px(if self.compact { 16. } else { 20. }))
                        .whitespace_nowrap()
                        .child(div().font_weight(MEDIUM).child("Your goal"))
                        .child(
                            div().text_size(px(13.)).line_height(px(17.)).text_color(ui::mute()).child(label),
                        ),
                )
        });
        let glow_top = if browse { 56. } else { 46. };
        let glow_high = if browse { 120. } else { 110. };
        let glows: Vec<(Bounds<Pixels>, Rgba)> = shapes
            .iter()
            .filter_map(|s| {
                let left = s.bounds.left() + px(PADDING);
                let high = glow_high * s.level;
                let at = point(left, px(glow_top + glow_high - high));
                Some((Bounds::new(at, size(s.bounds.size.width, px(high))), s.color?))
            })
            .filter(|(b, _)| b.size.height > px(1.))
            .collect();
        div()
            .relative()
            .flex_none()
            .w(px(self.width))
            .h(px(self.height))
            .when(!ui::solid(), |d| {
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            for (area, color) in &glows {
                                let area = Bounds::new(bounds.origin + area.origin, area.size);
                                window.paint_shadows(area, Corners::default(), &[blurred(*color)]);
                            }
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
            })
            .child(glass(Face::Casing, if browse { 34. } else { 32. }))
            .child(
                div()
                    .absolute()
                    .left(px(PADDING))
                    .top(px(PADDING))
                    .w(px(inner))
                    .h(px(high))
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                for shape in &shapes {
                                    paint_part(shape, bounds, !browse, window);
                                }
                                if let Some((area, radius, color)) = lens {
                                    let area = Bounds::new(bounds.origin + area.origin, area.size);
                                    paint_lens(area, radius, color, window);
                                }
                            },
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                    .children(labels)
                    .children(mark),
            )
            .into_any_element()
    }

    /// A tube with nothing in it.
    pub fn empty(self) -> AnyElement {
        let radius = if self.ends > 22. { 34. } else { 32. };
        div()
            .relative()
            .flex_none()
            .w(px(self.width))
            .h(px(self.height))
            .child(glass(Face::Casing, radius))
            .child(
                div()
                    .absolute()
                    .inset(px(PADDING))
                    .rounded(px(self.ends))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(white(0.02), 0.),
                        linear_color_stop(white(0.07), 1.),
                    ))
                    .child(ui::ring(self.ends, white(0.07))),
            )
            .into_any_element()
    }
}

/// The light that falls out of the tube.
fn blurred(color: Rgba) -> BoxShadow {
    BoxShadow {
        color: Hsla::from(color).opacity(0.42),
        offset: point(px(0.), px(0.)),
        blur_radius: px(46.),
        spread_radius: px(0.),
    }
}

fn paint_part(shape: &Shape, at: Bounds<Pixels>, container: bool, window: &mut Window) {
    let bounds = Bounds::new(at.origin + shape.bounds.origin, shape.bounds.size);
    if container {
        window.paint_quad(fill(bounds, white(0.05)).corner_radii(shape.radii));
        ui::edges(bounds, shape.radii, 0.07, 0.07, 0.07, window);
    }
    let Some(color) = shape.color.filter(|_| shape.level > 0.005) else { return };
    let high = bounds.size.height * shape.level;
    let liquid = Bounds::new(
        point(bounds.left(), bounds.bottom() - high),
        size(bounds.size.width, high),
    );
    let blur = 14. * window.scale_factor();
    window.with_content_mask(Some(ContentMask { bounds: liquid }), |window| {
        let mut radii = shape.radii;
        window.paint_quad(fill(bounds, color).corner_radii(radii));
        if shape.level < 0.999 {
            radii.top_left = px(0.);
            radii.top_right = px(0.);
        }
        window.paint_quad(fill(liquid, bloom(white(0.42), 0.91, 0.56, 1.12)).corner_radii(radii));
        window.paint_quad(fill(liquid, inner_glow(white(0.16), blur, 0.)).corner_radii(radii));
        ui::edges(liquid, radii, 0.55, 0., 0., window);
    });
}

fn paint_lens(bounds: Bounds<Pixels>, radius: Pixels, color: Rgba, window: &mut Window) {
    let radius = radius.min(bounds.size.width / 2.);
    let scale = window.scale_factor();
    ui::drop_shadow(bounds, radius, 14., 17., 0.34, window);
    let shine = linear_gradient(
        180.,
        linear_color_stop(white(0.3), 0.),
        linear_color_stop(white(0.), 0.34),
    );
    window.paint_quad(fill(bounds, color).corner_radii(radius));
    window.paint_quad(fill(bounds, shine).corner_radii(radius));
    window.paint_quad(fill(bounds, bloom(white(0.6), 0.864, 0.504, 1.08)).corner_radii(radius));
    window.paint_quad(
        fill(bounds, inner_glow(white(0.42), 18. * scale, 3. * scale)).corner_radii(radius),
    );
    window.paint_quad(
        fill(bounds, black(0.)).corner_radii(radius).border_widths(px(1.5)).border_color(white(0.8)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_parts_stay_visible_and_everything_fits() {
        let all = places(&[1000, 10, 1], 1011);
        assert!(all[2].width > 0.012);
        let end = all[2].left + all[2].width;
        assert!((end - 1.).abs() < 0.001, "{end}");
        // Less than the scale leaves the rest of the tube empty.
        let some = places(&[25, 25], 100);
        assert_eq!((some[1].left, some[1].width), (0.25, 0.25));
    }
}
