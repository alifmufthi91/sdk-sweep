//! Squarified treemap layout. Pure geometry, no drawing.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn inset(self, d: f32) -> Self {
        Self::new(
            self.x + d,
            self.y + d,
            (self.w - 2. * d).max(0.),
            (self.h - 2. * d).max(0.),
        )
    }

    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    pub fn lerp(self, to: Self, t: f32) -> Self {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Self::new(
            f(self.x, to.x),
            f(self.y, to.y),
            f(self.w, to.w),
            f(self.h, to.h),
        )
    }

    /// Where `self` lands when the area `camera` is stretched to fill `screen`.
    pub fn through(self, camera: Self, screen: Self) -> Self {
        let sx = screen.w / camera.w.max(0.001);
        let sy = screen.h / camera.h.max(0.001);
        Self::new(
            screen.x + (self.x - camera.x) * sx,
            screen.y + (self.y - camera.y) * sy,
            self.w * sx,
            self.h * sy,
        )
    }
}

fn worst_ratio(row: &[f32], sum: f32, side: f32) -> f32 {
    let depth = sum / side;
    row.iter().fold(1f32, |worst, area| {
        let len = area / depth;
        worst.max(len / depth).max(depth / len)
    })
}

/// Returns one rect per value, in input order. Values must be positive and sorted
/// from largest to smallest for the squarest result.
pub fn squarify(values: &[f32], area: Rect) -> Vec<Rect> {
    let total: f32 = values.iter().sum();
    if total <= 0. || area.w <= 0. || area.h <= 0. {
        return vec![Rect::default(); values.len()];
    }
    let scale = area.w * area.h / total;
    let areas: Vec<f32> = values.iter().map(|v| v * scale).collect();
    let mut out = Vec::with_capacity(values.len());
    let mut free = area;
    let mut start = 0;
    while start < areas.len() {
        let side = free.w.min(free.h).max(0.001);
        let mut end = start + 1;
        let mut sum = areas[start];
        let mut worst = worst_ratio(&areas[start..end], sum, side);
        while end < areas.len() {
            let next = worst_ratio(&areas[start..=end], sum + areas[end], side);
            if next > worst {
                break;
            }
            sum += areas[end];
            worst = next;
            end += 1;
        }
        let depth = sum / side;
        let mut offset = 0.;
        for a in &areas[start..end] {
            let len = a / depth;
            out.push(if free.w >= free.h {
                Rect::new(free.x, free.y + offset, depth, len)
            } else {
                Rect::new(free.x + offset, free.y, len, depth)
            });
            offset += len;
        }
        if free.w >= free.h {
            free.x += depth;
            free.w = (free.w - depth).max(0.);
        } else {
            free.y += depth;
            free.h = (free.h - depth).max(0.);
        }
        start = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 10., y: 20., w: 900., h: 500. };

    fn values() -> Vec<f32> {
        (1..=500).rev().map(|v| v as f32).collect()
    }

    #[test]
    fn areas_are_proportional_and_fill_the_space() {
        let v = values();
        let total: f32 = v.iter().sum();
        let rects = squarify(&v, AREA);
        assert_eq!(rects.len(), v.len());
        for (r, v) in rects.iter().zip(&v) {
            let want = v / total * AREA.w * AREA.h;
            assert!((r.w * r.h - want).abs() < want * 0.02 + 0.05, "{r:?} {want}");
        }
    }

    #[test]
    fn rects_stay_inside_and_do_not_overlap() {
        let rects = squarify(&values(), AREA);
        for (i, a) in rects.iter().enumerate() {
            assert!(a.x >= AREA.x - 0.1 && a.x + a.w <= AREA.x + AREA.w + 0.1);
            assert!(a.y >= AREA.y - 0.1 && a.y + a.h <= AREA.y + AREA.h + 0.1);
            for b in &rects[i + 1..] {
                let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
                let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
                assert!(w < 0.1 || h < 0.1, "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn empty_input_and_empty_area_are_safe() {
        assert!(squarify(&[], AREA).is_empty());
        assert_eq!(squarify(&[1.], Rect::default()), vec![Rect::default()]);
    }

    #[test]
    fn camera_maps_itself_onto_the_screen() {
        let cam = Rect::new(100., 50., 200., 100.);
        assert_eq!(cam.through(cam, AREA), AREA);
    }
}
