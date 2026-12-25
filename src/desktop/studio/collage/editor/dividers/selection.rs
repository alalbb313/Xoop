//! Selection operates on complete parent containers. A polygon split and
//! a multi-slot layout therefore remain single units when moved together.
use super::*;

impl Divider {
    pub(in super::super) fn selected(&self, primary: usize, i: usize) -> bool {
        !self.no_selection && (i == primary || self.extra.contains(&i))
    }
    pub(in super::super) fn select(&mut self, primary: &mut usize, index: usize, add: bool) {
        self.canvas_focus = true;
        self.photo = None;
        self.photo_preview = None;
        self.motion = None;
        if !add || self.no_selection {
            *primary = index;
            self.extra.clear();
            self.no_selection = false;
        } else if index == *primary {
            if self.extra.is_empty() {
                self.no_selection = true;
            } else {
                *primary = self.extra.remove(0);
            }
        } else if let Some(pos) = self.extra.iter().position(|&i| i == index) {
            self.extra.remove(pos);
        } else {
            self.extra.push(index);
        }
        if !self.extra.is_empty() {
            self.mode = None;
        }
    }
    /// Window-local logical coordinates, shared with the annotation layer.
    pub(in super::super) fn take_marquee(&mut self) -> Option<(Rect, bool)> {
        self.marquee_result.take()
    }
    pub(in super::super) fn clear_selection(&mut self) {
        self.photo = None;
        self.photo_preview = None;
        self.motion = None;
        self.extra.clear();
        self.no_selection = true;
    }
    pub(super) fn marquee(
        &mut self,
        primary: &mut usize,
        plan: &Plan,
        image: Rect,
        r: Rect,
        add: bool,
    ) {
        if !add {
            self.clear_selection();
        }
        if r.w.max(r.h) < 2. {
            return;
        }
        for i in 0..plan.tiles.len() {
            let b = Tile::new(image, plan, i).bounds;
            if b.x > r.right() || b.right() < r.x || b.y > r.bottom() || b.bottom() < r.y {
                continue;
            }
            if !self.selected(*primary, i) {
                self.select(primary, i, true);
            }
        }
    }
    pub(super) fn remove_selected(&mut self, parts: &mut Vec<Part>, primary: usize) {
        self.remember(parts);
        for i in (0..parts.len()).rev() {
            if self.selected(primary, i) {
                parts.remove(i);
            }
        }
        self.sources = Self::source_ids(parts);
        self.clear_selection();
        self.leave();
    }
    pub(super) fn front(&mut self, parts: &mut [Part], primary: usize) -> usize {
        let mut order: Vec<usize> = (0..parts.len()).collect();
        order.sort_by_key(|&i| self.selected(primary, i));
        let mut remap = vec![0; parts.len()];
        let originals = parts.to_vec();
        for (i, &j) in order.iter().enumerate() {
            parts[i] = originals[j].clone();
            remap[j] = i;
        }
        for i in &mut self.extra {
            *i = remap[*i];
        }
        remap[primary]
    }
}

struct Unit {
    bounds: Rect,
    indices: Vec<usize>,
}
pub(super) struct Flow {
    units: Vec<Unit>,
    horizontal: bool,
    pub caret: Line,
}
impl Flow {
    pub fn new(
        divider: &Divider,
        primary: usize,
        plan: &Plan,
        image: Rect,
        point: Point,
        design: Design,
    ) -> Option<Self> {
        Self::calculate(divider, primary, plan, image, point, design, false)
    }
    pub fn copy_caret(
        divider: &Divider,
        primary: usize,
        plan: &Plan,
        image: Rect,
        point: Point,
        design: Design,
    ) -> Option<Line> {
        Self::calculate(divider, primary, plan, image, point, design, true).map(|p| p.caret)
    }
    fn calculate(
        divider: &Divider,
        primary: usize,
        plan: &Plan,
        image: Rect,
        point: Point,
        design: Design,
        duplicating: bool,
    ) -> Option<Self> {
        if !partition::inside(&partition::rectangle(image), point) {
            return None;
        }
        let horizontal = design.fixed == [false, true];
        let mut others = Vec::new();
        let mut moving = Vec::new();
        let mut corners = Vec::new();
        for (i, &(x, y, w, h)) in plan.tiles.iter().enumerate() {
            let r = Rect::new(x as f32, y as f32, w as f32, h as f32);
            let selected = divider.selected(primary, i);
            if selected {
                moving.push(i);
                corners.extend(partition::rectangle(r));
            }
            if !selected || duplicating {
                others.push(Unit {
                    indices: vec![i],
                    bounds: r,
                });
            }
        }
        if moving.is_empty() || others.is_empty() {
            return None;
        }
        let center = |u: &Unit| {
            if horizontal {
                u.bounds.x + u.bounds.w * 0.5
            } else {
                u.bounds.y + u.bounds.h * 0.5
            }
        };
        others.sort_by(|a, b| center(a).total_cmp(&center(b)));
        let scale = image.w / plan.size.0 as f32;
        let axis = (if horizontal {
            point.0 - image.x
        } else {
            point.1 - image.y
        }) / scale;
        let at = others.partition_point(|u| center(u) <= axis);
        let b = design.border.min(400) as f32 * scale;
        let last = others.last()?.bounds;
        let caret = if horizontal {
            let x = image.x + others.get(at).map_or(last.right(), |u| u.bounds.x) * scale;
            Line((x, image.y + b), (x, image.bottom() - b))
        } else {
            let y = image.y + others.get(at).map_or(last.bottom(), |u| u.bounds.y) * scale;
            Line((image.x + b, y), (image.right() - b, y))
        };
        others.insert(
            at,
            Unit {
                indices: moving,
                bounds: partition::bounds(&corners),
            },
        );
        Some(Self {
            units: others,
            horizontal,
            caret,
        })
    }
    pub fn apply(
        self,
        divider: &mut Divider,
        parts: &mut Vec<Part>,
        plan: &Plan,
        design: Design,
    ) -> bool {
        let mut next = parts.clone();
        let max_cross = self
            .units
            .iter()
            .map(|u| {
                if self.horizontal {
                    u.bounds.h
                } else {
                    u.bounds.w
                }
            })
            .fold(0., f32::max);
        let mut cursor = 0.;
        let [fixed_x, fixed_y] = design.fixed;
        for group in self.units {
            let a = group.bounds;
            let (left, top) = if self.horizontal {
                (cursor, (max_cross - a.h) * 0.5)
            } else {
                (if fixed_x { (max_cross - a.w) * 0.5 } else { 0. }, cursor)
            };
            for i in group.indices {
                let (x, y, w, h) = plan.tiles[i];
                let r = Rect::new(
                    (left + x as f32 - a.x).round(),
                    (top + y as f32 - a.y).round(),
                    w as f32,
                    h as f32,
                );
                let mut placement = partition::Placement::new(r, &next[i], design);
                placement.flow = fixed_x || fixed_y;
                next[i].placement = Some(placement);
            }
            cursor += if self.horizontal { a.w } else { a.h };
            cursor += design.gap.min(200) as f32;
        }
        if design.plan(&next).is_err() {
            return false;
        }
        divider.remember(parts);
        *parts = next;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiles() -> Vec<Part> {
        (0..3)
            .map(|i| Part::new(i.to_string(), RgbaImage::new(40, 20)))
            .collect()
    }

    #[test]
    fn marquee_shift_toggle_and_stack_keep_the_selected_tiles() -> Result<()> {
        let mut parts = tiles();
        let mut primary = 0;
        let mut d = Divider::default();
        let design = Design {
            layout: Layout::Horizontal,
            ..Default::default()
        };
        let plan = design.plan(&parts)?;
        let image = Rect::new(0., 0., 120., 20.);
        d.marquee(
            &mut primary,
            &plan,
            image,
            Rect::new(10., 1., 45., 12.),
            false,
        );
        assert!(d.selected(primary, 0) && d.selected(primary, 1) && !d.selected(primary, 2));
        assert!(!d.can_split(&parts, primary));
        d.select(&mut primary, 0, true);
        assert_eq!(primary, 1);
        d.select(&mut primary, 0, true);
        primary = d.front(&mut parts, primary);
        assert_eq!(primary, 2);
        assert!(d.selected(primary, 1) && !d.selected(primary, 0));
        d.remove_selected(&mut parts, primary);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].label, "2");
        assert!(d.undo(&mut parts));
        assert_eq!(parts.len(), 3);
        Ok(())
    }

    #[test]
    fn alt_drag_preserves_the_original_stack_and_undo_restores_it() -> Result<()> {
        let mut parts = tiles();
        let mut d = Divider::default();
        let mut primary = 1;
        d.select(&mut primary, 0, true);
        let design = Design {
            layout: Layout::Horizontal,
            ..Default::default()
        };
        let plan = design.plan(&parts)?;
        let image = Rect::new(0., 0., 120., 20.);
        assert!(d.duplicate(
            &mut parts,
            &mut primary,
            &plan,
            design,
            image,
            (50., 45.),
            (0., 40.)
        ));
        assert_eq!(primary, 4);
        assert!(d.selected(primary, 3));
        assert_eq!(design.plan(&parts)?.tiles[3], (0, 40, 40, 20));
        assert!(Arc::ptr_eq(&parts[3].image, &parts[0].image));
        assert!(d.undo(&mut parts));
        assert_eq!(parts.len(), 3);
        assert!(!d.can_undo());
        Ok(())
    }

    #[test]
    fn locked_reflow_has_an_insertion_caret_and_preserves_group_offsets() -> Result<()> {
        let mut parts = tiles();
        let mut d = Divider::default();
        let design = Design {
            layout: Layout::Vertical,
            gap: 2,
            ..Default::default()
        };
        let plan = design.plan(&parts)?;
        let image = Rect::new(0., 0., 40., 64.);
        assert!(Flow::new(&d, 2, &plan, image, (-1., 1.), design).is_none());
        let flow = Flow::new(&d, 2, &plan, image, (10., 1.), design).unwrap();
        assert_eq!(flow.caret, Line((0., 0.), (40., 0.)));
        assert!(flow.apply(&mut d, &mut parts, &plan, design));
        let after = design.plan(&parts)?;
        assert_eq!(after.tiles[2].1, 0);
        assert_eq!(after.tiles[0].1, 22);
        assert!(d.undo(&mut parts));

        let design = Design {
            layout: Layout::Horizontal,
            fixed: [false, true],
            output: Some((120, 20)),
            ..Default::default()
        };
        let mut primary = 0;
        d.select(&mut primary, 1, true);
        let plan = design.plan(&parts)?;
        let image = Rect::new(0., 0., 120., 20.);
        let flow = Flow::new(&d, primary, &plan, image, (119., 10.), design).unwrap();
        assert!(flow.apply(&mut d, &mut parts, &plan, design));
        let after = design.plan(&parts)?;
        assert_eq!(after.tiles[2].0, 0);
        assert_eq!(after.tiles[0].0, 40);
        assert_eq!(after.tiles[1].0, 80);
        Ok(())
    }
}
