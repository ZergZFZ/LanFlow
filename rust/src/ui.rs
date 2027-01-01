//! Shared presentation for launcher commands. Navigation, drags and text input
//! still belong to the owning view, not to this layer.
use crate::panel::Palette;
use gpui::{prelude::*, *};
use gpui_component::{Disableable, Sizable, button::{Button, ButtonCustomVariant, ButtonVariants}};

pub(crate) mod surfaces;

pub(crate) const ADD: &str = "\u{e710}";
pub(crate) const CHECK: &str = "\u{e73e}";
pub(crate) const ORGANIZE: &str = "\u{e762}"; // Segoe MDL2: MultiSelect
pub(crate) const DISABLED: f32 = 0.55;

// The label has its own ink to avoid the library's hover override. Dim the
// whole button on disable, including custom text and icon children.
pub(crate) trait CommandState {
    fn inactive(self, disabled: bool) -> Self;
}

impl CommandState for Button {
    fn inactive(self, disabled: bool) -> Self {
        self.disabled(disabled).when(disabled, |el| el.opacity(DISABLED))
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Tone {
    Ghost,
    QuietDanger,
    Outline,
    Primary,
    Danger,
}

/// The glyph font ships with Windows. A fixed em square keeps label columns
/// aligned even when the glyph's advance differs from its visible bounds.
pub(crate) fn glyph(icon: &'static str, size: f32) -> Div {
    let em = rems(size / 16.);
    div()
        .flex_none()
        .size(em)
        .text_center()
        .font_family("Segoe MDL2 Assets")
        .text_size(em)
        .line_height(em)
        .child(icon)
}

/// A 16-unit outline icon, sized by the same em slot as the R3 glyphs.
/// Direct GPUI paths avoid missing private-use characters on Windows.
pub(crate) fn group_icon(all: bool, ink: Rgba) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, (), win, _| {
        let unit = bounds.size.width / 16.;
        let at = |x, y| bounds.origin + point(unit * x, unit * y);
        let mut path = PathBuilder::stroke(unit * 1.35);
        if all {
            for (x, y) in [(2., 2.), (9., 2.), (2., 9.), (9., 9.)] {
                path.move_to(at(x, y));
                path.line_to(at(x + 5., y));
                path.line_to(at(x + 5., y + 5.));
                path.line_to(at(x, y + 5.));
                path.close();
            }
        } else {
            path.move_to(at(3., 3.5));
            path.line_to(at(6., 3.5));
            path.line_to(at(7.7, 5.3));
            path.line_to(at(13., 5.3));
            path.curve_to(at(14.4, 6.7), at(14.4, 5.3));
            path.line_to(at(14.4, 11.5));
            path.curve_to(at(13., 13.), at(14.4, 13.));
            path.line_to(at(3., 13.));
            path.curve_to(at(1.6, 11.5), at(1.6, 13.));
            path.line_to(at(1.6, 5.));
            path.curve_to(at(3., 3.5), at(1.6, 3.5));
            path.close();
        }
        if let Ok(shape) = path.build() { win.paint_path(shape, ink); }
    }).size_4().flex_none()
}

fn control(id: impl Into<ElementId>, tone: Tone, c: Palette, cx: &App) -> (Button, Rgba) {
    let style = ButtonCustomVariant::new(cx);
    let (style, ink) = match tone {
        Tone::Ghost | Tone::Outline | Tone::QuietDanger => {
            let style = style.hover(c.hover.into()).active(c.tint.into());
            let style = match tone {
                Tone::Outline => style.border(c.line.into()),
                _ => style,
            };
            (style, if matches!(tone, Tone::QuietDanger) { c.danger } else { c.ink })
        }
        Tone::Primary | Tone::Danger => {
            let fill = if matches!(tone, Tone::Danger) { c.danger } else { c.accent };
            let shade = |a| fill.blend(Rgba { a, ..c.ink }).into();
            (style.color(fill.into()).hover(shade(0.10)).active(shade(0.20)), c.sheet)
        }
    };
    // Keep focus on the existing input/action owner when pressing a command.
    let button = Button::new(id)
        .occlude()
        .tab_stop(false)
        .custom(style.foreground(ink.into()));
    (button, ink)
}

pub(crate) fn command(
    id: impl Into<ElementId>,
    caption: impl Into<SharedString>,
    tone: Tone,
    c: Palette,
    cx: &App,
) -> Button {
    let (button, ink) = control(id, tone, c, cx);
    // 0.5.1 hard-codes a red hovered foreground on Button. Color the semantic
    // label instead, so neutral actions never look destructive on hover.
    button.child(div().flex_none().line_height(relative(1.)).text_color(ink).child(caption.into()))
}

pub(crate) fn icon_button(
    id: &'static str,
    icon: &'static str,
    name: &'static str,
    c: Palette,
    cx: &App,
) -> Button {
    let (button, _) = control(id, Tone::Ghost, c, cx);
    button.size_8().p_0().child(glyph(icon, 16.).text_color(c.soft)).tooltip(name)
}

pub(crate) fn step_button(id: impl Into<ElementId>, increase: bool, c: Palette, cx: &App) -> Button {
    let (button, ink) = control(id, Tone::Outline, c, cx);
    button.small().size_6().p_0().tab_stop(true)
        .child(glyph(if increase { ADD } else { "\u{e738}" }, 14.).text_color(ink))
}

pub(crate) fn labeled_button(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    tone: Tone,
    c: Palette,
    cx: &App,
) -> Button {
    let (button, ink) = control(id, tone, c, cx);
    button.px_3().child(glyph(icon, 16.).text_color(ink))
        .child(div().flex_none().line_height(relative(1.)).text_color(ink).child(label))
}

/// The slot remains in the layout even when the choice is not selected.
pub(crate) fn check_slot(selected: bool) -> Div {
    div().flex_none().size(rems(0.875)).when(selected, |s| s.child(glyph(CHECK, 14.)))
}
