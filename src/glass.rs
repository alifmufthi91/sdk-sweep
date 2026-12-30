//! Every use of the glass library goes through here, so it can be replaced in one place.
use glassloom::{
    GlassButton, GlassSegmentedPicker, GlassSlider, GlassSurface,
    gpui::{AnyElement, App, ElementId, Rgba, SharedString, Window, div, prelude::*, px, size},
};

#[derive(Clone, Copy)]
pub struct Glass {
    /// 0 is clear, 0.5 regular, 1 frosted.
    pub strength: f32,
    pub solid: bool,
}

impl Glass {
    /// A floating panel. Text placed in it should use the returned color.
    pub fn panel(self, radius: f32, window: &Window) -> (AnyElement, Rgba) {
        let (surface, ink) = GlassSurface::at_strength(self.strength, px(radius))
            .content_backing(0.62)
            .opaque(self.solid)
            .with_adaptive_foreground(window);
        (surface.into_any_element(), ink)
    }

    /// A panel that covers the window, for text that must be read with care.
    pub fn screen(self, radius: f32, window: &Window) -> (AnyElement, Rgba) {
        let (surface, ink) = GlassSurface::at_strength(1., px(radius))
            .content_backing(0.85)
            .opaque(self.solid)
            .with_adaptive_foreground(window);
        (surface.into_any_element(), ink)
    }

    /// The capsule behind the controls. They share it, which costs less than one surface each.
    pub fn bar(self, height: f32, window: &Window) -> (AnyElement, Rgba) {
        let (surface, ink) = GlassSurface::at_strength(self.strength, px(height / 2.))
            .content_backing(0.45)
            .opaque(self.solid)
            .with_adaptive_foreground(window);
        (surface.into_any_element(), ink)
    }

    /// A button for use on a panel or bar.
    pub fn button(
        self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        width: f32,
        height: f32,
        press: impl Fn(&mut Window, &mut App) + 'static,
    ) -> GlassButton {
        GlassButton::new(id, label, press).on_shared_surface(size(px(width), px(height)))
    }

    /// The main action of a panel, in the accent color.
    pub fn action(
        self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        width: f32,
        press: impl Fn(&mut Window, &mut App) + 'static,
    ) -> GlassButton {
        let label = label.into();
        let text = div().w(px(width)).flex().justify_center().child(label.clone());
        GlassButton::new(id, label, press).prominent(true).opaque(self.solid).content(text)
    }

    pub fn picker(
        self,
        id: &'static str,
        name: &'static str,
        labels: impl IntoIterator<Item = &'static str>,
        selected: usize,
        change: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> GlassSegmentedPicker {
        GlassSegmentedPicker::new(id, name, labels, selected, change)
            .opaque(self.solid)
    }

    pub fn slider(
        self,
        value: f64,
        change: impl Fn(f64, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        GlassSlider::new("strength", "Glass strength", 0.0..=100.0, value, change)
            .step(5.)
            .strength(self.strength)
    }
}
