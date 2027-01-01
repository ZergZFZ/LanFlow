//! Short-lived side-by-side review. Only the current crop reaches GPUI, not the desktop.
use crate::{launcher::Launcher, panel::Palette, ui::{command, surfaces::{modal_scope, modal_surface}, CommandState, Tone}};
use flickd_preview::platform::capture::ocr::LineBounds;
use gpui::{prelude::*, *};
use gpui_component::{RopeExt, input::{self, Input, InputEvent, InputState}, tooltip::Tooltip};
use image::{RgbaImage, Frame, imageops};
use std::sync::Arc;

pub(super) struct Preview {
    image: Arc<RenderImage>,
    dimensions: (u32,u32),
    lines: Vec<Option<LineBounds>>,
    has_coordinates: bool,
    zoom: bool,
}

impl Preview {
    pub(super) fn new(mut pixels:RgbaImage, lines:Vec<Option<LineBounds>>) -> Self {
        let dimensions = pixels.dimensions();
        // Bound GPU atlas allocation even for a very wide multi-monitor crop.
        if dimensions.0.max(dimensions.1) > 4096 {
            let ratio = 4096. / dimensions.0.max(dimensions.1) as f32;
            let side = |n:u32| ((n as f32 * ratio).round() as u32).max(1);
            pixels = imageops::resize(&pixels,side(dimensions.0),side(dimensions.1),imageops::FilterType::Triangle);
        }
        for p in pixels.pixels_mut() { p.0.swap(0,2); } // RGBA → GPUI BGRA
        let image = Arc::new(RenderImage::new(vec![Frame::new(pixels)]));
        let has_coordinates = lines.iter().any(Option::is_some);
        Self { image, dimensions, lines, has_coordinates, zoom:false }
    }

    fn render(&self, line:Option<LineBounds>, c:Palette) -> impl IntoElement + use<> {
        let image = self.image.clone();
        let (w,h) = self.dimensions;
        let zoom = self.zoom;
        canvas(|_,_,_|(),move |bounds,_,win,_| {
            if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) { return; }
            let (frame, mark) = fit(bounds,(w,h),line,zoom);
            win.with_content_mask(Some(ContentMask{bounds}),|win| {
                if win.paint_image(frame,Default::default(),image,0,false).is_ok()
                    && let Some(mark) = mark {
                    // Contrast keyline for arbitrary underlying image colors.
                    win.paint_quad(outline(mark.dilate(px(3.)), c.sheet, BorderStyle::default()));
                    win.paint_quad(outline(mark.dilate(px(2.)), c.accent, BorderStyle::default()));
                }
            });
        }).size_full()
    }

    fn highlight(&self, row:usize, count:usize, mapped:bool) -> Option<LineBounds> {
        self.lines.get(row).copied().flatten().filter(|_| mapped && count==self.lines.len())
    }
}

/// Keep original row identities only through unambiguous local corrections.
/// Once lost, an equal count is not evidence that they have returned.
struct RowMapping {
    original: SharedString,
    previous: SharedString,
    reliable: bool,
}

impl RowMapping {
    fn new(text: SharedString) -> Self {
        Self { original: text.clone(), previous: text, reliable: true }
    }

    fn update(&mut self, text: SharedString) -> bool {
        let reliable = if text == self.original {
            true
        } else {
            self.reliable && local_correction(self.previous.as_str(), text.as_str(), self.original.as_str())
        };
        self.previous = text;
        std::mem::replace(&mut self.reliable, reliable) != reliable
    }
}

fn local_correction(before: &str, after: &str, original: &str) -> bool {
    let mut changed = None;
    let mut old_rows = before.split('\n');
    let mut new_rows = after.split('\n');
    for ix in 0.. {
        match (old_rows.next(), new_rows.next()) {
            (Some(old), Some(new)) if old == new => {}
            (Some(old), Some(new)) if changed.is_none() && !new.trim().is_empty() => {
                changed = Some((ix, old.trim(), new.trim()));
            }
            (None, None) => break,
            _ => return false,
        }
    }
    // A single edited row that is now a copy of another row is ambiguous too.
    changed.is_none_or(|(ix, old, new)| {
        if old == new { return true; }
        [before, original].into_iter().all(|text| !text.split('\n').enumerate()
            .any(|(other, line)| other != ix && line.trim() == new))
    })
}

fn fit(bounds:Bounds<Pixels>, (w,h):(u32,u32), line:Option<LineBounds>, zoom:bool) -> (Bounds<Pixels>,Option<Bounds<Pixels>>) {
    let (bw,bh)=(f32::from(bounds.size.width),f32::from(bounds.size.height));
    let (w,h)=(w as f32,h as f32);
    let scale=(bw/w).min(bh/h);
    let (scale,cx,cy) = if zoom && let Some(b)=line {
        let width=(b.right-b.left)*w;
        let height=(b.bottom-b.top)*h;
        ((bw/(width+24.)).min(bh/(height*3.+24.)).min(3.).max(scale), (b.left+b.right)*0.5,(b.top+b.bottom)*0.5)
    } else { (scale, 0.5,0.5) };
    let width=w*scale;
    let height=h*scale;
    let start=|side:f32,extent:f32,center:f32| if extent<=side { (side-extent)*0.5 } else { (side*0.5-extent*center).clamp(side-extent,0.) };
    let origin=bounds.origin+point(px(start(bw,width,cx)),px(start(bh,height,cy)));
    let frame=Bounds::new(origin,size(px(width),px(height)));
    let mark=line.map(|b|Bounds::from_corners(origin+point(px(b.left*width),px(b.top*height)),origin+point(px(b.right*width),px(b.bottom*height))));
    (frame,mark)
}

pub(crate) struct OcrReview {
    input:Entity<InputState>,
    preview:Preview,
    mapping:RowMapping,
    composing:bool,
    focus:FocusHandle,
    controls:[FocusHandle; 4],
    status:Option<SharedString>,
    error:Option<SharedString>,
    _cursor:Subscription,
    _edits:Subscription,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReviewStop { Zoom, Input, Reselect, Close, Copy }

fn review_stops(mapped: bool, in_settings: bool, busy: bool, empty: bool) -> impl DoubleEndedIterator<Item = ReviewStop> {
    use ReviewStop::*;
    [(Zoom, mapped && !busy), (Input, true), (Reselect, !in_settings && !busy),
        (Close, !busy), (Copy, !empty && !busy)].into_iter().filter_map(|(stop, enabled)| enabled.then_some(stop))
}

impl OcrReview {
    fn handle(&self, stop: ReviewStop, cx: &App) -> FocusHandle {
        match stop {
            ReviewStop::Input => self.input.read(cx).focus_handle(cx),
            ReviewStop::Zoom => self.controls[0].clone(),
            ReviewStop::Reselect => self.controls[1].clone(),
            ReviewStop::Close => self.controls[2].clone(),
            ReviewStop::Copy => self.controls[3].clone(),
        }
    }

    fn line(&self, state: &InputState) -> Option<LineBounds> {
        self.preview.highlight(state.text().offset_to_point(state.cursor()).row,
            state.text().lines_len(), self.mapping.reliable && !self.composing)
    }
}

// The review controls own a stable keyboard target. The child Button handles
// pointer input; the same command is dispatched from the wrapper for Enter/Space.
fn review_control(handle: &FocusHandle, enabled: bool, control: impl IntoElement, c: Palette) -> Div {
    div().flex_none().rounded_md().border_1().border_color(c.sheet)
        .when(enabled, |el| el.track_focus(handle).focus(move |style| style.border_color(c.accent)))
        .child(control)
}

impl OcrReview {
    pub(super) fn resume(&mut self,result:Result<Option<&'static str>, String>,win:&mut Window,cx:&mut Context<Launcher>){
        (self.status,self.error)=match result {
            Err(error) => (None, Some(error.into())),
            Ok(message) => (message.map(Into::into), None),
        };
        self.input.update(cx, |input,cx| input.focus(win,cx));
    }
}

impl Launcher {
    pub(crate) fn show_ocr(&mut self,text:String,win:&mut Window,cx:&mut Context<Self>){
        // Exercise the same image and focus path during isolated UI smoke tests.
        let pixels=RgbaImage::from_pixel(200,100,image::Rgba([255;4]));
        let synthetic_edit = self.smoke && text == "FlickD\nOCR";
        let mut coordinates = LineBounds::default();
        coordinates.right = 0.5;
        coordinates.bottom = 0.4;
        let lines = if synthetic_edit { vec![Some(coordinates); 2] } else { vec![] };
        self.open_review(text,Preview::new(pixels,lines),win,cx);
        if synthetic_edit {
            // GPUI activates newly registered subscriptions in the deferred
            // effect queue. Vary the real field only after that activation.
            cx.defer_in(win, move |app,win,cx| {
                let input = app.ocr_result.as_ref().expect("synthetic OCR review").input.clone();
                input.update(cx, |state,cx| state.set_value("OCR\nFlickD",win,cx));
                cx.defer_in(win, move |app,win,cx| {
                    let review = app.ocr_result.as_ref().expect("synthetic review after reorder");
                    assert!(!review.mapping.reliable);
                    input.update(cx, |state,cx| state.set_value("FlickD\nOCR",win,cx));
                    cx.defer_in(win, |app,_,_| {
                        let review = app.ocr_result.as_ref().expect("synthetic review after restore");
                        assert!(review.mapping.reliable);
                        eprintln!("OCR mapping smoke ok: same-count reorder pauses; restoring original resumes");
                    });
                });
            });
        }
    }

    pub(super) fn open_review(&mut self,text:String,preview:Preview,win:&mut Window,cx:&mut Context<Self>){
        let text: SharedString = text.into();
        let input=cx.new(|cx|InputState::new(win,cx).multi_line(true).rows(8).default_value(text.clone()));
        input.update(cx, |input,cx|input.focus(win,cx));
        let mut previous=(0, input.read(cx).text().lines_len(),false);
        let cursor=cx.observe_in(&input,win,move |app,field,win,cx| {
            let Some(review) = app.ocr_result.as_mut().filter(|r| r.input.entity_id() == field.entity_id()) else { return; };
            // InputState's marked_text_range is a read-only lookup; update
            // supplies its required context but neither the lookup nor GPUI's
            // entity lease emits a notification for the input.
            let composing = field.update(cx, |state,cx| state.marked_text_range(win,cx).is_some());
            let state=field.read(cx);
            let current=(state.text().offset_to_point(state.cursor()).row,state.text().lines_len(),state.text().len()==0);
            let composition_changed = std::mem::replace(&mut review.composing, composing) != composing;
            if current!=previous || composition_changed { previous=current;cx.notify(); }
        });
        let edits=cx.subscribe(&input, |app,field,event:&InputEvent,cx| {
            if !matches!(event, InputEvent::Change) { return; }
            let Some(review) = app.ocr_result.as_mut().filter(|r| r.input.entity_id() == field.entity_id()) else { return; };
            if review.mapping.update(field.read(cx).value()) { cx.notify(); }
        });
        self.ocr_result=Some(OcrReview{input,preview,mapping:RowMapping::new(text),composing:false,
            focus:cx.focus_handle(),controls:std::array::from_fn(|_| cx.focus_handle()),
            status:None,error:None,_cursor:cursor,_edits:edits});
    }

    pub(super) fn release_ocr(&mut self,win:&mut Window){
        if let Some(review)=self.ocr_result.take() {
            let _=win.drop_image(review.preview.image);
        }
    }

    pub(crate) fn ocr_composing(&self,win:&mut Window,cx:&mut Context<Self>)->bool{
        self.ocr_result.as_ref().is_some_and(|r|r.input.update(cx,|input,cx|input.marked_text_range(win,cx).is_some()))
    }

    pub fn close_ocr(&mut self,win:&mut Window,cx:&mut Context<Self>){
        if self.capture_busy { return; }
        self.release_ocr(win);
        self.focus_after_review(win,cx);
        cx.notify();
    }

    fn copy_ocr(&mut self,win:&mut Window,cx:&mut Context<Self>){
        if self.capture_busy || self.ocr_composing(win,cx) {return;}
        let Some(review)=self.ocr_result.as_mut() else {return;};
        let text=review.input.read(cx).value();
        if text.is_empty() {return;}
        if let Err(error) = super::copy_window_text(text.as_str(), win, cx, self.smoke) {
            // Stay on the same input/control and retain the original undo and selection.
            review.status = None;
            review.error = Some(format!("未复制文字：{error}").into());
            cx.notify();
            return;
        }
        if self.settings.is_none() { self.message="识别文字已复制".into(); }
        self.close_ocr(win,cx);
    }

    fn review_tab(&self,back:bool,win:&mut Window,cx:&mut Context<Self>){
        let Some(r)=self.ocr_result.as_ref() else {return;};
        if self.ocr_composing(win,cx){return;}
        let state = r.input.read(cx);
        let handles = review_stops(r.line(state).is_some(), self.settings.is_some(), self.capture_busy, state.text().len()==0)
            .map(|stop| r.handle(stop,cx)).collect::<Vec<_>>();
        let index = handles.iter().position(|handle| handle.is_focused(win));
        let len = handles.len(); // the input is always present
        let next = index.map_or(if back { len - 1 } else { 0 },
            |i| (i + if back { len - 1 } else { 1 }) % len);
        handles[next].focus(win);
    }

    fn activate_review_control(&mut self, win: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(review) = &self.ocr_result else { return false; };
        let state = review.input.read(cx);
        let stop = review_stops(review.line(state).is_some(), self.settings.is_some(), self.capture_busy, state.text().len()==0)
            .find(|stop| *stop != ReviewStop::Input && review.handle(*stop,cx).is_focused(win));
        let Some(stop) = stop else { return false; };
        match stop {
            ReviewStop::Zoom => self.toggle_review_zoom(cx),
            ReviewStop::Reselect => self.reselect_ocr(win,cx),
            ReviewStop::Close => self.close_ocr(win,cx),
            ReviewStop::Copy => self.copy_ocr(win,cx),
            ReviewStop::Input => unreachable!(),
        }
        true
    }

    fn reselect_ocr(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.ocr_composing(win,cx) { self.capture_region(super::Origin::Panel,win,cx); }
    }

    fn toggle_review_zoom(&mut self, cx: &mut Context<Self>) {
        if let Some(r)=self.ocr_result.as_mut() { r.preview.zoom=!r.preview.zoom; cx.notify(); }
    }

    /// Drive only app-local key events against a window-scoped fake writer.
    pub(crate) fn smoke_ocr_controls(view: &WeakEntity<Self>, cx: &mut AsyncWindowContext) {
        use std::{cell::Cell, rc::Rc};
        cx.update(|win,cx| {
            let app = view.upgrade().expect("smoke launcher");
            let (handle, text, zoom, settings) = {
                let app=app.read(cx);
                assert!(app.smoke);
                let review=app.ocr_result.as_ref().expect("smoke draft");
                let state=review.input.read(cx);
                (review.input.clone(), state.value(), review.line(state).is_some(), app.settings.is_some())
            };
            let input=handle.read(cx).focus_handle(cx);
            input.focus(win);
            assert_eq!(super::copy_window_text(text.as_str(), win, cx, true),
                Err("未设置隔离剪贴板后端。".into()));
            let calls=Rc::new(Cell::new(0));
            let check_calls=calls.clone();
            let expected=text.clone();
            super::FakeClipboard::scoped(win,cx,move |written| {
                assert_eq!(written,expected.as_str());
                check_calls.set(check_calls.get()+1);
                Err(format!("测试：{}", "剪贴板正忙，请重试。".repeat(64)))
            }, |win,cx| {
                let check_draft=|win:&Window,cx:&App,stop:ReviewStop| {
                    let review=app.read(cx).ocr_result.as_ref().expect("copy failure keeps the draft");
                    assert_eq!(review.input.entity_id(),handle.entity_id());
                    assert_eq!(review.input.read(cx).value(),text);
                    assert!(review.handle(stop,cx).is_focused(win),"expected focus on {stop:?}");
                };
                let key=|name:&str,win:&mut Window,cx:&mut App| {
                    win.draw(cx).clear();
                    win.dispatch_keystroke(Keystroke::parse(name).unwrap(),cx);
                };
                key("secondary-enter",win,cx);
                assert_eq!(calls.get(),1);
                check_draft(win,cx,ReviewStop::Input);
                assert!(app.read(cx).ocr_result.as_ref().unwrap().error.as_ref().unwrap().starts_with("未复制文字："));

                if zoom {
                    key("shift-tab",win,cx);
                    check_draft(win,cx,ReviewStop::Zoom);
                }
                key("shift-tab",win,cx);
                check_draft(win,cx,ReviewStop::Copy);
                key("enter",win,cx);
                assert_eq!(calls.get(),2);
                check_draft(win,cx,ReviewStop::Copy);

                key("tab",win,cx);
                if zoom {
                    check_draft(win,cx,ReviewStop::Zoom);
                    key("tab",win,cx);
                }
                check_draft(win,cx,ReviewStop::Input);
                key("tab",win,cx);
                if !settings {
                    check_draft(win,cx,ReviewStop::Reselect);
                    key("tab",win,cx);
                }
                check_draft(win,cx,ReviewStop::Close);
                key("tab",win,cx);
                check_draft(win,cx,ReviewStop::Copy);
                // Leave this fixture open for the caller's existing Esc test.
                app.update(cx,|app,cx| {
                    let review=app.ocr_result.as_mut().unwrap();
                    review.error=None;
                    review.input.update(cx,|state,cx|state.focus(win,cx));
                    cx.notify();
                });
                eprintln!("OCR controls smoke ok: clipboard failure and focus loop (settings={settings}, zoom={zoom})");
            });
        }).expect("smoke OCR controls window");
    }

    pub fn ocr_overlay(&self,cx:&mut Context<Self>)->AnyElement {
        let Some(review)=self.ocr_result.as_ref() else {return div().into_any_element();};
        let c=Palette::themed(self.dark,self.prefs.accent);
        let state=review.input.read(cx);
        let row=state.text().offset_to_point(state.cursor()).row;
        let count=state.text().lines_len();
        let empty=state.text().len()==0;
        let column=||div().flex_1().min_w_0().h_full().flex().flex_col().gap_2();
        let header=||div().flex_none().h_8().flex().items_center().justify_between().text_base().font_weight(FontWeight::SEMIBOLD);
        let note=||div().text_xs().font_weight(FontWeight::NORMAL).text_color(c.soft);
        let mut body=div().flex_1().min_h_0().flex().gap_4();
        {
            let p=&review.preview;
            let (w,h)=p.dimensions;
            let line=review.line(state);
            let mapped=line.is_some();
            let enabled=mapped && !self.capture_busy;
            let zoom=command("ocr-zoom",if p.zoom&&mapped {"适应窗口"}else{"聚焦当前行"},Tone::Ghost,c,cx)
                .inactive(!enabled).on_click(cx.listener(|app,_,_,cx|app.toggle_review_zoom(cx)));
            let status=if mapped {format!("第 {} / {count} 行",row+1)}
                else if !review.mapping.reliable && p.has_coordinates {"行定位已暂停 · 恢复原文可继续".into()}
                else {format!("{count} 行 · 无对应坐标")};
            body=body.child(column().child(header().child("原图").child(note().child(format!("{w} × {h} px"))))
                .child(div().flex_1().min_h_0().p_2().bg(c.base).rounded_md().child(p.render(line,c)))
                .child(header().gap_1().child(note().id("ocr-line-status").min_w_0().truncate().child(status.clone())
                        .tooltip(move |win,cx|Tooltip::new(SharedString::from(status.clone())).build(win,cx)))
                    .child(review_control(&review.controls[0],enabled,zoom,c))));
        }
        body=body.child(column().child(header().child("识别结果").child(note().child("可编辑")))
            .child(div().flex_1().min_h_0().child(Input::new(&review.input).h(relative(1.)).bg(c.field)))
            .child(header().child(note().child("Ctrl+Enter 复制文字"))));
        let controls=div().flex_none().flex().items_center().justify_end().gap_2().border_t_1().border_color(c.line).pt_3()
            .child(note().flex_1().min_w_0().child(review.status.clone()
                .unwrap_or_else(|| "仅在本机识别，不保存历史。".into())))
            .when(self.settings.is_none(), |bar| bar.child(review_control(&review.controls[1],!self.capture_busy,
                command("ocr-reselect","重新框选…",Tone::Ghost,c,cx).inactive(self.capture_busy)
                    .tooltip("按 O 识别；只有识别成功才替换当前草稿")
                    .on_click(cx.listener(|app,_,win,cx|app.reselect_ocr(win,cx))),c)))
            .child(review_control(&review.controls[2],!self.capture_busy,
                command("ocr-close","关闭",Tone::Outline,c,cx).inactive(self.capture_busy)
                    .on_click(cx.listener(|app,_,win,cx|app.close_ocr(win,cx))),c))
            .child(review_control(&review.controls[3],!empty && !self.capture_busy,
                command("ocr-copy","复制文字",if empty { Tone::Outline } else { Tone::Primary },c,cx)
                    .inactive(empty || self.capture_busy).on_click(cx.listener(|app,_,win,cx|app.copy_ocr(win,cx))),c));
        modal_scope().id("ocr-review").p_4()
            .flex().items_center().justify_center().track_focus(&review.focus).tab_group().key_context("Input")
            .capture_action(cx.listener(|app,action:&input::Enter,win,cx|{
                if action.secondary {cx.stop_propagation();app.copy_ocr(win,cx);}
                else if app.activate_review_control(win,cx) {cx.stop_propagation();}
            }))
            .on_key_down(cx.listener(|app,event:&KeyDownEvent,win,cx| {
                if event.keystroke.key == "space" && !event.keystroke.modifiers.modified()
                    && !event.is_held && app.activate_review_control(win,cx) { cx.stop_propagation(); }
            }))
            .capture_action(cx.listener(|app,_:&input::IndentInline,win,cx|{cx.stop_propagation();app.review_tab(false,win,cx);}))
            .capture_action(cx.listener(|app,_:&input::OutdentInline,win,cx|{cx.stop_propagation();app.review_tab(true,win,cx);}))
            .child(modal_surface(c).size_full().max_w(rems(64.)).max_h(rems(36.)).p_4().gap_3().flex().flex_col()
                .child(div().flex_none().text_lg().font_weight(FontWeight::SEMIBOLD).child("本地识字校对"))
                .child(body)
                .when_some(review.error.clone(),|s,msg|s.child(div().id("ocr-error").flex_none().min_w_0()
                    .max_h_12().overflow_y_scroll().text_sm().text_color(c.danger).whitespace_normal()
                    .child(msg.clone()).tooltip(move |win,cx|Tooltip::new(msg.clone()).build(win,cx))))
                .child(controls)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{fit, LineBounds, Preview, RgbaImage, RowMapping, ReviewStop, review_stops};
    use gpui::{point, px, size, Bounds};

    #[test]
    fn review_focus_order_omits_disabled_and_absent_controls() {
        use ReviewStop::*;
        assert_eq!(review_stops(true,false,false,false).collect::<Vec<_>>(),[Zoom,Input,Reselect,Close,Copy]);
        assert_eq!(review_stops(false,true,false,false).rev().collect::<Vec<_>>(),[Copy,Close,Input]);
        assert_eq!(review_stops(false,false,false,true).collect::<Vec<_>>(),[Input,Reselect,Close]);
        assert_eq!(review_stops(true,false,true,false).collect::<Vec<_>>(),[Input]);
    }

    fn last_line() -> LineBounds {
        let mut b = LineBounds::default();
        b.left = 0.75;
        b.top = 0.75;
        b.right = 1.;
        b.bottom = 1.;
        b
    }

    #[test]
    fn preview_swaps_channels_and_suspends_links_when_row_count_changes() {
        let image=RgbaImage::from_pixel(1,1,image::Rgba([11,22,33,255]));
        let p=Preview::new(image,vec![None,Some(last_line())]);
        assert_eq!(p.image.as_bytes(0).unwrap(),&[33,22,11,255]);
        assert_eq!(p.highlight(1,2,true),Some(last_line()));
        assert_eq!(p.highlight(1,3,true),None);
        assert_eq!(p.highlight(0,2,true),None);
        assert_eq!(p.highlight(1,2,false),None);
    }

    #[test]
    fn repeated_in_place_word_corrections_keep_row_coordinates() {
        let mut map = RowMapping::new("截图 helo\n校对结果".into());
        assert!(!map.update("截图 hello\n校对结果".into()));
        assert!(!map.update("截图 hello\n校对完成".into()));
        assert!(map.reliable);
    }

    #[test]
    fn equal_count_reorder_and_intermediate_line_changes_stay_unmapped_until_original() {
        let original = "第一行\n第二行\n第三行";
        let mut map = RowMapping::new(original.into());
        assert!(map.update("第二行\n第一行\n第三行".into()));
        assert!(!map.reliable);
        assert!(!map.update("第一行\n第二行\n改第三行".into()));
        assert!(map.update(original.into()) && map.reliable);
        assert!(map.update("第一行\n第三行".into()) && !map.reliable);
        assert!(!map.update("第一行\n第三行\n新行".into()) && !map.reliable);
        assert!(map.update(original.into()) && map.reliable);
    }

    #[test]
    fn an_edited_row_that_duplicates_another_row_pauses_mapping() {
        let mut map = RowMapping::new("first\nsecond".into());
        assert!(!map.update("first\nsecond corrected".into()));
        assert!(map.update("second corrected\nsecond corrected".into()));
        assert!(!map.reliable);
    }

    #[test]
    fn zoom_without_a_trusted_line_fits_the_full_image() {
        let bounds=Bounds::new(point(px(20.),px(30.)),size(px(400.),px(300.)));
        assert_eq!(fit(bounds,(800,400),None,true),fit(bounds,(800,400),None,false));
    }

    #[test]
    fn line_follows_letterboxing_and_zoom_at_crop_edge() {
        let bounds=Bounds::new(point(px(20.),px(30.)),size(px(400.),px(300.)));
        let (frame,mark)=fit(bounds,(800,400),Some(last_line()),false);
        assert_eq!(frame,Bounds::new(point(px(20.),px(80.)),size(px(400.),px(200.))));
        let mark=mark.unwrap();
        assert_eq!(mark.origin,point(px(320.),px(230.)));
        let (_,enlarged)=fit(bounds,(800,400),Some(last_line()),true);
        let enlarged=enlarged.unwrap();
        assert!(enlarged.size.width>mark.size.width);
        assert_eq!(enlarged.intersect(&bounds),enlarged);
    }
}
