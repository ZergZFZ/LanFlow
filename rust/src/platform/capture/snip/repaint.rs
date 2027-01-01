//! Coalesce pointer updates until WM_PAINT. Like WinShun AnnotationCanvas,
//! track damaged regions rather than restoring every pixel of the desktop.
use super::*;

impl Rect {
    pub(super) fn expanded(self,n:i32)->Self {
        Self::new(self.x-n,self.y-n,self.w+2*n,self.h+2*n)
    }
    pub(super) fn intersect(self,b:Self)->Option<Self> {
        let (x,y)=(self.x.max(b.x),self.y.max(b.y));
        let (w,h)=(self.right().min(b.right())-x,self.bottom().min(b.bottom())-y);
        (w>0 && h>0).then_some(Self::new(x,y,w,h))
    }
    fn union(self,b:Self)->Self {
        let (x,y)=(self.x.min(b.x),self.y.min(b.y));
        Self::new(x,y,self.right().max(b.right())-x,self.bottom().max(b.bottom())-y)
    }
    fn area(self)->i64 { self.w as i64 * self.h as i64 }
}

const MAX_REGIONS: usize = 48;

#[derive(Default)]
pub(super) struct Damage(pub Vec<Rect>);

impl Damage {
    pub fn bounds(&self)->Option<Rect> { self.0.iter().copied().reduce(Rect::union) }
    pub fn add(&mut self, r:Rect) {
        if r.w <= 0 || r.h <= 0 { return; }
        for old in &mut self.0 {
            let joined = old.union(r);
            if joined.area() <= (r.area()+old.area())*5/4 {
                *old = joined;
                return;
            }
        }
        if self.0.len() >= MAX_REGIONS {
            let all = self.bounds().unwrap().union(r);
            self.0.clear(); self.0.push(all);
        } else { self.0.push(r); }
    }
    // A large moving rectangle only changes its perimeter and exposed strips.
    fn difference(&mut self, a:Rect, b:Rect) {
        let Some(i)=a.intersect(b) else { self.add(a); return; };
        self.add(Rect::new(a.x,a.y,a.w,i.y-a.y));
        self.add(Rect::new(a.x,i.bottom(),a.w,a.bottom()-i.bottom()));
        self.add(Rect::new(a.x,i.y,i.x-a.x,i.h));
        self.add(Rect::new(i.right(),i.y,a.right()-i.right(),i.h));
    }
    fn area_change(&mut self, old:Option<Rect>,new:Option<Rect>,margin:i32) {
        match (old,new) {
            (Some(a),Some(b)) => {
                self.difference(a.expanded(margin),b.expanded(-margin));
                self.difference(b.expanded(margin),a.expanded(-margin));
            }
            (Some(r),None)|(None,Some(r)) => self.add(r.expanded(margin)),
            _=>{}
        }
    }
}

pub(super) struct Visual {
    region:Option<Rect>, bar:Option<Rect>, hint:Option<Rect>, lens:Option<Rect>, stroke:Option<Rect>,
    selected:bool, hover:Option<Command>, pressed:Option<Command>, tool:Tool, dpi:i32, at:Point,
}

impl Overlay {
    // Snapshot before calling user32: no overlay borrow across window calls.
    // WM_PAINT's DC clips the final blit to this union, including full mosaic
    // sample boxes when a selection edge cuts through a previously drawn mask.
    pub(super) fn invalidations(&self) -> [Option<Rect>; MAX_REGIONS] {
        let mut regions = [None; MAX_REGIONS];
        let desktop = Rect::new(0,0,self.frame.desktop.w,self.frame.desktop.h);
        for (slot, &area) in regions.iter_mut().zip(&self.damage.0) {
            *slot = self.marks.expand_dirty(area).intersect(desktop);
        }
        regions
    }

    pub(super) fn loupe_visible(&self)->bool {
        !self.typing && self.tool == Tool::Select && !self.marks.drawing()
            && !self.selection.moving()
            && (self.selection.rect.is_none() || self.selection.adjusting()
                || self.selection.handle(self.at,self.monitor.px(5)).is_some())
            && !self.bar.as_ref().is_some_and(|b| b.contains(self.at))
    }
    pub(super) fn region(&self)->Option<Rect> {
        self.selection.rect.or_else(|| if self.selection.pressed() {None} else {self.snap})
    }
    pub(super) fn visual(&self)->Visual {
        let bar = self.bar.as_ref().map(Toolbar::bounds);
        let hint = if let Some(s) = self.region() { self.monitor.badge(s,bar) } else { self.monitor.hint() };
        Visual { region:self.region(), bar, hint:Some(hint),
            lens:self.loupe_visible().then(|| lens::bounds(self.monitor,self.at)),
            stroke:self.marks.dirty(), selected:self.selection.ready().is_some(),
            hover:self.hover, pressed:self.pressed, tool:self.tool, dpi:self.monitor.dpi, at:self.at }
    }
    pub(super) fn changed(&mut self, old:Visual) {
        let now=self.visual();
        let geometry = old.region != now.region || old.selected != now.selected || old.dpi != now.dpi;
        if geometry || old.tool != now.tool {
            let margin = 3 + (old.dpi.max(now.dpi)*6+48)/96;
            self.damage.area_change(old.region,now.region,margin);
        }
        let mut pair = |a:Option<Rect>, b:Option<Rect>,force:bool| {
            if a!=b || force {
                if let Some(r)=a {self.damage.add(r.expanded(2));}
                if let Some(r)=b {self.damage.add(r.expanded(2));}
            }
        };
        pair(old.hint,now.hint,geometry);
        pair(old.bar,now.bar,old.hover!=now.hover || old.pressed!=now.pressed || old.tool!=now.tool);
        pair(old.lens,now.lens,old.at!=now.at);
        pair(old.stroke,now.stroke,true);
        if self.marks.drawing() && now.stroke.is_none() { self.refresh_selection(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn moving_large_selection_does_not_dirty_its_whole_interior() {
        let mut damage=Damage::default();
        let a=Rect::new(50,50,3000,1800);
        let b=Rect::new(52,53,3000,1800);
        damage.area_change(Some(a),Some(b),9);
        assert!(damage.0.iter().map(|r|r.area()).sum::<i64>()<a.area()/10);
        for point in [(50,50),(3050,900),(2300,1852),(1500,51)] {
            assert!(damage.0.iter().any(|r|r.contains(point)));
        }
    }
}
