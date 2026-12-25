//! Transform the parent and all crop masks together, without resampling the
//! original raster. Reflection is applied after rotation in display space.
use super::*;

fn orientation(turns: &mut u8, mirror: &mut bool, clockwise: bool) {
    if clockwise {
        *turns = (*turns + if *mirror { 3 } else { 1 }) % 4;
    } else {
        *mirror = !*mirror;
    }
}

impl Part {
    pub(in super::super) fn transform(&mut self, action: usize, mut size: Point, gap: f32) {
        let sequence: &[bool] = match action {
            0 => &[true],
            1 => &[true, true, true],
            2 => &[false],
            3 => &[false, true, true],
            _ => return,
        };
        for &clockwise in sequence {
            let map = |(x, y): Point| if clockwise { (1. - y, x) } else { (1. - x, y) };
            let before = self.group.cells(size, gap);
            orientation(&mut self.turns, &mut self.mirror, clockwise);
            if let Some(grid) = &mut self.group.grid {
                grid.turn_or_reflect(clockwise);
            }
            if let Some(mask) = &mut self.group.mask {
                for q in mask.iter_mut() {
                    *q = map(*q);
                }
                // Reflections invert winding. Hit-testing assumes clockwise
                // vertices in the artboard's y-down coordinate space.
                if !clockwise {
                    mask.reverse();
                }
            }
            for line in &mut self.group.lines {
                *line = line.map(map);
            }
            let next = if clockwise { (size.1, size.0) } else { size };
            let after = self.group.cells(next, gap);
            let group = &mut self.group;
            for fill in group.fills.iter_mut().chain(group.base.iter_mut()) {
                let r = fill.frame;
                fill.frame = if clockwise {
                    Rect::new(1. - r.bottom(), r.x, r.h, r.w)
                } else {
                    Rect::new(1. - r.right(), r.y, r.w, r.h)
                };
                if !clockwise {
                    fill.angle = -fill.angle;
                }
                orientation(&mut fill.turns, &mut fill.mirror, clockwise);
                if let Some(poly) = before.get(fill.index) {
                    let (x, y) = split::centroid(poly);
                    let q = map((x / size.0, y / size.1));
                    if let Some(i) = after
                        .iter()
                        .position(|p| inside(p, (q.0 * next.0, q.1 * next.1)))
                    {
                        fill.index = i;
                    }
                }
            }
            size = next;
        }
    }
}
