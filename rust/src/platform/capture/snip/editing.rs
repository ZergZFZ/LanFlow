//! Text selection and live width scrubbing. Object indices live only until
//! the next structural edit; a scrub produces a single undoable change.
use super::*;

impl Overlay {
    pub(super) fn focused_text(&self) -> Option<(Rect,Style)> {
        self.marks.text_info(self.selected_text?)
    }

    fn invalidate_text(&mut self) {
        if let Some((r,_)) = self.focused_text() {
            self.damage.add(r.expanded(self.monitor.px(7)));
        }
    }

    pub(super) fn focus_text(&mut self, id:Option<usize>) {
        if id == self.selected_text { return; }
        self.invalidate_text();
        self.selected_text = id;
        if let Some((_,style)) = self.focused_text() {
            self.tool = Tool::Text;
            self.style.color = style.color;
            self.style.width = (1..=12).min_by_key(|&n| (self.monitor.px(n)-style.width).abs()).unwrap();
            self.invalidate_text();
            self.rebuild_bar();
        }
        if let Some(bar) = &self.bar { self.damage.add(bar.bounds()); }
    }

    pub(super) fn begin_text(&mut self, at:Point) {
        let Some(selection) = self.selection.ready() else { return; };
        let (anchor,style,size) = if let Some((r,style)) = self.focused_text() {
            ((r.x,r.y),style,Some((r.w,r.h)))
        } else { (at,self.physical_style(),None) };
        self.invalidate_text();
        let r = text::bounds(anchor,selection,style,self.monitor.dpi,size);
        self.editor_rect = Some(r);
        self.damage.add(r.expanded(2));
        self.text_at = Some(anchor);
        self.typing = true;
        self.rebuild_bar();
    }

    pub(super) fn finish_text(&mut self, commit:bool, at:Point, style:Style, value:String) {
        self.typing = false;
        self.editor_rect = None;
        if commit {
            if let Some(id) = self.selected_text {
                let empty = value.trim().is_empty();
                self.marks.edit_text(id,style,Some(if empty { String::new() } else { value }));
                if empty { self.selected_text = None; }
            } else if !value.trim().is_empty() {
                let id = self.marks.text(at,style,value);
                self.focus_text(id);
            }
        }
        self.rebuild_bar();
        self.refresh_selection();
    }

    pub(super) fn restyle_text(&mut self, color_only:bool) {
        if let Some(id) = self.selected_text && let Some((_,old)) = self.focused_text() {
            let mut style = self.physical_style();
            // Recolouring must not change size on another monitor.
            if color_only { style.width = old.width; }
            self.invalidate_text();
            self.marks.edit_text(id,style,None);
            self.invalidate_text();
        }
    }

    pub(super) fn start_width(&mut self, at:Point) {
        self.width_start = Some((self.style,self.focused_text().map(|(_,style)|style)));
        self.preview_width(at);
    }

    pub(super) fn preview_width(&mut self, at:Point) {
        let Some(bar) = &self.bar else { return; };
        let Some(Command::Width(width)) = bar.drag_width(at) else { return; };
        self.hover = Some(Command::Width(width));
        if self.style.width == width { return; }
        self.style.width = width;
        self.damage.add(bar.bounds());
        if let Some(id) = self.selected_text {
            self.invalidate_text();
            self.marks.preview_style(id,self.physical_style());
            self.invalidate_text();
        }
    }

    pub(super) fn end_width(&mut self, commit:bool) {
        let Some((before,original)) = self.width_start.take() else { return; };
        self.pressed = None;
        self.invalidate_text();
        if !commit { self.style = before; }
        if let (Some(id),Some(style)) = (self.selected_text,original) {
            self.marks.preview_style(id,style);
            if self.style.width != before.width { self.restyle_text(false); }
        }
        self.invalidate_text();
        self.rebuild_bar();
        if let Some(bar) = &self.bar { self.damage.add(bar.bounds()); }
    }
}
