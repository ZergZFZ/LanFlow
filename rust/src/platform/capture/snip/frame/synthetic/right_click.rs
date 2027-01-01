//! Drive the production overlay state with synthetic messages, not OS input.
use super::*;
use crate::platform::capture::snip::right_click::is_press;

fn right(o: &mut Overlay, msg: u32) {
    event(o, |o| match msg {
        WM_RBUTTONUP => o.release_right(),
        msg if is_press(msg) => o.press_right(false),
        _ => unreachable!(),
    });
}

#[test]
fn right_click_requires_a_matching_up_and_only_cancels_one_layer() {
    let mut o = overlay();
    drag(&mut o, (160, 120), (160, 120));
    key(&mut o, VK_R);
    right(&mut o, WM_RBUTTONUP);
    assert_eq!(o.tool, Tool::Rectangle);

    right(&mut o, WM_RBUTTONDOWN);
    right(&mut o, WM_RBUTTONDOWN);
    right(&mut o, WM_RBUTTONDBLCLK);
    assert!(o.right_click.held() && !o.finished());
    assert_eq!(o.tool, Tool::Rectangle);
    right(&mut o, WM_RBUTTONUP);
    assert_eq!(o.tool, Tool::Select);
    assert!(o.selection.ready().is_some());
    right(&mut o, WM_RBUTTONUP);
    assert!(!o.finished());

    // Win32 sends DBLCLK in place of DOWN on a second physical press.
    right(&mut o, WM_RBUTTONDBLCLK);
    assert!(o.right_click.held() && !o.finished());
    right(&mut o, WM_RBUTTONUP);
    assert!(o.quit && o.ready_to_exit() && o.confirmed.is_none() && o.color.is_none());
}

#[test]
fn right_hold_cannot_confirm_or_finish_a_left_gesture() {
    let mut o = overlay();
    let anchor = (160, 120);
    event(&mut o, |o| o.pointer(WM_LBUTTONDOWN, anchor, false));
    assert!(o.pending_click.is_some());
    right(&mut o, WM_RBUTTONDOWN);
    right(&mut o, WM_RBUTTONUP);
    event(&mut o, |o| o.pointer(WM_LBUTTONUP, anchor, false));
    assert!(!o.finished() && o.pending_click.is_none() && o.selection.ready().is_none());

    drag(&mut o, anchor, anchor);
    let initial = o.selection.ready().unwrap();
    event(&mut o, |o| o.pointer(WM_LBUTTONDOWN, anchor, false));
    event(&mut o, |o| o.pointer(WM_MOUSEMOVE, (190, 170), false));
    assert_ne!(o.selection.rect, Some(initial));

    right(&mut o, WM_RBUTTONDOWN);
    event(&mut o, |o| o.pointer(WM_LBUTTONUP, (210, 190), false));
    assert!(o.selection.pressed());
    right(&mut o, WM_RBUTTONUP);
    assert_eq!(o.selection.ready(), Some(initial));
    assert!(!o.finished());

    key(&mut o, VK_R);
    event(&mut o, |o| o.pointer(WM_LBUTTONDOWN, anchor, false));
    assert!(o.marks.drawing());
    right(&mut o, WM_RBUTTONDOWN);
    right(&mut o, WM_RBUTTONUP);
    assert!(!o.marks.drawing());
    assert_eq!(o.tool, Tool::Rectangle);
    event(&mut o, |o| o.pointer(WM_LBUTTONUP, (220, 190), false));
    assert!(!o.marks.drawing());

    key(&mut o, VK_V);
    let save = button(&o, Command::Output(Action::Save));
    event(&mut o, |o| o.pointer(WM_LBUTTONDOWN, save, false));
    right(&mut o, WM_RBUTTONDOWN);
    event(&mut o, |o| o.pointer(WM_LBUTTONUP, save, false));
    key(&mut o, VK_RETURN);
    event(&mut o, |o| o.key(VK_S, true, false, false));
    assert!(o.pressed.is_some() && !o.finished());
    right(&mut o, WM_RBUTTONUP);
    assert!(o.pressed.is_none() && !o.finished());

    right(&mut o, WM_RBUTTONDOWN);
    key(&mut o, VK_RETURN);
    drag(&mut o, save, save);
    event(&mut o, |o| o.pointer(WM_LBUTTONDBLCLK, anchor, false));
    assert!(!o.finished());
    right(&mut o, WM_RBUTTONUP);
    assert!(o.quit && o.confirmed.is_none());
}

#[test]
fn right_release_reverts_width_and_does_not_repeat_editor_cancellation() {
    let mut o = overlay();
    drag(&mut o, (160, 120), (160, 120));
    let anchor = (350, 180);
    key(&mut o, VK_T);
    event(&mut o, |o| o.pointer(WM_LBUTTONDOWN, anchor, false));
    assert_eq!(o.text_at.take(), Some(anchor));
    o.finish_text(true, anchor, o.physical_style(), "original".into());
    let id = o.selected_text.unwrap();
    let original = o.style;
    let width = button(&o, Command::Width(10));

    event(&mut o, |o| o.pointer(WM_LBUTTONDOWN, width, false));
    assert_eq!(o.style.width, 10);
    right(&mut o, WM_RBUTTONDOWN);
    event(&mut o, |o| o.pointer(WM_LBUTTONUP, width, false));
    right(&mut o, WM_RBUTTONUP);
    assert_eq!(o.style, original);
    assert_eq!(o.selected_text, Some(id));
    assert_eq!(o.focused_text().unwrap().1.width, original.width);

    event(&mut o, |o| o.pointer(WM_LBUTTONDBLCLK, anchor, false));
    let at = o.text_at.take().unwrap();
    assert!(o.typing);
    // The pump consumes a right press outside a live edit before WndProc.
    o.finish_text(false, at, o.physical_style(), "draft".into());
    o.press_right(true);
    key(&mut o, VK_RETURN);
    right(&mut o, WM_RBUTTONUP);
    assert!(!o.typing && !o.finished());
    assert_eq!(o.marks.text_value(id).as_deref(), Some("original"));
    assert_eq!(o.selected_text, Some(id));
    assert_eq!(o.tool, Tool::Text);
}

#[test]
fn right_gesture_does_not_double_cancel_after_escape_or_stick_after_loss() {
    let mut o = overlay();
    drag(&mut o, (160, 120), (160, 120));
    key(&mut o, VK_R);
    right(&mut o, WM_RBUTTONDOWN);
    key(&mut o, VK_ESCAPE);
    assert_eq!(o.tool, Tool::Select);
    right(&mut o, WM_RBUTTONUP);
    assert!(!o.finished());

    right(&mut o, WM_RBUTTONDOWN);
    assert_eq!(o.capture_lost(), (false, false));
    assert!(!o.right_click.held());
    right(&mut o, WM_RBUTTONUP);
    assert!(!o.finished());

    right(&mut o, WM_RBUTTONDOWN);
    key(&mut o, VK_ESCAPE);
    assert!(o.quit && !o.ready_to_exit());
    assert_eq!(o.capture_lost(), (false, true));
    assert!(o.ready_to_exit());
    assert_eq!(o.capture_lost(), (false, false));

    let mut o = overlay();
    right(&mut o, WM_RBUTTONDOWN);
    assert!(o.request_exit(false)); // e.g. focus left the overlay/child
    assert!(o.quit && !o.right_click.held());
    right(&mut o, WM_RBUTTONUP);
    assert!(!o.request_exit(false));

    let mut o = overlay();
    right(&mut o, WM_RBUTTONDOWN);
    key(&mut o, VK_ESCAPE);
    key(&mut o, VK_RETURN);
    assert!(o.quit && !o.ready_to_exit());
    right(&mut o, WM_RBUTTONUP);
    assert!(o.ready_to_exit() && o.confirmed.is_none());

    let mut o = overlay();
    event(&mut o, |o| o.pointer(WM_LBUTTONDOWN, (160, 120), false));
    assert!(o.dragging());
    right(&mut o, WM_RBUTTONDOWN);
    assert_eq!(o.capture_lost(), (false, true)); // existing drag abort
    assert!(o.ready_to_exit() && o.confirmed.is_none());
}
