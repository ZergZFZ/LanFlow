//! Exercise the isolated smoke window, not the desktop or the user's workspace.
use super::{Launcher, saved};
use crate::{editor::GroupRemovalChoice, panel::GroupMenuAction};
use flickd_preview::{store::Store, workspace::Workspace};
use gpui::{AsyncWindowContext, Focusable, Keystroke, Timer, WeakEntity, point, px, size};
use serde_json::{Value, json};
use std::{fs, path::Path, sync::Arc, time::Duration};

type View = WeakEntity<Launcher>;

fn key(cx: &mut AsyncWindowContext, key: &str) {
    // Keep the Launcher entity unborrowed while its production listeners run.
    cx.update(|win, cx| {
        win.draw(cx).clear();
        win.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
    }).unwrap();
}

fn open_menu(view: &View, cx: &mut AsyncWindowContext, group: usize) {
    // GPUI 0.2.2 does not expose a native-window pointer dispatch result.
    // Exercise the whole-row right-click handler without sending OS input.
    view.update_in(cx, |app, win, cx| {
        assert!(app.open_group_menu(group, point(px(20.), px(20.)), win, cx));
        assert_eq!(app.group_menu_index(), Some(group));
    }).unwrap();
}

fn menu_item(view: &View, cx: &mut AsyncWindowContext, action: GroupMenuAction) {
    view.update_in(cx, |app, win, cx| {
        assert!(app.group_menu_command(action, win, cx));
        assert_eq!(app.group_menu_index(), None);
    }).unwrap();
}

fn confirm(view: &View, cx: &mut AsyncWindowContext) {
    view.update_in(cx, |app, win, cx| {
        assert!(app.smoke_focus_group_removal_confirm(win, cx));
    }).unwrap();
    key(cx, "enter");
}

fn assert_view(app: &Launcher, groups: &[&str], counts: &[usize], group: Option<usize>, query: &str) {
    assert_eq!(app.data.groups, groups);
    assert_eq!(app.counts, counts);
    assert_eq!(app.group, group);
    assert_eq!(app.query, query);
    assert_eq!(app.rows, app.data.search(group, query));
    assert!(app.hotkey.is_none() && !app.shell.integrated);
}

fn disk(dir: &Path) -> Vec<u8> {
    Store::open_in(dir.to_owned()).unwrap().1.expect("saved smoke document")
}

async fn undo(view: &View, cx: &mut AsyncWindowContext) {
    view.update_in(cx, |app, win, cx| app.undo_last(win, cx)).unwrap();
    saved(view, cx).await;
    view.read_with(cx, |app, _| {
        assert!(app.undo.is_none());
        assert_eq!(app.message, "已撤销上一步");
    }).unwrap();
}

pub(super) async fn run(view: &View, cx: &mut AsyncWindowContext, temp: &Path) {
    let root = temp.join("group-removal");
    let file = temp.join("group-source.txt");
    fs::write(&file, b"not an entry").unwrap();
    let source = json!({"vendor": {"keep": true}, "Groups": [
        {"Name": "常用", "sortMode": "frequency", "Items": [
            {"Name": "源记录", "Path": file, "Aliases": "Source", "UseCount": 1, "Extra": {"custom": 4}},
            {"Name": "离线记录", "Path": temp.join("offline.txt"), "UseCount": 8, "IsEnabled": false}
        ]},
        {"Name": "重叠", "Items": [{"Name": "同路径", "Path": file}]},
        {"Name": "目标", "Items": [{"Name": "目标记录", "Path": temp.join("destination.txt")}]},
        {"Name": "空分组", "Items": []}
    ]});
    let initial = serde_json::to_vec_pretty(&source).unwrap();
    let mut store = Store::open_in(root.clone()).unwrap().0;
    store.save(&initial).unwrap();
    view.update_in(cx, |app, win, cx| {
        assert!(app.smoke && !app.shell.integrated && !app.has_modal());
        if app.managing { app.toggle_manage(win, cx); }
        app.store = None;
        app.adopt(Arc::new(Workspace::from_bytes(&initial, &root).unwrap()), win);
        app.select_group(Some(2), win, cx);
    }).unwrap();

    // Render the menu and form at the minimum window size. This is a state
    // regression, not a pixel comparison. Settings smoke can change the theme.
    let requested = size(px(640.), px(440.));
    cx.update(|win, _| win.resize(requested)).unwrap();
    let is_compact = |actual: gpui::Size<gpui::Pixels>| {
        f32::from(actual.width - requested.width).abs() < 2.
            && f32::from(actual.height - requested.height).abs() < 2.
    };
    for _ in 0..20 {
        if is_compact(cx.update(|win, _| win.viewport_size()).unwrap()) { break; }
        Timer::after(Duration::from_millis(25)).await;
    }
    let actual = cx.update(|win, _| win.viewport_size()).unwrap();
    assert!(is_compact(actual), "{actual:?}");
    eprintln!("compact group smoke: {actual:?}");

    // Readonly, All, and active search cannot open the rename form via F2.
    key(cx, "f2");
    view.update_in(cx, |app, win, cx| {
        assert!(app.editor.is_none());
        assert!(!app.open_group_menu(0, point(px(20.), px(20.)), win, cx));
        app.store = Some(store);
        app.select_group(None, win, cx);
    }).unwrap();
    key(cx, "f2");
    key(cx, "shift-f10");
    view.update_in(cx, |app, win, cx| {
        assert!(app.editor.is_none() && app.group_menu_index().is_none());
        app.select_group(Some(2), win, cx);
        app.input.update(cx, |field, cx| field.set_value("源记录", win, cx));
    }).unwrap();
    key(cx, "f2");
    view.update_in(cx, |app, win, cx| {
        assert!(app.editor.is_none());
        assert_eq!(app.query, "源记录");
        app.select_group(Some(2), win, cx);
    }).unwrap();
    key(cx, "f2");
    view.update_in(cx, |app, win, cx| {
        let editor = app.editor.as_ref().expect("F2 opens the selected real group's rename form");
        assert!(app.smoke_group_removal(cx).is_none());
        editor.set_name("已改名", win, cx);
        app.submit_editor(win, cx);
    }).unwrap();
    saved(view, cx).await;
    let (previous, before) = view.read_with(cx, |app, _| {
        assert_view(app, &["常用", "重叠", "已改名", "空分组"], &[2, 1, 1, 0], Some(2), "");
        (app.undo.clone().unwrap(), app.data.clone())
    }).unwrap();
    let unchanged = disk(&root);

    // Exercise the rendered menu's keyboard entry and cancellation. Boundary
    // commands use the same eligibility as the displayed disabled menu items.
    for dismiss in ["escape", "tab", "shift-tab"] {
        key(cx, "shift-f10");
        view.read_with(cx, |app, _| assert_eq!(app.group_menu_index(), Some(2))).unwrap();
        key(cx, dismiss);
        view.update_in(cx, |app, win, cx| {
            assert!(app.group_menu_index().is_none(), "menu remained open after {dismiss}");
            assert!(app.input.read(cx).focus_handle(cx).is_focused(win));
        }).unwrap();
    }
    for (group, direction) in [(0, GroupMenuAction::Up), (3, GroupMenuAction::Down)] {
        open_menu(view, cx, group);
        view.update_in(cx, |app, win, cx| {
            assert!(!app.group_menu_command(direction, win, cx));
            assert_eq!(app.group_menu_index(), Some(group));
        }).unwrap();
        key(cx, "escape");
    }
    key(cx, "shift-f10");
    key(cx, "down"); // Rename is the first PopupMenu item.
    key(cx, "down"); // New Group is the next item.
    key(cx, "enter");
    view.update_in(cx, |app, win, cx| {
        app.editor.as_ref().expect("New Group opens its editor").set_name("不保存", win, cx);
    }).unwrap();
    key(cx, "escape");
    assert_eq!(disk(&root), unchanged);
    view.read_with(cx, |app, _| assert!(app.editor.is_none() && !app.saving)).unwrap();

    // Open the shared context menu on an unselected row. Escape cancels
    // the delete form and its pending choices without touching the snapshot.
    open_menu(view, cx, 0);
    menu_item(view, cx, GroupMenuAction::Remove);
    view.update_in(cx, |app, win, cx| {
        assert_eq!(app.smoke_group_removal(cx), Some((0, 2, vec![1, 2, 3], Some(GroupRemovalChoice::Existing(1)), String::new())));
        assert!(app.smoke_group_removal_cancel_focused(win));
        assert_eq!(app.group, Some(2));
    }).unwrap();
    Launcher::smoke_visual(view, cx, "r5-group-delete").await;
    view.update_in(cx, |app, win, cx| {
        app.open_group_removal_picker(win, cx);
        assert!(app.smoke_group_removal_picker_open());
    }).unwrap();
    key(cx, "escape");
    view.read_with(cx, |app, _| {
        assert!(app.editor.is_some() && !app.smoke_group_removal_picker_open());
    }).unwrap();
    key(cx, "escape");
    view.read_with(cx, |app, _| {
        assert!(app.editor.is_none() && Arc::ptr_eq(&app.data, &before));
        let old = app.undo.as_ref().unwrap();
        assert!(Arc::ptr_eq(&old.0, &previous.0) && old.1 == previous.1);
    }).unwrap();
    assert_eq!(disk(&root), unchanged);

    // The default destination has a duplicate. Then force an independent
    // storage conflict. Neither failure may rewrite undo or dismiss the form.
    open_menu(view, cx, 0);
    menu_item(view, cx, GroupMenuAction::Remove);
    key(cx, "enter"); // initial focus is Cancel, not the destructive button
    view.read_with(cx, |app, _| assert!(app.editor.is_none() && !app.saving)).unwrap();
    open_menu(view, cx, 0);
    menu_item(view, cx, GroupMenuAction::Remove);
    confirm(view, cx);
    saved(view, cx).await;
    let assert_failure = |app: &Launcher, cx: &gpui::App, choice, expected: &str| {
        let form = app.smoke_group_removal(cx).expect("delete form remains open");
        assert_eq!(form.3, Some(choice));
        assert!(app.message.contains(expected), "{}", app.message);
        assert!(Arc::ptr_eq(&app.data, &before));
        let old = app.undo.as_ref().unwrap();
        assert!(Arc::ptr_eq(&old.0, &previous.0) && old.1 == previous.1);
        assert_view(app, &["常用", "重叠", "已改名", "空分组"], &[2, 1, 1, 0], Some(2), "");
    };
    view.read_with(cx, |app, cx| assert_failure(app, cx, GroupRemovalChoice::Existing(1), "重复路径")).unwrap();
    assert_eq!(disk(&root), unchanged);
    let mut external = unchanged.clone();
    external.push(b'\n');
    fs::write(root.join("workspace.json"), &external).unwrap();
    view.update_in(cx, |app, win, cx| app.open_group_removal_picker(win, cx)).unwrap();
    key(cx, "down");
    key(cx, "enter");
    view.read_with(cx, |app, cx| {
        assert!(!app.smoke_group_removal_picker_open());
        assert_eq!(app.smoke_group_removal(cx).unwrap().3, Some(GroupRemovalChoice::Existing(2)));
        assert!(!app.saving);
    }).unwrap();
    confirm(view, cx);
    saved(view, cx).await;
    view.read_with(cx, |app, cx| assert_failure(app, cx, GroupRemovalChoice::Existing(2), "文件已被其他程序修改")).unwrap();
    assert_eq!(disk(&root), external);
    fs::write(root.join("workspace.json"), &unchanged).unwrap(); // isolated external writer restores its file

    // Retry in the same form. Removing the earlier source shifts an existing
    // selection; moved records retain stored order and untouched raw fields.
    confirm(view, cx);
    saved(view, cx).await;
    view.read_with(cx, |app, _| {
        assert!(!app.has_modal());
        assert_view(app, &["重叠", "已改名", "空分组"], &[1, 3, 0], Some(1), "");
        assert_eq!(app.message, "已删除分组“常用”，2 项已移至“已改名”");
        let ids = app.data.search(Some(1), "");
        assert_eq!(ids.iter().map(|&id| app.data.items[id].name.as_str()).collect::<Vec<_>>(),
            ["目标记录", "源记录", "离线记录"]);
    }).unwrap();
    let persisted: Value = serde_json::from_slice(&disk(&root)).unwrap();
    assert_eq!(persisted["Groups"][1]["Items"][1], source["Groups"][0]["Items"][0]);
    undo(view, cx).await;
    assert_eq!(disk(&root), unchanged);
    view.update_in(cx, |app, win, cx| {
        assert_eq!(app.group, Some(2));
        app.select_group(Some(0), win, cx);
    }).unwrap();

    // New-group validation keeps draft text and explicit commitment; the
    // completed transaction consumes exactly one undo, including the new group.
    open_menu(view, cx, 0);
    menu_item(view, cx, GroupMenuAction::Remove);
    view.update_in(cx, |app, win, cx| {
        app.choose_group_removal(GroupRemovalChoice::New, win, cx);
        app.editor.as_ref().unwrap().set_name(" 重叠 ", win, cx);
    }).unwrap();
    key(cx, "enter");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.smoke_group_removal(cx).unwrap().4, " 重叠 ");
        assert!(!app.saving && app.message.is_empty());
    }).unwrap();
    confirm(view, cx);
    saved(view, cx).await;
    view.update_in(cx, |app, win, cx| {
        let form = app.smoke_group_removal(cx).unwrap();
        assert_eq!((form.3, form.4.as_str()), (Some(GroupRemovalChoice::New), " 重叠 "));
        assert!(app.message.contains("分组名已存在"));
        assert!(app.undo.is_none());
        app.editor.as_ref().unwrap().set_name("迁入分组", win, cx);
    }).unwrap();
    assert_eq!(disk(&root), unchanged);
    confirm(view, cx);
    saved(view, cx).await;
    view.read_with(cx, |app, _| {
        assert!(!app.has_modal());
        assert_view(app, &["重叠", "已改名", "空分组", "迁入分组"], &[1, 1, 0, 2], Some(3), "");
        assert_eq!(app.message, "已删除分组“常用”，2 项已移至“迁入分组”");
    }).unwrap();
    let reloaded = Workspace::from_bytes(&disk(&root), &root).unwrap();
    assert_eq!(reloaded.groups, ["重叠", "已改名", "空分组", "迁入分组"]);
    assert_eq!(reloaded.search(Some(3), "").len(), 2);
    undo(view, cx).await;
    assert_eq!(disk(&root), unchanged);
    view.update_in(cx, |app, win, cx| {
        assert_eq!(app.group, Some(0));
        app.select_group(None, win, cx);
    }).unwrap();

    open_menu(view, cx, 0);
    menu_item(view, cx, GroupMenuAction::Remove);
    view.update_in(cx, |app, win, cx| app.choose_group_removal(GroupRemovalChoice::RemoveItems, win, cx)).unwrap();
    confirm(view, cx);
    saved(view, cx).await;
    view.read_with(cx, |app, _| {
        assert!(!app.has_modal());
        assert_view(app, &["重叠", "已改名", "空分组"], &[1, 1, 0], None, "");
        assert_eq!(app.message, "已删除分组“常用”，已移除 2 个入口，原文件未删除");
    }).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"not an entry");
    undo(view, cx).await;
    assert_eq!(disk(&root), unchanged);

    // Empty deletion takes the one-step empty path, keeping a valid fallback
    // for a selected last row when there is no group after it.
    view.update_in(cx, |app, win, cx| app.select_group(Some(3), win, cx)).unwrap();
    open_menu(view, cx, 3);
    menu_item(view, cx, GroupMenuAction::Remove);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.smoke_group_removal(cx), Some((3, 0, vec![], None, String::new())));
    }).unwrap();
    confirm(view, cx);
    saved(view, cx).await;
    view.read_with(cx, |app, _| {
        assert_view(app, &["常用", "重叠", "已改名"], &[2, 1, 1], Some(2), "");
        assert_eq!(app.message, "已删除空分组“空分组”");
    }).unwrap();
    undo(view, cx).await;
    assert_eq!(disk(&root), unchanged);

    // Context actions can be used during search. Deliberately remove an
    // earlier group so the query result IDs and group selection both shift.
    view.update_in(cx, |app, win, cx| app.input.update(cx, |field, cx|
        field.set_value("目标记录", win, cx))).unwrap();
    open_menu(view, cx, 0);
    menu_item(view, cx, GroupMenuAction::Remove);
    view.update_in(cx, |app, win, cx| app.choose_group_removal(GroupRemovalChoice::RemoveItems, win, cx)).unwrap();
    confirm(view, cx);
    saved(view, cx).await;
    view.read_with(cx, |app, cx| {
        assert_view(app, &["重叠", "已改名", "空分组"], &[1, 1, 0], Some(2), "目标记录");
        assert_eq!(app.input.read(cx).value().as_str(), "目标记录");
        assert_eq!(app.rows, [1]);
        assert_eq!(app.data.items[1].name, "目标记录");
    }).unwrap();
    undo(view, cx).await;

    // Move in both directions while organizing; the menu stays available and
    // a single undo restores the exact previous order.
    view.update_in(cx, |app, win, cx| {
        app.toggle_manage(win, cx);
        assert!(app.managing);
    }).unwrap();
    open_menu(view, cx, 2);
    menu_item(view, cx, GroupMenuAction::Up);
    saved(view, cx).await;
    view.read_with(cx, |app, _| {
        assert_view(app, &["常用", "已改名", "重叠", "空分组"], &[2, 1, 1, 0], Some(1), "");
        assert!(app.managing);
    }).unwrap();
    open_menu(view, cx, 1);
    menu_item(view, cx, GroupMenuAction::Down);
    saved(view, cx).await;
    assert_eq!(disk(&root), unchanged);
    undo(view, cx).await;
    view.update_in(cx, |app, win, cx| {
        assert_view(app, &["常用", "已改名", "重叠", "空分组"], &[2, 1, 1, 0], Some(1), "");
        assert!(app.managing);
        app.toggle_manage(win, cx);
        assert!(!app.managing);
    }).unwrap();

    // With no existing destination, moving to a new group is the safe
    // default. Choosing RemoveItems explicitly can leave a zero-group document.
    let only_dir = temp.join("only-group");
    let only = json!({"groups": [&source["Groups"][0]]});
    let only = serde_json::to_vec_pretty(&only).unwrap();
    let mut store = Store::open_in(only_dir.clone()).unwrap().0;
    store.save(&only).unwrap();
    view.update_in(cx, |app, win, cx| {
        app.store = Some(store);
        app.adopt(Arc::new(Workspace::from_bytes(&only, &only_dir).unwrap()), win);
        app.select_group(Some(0), win, cx);
    }).unwrap();
    open_menu(view, cx, 0);
    menu_item(view, cx, GroupMenuAction::Remove);
    view.update_in(cx, |app, win, cx| {
        assert_eq!(app.smoke_group_removal(cx), Some((0, 2, vec![], Some(GroupRemovalChoice::New), String::new())));
        assert!(app.smoke_group_removal_cancel_focused(win));
        assert!(!app.smoke_focus_group_removal_confirm(win, cx));
        app.choose_group_removal(GroupRemovalChoice::RemoveItems, win, cx);
    }).unwrap();
    confirm(view, cx);
    saved(view, cx).await;
    view.read_with(cx, |app, _| assert_view(app, &[], &[], None, "")).unwrap();
    assert!(Workspace::from_bytes(&disk(&only_dir), &only_dir).unwrap().groups.is_empty());
    assert_eq!(fs::read(file).unwrap(), b"not an entry");
    undo(view, cx).await;
    assert_eq!(disk(&only_dir), only);

    eprintln!("group smoke ok: shared menu, Shift+F10/F2, add/cancel/reorder, duplicate, external conflict, existing/new/remove/empty, selection, undo, reload");
}
