//! Native-window smoke with GPUI events and the existing isolated workspace.
use super::{Form, Stop};
use crate::launcher::Launcher;
use gpui::{AsyncWindowContext, EntityInputHandler, Focusable, KeyDownEvent, KeyUpEvent, Keystroke, WeakEntity};

type View = WeakEntity<Launcher>;

fn key(cx: &mut AsyncWindowContext, key: &str) {
    cx.update(|win, cx| {
        win.draw(cx).clear();
        assert!(win.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx), "unhandled shortcut: {key}");
    }).unwrap();
}

fn release(view: &View, cx: &mut AsyncWindowContext, key: &str) {
    // GPUI 0.2.2 exposes only a synthesized KeyDown on a live Window.
    // Drive the production listener for KeyUp; it still requires the actual
    // window KeyDown above to have reached and armed the focused control.
    view.update_in(cx, |app, win, cx| {
        let event = KeyUpEvent { keystroke: Keystroke::parse(key).unwrap() };
        if app.editor.is_some() { app.editor_key_up(&event, win, cx); }
        else if app.organizer_modal() { app.batch_key_up(&event, win, cx); }
        else { panic!("no overlay for synthetic {key} release"); }
    }).unwrap();
}

fn activate(view: &View, cx: &mut AsyncWindowContext, stroke: &str) {
    key(cx, stroke);
    release(view, cx, stroke);
}

fn focus(view: &View, cx: &mut AsyncWindowContext, expected: Stop) {
    view.update_in(cx, |app, win, cx| {
        let editor = app.editor.as_ref().unwrap();
        let stops = editor.stops(app.editable(), editor.choice_count(&app.data.groups) > 1, cx);
        assert_eq!(stops.iter().find(|(_, handle)| handle.is_focused(win)).map(|(stop, _)| *stop), Some(expected));
    }).unwrap();
}

fn picker(view: &View, cx: &mut AsyncWindowContext, row: usize, list_focused: bool) {
    view.update_in(cx, |app, win, _| {
        let picker = app.editor.as_ref().unwrap().picker.as_ref().unwrap();
        assert_eq!(picker.row(), Some(row));
        assert_eq!(picker.list_focused(win), list_focused);
        assert_eq!(picker.back_focused(win), !list_focused);
    }).unwrap();
}

impl Launcher {
    pub(crate) async fn smoke_editor_and_batch_keys(view: &View, cx: &mut AsyncWindowContext) {
        view.update_in(cx, |app, win, cx| {
            assert!(app.smoke && app.managing && app.editable() && !app.has_modal());
            assert_eq!(app.counts, [2, 0]);
            assert_eq!(app.group, Some(1)); // AddGroup selects the new, empty destination.
            app.select_group(Some(0), win, cx);
            assert_eq!(app.rows, [0, 1]);
            assert!(app.query.is_empty());
            app.open_editor(Form::EditItem(0), win, cx);
            app.editor.as_ref().unwrap().set_name("键盘草稿", win, cx);
        }).unwrap();
        focus(view, cx, Stop::Name);

        // Model composition on the real InputState. On Windows the platform
        // normally keeps composing keydowns out of GPUI before this check.
        view.update_in(cx, |app, win, cx| {
            let field = &app.editor.as_ref().unwrap().name;
            field.update(cx, |state, cx| state.replace_and_mark_text_in_range(None, "拼", None, win, cx));
        }).unwrap();
        for k in ["tab", "enter"] { key(cx, k); }
        focus(view, cx, Stop::Name);
        view.update_in(cx, |app, win, cx| {
            assert!(!app.saving && app.editor.as_ref().unwrap().composing(win, cx));
            let editor = app.editor.as_ref().unwrap();
            editor.name.update(cx, |state, cx| state.unmark_text(win, cx));
            editor.set_name("键盘草稿", win, cx);
        }).unwrap();

        key(cx, "shift-tab");
        focus(view, cx, Stop::Close);
        key(cx, "shift-tab");
        focus(view, cx, Stop::Save);
        key(cx, "shift-tab");
        focus(view, cx, Stop::Cancel);
        key(cx, "shift-tab");
        focus(view, cx, Stop::Group);
        key(cx, "shift-tab");
        focus(view, cx, Stop::Aliases);

        for (stop, stroke) in [(Stop::Folder, "space"), (Stop::File, "enter")] {
            key(cx, "shift-tab");
            focus(view, cx, stop);
            activate(view, cx, stroke);
            key(cx, "escape"); // The synthetic path request is still pending.
            view.update_in(cx, |app, _, cx| {
                let editor = app.editor.as_mut().unwrap();
                assert_eq!(editor.picking.take(), Some(stop));
                assert!(!app.saving);
                cx.notify();
            }).unwrap();
        }
        key(cx, "shift-tab");
        focus(view, cx, Stop::Path);
        for stop in [Stop::File, Stop::Folder, Stop::Aliases, Stop::Group] {
            key(cx, "tab");
            focus(view, cx, stop);
        }

        key(cx, "enter");
        view.update_in(cx, |app, win, cx| {
            let repeat = KeyDownEvent { keystroke: Keystroke::parse("enter").unwrap(), is_held: true };
            app.editor_key_down(&repeat, win, cx);
        }).unwrap();
        view.read_with(cx, |app, _| assert!(app.editor.as_ref().unwrap().picker.is_none())).unwrap();
        release(view, cx, "enter");
        picker(view, cx, 0, true);
        release(view, cx, "enter"); // An unmatched release from another layer cannot confirm.
        key(cx, "end");
        picker(view, cx, 1, true);
        key(cx, "tab");
        picker(view, cx, 1, false);
        key(cx, "shift-tab");
        picker(view, cx, 1, true);
        activate(view, cx, "space");
        focus(view, cx, Stop::Group);
        view.read_with(cx, |app, cx| {
            let editor = app.editor.as_ref().unwrap();
            assert!(editor.picker.is_none() && !app.saving);
            assert_eq!(editor.group, Some(1));
            assert_eq!(editor.name.read(cx).value().to_string(), "键盘草稿");
        }).unwrap();
        activate(view, cx, "enter");
        picker(view, cx, 1, true);
        key(cx, "up");
        picker(view, cx, 0, true);
        key(cx, "escape");
        focus(view, cx, Stop::Group);
        view.read_with(cx, |app, _| assert_eq!(app.editor.as_ref().unwrap().group, Some(1))).unwrap();
        key(cx, "tab");
        focus(view, cx, Stop::Cancel);
        activate(view, cx, "enter");
        view.update_in(cx, |app, win, cx| {
            assert!(!app.has_modal() && !app.saving && app.input.focus_handle(cx).is_focused(win));
            assert_eq!(app.counts, [2, 0]);
        }).unwrap();

        key(cx, "down");
        // Move up once to reach the first of the two fixture items, regardless
        // of the previous grid cursor position.
        key(cx, "up");
        key(cx, "ctrl-shift-s");
        key(cx, "down");
        key(cx, "ctrl-shift-s");
        key(cx, "alt-m");
        let batch_focus = |cx: &mut AsyncWindowContext, list| {
            view.update_in(cx, |app, win, _| assert_eq!(app.smoke_batch_focus(win), Some((Some(1), list)))).unwrap();
        };
        batch_focus(cx, true);
        key(cx, "home");
        batch_focus(cx, true); // The common source (0) is disabled.
        key(cx, "tab");
        batch_focus(cx, false);
        key(cx, "escape");
        view.update_in(cx, |app, win, cx| assert!(!app.has_modal() && app.input.focus_handle(cx).is_focused(win))).unwrap();
        key(cx, "alt-m"); // Selection survived Escape.
        batch_focus(cx, true);
        activate(view, cx, "enter");
        view.read_with(cx, |app, _| assert!(!app.has_modal() && app.saving)).unwrap();
        eprintln!("keyboard controls smoke ok: editor focus cycle, IME and busy guards, draft/group, batch destination and move");
    }
}
