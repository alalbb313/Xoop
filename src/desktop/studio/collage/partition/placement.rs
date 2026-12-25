//! An explicitly positioned container is independent of the import grid.
//! Store world-space frames; the export origin follows the content bounds.
use super::*;

#[derive(Clone, Copy)]
pub(in super::super) struct Placement {
    frame: Rect,
    pub flow: bool,
    quarter_turns: u8,
    template: (Layout, u32),
}
impl Placement {
    pub fn new(frame: Rect, part: &Part, design: Design) -> Self {
        Self {
            frame,
            flow: false,
            quarter_turns: part.turns,
            template: (design.layout, design.columns),
        }
    }
    pub fn current(self, design: Design) -> bool {
        self.template == (design.layout, design.columns)
    }
    fn bounds(self, turns: u8) -> Rect {
        let r = self.frame;
        if turns % 2 == self.quarter_turns % 2 {
            return r;
        }
        let d = (r.w - r.h) * 0.5;
        Rect::new((r.x + d).round(), (r.y - d).round(), r.h, r.w)
    }
}
impl Design {
    pub(in super::super) fn placed_plan(self, parts: &[Part]) -> Result<Plan> {
        let mut frames = Vec::with_capacity(parts.len());
        let gap = self.gap.min(200) as f32;
        let mut content = None::<Rect>;
        // First find existing groups. Files subsequently imported are added
        // beside them without moving or resizing the established placement.
        for p in parts {
            let frame = p.placement.map(|v| v.bounds(p.turns));
            if let Some(r) = frame {
                ensure!(
                    r.w > 0. && r.h > 0. && r.w <= 32768. && r.h <= 32768.,
                    PIXELS
                );
                content = Some(if let Some(prev) = content {
                    let x = prev.x.min(r.x);
                    let y = prev.y.min(r.y);
                    Rect::new(
                        x,
                        y,
                        prev.right().max(r.right()) - x,
                        prev.bottom().max(r.bottom()) - y,
                    )
                } else {
                    r
                });
            }
            frames.push(frame);
        }
        let mut content = content.context(PIXELS)?;
        for (frame, p) in frames.iter_mut().zip(parts) {
            if frame.is_some() {
                continue;
            }
            let (w, h) = p.size();
            ensure!(w > 0 && h > 0 && w <= 32768 && h <= 32768, PIXELS);
            let (w, h) = (w as f32, h as f32);
            let r = if self.layout == Layout::Horizontal {
                Rect::new(content.right() + gap, content.y, w, h)
            } else {
                Rect::new(content.x, content.bottom() + gap, w, h)
            };
            content.w = content.w.max(r.right() - content.x);
            content.h = content.h.max(r.bottom() - content.y);
            *frame = Some(r);
        }
        let border = self.border.min(400);
        let flow = parts.iter().any(|p| p.placement.is_some_and(|v| v.flow));
        let natural = (
            (content.w.round() as u32).saturating_add(border * 2),
            (content.h.round() as u32).saturating_add(border * 2),
        );
        let (mut w, mut h) = self.output.unwrap_or(natural);
        let mut fit = 1f32;
        if flow {
            if self.fixed[0] {
                fit = fit.min(w.saturating_sub(border * 2) as f32 / content.w);
            }
            if self.fixed[1] {
                fit = fit.min(h.saturating_sub(border * 2) as f32 / content.h);
            }
            if !self.fixed[0] {
                w = (content.w * fit).round().max(1.) as u32 + 2 * border;
            }
            if !self.fixed[1] {
                h = (content.h * fit).round().max(1.) as u32 + 2 * border;
            }
        }
        ensure!(
            w > 2 * border
                && h > 2 * border
                && w <= 32768
                && h <= 32768
                && u64::from(w) * u64::from(h) <= MAX_PIXELS,
            PIXELS
        );
        let edge = |value: f32, origin: f32, extent: f32, total: u32, center: bool| {
            let available = (total - 2 * border) as f32;
            let unit = if flow { fit } else { available / extent };
            let offset = if flow && center {
                (available - extent * unit) * 0.5
            } else {
                0.
            };
            let px = ((value - origin) * unit + offset).round() as u32;
            border + px.min(total - border * 2)
        };
        let tiles = frames
            .into_iter()
            .flatten()
            .map(|r| {
                let x = edge(r.x, content.x, content.w, w, self.fixed[0]).min(w - border - 1);
                let y = edge(r.y, content.y, content.h, h, self.fixed == [false, true])
                    .min(h - border - 1);
                let width = edge(r.right(), content.x, content.w, w, self.fixed[0])
                    .saturating_sub(x)
                    .max(1);
                let height = edge(
                    r.bottom(),
                    content.y,
                    content.h,
                    h,
                    self.fixed == [false, true],
                )
                .saturating_sub(y)
                .max(1);
                (x, y, width, height)
            })
            .collect();
        Ok(Plan {
            size: (w, h),
            tiles,
            axes: Default::default(),
        })
    }
}
