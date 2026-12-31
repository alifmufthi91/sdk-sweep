> Copy of glassloom-gpui-desktop 0.2.0, changed for Sweep: `set_app_appearance` in
> `src/platform/windows/util.rs` (exported in `src/platform.rs`) lets the app choose a
> light or dark look of its own, and `edge_light`, `bloom` and `inner_glow` in `src/color.rs`
> (drawn by `light_color` in `src/platform/windows/shaders.hlsl`) draw light inside a rounded
> shape. The same for macOS: `set_app_appearance` in `src/platform/mac/window_appearance.rs`,
> `light_color` in `src/platform/mac/shaders.metal`, and `start_window_move` in
> `src/platform/mac/window.rs`. Nothing else differs from the published crate.

# Glassloom renderer

Modified [GPUI 0.2.2](https://crates.io/crates/gpui/0.2.2) by Zed Industries and contributors, licensed under Apache-2.0. Glassloom changes window handling, scene composition and rendering. Use `glassloom::gpui` in apps.
