use super::*;

const STYLE: Style = Style { color: 0x0055ee, width: 3 };

fn drag(m: &mut Marks, tool: Tool, start: Point, end: Point) {
    m.begin(tool, STYLE, start);
    m.update(end, false);
    m.finish();
}

fn starts(m: &Marks) -> Vec<Point> {
    m.layers().map(|mark| mark.start).collect()
}

#[test]
fn preview_cancel_and_noop_preserve_redo() {
    let mut m = Marks::default();
    drag(&mut m, Tool::Pen, (3, 4), (3, 4));
    assert!(m.can_undo());
    m.undo();
    m.begin(Tool::Arrow, STYLE, (90, 60));
    m.update((30, 12), false);
    assert!(m.drawing());
    let dirty = m.dirty().unwrap();
    assert!(dirty.contains((30, 12)) && dirty.contains((90, 60)));
    assert_eq!(starts(&m), [(90, 60)]);
    m.cancel();
    drag(&mut m, Tool::Arrow, (4, 4), (4, 4));
    drag(&mut m, Tool::Eraser, (20, 20), (21, 21));
    assert_eq!(m.text((3, 4), STYLE, " \n\t".into()), None);
    m.clear();
    assert!(m.can_redo() && !m.can_undo() && !m.drawing());
    assert_eq!(m.dirty(), None);
    m.redo();
    assert_eq!(starts(&m), [(3, 4)]);
    m.undo();
    drag(&mut m, Tool::Highlight, (20, 20), (20, 20));
    assert!(!m.can_redo());
    assert_eq!(starts(&m), [(20, 20)]);
}

#[test]
fn one_erase_gesture_restores_stacking_order_across_multiple_moves_and_clear() {
    let mut m = Marks::default();
    for x in [20, 150, 40, 80] {
        drag(&mut m, Tool::Line, (x, 20), (x, 90));
    }
    let original = starts(&m);
    m.begin(Tool::Eraser, STYLE, (20, 50));
    m.update((110, 50), false);
    assert_eq!(starts(&m), [(150, 20)]);
    assert!(m.dirty().unwrap().contains((80, 90)));
    m.cancel();
    assert_eq!(starts(&m), original);
    drag(&mut m, Tool::Eraser, (20, 50), (110, 50));
    m.clear();
    assert!(m.items.is_empty());
    m.undo();
    assert_eq!(starts(&m), [(150, 20)]);
    m.undo();
    assert_eq!(starts(&m), original);
    m.redo();
    m.redo();
    assert!(m.items.is_empty());
    m.undo();
    m.undo();
    assert_eq!(starts(&m), original);
}

#[test]
fn eraser_respects_empty_interiors_and_coalesced_motion() {
    let mut m = Marks::default();
    for tool in [Tool::Ellipse, Tool::Rectangle] {
        drag(&mut m, tool, (10, 10), (130, 90));
    }
    drag(&mut m, Tool::Eraser, (50, 50), (80, 50));
    assert_eq!(m.items.len(), 2);
    drag(&mut m, Tool::Eraser, (10, 10), (10, 10));
    assert_eq!(m.items.len(), 1);
    assert!(matches!(m.items[0].kind, Kind::Ellipse));
    drag(&mut m, Tool::Eraser, (0, 50), (190, 50));
    assert!(m.items.is_empty());
}

#[test]
fn shift_snaps_from_anchor_and_releases_without_drift() {
    let mut m = Marks::default();
    for tool in [Tool::Rectangle, Tool::Ellipse, Tool::Mosaic] {
        m.begin(tool, STYLE, (80, 100));
        m.update((10, 119), true);
        assert_eq!(m.layers().next().unwrap().end, (10, 170));
        m.update((10, 119), false);
        assert_eq!(m.layers().next().unwrap().end, (10, 119));
        m.cancel();
    }
    for tool in [Tool::Line, Tool::Arrow, Tool::Pen, Tool::Highlight, Tool::Number] {
        m.begin(tool, STYLE, (20, 20));
        m.update((120, 30), true);
        assert_eq!(m.layers().next().unwrap().end, (120, 20));
        m.update((120, 110), true);
        assert_eq!(m.layers().next().unwrap().end, (115, 115));
        m.cancel();
    }
}

#[test]
fn shift_constrains_marks_in_the_viewport_and_preserves_the_snapped_slope() {
    // Annotations use document coordinates; the viewport can move past them.
    let viewport = Rect::new(-50, -20, 101, 41);
    for (start, mouse, end) in [
        ((-45, 20), (35, -20), (-5, -20)), // NE hits the top edge.
        ((45, 20), (-35, -20), (5, -20)),  // NW
        ((-45, -20), (35, 20), (-5, 20)),  // SE
        ((45, -20), (-35, 20), (5, 20)),   // SW
        ((0, 0), (100, 8), (50, 0)),      // Horizontal to the last included pixel.
        ((0, 0), (-3, 100), (0, 20)),     // Vertical, mouse outside the viewport.
    ] {
        for tool in [Tool::Arrow, Tool::Line, Tool::Pen, Tool::Highlight, Tool::Number] {
            let mut m = Marks::default();
            m.begin(tool, STYLE, start);
            m.update_in(viewport, mouse, true);
            let mark = m.layers().next().unwrap();
            assert_eq!(mark.end, end, "{tool:?} from {start:?} toward {mouse:?}");
            if let Kind::Ink { path, .. } = &mark.kind {
                let tip = path.points().last().unwrap();
                assert_eq!((tip.x, tip.y), end);
            }
            m.finish();
            assert_eq!(m.items[0].end, end);
        }
    }

    for (viewport, mouse, end) in [
        (Rect::new(0, 0, 1, 20), (6, 20), (0, 19)),
        (Rect::new(0, 0, 20, 1), (20, 6), (19, 0)),
        (Rect::new(0, 0, 1, 1), (6, 6), (0, 0)),
    ] {
        let mut m = Marks::default();
        m.begin(Tool::Arrow, STYLE, (0, 0));
        m.update_in(viewport, mouse, true);
        m.finish();
        assert_eq!(m.items.last().map(|m| m.end), (end != (0, 0)).then_some(end));
    }
}

#[test]
fn shift_square_uses_available_room_when_the_pointer_axis_has_no_direction() {
    let viewport = Rect::new(0, 0, 41, 41);
    for tool in [Tool::Rectangle, Tool::Ellipse] {
        for (start, mouse, end) in [
            ((5, 40), (30, 40), (30, 15)),
            ((40, 5), (40, 30), (15, 30)),
            ((5, 0), (30, 0), (30, 25)),
        ] {
            let mut m = Marks::default();
            m.begin(tool, STYLE, start);
            m.update_in(viewport, mouse, true);
            assert_eq!(m.layers().next().map(|m| m.end), Some(end));
        }
    }
}

#[test]
fn shift_changes_live_geometry_without_sampling_ink_or_committing() {
    let viewport = Rect::new(0, 0, 101, 41);
    let (start, middle, last) = ((5, 40), (37, 23), (85, 0));
    let points = |m: &Marks| -> Vec<Point> {
        let Kind::Ink { path, .. } = &m.layers().next().unwrap().kind else { panic!() };
        path.points().iter().map(|p| (p.x, p.y)).collect()
    };
    let mut m = Marks::default();
    m.begin(Tool::Pen, STYLE, start);
    m.update_in(viewport, middle, false);
    m.update_in(viewport, last, false);
    let freehand = points(&m);
    assert!(freehand.len() > 2);
    m.shift_changed(viewport, last, true);
    assert_eq!(points(&m), [start, (45, 0)]);
    // Deliberately use a distinct coordinate: a modifier is not new ink.
    m.shift_changed(viewport, (60, 15), false);
    assert_eq!(points(&m), freehand);
    assert!(!m.can_undo());
    m.shift_changed(viewport, last, true);
    m.finish();
    assert_eq!(points(&m), [start, (45, 0)]);
    assert!(m.can_undo());
    m.undo();
    assert!(!m.can_undo() && m.can_redo());
    m.redo();
    assert_eq!(points(&m), [start, (45, 0)]);

    // Modifier transitions cannot perform an eraser sweep either.
    m.begin(Tool::Eraser, STYLE, (80, 40));
    m.shift_changed(viewport, (25, 20), true);
    m.finish();
    assert_eq!(points(&m), [start, (45, 0)]);
}

#[test]
fn smoothed_path_stays_in_bounds_and_preserves_tip() {
    let mut m = Marks::default();
    m.begin(Tool::Pen, STYLE, (-20, 3));
    for p in [(100, 40), (60, 130), (80, 50), (80, 50)] {
        m.update(p, false);
    }
    let bounds = m.dirty().unwrap();
    m.finish();
    let Kind::Ink { path, .. } = &m.items[0].kind else { panic!() };
    let pts = path.points();
    assert!(pts.len() > 4);
    assert_eq!((pts[0].x, pts[0].y), (-20, 3));
    let last = pts.last().unwrap();
    assert_eq!((last.x, last.y), (80, 50));
    assert!(pts.iter().all(|p| bounds.contains((p.x, p.y))));
}

#[test]
fn number_sequence_follows_visible_history() {
    let mut m = Marks::default();
    for x in [10, 50, 90] {
        drag(&mut m, Tool::Number, (x, 20), (x, 20));
    }
    m.undo();
    drag(&mut m, Tool::Number, (150, 80), (320, 80));
    assert!(matches!(m.items[2].kind, Kind::Number { value: 3, .. }));
    assert!(m.items[2].bounds.contains((320, 80)));
    m.clear();
    drag(&mut m, Tool::Number, (10, 10), (10, 10));
    assert!(matches!(m.items[0].kind, Kind::Number { value: 1, .. }));
}

#[test]
fn dirty_closure_includes_transitive_mosaics_and_live_layer_only() {
    let mut m = Marks::default();
    drag(&mut m, Tool::Mosaic, (50, 15), (79, 30));
    drag(&mut m, Tool::Mosaic, (20, 10), (60, 40));
    drag(&mut m, Tool::Line, (5, 5), (150, 80));
    drag(&mut m, Tool::Mosaic, (150, 10), (180, 30));
    m.begin(Tool::Mosaic, STYLE, (70, 20));
    m.update((110, 35), false);
    let d = Rect::new(20, 10, 1, 1);
    assert_eq!(m.expand_dirty(d), Rect::new(20, 10, 91, 31));
    m.cancel();
    assert_eq!(m.expand_dirty(d), Rect::new(20, 10, 60, 31));
    let edge = Rect::new(80, 20, 10, 10);
    assert_eq!(m.expand_dirty(edge), edge);
}

#[test]
fn short_and_diagonal_arrow_caps_fit_the_dirty_box() {
    let mut m = Marks::default();
    for width in [1, 3, 12, 48] {
        for end in [(1, 0), (4, -7), (-1, 1), (8, 500), (-190, 80), (-330, -120)] {
            m.begin(Tool::Arrow, Style { width, ..STYLE }, (0, 0));
            m.update(end, false);
            let bounds = m.dirty().unwrap();
            let head = geometry::cap((0, 0), end, width);
            assert_eq!(head[0], end);
            assert!(head.iter().all(|&p| bounds.contains(p)));
            m.cancel();
        }
    }
}

#[test]
fn multiline_text_has_measured_bounds_and_survives_clear() {
    let mut m = Marks::default();
    let at = (80, 50);
    assert_eq!(m.text(at, STYLE, "A&B".into()), Some(0));
    let one = m.items[0].bounds;
    let value = "A&B\n第二行";
    assert_eq!(m.text(at, STYLE, value.into()), Some(1));
    m.clear();
    m.undo();
    let two = &m.items[1];
    assert_eq!(two.start, at);
    assert!(two.bounds.h > one.h && two.bounds.w >= one.w);
    let Kind::Text(text) = &two.kind else { panic!() };
    assert_eq!(String::from_utf16(text).unwrap(), value);
}

#[test]
fn text_hit_and_preview_use_stack_indices_before_dirty_filtering() {
    let mut m = Marks::default();
    let at = (40, 40);
    drag(&mut m, Tool::Line, (300, 300), (400, 400));
    let lower = m.text(at, STYLE, "lower".into()).unwrap();
    let upper = m.text(at, STYLE, "upper".into()).unwrap();
    drag(&mut m, Tool::Mosaic, at, (100, 100));
    assert_eq!(m.text_at(at), Some(upper));
    assert_eq!(m.text_at((39, 40)), None);
    let dirty = Rect::new(40, 40, 1, 1);
    let preview: Vec<_> = m.paint_layers(dirty, Some(upper)).collect();
    assert_eq!(preview.len(), 2);
    assert!(std::ptr::eq(preview[0], &m.items[lower]));
    assert!(matches!(preview[1].kind, Kind::Mosaic));
    assert_eq!(m.paint_layers(dirty, Some(3)).count(), 3);
    assert_eq!(m.paint_layers(dirty, None).count(), 3);
    assert!(m.edit_text(upper, STYLE, Some(String::new())));
    assert_eq!(m.text_at(at), Some(lower));
    m.undo();
    assert_eq!(m.text_at(at), Some(upper));
    assert_eq!(m.text_value(upper).as_deref(), Some("upper"));
    m.redo();
    assert_eq!(m.text_at(at), Some(lower));
    assert!(matches!(m.items[upper].kind, Kind::Mosaic));
}

#[test]
fn text_replacement_remeasures_in_place_and_round_trips_history() {
    let mut m = Marks::default();
    let at = (50, 25);
    let index = m.text(at, STYLE, "A".into()).unwrap();
    let (old, _) = m.text_info(index).unwrap();
    drag(&mut m, Tool::Line, (30, 10), (90, 10));
    let value = "A&B\r\n第二行🦀";
    assert!(m.edit_text(index, STYLE, Some(value.into())));
    let (new, _) = m.text_info(index).unwrap();
    assert_eq!((new.x, new.y), at);
    assert!(new.h > old.h && new.w > old.w);
    assert_eq!(m.text_at((new.x, old.bottom())), Some(index));
    assert_eq!(m.text_at((new.x, new.bottom())), None);
    let color = Style { color: 0x00bb33, ..STYLE };
    assert!(m.edit_text(index, color, None));
    assert_eq!(m.text_info(index), Some((new, color)));
    assert_eq!(starts(&m), [at, (30, 10)]);
    m.undo();
    assert_eq!(m.text_info(index), Some((new, STYLE)));
    m.undo();
    assert_eq!(m.text_info(index), Some((old, STYLE)));
    assert_eq!(m.text_value(index).as_deref(), Some("A"));
    assert_eq!(m.text_at((old.x, old.bottom())), None);
    m.redo();
    m.redo();
    assert_eq!(m.text_info(index), Some((new, color)));
    assert_eq!(m.text_value(index).as_deref(), Some(value));
    assert_eq!(starts(&m), [at, (30, 10)]);
}

#[test]
fn slider_preview_and_noops_preserve_redo_until_one_size_commit() {
    let mut m = Marks::default();
    drag(&mut m, Tool::Number, (5, 5), (5, 5));
    let index = m.text((10, 10), STYLE, "Hello".into()).unwrap();
    let (old, _) = m.text_info(index).unwrap();
    m.clear();
    m.undo();
    let depth = m.undo.len();
    let large = Style { width: 15, ..STYLE };
    for invalid in [0, usize::MAX] {
        assert_eq!(m.text_info(invalid), None);
        assert_eq!(m.text_value(invalid), None);
        m.preview_style(invalid, large);
        assert!(!m.edit_text(invalid, large, Some(String::new())));
    }
    assert!(!m.edit_text(index, STYLE, None));
    assert!(!m.edit_text(index, STYLE, Some("Hello".into())));
    m.preview_style(index, Style { width: 7, ..STYLE });
    m.preview_style(index, large);
    let (new, _) = m.text_info(index).unwrap();
    assert!(new.h > old.h && new.w > old.w);
    m.preview_style(index, STYLE);
    assert_eq!(m.text_info(index), Some((old, STYLE)));
    assert!(m.can_redo());
    assert_eq!(m.undo.len(), depth);
    assert!(m.edit_text(index, large, None));
    assert!(!m.can_redo());
    assert_eq!(m.undo.len(), depth + 1);
    m.undo();
    assert_eq!(m.text_info(index), Some((old, STYLE)));
    m.redo();
    assert_eq!(m.text_info(index), Some((new, large)));
    assert_eq!(m.text_value(index).as_deref(), Some("Hello"));
}
