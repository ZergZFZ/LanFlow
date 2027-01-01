//! Sidebar navigation and its single, object-scoped group menu.
use super::Palette;
use crate::{editor::Form, launcher::Launcher, ui::{self, CommandState, Tone}};
use flickd_preview::workspace::{Edit, Workspace};
use gpui::{prelude::*, *};
use gpui_component::{Sizable, menu::{PopupMenu, PopupMenuItem}, tooltip::Tooltip};
use std::{collections::HashMap, sync::Arc};

pub(super) const CONTEXT: &str = "FlickdLauncher";
const MENU_CONTEXT: &str = "FlickdGroupMenu";
actions!(flickd, [RenameSelectedGroup, OpenSelectedGroupMenu, TabFromGroupMenu, BackTabFromGroupMenu,
    PreviousLauncherGroup, NextLauncherGroup, OpenLauncherSettings, AddLauncherItem, ToggleLauncherOrganizer]);

pub(crate) fn bind_group_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("f2", RenameSelectedGroup, Some(CONTEXT)),
        KeyBinding::new("shift-f10", OpenSelectedGroupMenu, Some(CONTEXT)),
        KeyBinding::new("ctrl-pageup", PreviousLauncherGroup, Some(CONTEXT)),
        KeyBinding::new("ctrl-pagedown", NextLauncherGroup, Some(CONTEXT)),
        KeyBinding::new("ctrl-,", OpenLauncherSettings, Some(CONTEXT)),
        KeyBinding::new("ctrl-n", AddLauncherItem, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-m", ToggleLauncherOrganizer, Some(CONTEXT)),
        KeyBinding::new("tab", TabFromGroupMenu, Some(MENU_CONTEXT)),
        KeyBinding::new("shift-tab", BackTabFromGroupMenu, Some(MENU_CONTEXT)),
    ]);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GroupMenuAction { Rename, Add, Up, Down, Remove }

impl GroupMenuAction {
    const ALL: [Self; 5] = [Self::Rename, Self::Add, Self::Up, Self::Down, Self::Remove];

    fn label(self) -> &'static str {
        match self {
            Self::Rename => "编辑分组…",
            Self::Add => "新建分组…",
            Self::Up => "上移",
            Self::Down => "下移",
            Self::Remove => "删除分组…",
        }
    }

    fn enabled(self, index: usize, len: usize) -> bool {
        index < len && match self {
            Self::Up => index > 0,
            Self::Down => index + 1 < len,
            _ => true,
        }
    }

    fn reorder(self, from: usize, len: usize) -> Option<Edit> {
        if !self.enabled(from, len) { return None; }
        let to = match self { Self::Up => from - 1, Self::Down => from + 1, _ => return None };
        Some(Edit::ReorderGroup { from, to })
    }
}

struct GroupMenu {
    index: usize,
    source: Arc<Workspace>,
    position: Point<Pixels>,
    popup: Entity<PopupMenu>,
    previous_focus: Option<FocusHandle>,
    _dismiss: Subscription,
}

#[derive(Default)]
pub(crate) struct GroupRail {
    menu: Option<GroupMenu>,
    scroll: ScrollHandle,
    pub(super) load_error_scroll: ScrollHandle,
    feedback: (String, ScrollHandle),
}

impl GroupRail {
    pub(super) fn current_feedback_scroll(&self) -> ScrollHandle { self.feedback.1.clone() }

    pub(super) fn feedback_scroll(&mut self, text: &str) -> ScrollHandle {
        if self.feedback.0 != text {
            self.feedback.0 = text.to_owned();
            self.feedback.1.set_offset(point(px(0.), px(0.)));
        }
        self.feedback.1.clone()
    }

    fn row_bounds(&self, index: usize) -> Option<Bounds<Pixels>> {
        // The scroll handle stores layout bounds before applying the scroll offset.
        // Its first child is “全部项目”; real groups start at child 1.
        let mut row = self.scroll.bounds_for_item(index + 1)?;
        row.origin += self.scroll.offset();
        Some(row)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RailLayout { Stacked, Compact, Standard }

impl RailLayout {
    fn for_width(width: f32, rem_size: Pixels) -> Self {
        // Reserve room for the name before restoring secondary label chrome.
        // The thresholds follow the same font scale as the row and its gaps.
        if px(width) < rems(6.5).to_pixels(rem_size) { Self::Stacked }
        else if px(width) < rems(9.5).to_pixels(rem_size) { Self::Compact }
        else { Self::Standard }
    }

    fn rail_padding(self) -> Rems {
        rems(if self == Self::Standard { 0.75 } else { 0.25 })
    }

    fn row_padding(self) -> Rems {
        rems(match self { Self::Stacked => 0.25, Self::Compact => 0.5, Self::Standard => 0.75 })
    }
}

impl Launcher {
    pub(crate) fn group_menu_index(&self) -> Option<usize> {
        self.group_rail.menu.as_ref().map(|menu| menu.index)
    }

    pub(crate) fn smoke_sidebar_geometry(&self, index: usize) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        Some((self.group_rail.scroll.bounds(), self.group_rail.row_bounds(index)?))
    }

    pub(crate) fn smoke_group_menu_position(&self) -> Option<Point<Pixels>> {
        self.group_rail.menu.as_ref().map(|menu| menu.position)
    }

    fn group_actions_enabled(&self, cx: &App) -> bool {
        self.editable() && !self.saving && !self.has_dialog() && !self.capture_busy
            && !cx.has_active_drag()
    }

    fn launcher_shortcut_ready(&self, win: &mut Window, cx: &mut Context<Self>) -> bool {
        !self.launch_busy() && !cx.has_active_drag() && !self.composing(win, cx)
    }

    fn search_is_blank(&self, cx: &App) -> bool {
        // An uncommitted input change must not be cleared by a group command.
        self.query.is_empty() && self.input.read(cx).value().is_empty()
    }

    fn step_launcher_group(&mut self, next: bool, win: &mut Window, cx: &mut Context<Self>) {
        if !self.search_is_blank(cx) || !self.launcher_shortcut_ready(win, cx) {
            cx.propagate();
            return;
        }
        let len = self.data.groups.len();
        if len == 0 { cx.propagate(); return; }
        cx.stop_propagation();
        let row = self.group.map_or(0, |index| index + 1);
        let target = if next { row.saturating_add(1).min(len) } else { row.saturating_sub(1) };
        self.cancel_group_hover();
        self.group_rail.scroll.scroll_to_item(target);
        if row == target { cx.notify(); }
        else { self.select_group(target.checked_sub(1), win, cx); }
    }

    pub(super) fn previous_launcher_group(&mut self, _: &PreviousLauncherGroup, win: &mut Window, cx: &mut Context<Self>) {
        self.step_launcher_group(false, win, cx);
    }

    pub(super) fn next_launcher_group(&mut self, _: &NextLauncherGroup, win: &mut Window, cx: &mut Context<Self>) {
        self.step_launcher_group(true, win, cx);
    }

    pub(super) fn open_launcher_settings(&mut self, _: &OpenLauncherSettings, win: &mut Window, cx: &mut Context<Self>) {
        if !self.can_configure() || !self.launcher_shortcut_ready(win, cx) { cx.propagate(); return; }
        cx.stop_propagation();
        self.open_settings(win, cx);
    }

    pub(super) fn add_launcher_item(&mut self, _: &AddLauncherItem, win: &mut Window, cx: &mut Context<Self>) {
        if !self.editable() || self.managing || !self.search_is_blank(cx) || !self.launcher_shortcut_ready(win, cx) {
            cx.propagate();
            return;
        }
        cx.stop_propagation();
        self.open_editor(Form::AddItem, win, cx);
    }

    pub(super) fn toggle_launcher_organizer(&mut self, _: &ToggleLauncherOrganizer, win: &mut Window, cx: &mut Context<Self>) {
        if !self.editable() || !self.search_is_blank(cx) || !self.launcher_shortcut_ready(win, cx) {
            cx.propagate();
            return;
        }
        cx.stop_propagation();
        self.toggle_manage(win, cx);
    }

    pub(crate) fn open_group_menu(&mut self, index: usize, position: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.group_menu_index().is_some() || !self.group_actions_enabled(cx)
            || index >= self.data.groups.len() || self.composing(win, cx) { return false; }

        self.cancel_group_hover();
        let previous_focus = win.focused(cx);
        let owner = cx.weak_entity();
        let len = self.data.groups.len();
        let palette = Palette::themed(self.dark, self.prefs.accent);
        let popup = PopupMenu::build(win, cx, |mut menu, _, cx| {
            let popup = cx.entity_id();
            for action in GroupMenuAction::ALL {
                if action == GroupMenuAction::Remove { menu = menu.separator(); }
                let owner = owner.clone();
                // Custom contents retain the library's item geometry, hover handling,
                // keyboard navigation and disabled behavior. The parent R3 theme has
                // no destructive PopupMenu variant in gpui-component 0.5.1.
                let item = if matches!(action, GroupMenuAction::Rename | GroupMenuAction::Remove) {
                    PopupMenuItem::element(move |_, _| {
                        div().flex().flex_1().items_center().justify_between().gap_3()
                            .when(action == GroupMenuAction::Remove, |s| s.text_color(palette.danger))
                            .child(action.label())
                            .when(action == GroupMenuAction::Rename, |s| {
                                s.child(div().text_xs().text_color(palette.soft).child("F2"))
                            })
                    })
                } else { PopupMenuItem::new(action.label()) };
                menu = menu.item(item.disabled(!action.enabled(index, len)).on_click(move |_, win, cx| {
                    let _ = owner.update(cx, |app, cx| {
                        if app.group_rail.menu.as_ref().is_some_and(|menu| menu.popup.entity_id() == popup) {
                            app.group_menu_command(action, win, cx);
                        }
                    });
                }));
            }
            menu
        });
        // Do not use PopupMenu::action_context: 0.5.1 restores that focus after
        // executing the handler, which would steal focus from the editor it opened.
        let dismiss = cx.subscribe_in(&popup, win, |app, popup, _: &DismissEvent, win, cx| {
            if app.group_rail.menu.as_ref().is_some_and(|menu| &menu.popup == popup) {
                app.dismiss_group_menu(win, cx);
            }
        });
        popup.focus_handle(cx).focus(win);
        self.group_rail.menu = Some(GroupMenu {
            index, source: self.data.clone(), position, popup, previous_focus, _dismiss: dismiss,
        });
        cx.notify();
        true
    }

    pub(crate) fn dismiss_group_menu(&mut self, win: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.group_rail.menu.take() else { return false; };
        self.cancel_group_hover();
        if !self.has_dialog() {
            if let Some(focus) = menu.previous_focus { focus.focus(win); }
            else { self.focus(win, cx); }
        }
        cx.notify();
        true
    }

    pub(crate) fn group_menu_command(&mut self, action: GroupMenuAction, win: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = &self.group_rail.menu else { return false; };
        let index = menu.index;
        let len = self.data.groups.len();
        // Workspace adoption replaces the Arc. An old menu's index may now
        // denote a different group, even if both happen to have the same name.
        if !Arc::ptr_eq(&self.data, &menu.source) || !self.group_actions_enabled(cx) || self.composing(win, cx) {
            self.dismiss_group_menu(win, cx);
            return false;
        }
        if !action.enabled(index, len) { return false; }

        self.dismiss_group_menu(win, cx);
        match action {
            GroupMenuAction::Rename => self.open_editor(Form::RenameGroup(index), win, cx),
            GroupMenuAction::Add => self.open_editor(Form::AddGroup, win, cx),
            GroupMenuAction::Remove => self.open_editor(Form::RemoveGroup(index), win, cx),
            GroupMenuAction::Up | GroupMenuAction::Down => {
                if let Some(edit) = action.reorder(index, len) { self.save_edit(edit, win, cx); }
            }
        }
        true
    }

    fn group_shortcut_target(&self, win: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        if !self.group_actions_enabled(cx) || !self.search_is_blank(cx) || !self.launcher_shortcut_ready(win, cx) {
            return None;
        }
        self.group.filter(|&group| group < self.data.groups.len())
    }

    pub(super) fn rename_selected_group(&mut self, _: &RenameSelectedGroup, win: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.group_shortcut_target(win, cx) {
            cx.stop_propagation();
            self.cancel_group_hover();
            self.open_editor(Form::RenameGroup(index), win, cx);
        } else { cx.propagate(); }
    }

    pub(super) fn open_selected_group_menu(&mut self, _: &OpenSelectedGroupMenu, win: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.group_shortcut_target(win, cx) else { cx.propagate(); return; };
        // Open below the actual row, clipped to the scroll viewport. An
        // off-screen selection anchors on the nearest edge of the rail.
        let position = group_menu_anchor(self.group_rail.scroll.bounds(), self.group_rail.row_bounds(index));
        if self.open_group_menu(index, position, win, cx) { cx.stop_propagation(); }
        else { cx.propagate(); }
    }

    pub(super) fn tab_from_group_menu(&mut self, _: &TabFromGroupMenu, win: &mut Window, cx: &mut Context<Self>) {
        if self.dismiss_group_menu(win, cx) { cx.stop_propagation(); }
        else { cx.propagate(); }
    }

    pub(super) fn back_tab_from_group_menu(&mut self, _: &BackTabFromGroupMenu, win: &mut Window, cx: &mut Context<Self>) {
        if self.dismiss_group_menu(win, cx) { cx.stop_propagation(); }
        else { cx.propagate(); }
    }

    pub(super) fn group_menu_layer(&self) -> Option<AnyElement> {
        let menu = self.group_rail.menu.as_ref()?;
        Some(deferred(div().id("group-menu-layer").absolute().top_0().left_0().size_full().occlude()
            .key_context(MENU_CONTEXT)
            .child(anchored().position(menu.position).snap_to_window_with_margin(px(8.))
                .child(menu.popup.clone())))
            .with_priority(1).into_any_element())
    }

    pub(super) fn rail(&self, width: f32, rem_size: Pixels, colors: Palette, cx: &mut Context<Self>) -> Div {
        let actions = self.group_actions_enabled(cx);
        let drop_allowed = self.editable() && !self.saving && !self.has_modal() && !self.capture_busy;
        let layout = RailLayout::for_width(width, rem_size);
        let standard = layout == RailLayout::Standard;
        let show_brand_name = px(width) >= rems(7.5).to_pixels(rem_size);
        let mut names = HashMap::new();
        // The legacy format has no persisted group ID and may contain duplicate
        // titles. Name + occurrence gives a stable element key across reorders
        // of distinct groups; the actual target is snapshot-checked separately.
        let nav = (0..=self.data.groups.len()).map(|row_ix| {
            let group = row_ix.checked_sub(1);
            let title: SharedString = group.map_or_else(|| "全部项目".into(), |i| self.data.groups[i].clone().into());
            let row_key: SharedString = if group.is_some() {
                let occurrence = names.entry(title.clone()).or_insert(0);
                let key = format!("group:{}:{title}", *occurrence).into();
                *occurrence += 1;
                key
            } else { "all-groups".into() };
            self.group_row(row_ix, group, row_key, title, layout, actions, drop_allowed, colors, cx)
        });
        let divider = if self.glass_active { Rgba { a: 0.20, ..colors.soft } } else { colors.line };
        div().occlude().relative().w(px(width)).h_full().flex_none().flex().flex_col().px(layout.rail_padding()).pb_4()
            // Separate the rail without painting another pane over the glass.
            .child(div().absolute().right_0p5().top_3().bottom_3().w(px(1.)).bg(divider))
            .child(div().id("brand").h_20().flex_none().flex().items_center()
                .window_control_area(WindowControlArea::Drag)
                .child(img(self.logo.clone()).size_9().flex_none())
                .map(|brand| if show_brand_name {
                    brand.map(|brand| if standard { brand.pl_3().pr_1().gap_2() } else { brand.px_1().gap_1() })
                        .child(div().flex_1().min_w_0().truncate()
                        .font_family("Segoe UI").font_weight(FontWeight::BOLD).text_xl().child("FlickD"))
                } else { brand.justify_center() }))
            .child(div().id("rail-title").window_control_area(WindowControlArea::Drag)
                .h_9().flex_none().flex().items_center().text_xs().text_color(colors.soft)
                .map(|title| if standard { title.px_3() } else { title.justify_center() })
                .when(!self.data.groups.is_empty() && !self.has_modal(), |title| title.tooltip(|win, cx| {
                    Tooltip::new("搜索为空时，按 Ctrl+PageUp / Ctrl+PageDown 切换分组").build(win, cx)
                }))
                .child(if layout == RailLayout::Stacked { "工作区" } else { "我的工作区" }))
            .child(div().id("rail").flex_1().min_h_0().overflow_y_scroll()
                .track_scroll(&self.group_rail.scroll).children(nav))
            .when(self.editable(), |rail| rail.child(ui::labeled_button("new-group", ui::ADD,
                if layout == RailLayout::Stacked { "新建…" } else { "新建分组…" }, Tone::Ghost, colors, cx)
                .map(|button| match layout {
                    RailLayout::Stacked => button.small().compact().px_0(),
                    RailLayout::Compact => button.small().compact().px_1(),
                    RailLayout::Standard => button.justify_start(),
                })
                .when(layout == RailLayout::Stacked, |button| button.tooltip("新建分组…"))
                .tab_stop(true).inactive(!actions || self.group_menu_index().is_some())
                .on_click(cx.listener(|this, _, win, cx| {
                    if this.group_actions_enabled(cx) && !this.composing(win, cx) {
                        this.open_editor(Form::AddGroup, win, cx);
                    }
                }))))
    }

    fn group_row(&self, row_ix: usize, group: Option<usize>, key: SharedString, title: SharedString,
                 layout: RailLayout, actions: bool, drop_allowed: bool, colors: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let active = self.query.trim().is_empty() && group == self.group;
        let open = group.is_some() && self.group_menu_index() == group;
        let ink = if active { colors.accent } else { colors.ink };
        let icon_ink = if active { colors.accent } else { colors.soft };
        let count = group.map_or(self.data.items.len(), |index| self.counts[index]);
        let row_tooltip = layout != RailLayout::Standard;
        let count_label = group_count_label(count, layout);
        let click_source = Arc::downgrade(&self.data);
        let menu_source = click_source.clone();

        // One hitbox for navigation, context commands, and drag/drop. On the
        // narrowest rail, the name owns the whole first line, not just a few
        // pixels left over after an icon and a potentially long count.
        div().id(key).w_full().flex_none().flex().mb_1().px(layout.row_padding()).rounded_lg()
            .map(|row| match layout {
                RailLayout::Stacked => row.flex_col().justify_center().h_11().gap_0p5(),
                RailLayout::Compact => row.items_center().h_10().gap_1(),
                RailLayout::Standard => row.items_center().h_10().gap_2(),
            })
            .text_sm().text_color(ink)
            .when(active, |el| el.bg(colors.tint).font_weight(FontWeight::SEMIBOLD))
            .when(open && !active, |el| el.bg(colors.hover))
            .when(!active, |el| el.hover(move |s| s.bg(colors.hover)))
            .active(move |style| style.bg(colors.tint))
            .when(layout == RailLayout::Standard, |row| row.child(ui::group_icon(group.is_none(), icon_ink)))
            .child(group_title(title.clone(), count, layout == RailLayout::Stacked, !row_tooltip))
            .child(div().flex_none().text_xs().line_height(rems(0.875)).text_right().text_color(icon_ink)
                .when(layout == RailLayout::Stacked, |count| count.w_full()).child(count_label))
            .when(row_tooltip && !self.has_modal() && !cx.has_active_drag(), |row| {
                row.tooltip(move |win, cx| group_tooltip(&title, count, win, cx))
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, win, cx| {
                if ev.standard_click() && click_source.as_ptr() == Arc::as_ptr(&this.data) {
                    this.select_group(group, win, cx);
                }
            }))
            .when_some(group.filter(|_| self.managing), |row, index| self.organize_group(row, index, colors, cx))
            .when(drop_allowed, |row| row
                .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(colors.tint))
                .on_drop(cx.listener(move |this, files: &ExternalPaths, win, cx| {
                    this.add_paths(files.paths(), group, win, cx);
                })))
            .when(actions && group.is_some(), |row| row.on_mouse_down(MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, win, cx| {
                    let Some(index) = group else { return; };
                    if menu_source.as_ptr() != Arc::as_ptr(&this.data) { return; }
                    if this.open_group_menu(index, event.position, win, cx) {
                        cx.stop_propagation();
                        win.prevent_default();
                    }
                })))
            .on_hover(cx.listener(move |this, over: &bool, win, cx| this.hover_category(row_ix, *over, win, cx)))
    }
}

fn group_menu_anchor(viewport: Bounds<Pixels>, row: Option<Bounds<Pixels>>) -> Point<Pixels> {
    row.map_or(viewport.origin, |row| {
        point(row.left(), row.bottom().max(viewport.top()).min(viewport.bottom()))
    })
}

fn group_count_label(count: usize, layout: RailLayout) -> String {
    if layout != RailLayout::Standard && count > 9999 { "9999+".into() } else { count.to_string() }
}

fn group_tooltip(title: &str, count: usize, win: &mut Window, cx: &mut App) -> AnyView {
    Tooltip::new(format!("{title} · {count} 项")).max_w_80().build(win, cx)
}

fn group_title(title: SharedString, count: usize, stacked: bool, truncate_hint: bool) -> Div {
    let display: SharedString = if title.contains(['\n', '\r']) { title.replace(['\n', '\r'], " ").into() }
        else { title.clone() };
    let text = StyledText::new(display);
    div().min_w_0().truncate()
        .map(|el| if stacked { el.flex_none().w_full().line_height(rems(1.125)) } else { el.flex_1() })
        .map(|el| if truncate_hint {
            let layout = text.layout().clone();
            el.child(InteractiveText::new("group-title", text)
                .tooltip(move |_, win, cx| (layout.text() != title.as_ref())
                    .then(|| group_tooltip(&title, count, win, cx))))
        } else { el.child(text) })
}

#[cfg(test)]
mod tests {
    use super::GroupMenuAction::{self, *};
    use super::{RailLayout, group_count_label, group_menu_anchor};
    use flickd_preview::workspace::Edit;
    use gpui::{bounds, point, px, size};

    #[test]
    fn narrower_rail_gives_title_precedence_without_discarding_counts() {
        use RailLayout::{Compact, Stacked, Standard};
        for (width, expected) in [(80., Stacked), (120., Compact), (182., Standard), (240., Standard)] {
            assert_eq!(RailLayout::for_width(width, px(16.)), expected);
        }
        assert_eq!(RailLayout::for_width(120., px(20.)), Stacked);
        // At the nominal font scale, both stacked lines have room for their
        // leading and trailing insets, with at least four 14px CJK characters
        // on the title line and five 12px ems on the separate count line.
        let inner = px(80.) - (Stacked.rail_padding().to_pixels(px(16.)) + Stacked.row_padding().to_pixels(px(16.))) * 2.;
        assert!(inner >= px(4. * 14.) && inner >= px(5. * 12.));
        assert_eq!(group_count_label(0, Stacked), "0");
        assert_eq!(group_count_label(9999, Stacked), "9999");
        assert_eq!(group_count_label(10000, Stacked), "9999+");
        assert_eq!(group_count_label(usize::MAX, Compact), "9999+");
        assert_eq!(group_count_label(10000, Standard), "10000");
    }

    #[test]
    fn keyboard_menu_uses_the_row_edge_and_keeps_it_in_view() {
        let box_at = |x, y, w, h| bounds(point(px(x), px(y)), size(px(w), px(h)));
        let viewport = box_at(12., 116., 136., 220.);
        for (row_y, anchor_y) in [(150., 190.), (100., 140.), (82., 122.), (65., 116.), (308., 336.), (380., 336.)] {
            let row = box_at(12., row_y, 136., 40.);
            assert_eq!(group_menu_anchor(viewport, Some(row)), point(px(12.), px(anchor_y)));
        }
        assert_eq!(group_menu_anchor(viewport, None), viewport.origin);
    }

    #[test]
    fn movement_matches_current_index_and_disables_edges() {
        for action in GroupMenuAction::ALL { assert!(!action.enabled(0, 0)); }
        assert!(!Up.enabled(0, 1) && !Down.enabled(0, 1));
        assert!(Rename.enabled(0, 1) && Add.enabled(0, 1) && Remove.enabled(0, 1));
        assert!(Up.reorder(0, 3).is_none() && Down.reorder(2, 3).is_none());
        assert!(matches!(Up.reorder(1, 3), Some(Edit::ReorderGroup { from: 1, to: 0 })));
        assert!(matches!(Down.reorder(1, 3), Some(Edit::ReorderGroup { from: 1, to: 2 })));
        assert!(Remove.reorder(1, 3).is_none() && !Remove.enabled(3, 3));
    }
}
