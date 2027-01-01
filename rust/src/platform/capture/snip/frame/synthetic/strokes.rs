//! Real input, repaint, and export against memory DIBs only.
use super::*;
use image::imageops::{FilterType, crop_imm, replace, resize};

const RED: u32 = toolbar::COLORS[0];
const DARK: u32 = 0x302823;
const PANEL: Rect = Rect { x: 120, y: 112, w: 279, h: 166 };

fn fill(dc: HDC, r: Rect, color: u32) {
    unsafe {
        SetDCBrushColor(dc, color);
        assert_ne!(FillRect(dc, &r.native(), GetStockObject(DC_BRUSH)), 0);
    }
}

fn scene(bg: u32) -> Overlay {
    let (surface, bits) = dib();
    fill(surface.dc, Rect::new(0, 0, W, H), bg);
    overlay_from_original(surface, bits)
}

fn mouse(o: &mut Overlay, msg: u32, p: Point, shift: bool) {
    event(o, |o| o.pointer(msg, p, shift));
}

fn start(o: &mut Overlay) -> Rect {
    drag(o, (160, 120), (160, 120));
    key(o, VK_SPACE);
    o.selection.ready().unwrap()
}

fn pen(o: &mut Overlay, pts: &[Point]) {
    mouse(o, WM_LBUTTONDOWN, pts[0], false);
    for &p in &pts[1..] {
        mouse(o, WM_MOUSEMOVE, p, false);
    }
    mouse(o, WM_LBUTTONUP, *pts.last().unwrap(), false);
}

fn presentation(image: &RgbaImage, r: Rect) -> RgbaImage {
    crop_imm(image, r.x as u32, r.y as u32, r.w as u32, r.h as u32).to_image()
}

fn to_local(r: Rect, origin: Rect) -> Rect {
    Rect::new(r.x - origin.x, r.y - origin.y, r.w, r.h)
}

fn rgba(c: u32) -> [u8; 4] {
    [c as u8, (c >> 8) as u8, (c >> 16) as u8, 255]
}

fn assert_blended(image: &RgbaImage, r: Rect, bg: u32, name: &str, min: usize) {
    let (bg, red) = (rgba(bg), rgba(RED));
    let mut intermediate = 0;
    let mut shades = std::collections::BTreeSet::new();
    for p in presentation(image, r).pixels().map(|p| p.0) {
        assert_eq!(p[3], 255, "{name}: exported alpha");
        for c in 0..3 {
            // Allow a one-level round-trip difference for Windows' premultiplied
            // blend, without permitting black/white halos on the other color.
            let lo = bg[c].min(red[c]).saturating_sub(1);
            let hi = bg[c].max(red[c]).saturating_add(1);
            assert!((lo..=hi).contains(&p[c]), "{name}: {p:?} outside {bg:?}..{red:?}");
        }
        if p != bg && p != red {
            intermediate += 1;
            shades.insert(p);
        }
    }
    assert!(intermediate >= min && shades.len() >= 2,
        "{name} has {intermediate} intermediate pixels / {} shades", shades.len());
}

fn ink_at(image: &RgbaImage, p: Point, bg: u32) -> bool {
    image.get_pixel(p.0 as u32, p.1 as u32).0 != rgba(bg)
}

fn near_ink(image: &RgbaImage, (x, y): Point, bg: u32) -> bool {
    (y - 1..=y + 1).any(|v| (x - 1..=x + 1).any(|u| ink_at(image, (u, v), bg)))
}

#[test]
fn red_strokes_keep_smooth_edges_through_preview_and_crop() {
    let output = std::env::var_os("FLICKD_R9_MARKS_PREVIEW");
    let mut samples = Vec::new();
    let curve = [(144, 239), (161, 265), (183, 245), (203, 266), (225, 243), (258, 262)];
    for bg in [WHITE, DARK] {
        let mut o = scene(bg);
        let target = dib();
        let selection = start(&mut o);
        key(&mut o, VK_L);
        key(&mut o, VK_OEM_4);
        key(&mut o, VK_OEM_4);
        for (width, a, b) in [(1, (140, 133), (227, 161)), (2, (148, 164), (197, 215)),
                              (3, (219, 216), (248, 147))] {
            assert_eq!(o.physical_style().width, width);
            drag(&mut o, a, b);
            if width < 3 { key(&mut o, VK_OEM_6); }
        }
        drag(&mut o, (146, 225), (244, 225));

        key(&mut o, VK_A);
        key(&mut o, VK_OEM_4);
        drag(&mut o, (280, 148), (290, 148)); // cap depth exceeds gesture length
        drag(&mut o, (305, 148), (306, 148)); // rounded cap can collapse to a short line
        key(&mut o, VK_OEM_6);
        drag(&mut o, (308, 179), (372, 199));

        key(&mut o, VK_P);
        pen(&mut o, &curve);
        drag(&mut o, (288, 251), (288, 251));
        key(&mut o, VK_OEM_4);
        key(&mut o, VK_OEM_4);
        drag(&mut o, (274, 264), (274, 264));

        key(&mut o, VK_N);
        key(&mut o, VK_OEM_6);
        mouse(&mut o, WM_LBUTTONDOWN, (330, 229), false);
        mouse(&mut o, WM_MOUSEMOVE, (384, 263), false);
        let active = render(&mut o, &target);
        mouse(&mut o, WM_LBUTTONUP, (384, 263), false);
        let preview = render(&mut o, &target);
        assert_same(&active, &preview);

        for (name, r, min) in [
            ("1 px shallow line", Rect::new(140, 129, 90, 34), 35),
            ("2 px diagonal", Rect::new(146, 162, 55, 57), 22),
            ("3 px steep line", Rect::new(215, 174, 35, 47), 20),
            ("short arrow", Rect::new(276, 141, 18, 15), 4),
            ("arrowhead and join", Rect::new(350, 184, 26, 23), 14),
            ("curved pen stroke", Rect::new(141, 232, 120, 40), 45),
            ("3 px dot", Rect::new(283, 246, 11, 11), 2),
            ("number leader", Rect::new(351, 241, 36, 30), 16),
        ] {
            assert_blended(&preview, r, bg, name, min);
        }
        assert_eq!(preview.get_pixel(274, 264).0, rgba(RED), "1 px pen dot");
        for x in 153..238 {
            assert_eq!(preview.get_pixel(x, 225).0, rgba(RED), "3 px axial core x={x}");
        }
        // Check every column through the short cap and the long arrow's join,
        // not just for ink somewhere in the bounding rectangle. That rejects a
        // transparent crack or a short head that disappears into its shaft.
        for x in 280..290 {
            assert!((147..=149).any(|y| ink_at(&preview, (x, y), bg)), "short arrow gap at x={x}");
        }
        assert!((278..287).any(|x| ink_at(&preview, (x, 144), bg)), "short head lost a wing");
        assert!(near_ink(&preview, (305, 148), bg), "the shortest arrow disappeared");
        for x in 349..372 {
            let center = 179 + (x - 308) * 20 / 64;
            assert!((center - 1..=center + 2).any(|y| ink_at(&preview, (x, y), bg)),
                "long arrow join gap at x={x}");
        }
        for r in [Rect::new(173, 144, 30, 28), Rect::new(351, 189, 17, 11),
                  Rect::new(161, 244, 40, 14), Rect::new(367, 247, 13, 17), o.monitor.work] {
            o.damage.add(r);
            assert_same(&preview, &render(&mut o, &target));
        }

        key(&mut o, VK_F3);
        let (r, action) = o.confirmed.unwrap();
        assert_eq!((r, action), (selection, Action::Pin));
        let shot = o.frame.crop(r, action, &o.marks).unwrap();
        let inner = r.expanded(-1);
        assert_same(&presentation(&preview, inner), &presentation(&shot.image, to_local(inner, r)));
        if output.is_some() {
            samples.push(presentation(&shot.image, to_local(PANEL, r)));
        }
    }
    if let Some(path) = output {
        write_preview(std::path::Path::new(&path), &samples);
    }
}

#[test]
fn shift_without_pointer_motion_updates_preview_and_only_mouse_up_commits() {
    for tool in [VK_L, VK_A, VK_P, VK_R, VK_E] {
        assert_shift_annotation(tool);
    }
}

fn assert_shift_annotation(tool: u16) -> [RgbaImage; 2] {
    let bg = DARK;
    let mut o = scene(bg);
    let target = dib();
    // Shallow viewport: the desired 45°/square endpoint would overshoot
    // the top, so it needs to shorten equally on both axes instead.
    drag(&mut o, (100, 100), (200, 140));
    key(&mut o, VK_SPACE);
    let selection = o.selection.ready().unwrap();
    assert_eq!(selection, Rect::new(100, 100, 101, 41));
    key(&mut o, tool);
    let a = (106, 137);
    let b = (186, 100);
    mouse(&mut o, WM_LBUTTONDOWN, a, false);
    if tool == VK_P {
        mouse(&mut o, WM_MOUSEMOVE, (139, 134), false);
    }
    mouse(&mut o, WM_MOUSEMOVE, b, false);
    let free = render(&mut o, &target);
    assert!(o.marks.drawing() && !o.marks.can_undo());

    let forbidden = Rect::new(156, 103, 42, 30);
    assert!(presentation(&free, forbidden).pixels().any(|p| p.0 != rgba(bg)), "tool {tool}");
    event(&mut o, |o| o.shift_changed(true));
    let snapped = render(&mut o, &target);
    assert!(o.marks.drawing() && !o.marks.can_undo());
    assert!(presentation(&snapped, forbidden).pixels().all(|p| p.0 == rgba(bg)),
        "tool {tool}: snapped preview overshot the top instead of shortening");
    if matches!(tool, VK_L | VK_A | VK_P) {
        assert!(near_ink(&snapped, (129, 114), bg), "tool {tool}: lost 45° stroke");
        assert!(!near_ink(&snapped, (129, 126), bg), "tool {tool}: old unsnapped pixels");
    }

    event(&mut o, |o| o.shift_changed(false));
    assert!(o.marks.drawing() && !o.marks.can_undo());
    assert_same(&free, &render(&mut o, &target));
    event(&mut o, |o| o.shift_changed(true));
    assert_same(&snapped, &render(&mut o, &target));
    mouse(&mut o, WM_LBUTTONUP, b, true);
    assert!(!o.marks.drawing() && o.marks.can_undo());
    assert_same(&snapped, &render(&mut o, &target));
    event(&mut o, |o| o.shift_changed(false));
    assert_same(&snapped, &render(&mut o, &target));

    key(&mut o, VK_F3);
    let (r, action) = o.confirmed.unwrap();
    let shot = o.frame.crop(r, action, &o.marks).unwrap();
    let inner = r.expanded(-1);
    assert_same(&presentation(&snapped, inner), &presentation(&shot.image, to_local(inner, r)));
    [presentation(&free, inner), presentation(&snapped, inner)]
}

#[test]
fn shift_without_pointer_motion_preserves_ratio_when_selection_shrinks() {
    let mut o = scene(WHITE);
    drag(&mut o, (200, 170), (280, 210));
    key(&mut o, VK_SPACE);
    let original = Rect::new(200, 170, 81, 41);
    assert_eq!(o.selection.ready(), Some(original));
    mouse(&mut o, WM_LBUTTONDOWN, (280, 210), false);
    mouse(&mut o, WM_MOUSEMOVE, (260, 210), false);
    let free = Rect::new(200, 170, 61, 41);
    assert_eq!(o.region(), Some(free));
    assert!(o.selection.ready().is_none());

    event(&mut o, |o| o.shift_changed(true));
    let narrowed = o.region().unwrap();
    assert_eq!(narrowed, Rect::new(200, 170, 61, 31));
    assert!(o.selection.ready().is_none());
    event(&mut o, |o| o.shift_changed(false));
    assert_eq!(o.region(), Some(free));
    assert!(o.selection.ready().is_none());
    event(&mut o, |o| o.shift_changed(true));
    mouse(&mut o, WM_LBUTTONUP, (260, 210), true);
    assert_eq!(o.selection.ready(), Some(narrowed));
    event(&mut o, |o| o.shift_changed(false));
    assert_eq!(o.selection.ready(), Some(narrowed));
    key(&mut o, VK_F3);
    let (r, action) = o.confirmed.unwrap();
    let shot = o.frame.crop(r, action, &o.marks).unwrap();
    assert_eq!(shot.image.dimensions(), (narrowed.w as u32, narrowed.h as u32));
}

fn write_preview(path: &std::path::Path, samples: &[RgbaImage]) {
    assert!(path.is_absolute() && path.extension().and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png")),
        "FLICKD_R9_MARKS_PREVIEW must be an absolute .png path");
    let (surface, bits) = dib();
    let sheet = Rect::new(0, 0, 642, 499);
    fill(surface.dc, sheet, 0xf6f2ee);
    unsafe {
        let dc = surface.dc;
        let font = CreateFontW(-15, 0, 0, 0, FW_NORMAL as i32, 0, 0, 0,
            DEFAULT_CHARSET as u32, 0, 0, ANTIALIASED_QUALITY as u32, 0, w!("Microsoft YaHei UI"));
        assert!(!font.is_null());
        let old = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x372b27);
        for (x, y, title) in [(16, 5, "R9 实际成图 · 白底 · 原尺寸"),
            (330, 5, "R9 实际成图 · 深底 · 原尺寸"), (16, 200, "3 倍最近邻 · 细线"),
            (160, 200, "短箭头 / 箭头接缝"), (330, 200, "3 倍最近邻 · 细线"),
            (474, 200, "短箭头 / 箭头接缝"), (16, 331, "画笔弯折"), (160, 331, "序号引线"),
            (330, 331, "画笔弯折"), (474, 331, "序号引线"),
            (16, 472, "光标不动 · 无 Shift（2 倍）"), (330, 472, "按住 Shift · 45° 内收（2 倍）")] {
            let title: Vec<_> = title.encode_utf16().collect();
            TextOutW(dc, x, y, title.as_ptr(), title.len() as i32);
        }
        SelectObject(dc, old);
        DeleteObject(font);
        assert_ne!(GdiFlush(), 0);
    }
    let title_and_board = crop_bgrx(unsafe { slice::from_raw_parts(bits, LEN) },
        Rect::new(0, 0, W, H), sheet, Action::Copy).unwrap().image;
    let mut image = RgbaImage::from_pixel(sheet.w as u32, 585, image::Rgba(rgba(0xf6f2ee)));
    replace(&mut image, &title_and_board, 0, 0);
    for (sample, x) in samples.iter().zip([16, 330]) {
        replace(&mut image, sample, x, 27);
        for (r, dx, dy) in [(Rect::new(142, 132, 43, 33), 0, 222),
            (Rect::new(276, 139, 20, 21), 144, 222), (Rect::new(345, 184, 30, 25), 214, 222),
            (Rect::new(150, 238, 42, 32), 0, 353), (Rect::new(345, 236, 43, 37), 144, 353)] {
            let cutoff = presentation(sample, to_local(r, PANEL));
            let zoom = resize(&cutoff, (r.w * 3) as u32, (r.h * 3) as u32, FilterType::Nearest);
            replace(&mut image, &zoom, x + dx, dy);
        }
    }
    for (sample, x) in assert_shift_annotation(VK_L).iter().zip([16, 330]) {
        let zoom = resize(sample, sample.width() * 2, sample.height() * 2, FilterType::Nearest);
        replace(&mut image, &zoom, x, 496);
    }
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    image.write_to(&mut file, image::ImageFormat::Png).unwrap();
}
