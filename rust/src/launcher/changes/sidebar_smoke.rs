//! Exercise the real settings and launcher windows using only isolated state.
use super::{Launcher, Prefs};
use gpui::{AsyncWindowContext, EntityInputHandler, Focusable, Keystroke, Pixels, Size, Timer, WeakEntity, px, size};
use std::{path::Path, time::Duration};

type View = WeakEntity<Launcher>;

pub(super) const DEFAULT_WIDTH: u16 = 182;
pub(super) const MIN_WIDTH: u16 = 80;
pub(super) const MAX_WIDTH: u16 = 240;

fn key(dialog: &mut AsyncWindowContext, key: &str) -> bool {
    dialog.update(|win, cx| {
        win.draw(cx).clear();
        win.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx)
    }).unwrap()
}

fn width_focused(view: &View, dialog: &mut AsyncWindowContext) -> bool {
    view.update_in(dialog, |app, win, _| {
        app.settings.as_ref().unwrap().smoke_sidebar_width_focused(win)
    }).unwrap()
}

fn preview(view: &View, owner: &mut AsyncWindowContext, width: u16, cols: usize) {
    // Redraw without borrowing Launcher: its render consumes the live draft.
    owner.update(|win, cx| win.draw(cx).clear()).unwrap();
    view.update_in(owner, |app, win, cx| {
        let viewport = win.viewport_size().width;
        assert!((f32::from(viewport) - 880.).abs() < 2., "{viewport:?}");
        assert_eq!(app.effective_sidebar_width(win, cx), f32::from(width));
        assert_eq!(app.cols, cols, "painted columns for a {width}px sidebar");
    }).unwrap();
}

pub(super) fn keyboard(
    view: &View, owner: &mut AsyncWindowContext, dialog: &mut AsyncWindowContext,
) {
    // The previous smoke step left focus on the layout page's icon slider.
    // Traverse the actual tab group; width must be a distinct keyboard stop.
    assert!(!width_focused(view, dialog));
    for _ in 0..16 {
        key(dialog, "tab");
        if width_focused(view, dialog) { break; }
    }
    assert!(width_focused(view, dialog), "Tab did not reach sidebar width");
    for (name, expected, cols) in [
        ("home", MIN_WIDTH, 7), ("left", MIN_WIDTH, 7), ("right", MIN_WIDTH + 1, 7),
        ("end", MAX_WIDTH, 5), ("right", MAX_WIDTH, 5), ("left", MAX_WIDTH - 1, 5),
        ("end", MAX_WIDTH, 5),
    ] {
        assert!(key(dialog, name), "sidebar slider did not handle {name}");
        assert!(width_focused(view, dialog), "sidebar slider lost focus after {name}");
        preview(view, owner, expected, cols);
        view.read_with(owner, |app, cx| {
            let settings = app.settings.as_ref().unwrap();
            assert_eq!(settings.preview_sidebar_width(cx), expected, "sidebar {name}");
            assert_eq!(settings.preview_layout(cx).1, 63, "sidebar must not edit icon size");
            assert_eq!(settings.preview_opacity(cx), 94, "sidebar must not edit opacity");
            assert_eq!(app.prefs.sidebar_width, DEFAULT_WIDTH);
            assert!(!app.saving);
        }).unwrap();
    }
    key(dialog, "shift-tab");
    assert!(!width_focused(view, dialog), "Shift+Tab must leave the sidebar slider");
    key(dialog, "tab");
    assert!(width_focused(view, dialog), "Tab must return to the sidebar slider");
    eprintln!("sidebar smoke ok: separate Tab stop, keyboard {MIN_WIDTH}..={MAX_WIDTH}, live grid 7→5 columns");
}

pub(super) fn set_width_for_save(view: &View, dialog: &mut AsyncWindowContext, initial: u16, width: u16) {
    view.update_in(dialog, |app, win, cx| {
        let settings = app.settings.as_mut().unwrap();
        assert_eq!(settings.preview_sidebar_width(cx), initial);
        settings.smoke_page(3, win);
        cx.notify();
    }).unwrap();
    // Paint the new page before focusing the retained slider handle.
    dialog.update(|win, cx| win.draw(cx).clear()).unwrap();
    view.update_in(dialog, |app, win, _| {
        app.settings.as_ref().unwrap().smoke_focus_sidebar_width(win);
    }).unwrap();
    let endpoint = match width {
        MIN_WIDTH => "home",
        MAX_WIDTH => "end",
        _ => panic!("expected a sidebar endpoint"),
    };
    assert!(key(dialog, endpoint));
    view.read_with(dialog, |app, cx| {
        assert_eq!(app.settings.as_ref().unwrap().preview_sidebar_width(cx), width);
    }).unwrap();
}

pub(super) fn assert_cancelled(view: &View, owner: &mut AsyncWindowContext, dir: &Path) {
    preview(view, owner, DEFAULT_WIDTH, 6);
    assert!(!dir.join("preferences.json").exists(), "cancel wrote preferences");
}

pub(super) fn assert_saved(view: &View, owner: &mut AsyncWindowContext, dir: &Path, width: u16, cols: usize) {
    preview(view, owner, width, cols);
    let (_, reloaded) = Prefs::load(dir.to_path_buf()).unwrap();
    assert_eq!(reloaded.sidebar_width, width);
    view.read_with(owner, |app, _| assert_eq!(app.prefs, reloaded)).unwrap();
}

pub(super) fn reset_then_cancel(
    view: &View, owner: &mut AsyncWindowContext, dialog: &mut AsyncWindowContext, dir: &Path,
) {
    let file = dir.join("preferences.json");
    let saved = std::fs::read(&file).unwrap();
    view.update_in(dialog, |app, win, cx| {
        let settings = app.settings.as_mut().unwrap();
        assert_eq!(settings.preview_sidebar_width(cx), MAX_WIDTH);
        settings.smoke_page(3, win);
        app.smoke_reset_settings_draft(win, cx);
        assert_eq!(app.settings.as_ref().unwrap().preview_sidebar_width(cx), DEFAULT_WIDTH);
        assert_eq!(app.prefs.sidebar_width, MAX_WIDTH);
    }).unwrap();
    preview(view, owner, DEFAULT_WIDTH, 6);
    assert_eq!(std::fs::read(&file).unwrap(), saved);
    key(dialog, "escape");
}

async fn resize(owner: &mut AsyncWindowContext, requested: Size<Pixels>) {
    owner.update(|win, _| win.resize(requested)).unwrap();
    let close = |actual: Size<Pixels>| {
        f32::from(actual.width - requested.width).abs() < 2.
            && f32::from(actual.height - requested.height).abs() < 2.
    };
    for _ in 0..20 {
        if close(owner.update(|win, _| win.viewport_size()).unwrap()) { return; }
        Timer::after(Duration::from_millis(25)).await;
    }
    let actual = owner.update(|win, _| win.viewport_size()).unwrap();
    assert!(close(actual), "resize to {requested:?}, got {actual:?}");
}

pub(super) async fn minimum_resize(view: &View, owner: &mut AsyncWindowContext, dir: &Path) {
    let file = dir.join("preferences.json");
    let saved = std::fs::read(&file).unwrap();
    let original = owner.update(|win, _| win.viewport_size()).unwrap();
    resize(owner, size(px(640.), px(440.))).await;
    view.update_in(owner, |app, win, cx| app.select_group(None, win, cx)).unwrap();
    for expected in [None, Some(0), Some(1), Some(1)] {
        assert!(key(owner, if expected.is_none() { "ctrl-pageup" } else { "ctrl-pagedown" }));
        view.update_in(owner, |app, win, cx| {
            assert_eq!(app.group, expected);
            assert!(app.input.read(cx).focus_handle(cx).is_focused(win));
        }).unwrap();
    }
    owner.update(|win, cx| win.draw(cx).clear()).unwrap();
    let anchor = view.update_in(owner, |app, win, cx| {
        assert_eq!(app.effective_sidebar_width(win, cx), f32::from(MIN_WIDTH));
        assert_eq!(app.cols, 4);
        assert!(!app.compact_search, "a narrow rail leaves room for the full search prompt");
        let (viewport, row) = app.smoke_sidebar_geometry(1).expect("group row was laid out at 80px");
        // The compact layout stacks label and count, leaving two usable text
        // lines rather than splitting 80 logical pixels between three tokens.
        assert!(row.size.width >= px(56.) && row.size.height >= px(40.), "{row:?}");
        assert!(row.left() >= viewport.left() && row.right() <= viewport.right(), "{row:?} exceeds {viewport:?}");
        assert!(row.top() >= viewport.top() && row.bottom() <= viewport.bottom(), "{row:?} is clipped by {viewport:?}");
        assert!(viewport.size.width <= px(f32::from(MIN_WIDTH)), "{viewport:?} exceeds the sidebar");
        eprintln!("minimum sidebar bounds: viewport={viewport:?} row={row:?}");
        gpui::point(row.left(), row.bottom())
    }).unwrap();
    assert!(key(owner, "shift-f10"));
    view.read_with(owner, |app, _| {
        assert_eq!(app.group_menu_index(), Some(1));
        assert_eq!(app.smoke_group_menu_position(), Some(anchor));
    }).unwrap();
    key(owner, "ctrl-pageup");
    view.read_with(owner, |app, _| assert_eq!(app.group_menu_index(), Some(1))).unwrap();
    key(owner, "escape");
    assert!(key(owner, "f2"));
    view.read_with(owner, |app, _| assert!(app.editor.is_some())).unwrap();
    key(owner, "ctrl-pageup");
    view.read_with(owner, |app, _| assert!(app.editor.is_some() && app.group == Some(1))).unwrap();
    key(owner, "escape");
    view.update_in(owner, |app, win, cx| {
        assert!(!app.has_modal());
        assert_eq!(app.group, Some(1));
        assert!(app.input.read(cx).focus_handle(cx).is_focused(win));
    }).unwrap();
    keyboard_guards(view, owner);
    long_sidebar_and_feedback(view, owner);
    resize(owner, original).await;
    assert_saved(view, owner, dir, MIN_WIDTH, 7);
    assert_eq!(std::fs::read(file).unwrap(), saved, "resizing the 80px rail wrote preferences");
    eprintln!("minimum sidebar smoke ok: 80px at 640 and wide, Ctrl+PageUp/Down, Shift+F10/F2, IME and focus restoration, scrollable errors");
}

fn keyboard_guards(view: &View, owner: &mut AsyncWindowContext) {
    view.update_in(owner, |app, win, cx| {
        app.input.update(cx, |state, cx| state.set_value("无匹配的隔离测试", win, cx));
    }).unwrap();
    key(owner, "ctrl-pageup");
    view.read_with(owner, |app, _| {
        assert!(app.rows.is_empty() && app.group == Some(1));
        assert_eq!(app.query, "无匹配的隔离测试");
    }).unwrap();
    key(owner, "escape");
    view.update_in(owner, |app, win, cx| {
        assert!(app.query.is_empty() && app.group == Some(1));
        app.input.update(cx, |state, cx| state.replace_and_mark_text_in_range(None, "拼", None, win, cx));
        assert!(app.composing(win, cx));
    }).unwrap();
    key(owner, "ctrl-pageup");
    key(owner, "ctrl-shift-m");
    view.update_in(owner, |app, win, cx| {
        assert!(app.managing && app.group == Some(1) && app.composing(win, cx));
        assert_eq!(app.input.read(cx).value().as_str(), "拼");
    }).unwrap();
    key(owner, "escape");
    // The first Esc belongs to the composition; reset only isolated input
    // before verifying the organizer and editor commands.
    view.update_in(owner, |app, win, cx| {
        assert!(app.group == Some(1) && app.managing);
        app.input.update(cx, |state, cx| state.set_value("", win, cx));
        app.select_group(Some(1), win, cx);
    }).unwrap();
    assert!(key(owner, "ctrl-shift-m"));
    view.read_with(owner, |app, _| assert!(!app.managing)).unwrap();
    assert!(key(owner, "ctrl-n"));
    view.read_with(owner, |app, _| assert!(app.editor.is_some())).unwrap();
    key(owner, "escape");
    assert!(key(owner, "ctrl-shift-m"));
    view.read_with(owner, |app, _| assert!(app.managing && !app.has_modal())).unwrap();
}

fn long_sidebar_and_feedback(view: &View, owner: &mut AsyncWindowContext) {
    // The real project snapshot/disk are not changed. These temporary empty
    // rows and the synthetic recovery instructions live only in this window.
    let (data, counts) = view.update_in(owner, |app, win, cx| {
        let mut fixture = flickd_preview::workspace::Workspace::empty();
        fixture.groups = (1..=20).map(|i| format!("测试分组 {i:02}")).collect();
        let data = std::mem::replace(&mut app.data, std::sync::Arc::new(fixture));
        let counts = std::mem::replace(&mut app.counts, vec![0; 20]);
        app.select_group(None, win, cx);
        (data, counts)
    }).unwrap();
    for _ in 0..20 { assert!(key(owner, "ctrl-pagedown")); }
    owner.update(|win, cx| win.draw(cx).clear()).unwrap();
    view.read_with(owner, |app, _| {
        assert_eq!(app.group, Some(19));
        let (viewport, row) = app.smoke_sidebar_geometry(19).unwrap();
        assert!(row.top() >= viewport.top() && row.bottom() <= viewport.bottom(), "{row:?} not visible in {viewport:?}");
    }).unwrap();
    view.update_in(owner, |app, win, cx| {
        app.select_group(None, win, cx);
        app.data = data;
        app.counts = counts;
        app.select_group(Some(1), win, cx);
        app.load_error = Some(("工作区读取失败，原件未改动。\n".to_owned() + &"请先保留原件，再核对可信备份。\n".repeat(30))
            + &format!(r"C:\Isolated\{}\workspace.json", "LongSegment".repeat(45)));
        cx.notify();
    }).unwrap();
    assert!(key(owner, "pagedown"));
    view.update_in(owner, |app, win, cx| {
        let scroll = app.smoke_load_error_scroll();
        let bounds = scroll.bounds();
        assert!(bounds.top() >= px(0.) && bounds.bottom() <= win.viewport_size().height && bounds.size.height > px(0.));
        assert!(scroll.max_offset().height > px(0.) && scroll.offset().y < px(0.));
        assert!(app.input.read(cx).focus_handle(cx).is_focused(win));
    }).unwrap();
    assert!(key(owner, "pageup"));
    view.update_in(owner, |app, _, cx| {
        assert_eq!(app.smoke_load_error_scroll().offset().y, px(0.));
        app.load_error = None;
        app.message = format!(r"{}C:\Isolated\{}\restore.json", crate::session::RESTORE_COPY_STATUS, "BackupSegment".repeat(45));
        cx.notify();
    }).unwrap();
    assert!(key(owner, "pagedown"));
    view.update_in(owner, |app, _, cx| {
        assert!(app.smoke_feedback_scroll().offset().y < px(0.));
        app.message = "恢复失败，请保留原件。".repeat(60);
        cx.notify();
    }).unwrap();
    owner.update(|win, cx| win.draw(cx).clear()).unwrap();
    view.update_in(owner, |app, _, cx| {
        assert_eq!(app.smoke_feedback_scroll().offset().y, px(0.));
        app.message.clear();
        cx.notify();
    }).unwrap();
}

pub(super) async fn frosted_resize(view: &View, owner: &mut AsyncWindowContext, dir: &Path) {
    let file = dir.join("preferences.json");
    let saved = std::fs::read(&file).unwrap();
    let original = owner.update(|win, _| win.viewport_size()).unwrap();
    preview(view, owner, MAX_WIDTH, 6);
    let (input, group, rows, selected) = view.read_with(owner, |app, _| {
        assert!(app.prefs.glass && app.prefs.blur && app.query.is_empty());
        assert_eq!(app.prefs.sidebar_width, MAX_WIDTH);
        assert!(!app.compact_search);
        (app.input.clone(), app.group, app.rows.clone(), app.selected)
    }).unwrap();
    Launcher::smoke_visual(view, owner, "r5-frosted").await;
    resize(owner, size(px(640.), px(440.))).await;
    // Give the window system time to settle and paint after changing bounds.
    Timer::after(Duration::from_millis(120)).await;
    owner.update(|win, cx| win.draw(cx).clear()).unwrap();
    view.update_in(owner, |app, win, cx| {
        assert!((app.effective_sidebar_width(win, cx) - 182.).abs() < 2.);
        assert_eq!(app.prefs.sidebar_width, MAX_WIDTH);
        assert_eq!(app.cols, 4, "640px must fit four compact icon columns");
        assert!(app.compact_search && app.input == input && app.query.is_empty());
        assert_eq!(app.selected, selected);
        assert_eq!((app.group, &app.rows), (group, &rows));
        app.smoke_corners();
    }).unwrap();
    Launcher::smoke_visual(view, owner, "r5-frosted-compact").await;
    view.update_in(owner, |app, win, cx| {
        assert!(app.managing);
        app.toggle_manage(win, cx);
        app.input.update(cx, |field, cx| field.set_value("工作记录", win, cx));
    }).unwrap();
    owner.update(|win, cx| win.draw(cx).clear()).unwrap();
    let matches = view.read_with(owner, |app, _| {
        assert_eq!(app.query, "工作记录");
        assert_eq!(app.cols, 1);
        assert_eq!(app.rows.len(), 1);
        assert_eq!(app.selected, Some(0));
        app.rows.clone()
    }).unwrap();
    resize(owner, original).await;
    owner.update(|win, cx| win.draw(cx).clear()).unwrap();
    view.read_with(owner, |app, cx| {
        assert!(!app.compact_search && app.input == input);
        assert_eq!(app.input.read(cx).value().as_str(), "工作记录");
        assert_eq!(app.query, "工作记录");
        assert_eq!((app.group, &app.rows, app.selected), (group, &matches, Some(0)));
        assert_eq!(app.cols, 1, "search must remain in list mode at the wider size");
    }).unwrap();
    key(owner, "escape");
    view.update_in(owner, |app, win, cx| app.toggle_manage(win, cx)).unwrap();
    preview(view, owner, MAX_WIDTH, 6);
    Timer::after(Duration::from_millis(120)).await;
    view.read_with(owner, |app, _| {
        assert!(!app.compact_search && app.input == input && app.query.is_empty());
        assert_eq!(app.selected, selected);
        assert_eq!((app.group, &app.rows), (group, &rows));
        assert_eq!(app.prefs.sidebar_width, MAX_WIDTH);
        app.smoke_corners();
    }).unwrap();
    assert_eq!(std::fs::read(file).unwrap(), saved, "resizing wrote preferences");
    eprintln!("sidebar smoke ok: cancel, both endpoint saves, reset, 640px cap without writing, preserve search and restore 6 columns");
}
