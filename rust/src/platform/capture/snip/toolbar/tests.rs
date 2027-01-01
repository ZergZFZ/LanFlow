use super::*;

fn center(r: Rect) -> Point {
    (r.x + r.w / 2, r.y + r.h / 2)
}

fn key(bar: &Toolbar, cmd: Command) -> Rect {
    bar.buttons.iter().find(|b| b.command == cmd).unwrap().rect
}

#[test]
fn anchor_is_right_aligned_below_then_above_then_inside() {
    let work = Rect::new(-1920, -280, 1920, 1080);
    let m = Monitor { work, dpi: 120 };
    let top = Rect::new(-1650, -260, 1220, 320);
    let bottom = Rect::new(-1650, 450, 1220, 320);
    let below = Toolbar::new(m, top, Tool::Pen);
    let above = Toolbar::new(m, bottom, Tool::Pen);
    let inside = Toolbar::new(m, work, Tool::Pen);
    assert_eq!(below.bounds().right(), top.right());
    assert_eq!(below.panel.y, top.bottom() + m.px(8));
    assert_eq!(above.panel.bottom(), bottom.y - m.px(8));
    assert_eq!(inside.panel.bottom(), work.bottom() - m.px(8));
    assert!(work.fits(inside.bounds()));
    let pen = Command::Tool(Tool::Pen);
    assert!(key(&below, pen).y < key(&below, Command::Width(4)).y);
    assert!(key(&above, pen).y > key(&above, Command::Width(4)).y);
    for s in [top, bottom, work] {
        let basic = Toolbar::new(m, s, Tool::Select);
        let expanded = Toolbar::new(m, s, Tool::Pen);
        assert_eq!(key(&basic, pen), key(&expanded, pen));
        assert_eq!(basic.panel, expanded.panel);
        assert_eq!(basic.panel.h, m.px(32) + 2 * m.px(6));
        assert!(basic.properties.is_none());
        let properties = expanded.properties.as_ref().unwrap();
        assert_eq!(properties.panel.h, basic.panel.h);
        assert_eq!(properties.panel.x, expanded.panel.x);
        assert!(!properties.panel.overlaps(expanded.panel));
    }
}

#[test]
fn cross_monitor_wrapping_preserves_every_hit_target() {
    for (w, h, dpi) in [(1920, 1080, 96), (1024, 720, 168), (410, 800, 192), (240, 160, 384)] {
        let work = Rect::new(-w, -h / 2, w, h);
        let m = Monitor { work, dpi };
        for selection in [Rect::new(-2300, -120, 3000, 230), Rect::new(-w, 0, 2, 2), work] {
            let bar = Toolbar::new(m, selection, Tool::Pen);
            assert!(work.fits(bar.bounds()));
            assert_eq!(bar.buttons.len(), 19 + 6 + 12);
            assert!(bar.bounds().fits(bar.tip));
            assert!(!bar.contains(center(bar.tip)));
            assert_eq!(bar.hit(center(bar.tip)), None);
            if w == 1024 {
                assert_eq!(bar.cell, m.px(32));
                assert_ne!(key(&bar, Command::Tool(Tool::Select)).y, key(&bar, Command::Cancel).y);
            }
            for (index, b) in bar.buttons.iter().enumerate() {
                let r = b.rect;
                let surface = match b.command {
                    Command::Color(_) | Command::Width(_) => bar.properties.as_ref().unwrap().panel,
                    _ => bar.panel,
                };
                assert!(surface.fits(r));
                assert!(bar.contains(center(r)));
                assert_eq!(bar.hit(center(r)), Some(b.command));
                assert_eq!(bar.hit((r.x, r.y)), Some(b.command));
                assert_ne!(bar.hit((r.right(), r.y)), Some(b.command));
                assert!(bar.buttons[..index].iter().all(|a| a.command != b.command && !a.rect.overlaps(r)));
                if b.separator {
                    let separator = (r.x - 1, r.y + r.h / 2);
                    assert!(bar.contains(separator));
                    assert_eq!(bar.hit(separator), None);
                }
            }
        }
    }
}

#[test]
fn style_keys_follow_tool_capabilities_and_shortcuts() {
    let work = Rect::new(0, 0, 1280, 720);
    let m = Monitor { work, dpi: 96 };
    for tool in [Tool::Select, Tool::Mosaic, Tool::Eraser, Tool::Pen, Tool::Text] {
        let bar = Toolbar::new(m, work, tool);
        let has = |cmd| bar.buttons.iter().any(|b| b.command == cmd);
        for (i, color) in COLORS.into_iter().enumerate() {
            let cmd = Command::Color(color);
            assert_eq!(has(cmd), matches!(tool, Tool::Pen | Tool::Text));
            assert!(bar.hint(tool, cmd).ends_with(&(i + 1).to_string()));
        }
        for width in 1..=12 {
            assert_eq!(has(Command::Width(width)), tool != Tool::Select);
        }
        assert!(bar.hint(tool, Command::Width(12)).contains("[ ]"));
        assert!(bar.hint(tool, Command::Output(Action::Copy)).contains("Ctrl+C"));
        assert!(bar.hint(tool, Command::Output(Action::Pin)).contains("F3"));
    }
}

#[test]
fn slider_stays_contiguous_and_captured_drag_clamps_to_its_ends() {
    for (w, h, dpi) in [(1920, 1080, 96), (790, 630, 144), (410, 800, 192), (240, 160, 384)] {
        let work = Rect::new(-w, -h / 2, w, h);
        let m = Monitor { work, dpi };
        assert_eq!(Toolbar::new(m, work, Tool::Select).drag_width((0, 0)), None);
        for tool in [Tool::Pen, Tool::Text, Tool::Eraser, Tool::Mosaic] {
            let bar = Toolbar::new(m, work, tool);
            let first = key(&bar, Command::Width(1));
            for n in 1..=12 {
                let cmd = Command::Width(n);
                let r = key(&bar, cmd);
                assert_eq!(r.y, first.y);
                assert_eq!(r.x, first.x + first.w * (n - 1));
                for x in r.x..r.right() {
                    assert_eq!(bar.hit((x, r.y)), Some(cmd));
                    assert_eq!(bar.drag_width((x, work.bottom())), Some(cmd));
                }
            }
            let last = key(&bar, Command::Width(12));
            assert!(last.right() + readout(bar.cell) <= bar.panel.right());
            assert_eq!(bar.hit((last.right(), last.y)), None);
            assert_eq!(bar.drag_width((work.x, 0)), Some(Command::Width(1)));
            assert_eq!(bar.drag_width((work.right(), 0)), Some(Command::Width(12)));
        }
    }
}

#[test]
fn text_readout_uses_physical_em_not_the_collapsed_toolbar_scale() {
    let work = Rect::new(0, 0, 240, 160);
    for (dpi, width, em) in [(96, 1, 17), (144, 3, 29), (192, 12, 86), (768, 12, 158)] {
        let bar = Toolbar::new(Monitor { work, dpi }, work, Tool::Text);
        assert_eq!(bar.display_size(Tool::Text, width), em);
        assert!(bar.hint(Tool::Text, Command::Width(width)).starts_with(&format!("字号 {em} px")));
        assert_eq!(bar.display_size(Tool::Pen, width), (em - 14) / 3);
    }
}

#[test]
fn selected_text_readout_uses_document_pixels_not_the_nearest_preset() {
    let work = Rect::new(0,0,240,160);
    let bar = Toolbar::new(Monitor { work,dpi:144 },work,Tool::Text);
    let preset = Style { color:COLORS[0], width:1 };
    let mut text = Appearance { tool:Tool::Text, preset, focused_text:Some(preset) };
    assert_eq!(bar.readout_size(&text),17);
    text.focused_text = None;
    assert_eq!(bar.readout_size(&text),20);
}

#[test]
fn output_labels_and_style_changes_preserve_main_targets() {
    let m = Monitor { work: Rect::new(0, 0, 1280, 800), dpi: 96 };
    // Enough room for the main controls below, but not an expanded palette.
    // The *first* click must choose the same side as the second.
    let selection = Rect::new(300, 400, 812, 300);
    let bar = Toolbar::new(m, selection, Tool::Select);
    assert_eq!((bar.panel.w, bar.panel.h), (790, 44));
    assert_eq!(bar.panel.bottom(), selection.y - 8);
    for (action, width) in [(Action::Ocr, 78), (Action::Copy, 84)] {
        let cmd = Command::Output(action);
        let r = key(&bar, cmd);
        assert_eq!(r.w, width);
        assert_eq!(bar.hit((r.right() - 1, r.y + 16)), Some(cmd));
    }
    for tool in [Tool::Arrow, Tool::Text, Tool::Mosaic, Tool::Eraser] {
        let b = Toolbar::new(m, selection, tool);
        for k in &bar.buttons {
            assert_eq!(key(&b, k.command), k.rect);
        }
        let p = b.properties.as_ref().unwrap();
        assert_eq!(p.panel.bottom(), b.panel.y);
        assert!(b.contains(center(p.title)) && b.contains(center(p.label)));
        assert_eq!(b.hit(center(p.title)), None);
        assert!(!b.contains((p.panel.right(), p.panel.y + 16)));
        assert!(!m.badge(selection, Some(b.bounds())).overlaps(b.bounds()));
    }
}

#[test]
fn compact_properties_stay_on_screen_and_never_steal_pointer_events() {
    for dpi in [96, 120, 144, 168, 192, 384] {
        for width in [240, 320, 410, 420, 550, 591, 789, 790, 1366, 2560] {
            let work = Rect::new(-width, -120, width, 768);
            let m = Monitor { work, dpi };
            let main = Toolbar::new(m, work, Tool::Select);
            for tool in [Tool::Pen, Tool::Mosaic] {
                let bar = Toolbar::new(m, work, tool);
                assert_eq!(bar.panel, main.panel);
                let p = bar.properties.as_ref().unwrap();
                assert!(work.fits(bar.bounds()) && bar.bounds().fits(p.panel));
                assert!(p.panel.fits(p.label) && p.panel.fits(p.title));
                assert!(!p.panel.overlaps(bar.panel) && !p.panel.overlaps(bar.tip));
                for b in &bar.buttons {
                    assert!(!b.rect.overlaps(p.label) && !b.rect.overlaps(p.title));
                    assert_eq!(bar.hit(center(b.rect)), Some(b.command));
                }
                let last = key(&bar, Command::Width(STEPS));
                assert!(last.right() + readout(bar.cell) <= p.panel.right());
            }
        }
    }
}

#[test]
fn tool_specific_readout_and_disabled_commands_match_the_current_document() {
    let work = Rect::new(0, 0, 1280, 720);
    let bar = Toolbar::new(Monitor { work, dpi: 144 }, work, Tool::Mosaic);
    assert!(bar.hint(Tool::Mosaic, Command::Width(4)).starts_with("粒度 16 px"));
    assert!(bar.hint(Tool::Eraser, Command::Width(1)).starts_with("半径 4 px"));
    assert!(bar.hint(Tool::Highlight, Command::Width(4)).starts_with("粗细 24 px"));
    let mut marks = Marks::default();
    assert!(!enabled(Command::Clear, &marks));
    assert!(!enabled(Command::Undo, &marks));
    marks.begin(Tool::Rectangle, Style { color: COLORS[0], width: 2 }, (2, 2));
    marks.update((20, 20), false);
    marks.finish();
    assert!(enabled(Command::Clear, &marks));
    marks.clear();
    assert!(enabled(Command::Undo, &marks) && !enabled(Command::Clear, &marks));
    marks.undo();
    assert!(enabled(Command::Redo, &marks) && enabled(Command::Clear, &marks));
}
