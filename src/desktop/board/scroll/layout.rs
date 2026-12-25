use super::*;

// All four trims are in image pixels. Appending a new page preserves the
// offsets from each edge, and inspecting the preview never changes the crop.
#[derive(Default, Debug, Clone, Copy)]
pub(super) struct Inspect {
    pub trim: [u32; 4],
    pub locked_pan: Option<f32>,
    pub top: f32,
    pub drag: Option<DragView>,
}
#[derive(Debug, Clone, Copy)]
pub(super) enum DragView {
    Trim(i8, i8, bool),
    Pan(f32, f32),
    Scrub(f32),
}

#[derive(Clone, Copy)]
pub(in crate::desktop::board) struct Layout {
    pub main: Rect,
    pub side: Rect,
    pub page: View,
    pub preview: View,
    pub focus: Rect,
    pub max: f32,
    pub dpi: f32,
}

impl Layout {
    pub fn hit_side(self, (x, y): Point, edit: bool) -> bool {
        // Only the edit handles protrude. Expanding the hover target during
        // capture would pause scrolling just inside the edge of the crop.
        let r = if edit {
            self.side.inset(-6., -6.)
        } else {
            self.side
        };
        x >= r.x && x <= r.right() && y >= r.y && y <= r.bottom()
    }
}

impl Inspect {
    pub fn crop(self, full: Region) -> Region {
        let [l, t, r, b] = self.trim;
        let x = l.min(full.w - 1);
        let y = t.min(full.h - 1);
        Region {
            x,
            y,
            w: (full.w - x).saturating_sub(r).max(1),
            h: (full.h - y).saturating_sub(b).max(1),
        }
    }
    pub fn layout(
        self,
        main: Rect,
        bar: Rect,
        screen: dock::Screen,
        full: Region,
        scale: Point,
    ) -> Layout {
        let work = screen.work;
        let dpi = screen.scale;
        let gap = 4. * dpi;
        let w = (210. * dpi)
            .min(work.w)
            .min(8192. * full.w as f32 / full.h as f32)
            .max(1.);
        let k = w / full.w as f32;
        let h = k * full.h as f32;
        let top_margin = work.y + 12. * dpi;
        let bottom = bar.y - gap;
        let height = (bottom - top_margin).max(80.).min(h).min(work.h).max(1.);
        let right = main.right() + gap;
        let left = main.x - w - gap;
        let x = if right + w <= work.right() {
            right
        } else {
            left
        };
        let side = screen.fit((x, bottom - height), w, height);
        let viewport = main.h / scale.1;
        let max = (full.h as f32 - viewport).max(0.);
        let top = self.top.clamp(0., max);
        let max_pan = (h - height).max(0.);
        let margin = ((height - viewport * k) * 0.5).max(0.);
        let pan = self
            .locked_pan
            .unwrap_or_else(|| {
                if top >= max {
                    max_pan
                } else {
                    top * k - margin
                }
            })
            .clamp(0., max_pan);
        let page = View {
            bounds: Rect::new(
                main.x,
                main.y - top * scale.1,
                main.w,
                full.h as f32 * scale.1,
            ),
            scale,
        };
        let preview = View {
            bounds: Rect::new(side.x, side.y - pan, w, h),
            scale: (k, k),
        };
        let focus = Rect::new(
            side.x,
            side.y - pan + top * k,
            side.w,
            viewport.min(full.h as f32) * k,
        );
        Layout {
            main,
            side,
            page,
            preview,
            focus,
            max,
            dpi,
        }
    }
    pub fn hit(
        &self,
        pos: Point,
        geo: Layout,
        full: Region,
        edit: bool,
        active: bool,
    ) -> Option<DragView> {
        let side = geo.hit_side(pos, edit);
        // A click queued just before the aperture opens must not grab the
        // stitched image and replace the page while it is still scrolling.
        if active && !side {
            return None;
        }
        let (view, area) = if side {
            (geo.preview, geo.side)
        } else {
            (geo.page, geo.main)
        };
        if !inside(area.inset(-6., -6.), pos) {
            return None;
        }
        let crop = view.rect(self.crop(full));
        // Preview handles exist only in edit mode. On the main image an
        // existing cut remains draggable until a drawing tool is selected.
        if !side || edit {
            let pad = if side { 2. * geo.dpi } else { 0. };
            let band = if side { 8. * geo.dpi } else { 6. * geo.dpi };
            let pin = |v: f32, lo: f32, hi: f32| {
                v.clamp(lo + pad.min((hi - lo) / 2.), hi - pad.min((hi - lo) / 2.))
            };
            let (x, y) = pos;
            let [l, t, r, b] = self.trim;
            let edges = [
                (
                    (y - pin(crop.y, area.y, area.bottom())).abs(),
                    0,
                    -1,
                    t,
                    crop.y,
                    area.y,
                    area.bottom(),
                ),
                (
                    (y - pin(crop.bottom(), area.y, area.bottom())).abs(),
                    0,
                    1,
                    b,
                    crop.bottom(),
                    area.y,
                    area.bottom(),
                ),
                (
                    (x - pin(crop.x, area.x, area.right())).abs(),
                    -1,
                    0,
                    l,
                    crop.x,
                    area.x,
                    area.right(),
                ),
                (
                    (x - pin(crop.right(), area.x, area.right())).abs(),
                    1,
                    0,
                    r,
                    crop.right(),
                    area.x,
                    area.right(),
                ),
            ];
            if let Some((_, dx, dy, ..)) = edges
                .into_iter()
                .filter(|&(d, _, _, n, v, lo, hi)| {
                    d <= band && (side || n > 0 && v >= lo - 2. && v <= hi + 2.)
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
            {
                return Some(DragView::Trim(dx, dy, side));
            }
        }
        if side {
            let frac = if inside(geo.focus, pos) {
                (pos.1 - geo.focus.y) / geo.focus.h.max(1.)
            } else {
                0.5
            };
            return Some(DragView::Scrub(frac));
        }
        (inside(geo.main, pos)).then_some(DragView::Pan(pos.1, self.top))
    }
    pub fn update(&mut self, pos: Point, geo: Layout, full: Region) {
        match self.drag {
            Some(DragView::Pan(y, start)) => self.top = start + (y - pos.1) / geo.page.scale.1,
            Some(DragView::Scrub(bias)) => {
                let delta = pos.1 - geo.focus.y - bias * geo.focus.h;
                let travel = geo.side.h - geo.focus.h;
                if travel > 0. {
                    self.top = (pos.1 - geo.side.y - bias * geo.focus.h) / travel * geo.max;
                } else {
                    self.top += delta / geo.preview.scale.1;
                }
            }
            Some(DragView::Trim(dx, dy, side)) => {
                let view = if side { geo.preview } else { geo.page };
                let (x, y) = view.pixel(pos);
                let x = (x.round() as u32).min(full.w);
                let y = (y.round() as u32).min(full.h);
                let [l, t, r, b] = &mut self.trim;
                let w = full.w.saturating_sub(40);
                let h = full.h.saturating_sub(40);
                match dx {
                    -1 => *l = x.min(w.saturating_sub(*r)),
                    1 => *r = (full.w - x).min(w.saturating_sub(*l)),
                    _ => (),
                }
                match dy {
                    -1 => *t = y.min(h.saturating_sub(*b)),
                    1 => *b = (full.h - y).min(h.saturating_sub(*t)),
                    _ => (),
                }
                if side && dy != 0 {
                    let bound = if dy < 0 { *t } else { full.h - *b };
                    self.top = bound as f32 - geo.main.h / geo.page.scale.1 * 0.5;
                }
            }
            None => (),
        }
        self.top = self.top.clamp(0., geo.max);
    }
}
