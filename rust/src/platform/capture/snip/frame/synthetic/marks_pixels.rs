use super::*;
use image::imageops::{FilterType, crop_imm, replace, resize};

const RED: u32 = toolbar::COLORS[0];
const DARK: u32 = 0x302823;
const CIRCLE: Rect = Rect { x: 126, y: 127, w: 61, h: 61 };
const ELLIPSE: Rect = Rect { x: 206, y: 142, w: 83, h: 47 };
const NUMBER: Rect = Rect { x: 303, y: 134, w: 37, h: 37 };
const ONE: Point = (321, 152);
const PANEL: Rect = Rect { x: 116, y: 114, w: 236, h: 86 };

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

fn pixel(image: &RgbaImage, p: Point) -> [u8; 4] {
    image.get_pixel(p.0 as u32, p.1 as u32).0
}

fn inset(image: &RgbaImage, r: Rect) -> RgbaImage {
    crop_imm(image, r.x as u32, r.y as u32, r.w as u32, r.h as u32).to_image()
}

fn rgba(c: u32) -> [u8; 4] {
    [c as u8, (c >> 8) as u8, (c >> 16) as u8, 255]
}

fn mixed(p: [u8; 4], a: [u8; 4], b: [u8; 4]) -> bool {
    p != a && p != b && (0..4).all(|i| (a[i].min(b[i])..=a[i].max(b[i])).contains(&p[i]))
}

fn assert_ring(image: &RgbaImage, r: Rect, bg: [u8; 4]) {
    let red = rgba(RED);
    let center = r.x + r.w / 2;
    assert_eq!(pixel(image, (center, r.y + r.h / 2)), bg, "filled ring: {r:?}");
    assert_eq!(pixel(image, (r.x - 2, r.y - 2)), bg, "outside ring: {r:?}");
    let (mut outer, mut inner) = (0, 0);
    for y in r.y + r.h / 5..r.bottom() - r.h / 5 {
        // Scan the left flank. Solid ink separates the outer transition from
        // the inner one, without baking the rasterizer's sampling grid into the test.
        let row = r.x - 3..center;
        let Some(first) = row.clone().find(|&x| pixel(image, (x, y)) == red) else { continue };
        let last = row.clone().rfind(|&x| pixel(image, (x, y)) == red).unwrap();
        outer += (row.start..first).any(|x| mixed(pixel(image, (x, y)), red, bg)) as usize;
        inner += (last + 1..row.end).any(|x| mixed(pixel(image, (x, y)), red, bg)) as usize;
    }
    assert!(outer >= 8 && inner >= 8, "missing outer/inner blends at {r:?}: {outer}/{inner}");
}

fn assert_number(image: &RgbaImage, bg: [u8; 4]) {
    let red = rgba(RED);
    let white = rgba(WHITE);
    assert_eq!(pixel(image, (ONE.0 + 10, ONE.1)), red);
    assert_eq!(pixel(image, (NUMBER.x, NUMBER.y)), bg);
    let soft_rim: Vec<_> = (NUMBER.y + 7..NUMBER.bottom() - 7)
        .flat_map(|y| (NUMBER.x - 1..NUMBER.right() + 1).map(move |x| (x, y)))
        .filter(|&(x, _)| (x - ONE.0).abs() >= 12)
        .map(|p| pixel(image, p))
        .filter(|&p| mixed(p, red, bg))
        .collect();
    let shades = soft_rim.iter().collect::<std::collections::BTreeSet<_>>().len();
    assert!(soft_rim.len() >= 12 && shades >= 4,
        "disc has no substantial transition into {bg:?}: {} samples, {shades} shades", soft_rim.len());
    // Only sample inside the disc; on the light panel white outside the disc
    // is the backdrop, not a glyph. No golden glyph tied to local font hinting.
    let center = inset(image, Rect::new(ONE.0 - 8, ONE.1 - 12, 17, 25));
    let mut bounds: Option<(u32, u32, u32, u32)> = None;
    let mut white_core = 0;
    for (x, y, p) in center.enumerate_pixels() {
        assert!(p.0 == red || p.0 == white || mixed(p.0, red, white));
        if p.0 != red {
            white_core += (p.0 == white) as usize;
            let (l, t, r, b) = bounds.unwrap_or((x, y, x, y));
            bounds = Some((l.min(x), t.min(y), r.max(x), b.max(y)));
        }
    }
    let (l, t, r, b) = bounds.expect("missing #1 glyph");
    assert!(white_core >= 5 && b - t >= 8 && b - t > r - l, "unexpected #1 glyph at {l},{t}–{r},{b}");
}

#[test]
fn red_annotations_keep_smooth_edges_through_preview_and_crop() {
    let output = std::env::var_os("FLICKD_R8_MARKS_PREVIEW");
    let mut samples = Vec::new();
    for bg in [WHITE, DARK] {
        let mut o = scene(bg);
        let target = dib();
        drag(&mut o, (160, 120), (160, 120));
        let selection = o.selection.ready().unwrap();
        key(&mut o, VK_SPACE);
        key(&mut o, VK_E);
        key(&mut o, VK_OEM_4);
        assert_eq!(o.physical_style().width, 2);
        assert_eq!(o.physical_style().color, RED);

        let start = |r: Rect| (r.x, r.y);
        let end = |r: Rect| (r.right() - 1, r.bottom() - 1);
        event(&mut o, |o| o.pointer(WM_LBUTTONDOWN, start(CIRCLE), false));
        event(&mut o, |o| o.pointer(WM_MOUSEMOVE, end(CIRCLE), false));
        assert!(o.marks.drawing());
        let live = render(&mut o, &target);
        assert_ring(&live, CIRCLE, rgba(bg));
        event(&mut o, |o| o.pointer(WM_LBUTTONUP, end(CIRCLE), false));
        assert_same(&live, &render(&mut o, &target));

        key(&mut o, VK_OEM_6);
        assert_eq!(o.physical_style().width, 3);
        drag(&mut o, start(ELLIPSE), end(ELLIPSE));
        key(&mut o, VK_N);
        drag(&mut o, ONE, ONE);
        let preview = render(&mut o, &target);
        assert_ring(&preview, ELLIPSE, rgba(bg));
        assert_number(&preview, rgba(bg));

        // Replay over damaged slivers through both curves and the glyph, then
        // repaint everything. The untouched frozen backdrop must be restored first.
        for r in [Rect::new(130, 135, 26, 20), Rect::new(210, 147, 24, 22),
                  Rect::new(312, 139, 24, 22), o.monitor.work] {
            o.damage.add(r);
            assert_same(&preview, &render(&mut o, &target));
        }

        // Export independently from a pristine DIB; the border, badge and toolbar
        // are not part of the capture. Compare every interior pixel, not just ink.
        let shot = scene(bg).frame.crop(selection, Action::Copy, &o.marks).unwrap();
        let interior = selection.expanded(-1);
        let local = Rect::new(1, 1, interior.w, interior.h);
        assert_same(&inset(&preview, interior), &inset(&shot.image, local));
        if output.is_some() {
            samples.push(inset(&shot.image, Rect::new(PANEL.x - selection.x,
                PANEL.y - selection.y, PANEL.w, PANEL.h)));
        }

        // Nudge the viewport across the circle and the #1 disc/glyph. Marks
        // stay in screen coordinates; only their visible region changes.
        for _ in 0..8 {
            event(&mut o, |o| o.key(VK_RIGHT, false, true, false));
        }
        for _ in 0..9 {
            event(&mut o, |o| o.key(VK_DOWN, false, true, false));
        }
        let clipped = render(&mut o, &target);
        let area = o.selection.ready().unwrap();
        assert_eq!(area.x, (selection.x + 80).min(W - selection.w));
        assert_eq!(area.y, selection.y + 90);
        let x = area.x - 4;
        assert!(CIRCLE.x < x && x < CIRCLE.right());
        let mut ys = CIRCLE.y - 2..CIRCLE.bottom() + 2;
        assert!(ys.clone().any(|y| pixel(&preview, (x, y)) != rgba(bg)));
        let shade = pixel(&clipped, (10, CIRCLE.y));
        assert!(ys.all(|y| pixel(&clipped, (x, y)) == shade), "ink escaped the selection");
        let outside_disc = (ONE.0, area.y - 4);
        assert_ne!(pixel(&preview, outside_disc), rgba(bg));
        assert_eq!(pixel(&clipped, outside_disc), shade, "number escaped the selection");
        let keep = area.intersect(selection).unwrap().expanded(-1);
        assert_same(&inset(&preview, keep), &inset(&clipped, keep));

        key(&mut o, VK_F3);
        let (r, action) = o.confirmed.unwrap();
        assert_eq!((r, action), (area, Action::Pin));
        let shot = o.frame.crop(r, action, &o.marks).unwrap();
        assert_same(&inset(&clipped, r.expanded(-1)),
            &inset(&shot.image, Rect::new(1, 1, r.w - 2, r.h - 2)));
    }
    if let Some(path) = output {
        preview_png(std::path::Path::new(&path), &samples);
    }
}

// Only the previous GDI calls, on a synthetic memory DIB. This is not a run
// of a historical EXE and is never used as the expected result of a test.
fn legacy_sample(bg: u32) -> RgbaImage {
    let (surface, bits) = dib();
    let dc = surface.dc;
    fill(dc, PANEL, bg);
    unsafe {
        SelectObject(dc, GetStockObject(HOLLOW_BRUSH));
        for (r, width) in [(CIRCLE, 2), (ELLIPSE, 3)] {
            let brush = LOGBRUSH { lbStyle: BS_SOLID, lbColor: RED, lbHatch: 0 };
            let flags = (PS_GEOMETRIC | PS_SOLID | PS_ENDCAP_ROUND | PS_JOIN_ROUND) as u32;
            let pen = ExtCreatePen(flags, width, &brush, 0, ptr::null());
            assert!(!pen.is_null());
            let old = SelectObject(dc, pen);
            assert_ne!(Ellipse(dc, r.x, r.y, r.right(), r.bottom()), 0);
            SelectObject(dc, old);
            DeleteObject(pen);
        }
        SelectObject(dc, GetStockObject(NULL_PEN));
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SetDCBrushColor(dc, RED);
        assert_ne!(Ellipse(dc, NUMBER.x, NUMBER.y, NUMBER.right(), NUMBER.bottom()), 0);
        let font = CreateFontW(-(NUMBER.h / 2), 0, 0, 0, FW_BOLD as i32, 0, 0, 0,
            DEFAULT_CHARSET as u32, 0, 0, ANTIALIASED_QUALITY as u32, 0, w!("Microsoft YaHei UI"));
        assert!(!font.is_null());
        let old = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, WHITE);
        DrawTextW(dc, w!("1"), 1, &mut NUMBER.native(), DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
        SelectObject(dc, old);
        DeleteObject(font);
        assert_ne!(GdiFlush(), 0);
        crop_bgrx(slice::from_raw_parts(bits, LEN), Rect::new(0, 0, W, H), PANEL, Action::Copy).unwrap().image
    }
}

// No file is opened by default. Only an explicit absolute path is accepted;
// create_new refuses an existing file rather than replacing it.
fn preview_png(path: &std::path::Path, samples: &[RgbaImage]) {
    assert!(path.is_absolute() && path.extension().and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png")),
        "FLICKD_R8_MARKS_PREVIEW must be an absolute .png path");
    let (surface, bits) = dib();
    let sheet = Rect::new(0, 0, 646, 500);
    fill(surface.dc, sheet, 0xf6f2ee);
    unsafe {
        let dc = surface.dc;
        let font = CreateFontW(-14, 0, 0, 0, FW_NORMAL as i32, 0, 0, 0,
            DEFAULT_CHARSET as u32, 0, 0, ANTIALIASED_QUALITY as u32, 0, w!("Microsoft YaHei UI"));
        assert!(!font.is_null());
        let old = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x372b27);
        for (x, y, caption) in [(16, 4, "原绘法 · GDI（非旧版 EXE）"),
                                (338, 4, "R8 · 实际成图（2 px / 3 px / #1）"),
                                (16, 110, "白底局部 · 最近邻 3 倍"),
                                (338, 110, "白底局部 · 最近邻 3 倍"),
                                (16, 345, "深底局部 · 最近邻 3 倍"),
                                (338, 345, "深底局部 · 最近邻 3 倍")] {
            let caption: Vec<u16> = caption.encode_utf16().collect();
            TextOutW(dc, x, y, caption.as_ptr(), caption.len() as i32);
        }
        SelectObject(dc, old);
        DeleteObject(font);
        assert_ne!(GdiFlush(), 0);
    }
    let mut image = crop_bgrx(unsafe { slice::from_raw_parts(bits, LEN) },
        Rect::new(0, 0, W, H), sheet, Action::Copy).unwrap().image;
    for ((bg, sample), y) in [WHITE, DARK].into_iter().zip(samples).zip([24, 259]) {
        let legacy = legacy_sample(bg);
        for (sample, x) in [(&legacy, 16), (sample, 338)] {
            replace(&mut image, sample, x, y);
            for (r, dx) in [(Rect::new(9, 12, 24, 28), 0), (Rect::new(90, 28, 24, 28), 80),
                            (Rect::new(184, 17, 43, 43), 160)] {
                let zoom = resize(&inset(sample, r), (r.w * 3) as u32, (r.h * 3) as u32, FilterType::Nearest);
                replace(&mut image, &zoom, x + dx, y + 104);
            }
        }
    }
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    image.write_to(&mut file, image::ImageFormat::Png).unwrap();
}
