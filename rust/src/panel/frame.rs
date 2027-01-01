//! Paint the launcher's outside edge exactly once in GPUI's alpha swap chain.

use super::{Launcher, Palette};
use flickd_preview::platform::desktop::{self, PanelEdge};
use gpui::{
    AnyElement, Bounds, Div, Edges, InteractiveElement, IntoElement, ParentElement, Pixels, Rgba,
    Styled, Window, canvas, div, px, quad, transparent_black,
};

// Win11's normal DWM rounding is smaller than the app-owned radius; leave it
// in charge of the whole backdrop and draw only a soft, inset interior line.
const NATIVE_OUTLINE_RADIUS: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FramePaint {
    pub(crate) pixels: (f32, f32),
    pub(crate) edge: PanelEdge,
    pub(crate) radius: f32,
    pub(crate) hairline: f32,
    pub(crate) alpha: f32,
    pub(crate) fullscreen: bool,
}

#[derive(Clone, Copy, Debug)]
struct FrameGeometry {
    radius: Pixels,
    hairline: Pixels,
    edge: PanelEdge,
}

impl FrameGeometry {
    fn new(edge: PanelEdge, scale: f32, expanded: bool) -> Self {
        let edge = if expanded { PanelEdge::Square } else { edge };
        let radius = match edge {
            PanelEdge::Gpu | PanelEdge::LegacyAcrylic => desktop::PANEL_RADIUS,
            PanelEdge::Native => NATIVE_OUTLINE_RADIUS,
            PanelEdge::Square => 0.,
        };
        Self { edge, radius: px(radius), hairline: px(1. / scale) }
    }

    fn for_window(edge: PanelEdge, window: &Window) -> Self {
        Self::new(edge, window.scale_factor(), window.is_maximized() || window.is_fullscreen())
    }
}

fn blend_surface(base: Rgba, tint: Rgba, strength: f32) -> Rgba {
    // Mix colors without writing another alpha layer. In the pinned Windows
    // quad pipeline alpha accumulates additively across separate primitives.
    let mix = |base, tint| base * (1. - strength) + tint * strength;
    Rgba { r: mix(base.r, tint.r), g: mix(base.g, tint.g), b: mix(base.b, tint.b), ..base }
}

fn frame_outline_color(base: Rgba, palette: Palette, active: bool) -> Rgba {
    if active { blend_surface(base, palette.accent, 0.52) }
    else { blend_surface(base, palette.ink, 0.21) }
}

impl Palette {
    pub(super) fn surfaces(self, glass: bool, opacity: u8) -> (Rgba, Option<Rgba>) {
        if glass {
            (Rgba { a: opacity as f32 / 100., ..self.base }, None)
        } else {
            (self.base, Some(self.sheet))
        }
    }
}

impl Launcher {
    fn panel_dialog_visible(&self) -> bool {
        self.has_dialog() && self.settings.is_none() && !self.settings_opening
    }

    pub(super) fn panel_content_opacity(&self) -> f32 {
        if self.panel_dialog_visible() { 0.80 - 0.10 * self.overlay.value() } else { 1. }
    }

    pub(super) fn panel_frame(&self, base: Rgba, window: &Window, palette: Palette) -> Div {
        let geometry = FrameGeometry::for_window(self.panel_edge(), window);
        let frame_base = if self.panel_dialog_visible() {
            blend_surface(base, palette.scrim, palette.scrim.a * (0.5 + 0.5 * self.overlay.value()))
        } else { base };
        let smoke = self.panel_paint_probe();

        div().child(canvas(|_, _, _| (), move |bounds, (), window, _| {
            let (radius, hairline) = (geometry.radius, geometry.hairline);
            let (paint_radius, width) = match geometry.edge {
                PanelEdge::Gpu | PanelEdge::LegacyAcrylic => (radius, hairline),
                _ => (px(0.), px(0.)),
            };
            let active = window.is_window_active();
            let edge_color = frame_outline_color(frame_base, palette, active);
            // One quad drives all four straight edge segments and arcs. An
            // extra top stroke would double-cover the first physical pixel.
            window.paint_quad(quad(bounds, paint_radius, frame_base, width, edge_color, Default::default()));
            if geometry.edge == PanelEdge::Native {
                // Native covers the visible silhouette. This is an internal
                // keyline, so the 1-device-pixel native inset cannot clip it.
                paint_inner_outline(window, bounds, geometry, Rgba { a: if active { 0.50 } else { 0.24 },
                    ..if active { palette.accent } else { palette.ink } });
            }
            if let Some(smoke) = smoke {
                let scale = window.scale_factor();
                smoke.set(Some(FramePaint {
                    pixels: (f32::from(bounds.size.width) * scale, f32::from(bounds.size.height) * scale),
                    edge: geometry.edge,
                    radius: f32::from(radius) * scale,
                    hairline: if geometry.edge == PanelEdge::Square { 0. } else { f32::from(hairline) * scale },
                    alpha: frame_base.a,
                    fullscreen: window.is_fullscreen(),
                }));
            }
        }).absolute().top_0().left_0().size_full())
    }

    pub(super) fn panel_modal_layer(&self, window: &Window, overlay: AnyElement) -> Div {
        let geometry = FrameGeometry::for_window(self.panel_edge(), window);
        // GPUI 0.2.2 only supports rectangular content masks. Keep opaque
        // dialog/sheet pixels (and their shadows) off the anti-aliased corners.
        // The outer, paint-free occluder retains the original hit-test scope.
        let inset = if geometry.edge == PanelEdge::Square {
            px(0.)
        } else {
            // A symmetric rectangle clears the curve at the 45° point; using
            // the full radius would unnecessarily shrink a compact modal.
            geometry.radius * (1. - std::f32::consts::FRAC_1_SQRT_2) + geometry.hairline * 2.
        };
        div().absolute().top_0().left_0().size_full().occlude()
            .opacity(0.5 + 0.5 * self.overlay.value())
            .child(div().absolute().top(inset).right(inset).bottom(inset).left(inset)
                .overflow_hidden().child(overlay))
    }
}

pub(crate) fn opaque_window_frame(base: Rgba, window: &Window, edge: PanelEdge) -> Div {
    let geometry = FrameGeometry::for_window(edge, window);
    let radius = if geometry.edge == PanelEdge::Gpu { geometry.radius } else { px(0.) };
    div().relative().size_full().bg(base).rounded(radius)
}

pub(crate) fn opaque_window_outline(palette: Palette, window: &Window, edge: PanelEdge) -> impl IntoElement + use<> {
    let geometry = FrameGeometry::for_window(edge, window);
    canvas(|_, _, _| (), move |bounds, (), window, _| {
        // Square fallback keeps the system's real accessibility border.
        if geometry.edge != PanelEdge::Square {
            let active = window.is_window_active();
            let edge_color = if active { Rgba { a: 0.48, ..palette.accent } }
                else { Rgba { a: 0.21, ..palette.ink } };
            paint_inner_outline(window, bounds, geometry, edge_color);
        }
    }).absolute().top_0().left_0().size_full()
}

fn paint_inner_outline(window: &mut Window, bounds: Bounds<Pixels>, geometry: FrameGeometry, color: Rgba) {
    // Keep this second primitive's AA pixels away from the foreground shape;
    // blending in the same curve would accumulate alpha in its transition.
    let inset = if geometry.edge == PanelEdge::Gpu { geometry.hairline * 1.5 } else { geometry.hairline };
    let radius = (geometry.radius - inset).max(px(0.));
    window.paint_quad(quad(bounds.inset(inset), radius, transparent_black(), Edges::all(geometry.hairline), color, Default::default()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_hairline_is_one_device_pixel_and_expand_is_square() {
        for scale in [1., 1.25, 1.5, 1.75, 2., 2.5, 3.] {
            for edge in [PanelEdge::Gpu, PanelEdge::LegacyAcrylic, PanelEdge::Native, PanelEdge::Square] {
                let geometry = FrameGeometry::new(edge, scale, false);
                assert!((f32::from(geometry.hairline) * scale - 1.).abs() < f32::EPSILON * 2.);
                let radius = if edge == PanelEdge::Square { 0. } else if edge == PanelEdge::Native { 8. } else { 12. };
                assert_eq!(f32::from(geometry.radius) * scale, radius * scale);
                let expanded = FrameGeometry::new(edge, scale, true);
                assert_eq!(expanded.edge, PanelEdge::Square);
                assert_eq!(expanded.radius, px(0.));
            }
        }
    }

    #[test]
    fn tint_and_modal_keep_user_alpha() {
        for dark in [false, true] {
            let palette = Palette::new(dark);
            for opacity in 35..=95 {
                let (base, _) = palette.surfaces(true, opacity);
                let edge = frame_outline_color(base, palette, true);
                let inactive = frame_outline_color(base, palette, false);
                let modal = blend_surface(base, palette.scrim, palette.scrim.a);
                assert_eq!(base.a, opacity as f32 / 100.);
                assert_eq!((edge.a, modal.a), (base.a, base.a));
                assert_ne!(edge, base);
                assert_ne!(edge, inactive);
            }
        }
    }
}
