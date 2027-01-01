//! In-memory DIBs only. Exercise the real event, damage, drawing and export
//! paths without opening a window, reading the screen or writing the clipboard.
use super::*;
use super::super::{Command, Monitor, Targets, Entry, text, toolbar};
use windows_sys::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};

mod marks_pixels;
mod right_click;
mod strokes;

const W: i32 = 960;
const H: i32 = 500;
const LEN: usize = (W * H * 4) as usize;

fn dib() -> (Surface, *mut u8) {
    let mut info: BITMAPINFO = unsafe { zeroed() };
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = W;
    info.bmiHeader.biHeight = -H;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mut pixels = ptr::null_mut();
    let bitmap = unsafe {
        CreateDIBSection(ptr::null_mut(), &info, DIB_RGB_COLORS, &mut pixels, ptr::null_mut(), 0)
    };
    let surface = Surface::new(ptr::null_mut(), bitmap).unwrap();
    assert!(!pixels.is_null());
    (surface, pixels.cast())
}

fn overlay() -> Overlay {
    let work = Rect::new(0,0,W,H);
    let window = Rect::new(78,58,804,300);
    let (original,bits) = dib();
    let dc = original.dc;
    let fill = |r:Rect, c| unsafe {
        SetDCBrushColor(dc,c);
        FillRect(dc,&r.native(),GetStockObject(DC_BRUSH));
    };
    fill(work,0xf9f4ef);
    fill(window,0xffffff);
    fill(Rect::new(78,58,804,4),0x9b9160);
    unsafe {
        SetBkMode(dc,TRANSPARENT as i32);
        SetTextColor(dc,0x48382a);
        let font = CreateFontW(-20,0,0,0,500,0,0,0,DEFAULT_CHARSET as u32,0,0,0,0,w!("Microsoft YaHei UI"));
        let old = SelectObject(dc,font);
        for (y,text) in [(86,"FlickD    /    本周概览"),(153,"周一"),(210,"周二"),(267,"周三"),(313,"示例编号   FD-1024-8601")] {
            let text:Vec<u16> = text.encode_utf16().collect();
            TextOutW(dc,124,y,text.as_ptr(),text.len() as i32);
        }
        SelectObject(dc,old);
        DeleteObject(font);
    }
    for (y,w) in [(153,242),(210,388),(267,325)] {
        fill(Rect::new(208,y,605,25),0xf8f6f3);
        fill(Rect::new(208,y,w,25),if y==210 {0xaeab39} else {0xddd29c});
    }
    overlay_from_original(original,bits)
}

fn overlay_from_original(original: Surface, bits: *mut u8) -> Overlay {
    let desktop = Rect::new(-W,-120,W,H);
    let work = Rect::new(0,0,W,H);
    let window = Rect::new(78,58,804,300);
    let (shaded,_) = dib();
    unsafe {
        PatBlt(shaded.dc,0,0,W,H,BLACKNESS);
        let blend = BLENDFUNCTION { BlendOp:0,BlendFlags:0,SourceConstantAlpha:140,AlphaFormat:0 };
        assert_ne!(AlphaBlend(shaded.dc,0,0,W,H,original.dc,0,0,W,H,blend),0);
        assert_ne!(GdiFlush(),0);
    }
    let frame = Frame { desktop,original,shaded,back:dib().0,bits,len:LEN,
        font:ptr::null_mut(),lens_font:ptr::null_mut(),font_dpi:0 };
    let monitor = Monitor { work,dpi:96 };
    Overlay::new(frame,monitor,(160,120),Targets::synthetic(desktop,window,&[(work,monitor)]))
}

fn event(o:&mut Overlay, apply:impl FnOnce(&mut Overlay)) {
    let before = o.visual();
    apply(o);
    o.changed(before);
}

fn drag(o:&mut Overlay, a:Point, b:Point) {
    event(o, |o| o.pointer(WM_LBUTTONDOWN,a,false));
    event(o, |o| o.pointer(WM_MOUSEMOVE,b,false));
    event(o, |o| o.pointer(WM_LBUTTONUP,b,false));
}

fn key(o:&mut Overlay, key:u16) { event(o,|o| o.key(key,false,false,false)); }

fn render(o:&mut Overlay, target:&(Surface,*mut u8)) -> RgbaImage {
    let dc = target.0.dc;
    let area = o.monitor.work;
    unsafe {
        let clip = CreateRectRgn(0,0,0,0);
        for r in o.invalidations().into_iter().flatten() {
            let piece = CreateRectRgn(r.x,r.y,r.right(),r.bottom());
            CombineRgn(clip,clip,piece,RGN_OR);
            DeleteObject(piece);
        }
        SelectClipRgn(dc,clip);
        DeleteObject(clip);
        assert!(o.paint(dc,area.native()));
        SelectClipRgn(dc,ptr::null_mut());
        assert_ne!(GdiFlush(),0);
        crop_bgrx(slice::from_raw_parts(target.1,LEN),area,area,Action::Copy).unwrap().image
    }
}

fn assert_same(a:&RgbaImage,b:&RgbaImage) {
    assert_eq!(a.dimensions(),b.dimensions());
    if let Some((x,y,p)) = a.enumerate_pixels().find(|&(x,y,p)| p!=b.get_pixel(x,y)) {
        panic!("stale pixel at {x},{y}: {p:?} vs {:?}",b.get_pixel(x,y));
    }
}

fn button(o:&Overlay,command:Command) -> Point {
    let bar = o.bar.as_ref().unwrap();
    let r = bar.bounds();
    (r.y..r.bottom()).flat_map(|y| (r.x..r.right()).map(move |x| (x,y)))
        .find(|&p| bar.hit(p)==Some(command)).unwrap()
}

#[test]
fn keyboard_nudge_crosses_displays_without_rescaling_existing_marks() {
    let mut o = overlay(); // Virtual desktop has a negative native origin.
    assert_eq!((o.frame.desktop.x,o.frame.desktop.y),(-W,-120));
    let left = Monitor { work: Rect::new(0,0,610,470), dpi:96 };
    let right = Monitor { work: Rect::new(610,40,350,440), dpi:144 };
    o.targets = Targets::synthetic(o.frame.desktop, o.snap.unwrap(), &[
        (Rect::new(0,0,610,H),left), (Rect::new(610,10,350,H-10),right),
    ]);
    o.monitor = left;
    o.selection.rect = Some(Rect::new(556,80,100,220));
    o.snap = None;
    o.at = (560,140); // Keep the pointer on the first screen throughout the nudge.
    o.rebuild_bar();
    assert!(left.work.fits(o.bar.as_ref().unwrap().bounds()));
    key(&mut o,VK_T);
    key(&mut o,VK_OEM_4);
    key(&mut o,VK_OEM_4);
    let anchor = (621,125);
    event(&mut o,|o| o.pointer(WM_LBUTTONDOWN,anchor,false));
    assert_eq!(o.text_at.take(),Some(anchor));
    o.finish_text(true,anchor,o.physical_style(),"AB".into());
    let id = o.selected_text.unwrap();
    let original = o.focused_text().unwrap();
    let common = Rect::new(620,123,35,30);
    let pixels = overlay().frame.crop(common,Action::Copy,&o.marks).unwrap().image;
    let unmarked = overlay();
    assert!(pixels != unmarked.frame.crop(common,Action::Copy,&unmarked.marks).unwrap().image);
    assert_eq!(original.1.width,1);
    let shift_right = |o:&mut Overlay| event(o,|o| o.key(VK_RIGHT,false,true,false));
    event(&mut o,|o| o.pointer(WM_MOUSEMOVE,(560,140),false));

    key(&mut o,VK_RIGHT);
    assert_eq!(o.selection.ready().unwrap().x,557);
    assert_eq!(o.monitor.work,left.work);
    shift_right(&mut o);
    assert_eq!(o.selection.ready().unwrap().x,567);
    assert_eq!((o.monitor.work,o.monitor.dpi),(right.work,144));
    assert!(right.work.fits(o.bar.as_ref().unwrap().bounds()));
    assert!(left.work.contains(o.at));
    key(&mut o,VK_LEFT);
    assert_eq!(o.monitor.work,right.work);
    for _ in 0..5 { shift_right(&mut o); }
    assert_eq!(o.selection.ready(),Some(Rect::new(616,80,100,220)));
    assert_eq!(o.physical_style().width,2); // A new mark now uses 150%.
    assert_eq!(o.marks.text_info(id),Some(original));
    let after = overlay().frame.crop(common,Action::Copy,&o.marks).unwrap();
    assert_same(&pixels,&after.image);

    key(&mut o,VK_V);
    event(&mut o,|o| o.pointer(WM_LBUTTONDOWN,anchor,false));
    assert_eq!(o.selected_text,Some(id));
    let displayed = |o:&Overlay| o.bar.as_ref().unwrap().readout_size(&toolbar::Appearance {
        tool: o.tool, preset: o.style, focused_text: o.focused_text().map(|(_, style)| style),
    });
    assert_eq!(displayed(&o),17);
    let color = button(&o,Command::Color(toolbar::COLORS[3]));
    drag(&mut o,color,color);
    assert_eq!(displayed(&o),17);
    let width = button(&o,Command::Width(3));
    event(&mut o,|o| o.pointer(WM_LBUTTONDOWN,width,false));
    assert_eq!(displayed(&o),29);
    key(&mut o,VK_ESCAPE);
    assert_eq!(displayed(&o),17);
}

#[test]
fn text_is_reselectable_and_scrubbing_commits_once() {
    let mut o = overlay();
    let target = dib();
    drag(&mut o,(160,120),(160,120));
    key(&mut o,VK_T);
    let anchor = (632,200);
    event(&mut o,|o| o.pointer(WM_LBUTTONDOWN,anchor,false));
    assert_eq!(o.text_at.take(),Some(anchor));
    o.finish_text(true,anchor,o.physical_style(),"待复核".into());
    let id = o.selected_text.unwrap();
    let color = button(&o,Command::Color(toolbar::COLORS[3]));
    drag(&mut o,color,color);
    assert_eq!(o.focused_text().unwrap().1.color,toolbar::COLORS[3]);
    let first = button(&o,Command::Width(1));
    let last = button(&o,Command::Width(7));
    render(&mut o,&target);
    event(&mut o,|o|o.pointer(WM_LBUTTONDOWN,first,false));
    event(&mut o,|o|o.pointer(WM_MOUSEMOVE,(last.0,last.1+50),false));
    assert_eq!(o.focused_text().unwrap().1.width,7);
    event(&mut o,|o|o.pointer(WM_LBUTTONUP,last,false));
    let partial = render(&mut o,&target);
    o.damage.add(o.monitor.work);
    assert_same(&partial,&render(&mut o,&target));
    if let Some(path) = std::env::var_os("FLICKD_TEXT_PREVIEW") { partial.save(path).unwrap(); }
    event(&mut o,|o| o.key(VK_Z,true,false,false));
    let style = o.marks.text_info(id).unwrap().1;
    assert_eq!((style.width,style.color),(3,toolbar::COLORS[3]));
    key(&mut o,VK_V);
    drag(&mut o,anchor,anchor);
    assert_eq!(o.selected_text,Some(id));
    event(&mut o,|o|o.pointer(WM_LBUTTONDBLCLK,anchor,false));
    assert!(o.typing && o.confirmed.is_none());
    o.finish_text(false,anchor,style,"中止编辑".into());
    assert_eq!(o.marks.text_value(id).unwrap(),"待复核");
    o.finish_text(true,anchor,style,"已复核".into());
    assert_eq!(o.marks.text_value(id).unwrap(),"已复核");
    key(&mut o,VK_DELETE);
    assert!(o.marks.text_info(id).is_none());
}

#[test]
fn pressed_palette_and_dragging_thumb_restore_cleanly_on_cancel() {
    use image::GenericImageView;
    let mut o = overlay();
    let target = dib();
    drag(&mut o, (160,120), (160,120));
    key(&mut o, VK_A);
    let original = o.style;
    let swatch = button(&o, Command::Color(toolbar::COLORS[2]));
    let width = button(&o, Command::Width(10));
    event(&mut o, |o| o.pointer(WM_MOUSEMOVE, swatch, false));
    let hover = render(&mut o, &target);
    event(&mut o, |o| o.pointer(WM_LBUTTONDOWN, swatch, false));
    let pressed = render(&mut o, &target);
    assert_ne!(hover.view(swatch.0 as u32, swatch.1 as u32, 28, 32).to_image(),
        pressed.view(swatch.0 as u32, swatch.1 as u32, 28, 32).to_image());
    event(&mut o, |o| o.pointer(WM_LBUTTONUP, width, false));
    assert_eq!(o.style.color, original.color);
    let before = render(&mut o, &target);
    event(&mut o, |o| o.pointer(WM_LBUTTONDOWN, width, false));
    assert_eq!(o.style.width, 10);
    let dragging = render(&mut o, &target);
    if let Some(path) = std::env::var_os("FLICKD_SLIDER_PREVIEW") { dragging.save(path).unwrap(); }
    key(&mut o, VK_ESCAPE);
    assert_eq!(o.style.width, original.width);
    assert_same(&before, &render(&mut o, &target));
    assert_ne!(before, dragging);
}

#[test]
fn native_edit_prints_over_frozen_pixels_not_an_opaque_white_box() {
    use windows_sys::{Win32::Foundation::HWND,core::w};
    unsafe extern "system" fn parent(hwnd:HWND,msg:u32,wp:usize,lp:isize) -> isize {
        if msg == WM_CTLCOLOREDIT { return text::brush(wp as HDC); }
        unsafe { DefWindowProcW(hwnd,msg,wp,lp) }
    }
    let mut o = overlay();
    let target = dib();
    drag(&mut o,(160,120),(160,120));
    key(&mut o,VK_T);
    let at = (325,204);
    event(&mut o,|o|o.pointer(WM_LBUTTONDOWN,at,false));
    let r = o.editor_rect.unwrap();
    let bg = render(&mut o,&target);
    let source = o.preview_dc();
    let style = o.physical_style();
    let value = "进度确认";
    // This parent is NEVER shown and never takes focus. Print only our own
    // native child into a memory DIB; no desktop, clipboard or keyboard I/O.
    unsafe {
        let class = WNDCLASSW { lpfnWndProc:Some(parent),lpszClassName:w!("FlickD.Test.Edit"),
            hInstance:windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(ptr::null()),..zeroed() };
        assert_ne!(RegisterClassW(&class),0);
        let hwnd = CreateWindowExW(0,class.lpszClassName,ptr::null(),WS_POPUP,0,0,W,H,
            ptr::null_mut(),ptr::null_mut(),class.hInstance,ptr::null());
        assert!(!hwnd.is_null());
        let entry = Entry::open(hwnd,at,r,style,96,source,value).unwrap();
        let dc = target.0.dc;
        let saved = SaveDC(dc);
        SetViewportOrgEx(dc,at.0,at.1,ptr::null_mut());
        IntersectClipRect(dc,0,0,r.w-16,r.h-16);
        SendMessageW(entry.hwnd(),WM_PRINTCLIENT,dc as usize,(PRF_CLIENT | PRF_ERASEBKGND) as isize);
        RestoreDC(dc,saved);
        let (_,_,actual) = entry.take();
        DestroyWindow(hwnd);
        UnregisterClassW(class.lpszClassName,class.hInstance);
        assert_eq!(actual,value);
        assert_ne!(GdiFlush(),0);
        let image = crop_bgrx(slice::from_raw_parts(target.1,LEN),o.monitor.work,o.monitor.work,Action::Copy).unwrap().image;
        if let Some(path) = std::env::var_os("FLICKD_EDIT_PREVIEW") { image.save(path).unwrap(); }
        assert_ne!(bg.get_pixel(500,218).0,[255,255,255,255]);
        assert_eq!(bg.get_pixel(500,218),image.get_pixel(500,218));
        assert!((325..415).any(|x|(204..230).any(|y|image.get_pixel(x,y)!=bg.get_pixel(x,y))));
    }
}

#[test]
fn overlay_and_export_match_without_controls() {
    let mut o = overlay();
    let target = dib();
    assert_eq!(o.frame.color_at((275,222)),0xaeab39);
    let initial = render(&mut o,&target);
    if let Some(path) = std::env::var_os("FLICKD_SELECTION_PREVIEW") { initial.save(path).unwrap(); }
    let window = o.snap.unwrap();
    event(&mut o,|o| o.pointer(WM_LBUTTONDOWN,(160,120),false));
    assert_eq!(o.region(),Some(window));
    event(&mut o,|o| o.pointer(WM_LBUTTONUP,(161,119),false));
    assert_eq!(o.selection.ready(),Some(window));
    let clean = render(&mut o,&target);
    assert!(initial != clean);
    key(&mut o,VK_R);
    drag(&mut o,(193,199),(610,247));
    key(&mut o,VK_H);
    key(&mut o,VK_2);
    drag(&mut o,(120,104),(303,104));
    key(&mut o,VK_M);
    drag(&mut o,(218,310),(372,343));
    key(&mut o,VK_N);
    key(&mut o,VK_1);
    drag(&mut o,(656,168),(614,201));
    key(&mut o,VK_T);
    let style = o.physical_style();
    let _ = o.marks.text((686,151),style,"重点检查".into());
    o.refresh_selection();
    key(&mut o,VK_A);
    let bar = o.bar.as_ref().unwrap();
    let r = bar.bounds();
    let arrow = (r.y..r.bottom()).flat_map(|y| (r.x..r.right()).map(move |x| (x,y)))
        .find(|&p| bar.hit(p)==Some(Command::Tool(Tool::Arrow))).unwrap();
    event(&mut o,|o| o.pointer(WM_MOUSEMOVE,arrow,false));
    let preview = render(&mut o,&target);
    assert_ne!(preview.get_pixel(150,104),clean.get_pixel(150,104));
    assert_eq!(preview.get_pixel(208,199).0,[255,82,73,255]);
    assert!((240..350).any(|x| preview.get_pixel(x,325)!=clean.get_pixel(x,325)));
    if let Some(path) = std::env::var_os("FLICKD_SYNTHETIC_PREVIEW") { preview.save(path).unwrap(); }
    event(&mut o,|o| o.key(VK_Z,true,false,false));
    let undone = render(&mut o,&target);
    assert!((685..790).any(|x| (151..181).any(|y| preview.get_pixel(x,y)!=undone.get_pixel(x,y))));
    event(&mut o,|o| o.key(VK_Y,true,false,false));
    assert_same(&preview,&render(&mut o,&target));
    key(&mut o,VK_F3);
    let (r,action) = o.confirmed.unwrap();
    let shot = o.frame.crop(r,action,&o.marks).unwrap();
    assert_eq!((shot.x,shot.y,shot.action),(-882,-62,Action::Pin));
    assert_eq!(shot.image.get_pixel(0,0).0,[96,145,155,255]);
    assert_same(&image::imageops::crop_imm(&preview,79,59,802,298).to_image(),
        &image::imageops::crop_imm(&shot.image,1,1,802,298).to_image());
}

#[test]
fn loupe_center_matches_the_sample_at_fractional_and_integer_scales() {
    let mut o = overlay();
    let target = dib();
    for dpi in [96, 120, 144, 168, 192, 240, 288, 384] {
        o.monitor.dpi = dpi;
        event(&mut o, |o| o.pointer(WM_MOUSEMOVE, (275,222), false));
        o.damage.add(o.monitor.work);
        let preview = render(&mut o, &target);
        let r = lens::bounds(o.monitor, o.at);
        let center = (r.x + r.w / 2, r.y + (r.h - o.monitor.px(44) + o.monitor.px(4)) / 2);
        assert_eq!(preview.get_pixel(center.0 as u32, center.1 as u32).0, [57,171,174,255]);
    }
}

#[test]
fn save_button_and_ctrl_s_produce_the_same_unobstructed_crop() {
    for shortcut in [true, false] {
        let mut o = overlay();
        drag(&mut o, (160,120), (160,120));
        if shortcut {
            event(&mut o, |o| o.key(VK_S, true, false, false));
        } else {
            let save = button(&o, Command::Output(Action::Save));
            drag(&mut o, save, save);
        }
        let (rect, action) = o.confirmed.unwrap();
        assert_eq!(action, Action::Save);
        let image = o.frame.crop(rect, action, &o.marks).unwrap().image;
        assert_eq!(image.dimensions(), (804,300));
        assert_eq!(image.get_pixel(275-78,222-58).0, [57,171,174,255]);
    }
}

#[test]
fn shortcuts_distinguish_color_text_and_image_without_touching_clipboard() {
    let mut o = overlay();
    event(&mut o,|o| o.pointer(WM_MOUSEMOVE,(275,222),false));
    key(&mut o,VK_C);
    assert_eq!(o.color.take().as_deref(),Some("#39ABAE"));
    key(&mut o,VK_TAB);
    assert_eq!(o.snap,Some(o.monitor.work));
    drag(&mut o,(100,100),(402,300));
    assert!(o.bar.is_some());
    key(&mut o,VK_SPACE);
    assert!(o.bar.is_none());
    key(&mut o,VK_SPACE);
    assert!(o.bar.is_some());
    event(&mut o,|o| o.key(VK_C,false,true,false));
    assert_eq!(o.confirmed,Some((Rect::new(100,100,303,201),Action::CopyText)));
    assert!(o.color.is_none());
}

#[test]
fn partial_updates_match_full_repaint_across_mosaic_and_loupe() {
    let mut o = overlay();
    let target = dib();
    drag(&mut o,(90,66),(850,350));
    key(&mut o,VK_M);
    drag(&mut o,(215,310),(375,342));
    key(&mut o,VK_V);
    render(&mut o,&target);
    for (msg,p) in [(WM_LBUTTONDOWN,(90,200)),(WM_MOUSEMOVE,(246,230)),
        (WM_MOUSEMOVE,(271,230)),(WM_LBUTTONUP,(271,230)),(WM_MOUSEMOVE,(551,200)),
        (WM_LBUTTONDOWN,(551,200)),(WM_MOUSEMOVE,(554,197)),(WM_LBUTTONUP,(554,197))] {
        event(&mut o,|o| o.pointer(msg,p,false));
        let partial = render(&mut o,&target);
        o.damage.add(o.monitor.work);
        assert_same(&partial,&render(&mut o,&target));
    }
}
