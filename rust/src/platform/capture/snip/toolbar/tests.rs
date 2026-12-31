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
        assert_eq!(basic.panel.h, m.px(40));
        assert_eq!(expanded.panel.h, m.px(72));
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
                assert!(bar.panel.fits(r));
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
        assert_eq!(bar.display_size(Tool::Pen, width), width);
    }
}
