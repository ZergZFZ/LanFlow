//! Appearance for in-window dialogs and sheets. Hosts own the window shape
//! and any backdrop; these helpers do not own focus or dismissal.
use crate::panel::Palette;
use gpui::{div, point, px, rems, BoxShadow, Div, Rgba, Styled};

pub(crate) fn modal_scope() -> Div {
    use gpui::InteractiveElement as _;

    div().absolute().top_0().left_0().size_full().occlude()
}

pub(crate) fn modal_surface(c: Palette) -> Div {
    div()
        .rounded(rems(0.875))
        .border_1()
        .border_color(c.line)
        .bg(c.sheet)
        .text_color(c.ink)
        // Shadow lengths are paint geometry, not layout. Use one soft layer.
        .shadow(vec![BoxShadow {
            color: Rgba { a: 0.16, ..c.scrim }.into(),
            offset: point(px(0.), px(2.)),
            blur_radius: px(8.),
            spread_radius: px(-1.),
        }])
}
