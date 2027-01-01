//! Focus and row navigation shared by the in-window destination choosers.
use crate::{launcher::Launcher, panel::Palette};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

pub(crate) fn cycle_focus<'a, T>(stops: &'a [(T, FocusHandle)], reverse: bool, win: &Window) -> Option<&'a (T, FocusHandle)> {
    let last = stops.len().checked_sub(1)?;
    let current = stops.iter().position(|(_, handle)| handle.is_focused(win));
    let next = match (current, reverse) {
        (Some(0) | None, true) => last,
        (Some(pos), true) => pos - 1,
        (Some(pos), false) if pos < last => pos + 1,
        _ => 0,
    };
    stops.get(next)
}

// Keep the original Button geometry. The outside wrapper owns Tab focus and
// keyboard actions, while the Button still handles pointer activation.
pub(crate) fn command_focus(focus: &FocusHandle, enabled: bool, control: impl IntoElement, c: Palette) -> Div {
    div().track_focus(focus).rounded_md()
        .when(enabled, |el| el.focus(move |style| style.shadow(vec![BoxShadow {
            color: c.accent.into(), offset: point(px(0.), px(0.)),
            blur_radius: px(0.), spread_radius: px(1.),
        }])))
        .child(control)
}

fn activation_key(stroke: &Keystroke) -> bool {
    !stroke.modifiers.modified() && matches!(stroke.key.as_str(), "enter" | "space")
}

#[derive(Default)]
pub(crate) struct ButtonPress(Option<(FocusHandle, bool)>);

impl ButtonPress {
    // A release may only activate the same control that received the initial
    // press, never one reached after Tab, an IME commit, or a new overlay.
    pub(crate) fn press(&mut self, event: &KeyDownEvent, focus: Option<FocusHandle>) -> bool {
        if !activation_key(&event.keystroke) {
            self.clear();
            return false;
        }
        if !event.is_held {
            self.0 = focus.clone().map(|focus| (focus, event.keystroke.key == "enter"));
        }
        focus.is_some()
    }

    pub(crate) fn release(&mut self, event: &KeyUpEvent, win: &Window) -> bool {
        if !matches!(event.keystroke.key.as_str(), "enter" | "space") { return false; }
        self.0.take().is_some_and(|(focus, enter)| {
            activation_key(&event.keystroke) && enter == (event.keystroke.key == "enter") && focus.is_focused(win)
        })
    }

    pub(crate) fn clear(&mut self) { self.0 = None; }
}

pub(crate) fn destination_name(name: impl Into<SharedString>) -> Stateful<Div> {
    let name = name.into();
    div().id("destination-name").flex_1().min_w_0().whitespace_normal().child(name.clone())
        .tooltip(move |win, cx| Tooltip::new(name.clone()).build(win, cx))
}

#[derive(Clone, Copy)]
pub(crate) enum Highlight {
    Previous,
    Next,
    First,
    Last,
}

pub(crate) struct DestinationPicker {
    count: usize,
    disabled: Option<usize>,
    row: Option<usize>,
    list: FocusHandle,
    back: FocusHandle,
    scroll: ScrollHandle,
}

impl DestinationPicker {
    pub(crate) fn new(count: usize, preferred: Option<usize>, disabled: Option<usize>, cx: &Context<Launcher>) -> Self {
        let mut picker = Self {
            count, disabled, row: None, list: cx.focus_handle(), back: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        };
        let row = preferred.filter(|&row| picker.enabled(row))
            .or_else(|| picker.next_row(Highlight::First));
        picker.reveal(row);
        picker
    }

    pub(crate) fn enabled(&self, row: usize) -> bool { row < self.count && self.disabled != Some(row) }

    pub(crate) fn row(&self) -> Option<usize> { self.row }

    pub(crate) fn focus_initial(&self, win: &mut Window) {
        if self.row.is_some() { self.list.focus(win); } else { self.back.focus(win); }
    }

    pub(crate) fn list_focused(&self, win: &Window) -> bool { self.list.is_focused(win) }

    pub(crate) fn back_focused(&self, win: &Window) -> bool { self.back.is_focused(win) }

    pub(crate) fn focused_control(&self, win: &Window) -> Option<FocusHandle> {
        if self.list_focused(win) && self.row.is_some() { Some(self.list.clone()) }
        else if self.back_focused(win) { Some(self.back.clone()) }
        else { None }
    }

    pub(crate) fn tab(&self, win: &mut Window) {
        // Two stops: Tab and Shift+Tab follow the same cycle. Leave the list
        // out entirely when there is no enabled choice.
        if let Some(row) = self.row && !self.list_focused(win) {
            self.scroll.scroll_to_item(row);
            self.list.focus(win);
        } else {
            self.back.focus(win);
        }
    }

    pub(crate) fn move_highlight(&mut self, to: Highlight, win: &Window) -> bool {
        if !self.list_focused(win) { return false; }
        let next = self.next_row(to);
        self.reveal(next);
        true
    }

    fn next_row(&self, to: Highlight) -> Option<usize> {
        let enabled = |row| self.enabled(row);
        match (to, self.row) {
            (Highlight::Previous, Some(row)) => (0..row).rev().find(|&row| enabled(row)).or(self.row),
            (Highlight::Next, Some(row)) => (row + 1..self.count).find(|&row| enabled(row)).or(self.row),
            (Highlight::Last, _) => (0..self.count).rev().find(|&row| enabled(row)),
            _ => (0..self.count).find(|&row| enabled(row)),
        }
    }

    fn reveal(&mut self, row: Option<usize>) {
        self.row = row;
        if let Some(row) = row { self.scroll.scroll_to_item(row); }
    }

    pub(crate) fn list(&self, id: &'static str, c: Palette) -> Stateful<Div> {
        div().id(id).track_focus(&self.list).track_scroll(&self.scroll)
            .rounded_md().border_1().border_color(transparent_black())
            .focus(move |style| style.border_color(c.accent))
            .flex().flex_col().min_h_0().min_w_0().overflow_y_scroll().max_h(rems(14.))
    }

    pub(crate) fn row_style(&self, row: usize, c: Palette) -> Stateful<Div> {
        let active = self.row == Some(row);
        div().id(("destination", row)).min_h_8().flex_none().flex().items_center().gap_2()
            .px_3().py_1().rounded_md().border_1().border_color(transparent_black())
            .when(active, |el| el.border_color(c.accent))
            .when(self.enabled(row), |el| el.hover(move |style| style.bg(c.hover))
                .active(move |style| style.bg(c.tint)))
    }

    pub(crate) fn back_button(&self, button: impl IntoElement, c: Palette) -> Div {
        command_focus(&self.back, true, button, c)
    }
}
