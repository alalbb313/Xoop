//! Grid dividers move in output pixels. Show a guide while dragging and only
//! rebuild the preview on release, even on a large, rotated source.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Table {
    axis: usize,
    index: usize,
    at: f32,
    min: f32,
    max: f32,
    origin: f32,
    unit: f32,
}

impl Table {
    fn locate(plan: &Plan, design: Design, rect: Rect, point: [f32; 2]) -> Option<Self> {
        let origin = [rect.x, rect.y];
        let size = [rect.w, rect.h];
        let full = [plan.size.0, plan.size.1];
        if (0..2).any(|i| point[i] < origin[i] || point[i] > origin[i] + size[i]) {
            return None;
        }
        for axis in 0..2 {
            let track = &plan.axes[axis];
            let scale = size[axis] / full[axis] as f32;
            let unit = track.iter().sum::<u32>() as f32 * scale;
            let gap = design.gap.min(200) as f32;
            let mut end = 0;
            for (index, pair) in track.windows(2).enumerate() {
                end += pair[0];
                let base = origin[axis]
                    + (design.border.min(400) as f32 + gap * (index as f32 + 0.5)) * scale;
                let at = base + end as f32 * scale;
                if (point[axis] - at).abs() <= 5. {
                    return Some(Self {
                        axis,
                        index,
                        at,
                        min: at - (pair[0] - 1) as f32 * scale,
                        max: at + (pair[1] - 1) as f32 * scale,
                        origin: base,
                        unit,
                    });
                }
            }
        }
        None
    }

    fn set(&self, design: &mut Design) {
        let value = ((self.at - self.origin) * 10000. / self.unit)
            .round()
            .clamp(1., 9999.) as u16;
        design.cuts[self.axis][self.index] = value;
    }

    pub(super) fn interact(
        active: &mut Option<Self>,
        design: &mut Design,
        plan: &Plan,
        image: Rect,
        ui: &mut Ui<'_>,
        response: &cpui::Response,
    ) -> bool {
        let rect = response.rect();
        let pointer = ui.pointer().map(|(x, y)| [x - rect.x, y - rect.y]);
        let hover = pointer
            .filter(|_| response.hovered())
            .and_then(|pt| Self::locate(plan, *design, image, pt));
        if response.pressed() && active.is_none() {
            *active = hover;
        }
        if let Some(line) = active.as_mut()
            && let Some(pt) = pointer
        {
            line.at = pt[line.axis].clamp(line.min, line.max);
        }
        if let Some(line) = active.or(hover) {
            let horizontal = line.axis == 0;
            ui.set_cursor(if horizontal {
                cpui::CursorIcon::ResizeHorizontal
            } else {
                cpui::CursorIcon::ResizeVertical
            });
            let mark = if horizontal {
                Rect::new(line.at - 1., image.y, 2., image.h)
            } else {
                Rect::new(image.x, line.at - 1., image.w, 2.)
            };
            let accent = ui.theme().accent;
            ui.canvas(rect.w, rect.h)
                .pointer_events_none()
                .paint(|p| p.rect(mark, accent));
        }
        if let Some(line) = *active
            && !ui.input().down
        {
            *active = None;
            line.set(design);
            ui.request_repaint();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drag_across_a_scaled_preview_only_resizes_adjacent_columns() {
        let mut d = Design {
            output: Some((350, 100)),
            layout: Layout::Horizontal,
            gap: 5,
            border: 20,
            ..Default::default()
        };
        let parts = vec![Part::new("x".into(), RgbaImage::new(1, 1)); 3];
        let plan = d.plan(&parts).unwrap();
        let mut divider =
            Table::locate(&plan, d, Rect::new(10., 10., 175., 50.), [71., 32.]).unwrap();
        divider.at += 10.;
        divider.set(&mut d);
        let after = d.plan(&parts).unwrap();
        assert_eq!(after.size, (350, 100));
        assert_eq!(after.axes[0], [120, 80, 100]);
        assert_eq!(after.axes[1], [60]);
        assert_eq!(compose(&parts, d, false).unwrap().dimensions(), (350, 100));
    }
}
