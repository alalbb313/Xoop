//! The reference keeps a local container clipboard. Copying a selection preserves
//! each image's crop and transform and never touches the system clipboard.
use super::*;

type TileBounds = (u32, u32, u32, u32);

#[derive(Default)]
pub(super) struct Clipboard {
    contents: Option<Bundle>,
    pastes: u32,
    handled: bool,
}

struct Bundle {
    cells: Vec<(Part, TileBounds)>,
    primary: usize,
}

impl Bundle {
    fn snapshot(
        divider: &Divider,
        parts: &[Part],
        selected: usize,
        plan: &Plan,
        design: Design,
    ) -> Option<Self> {
        let mut cells = Vec::new();
        let mut primary = 0;
        for (i, p) in parts.iter().enumerate() {
            if !divider.selected(selected, i) {
                continue;
            }
            let &(x, y, w, h) = plan.tiles.get(i)?;
            if i == selected {
                primary = cells.len();
            }
            for (part, rect) in p.detached((w as f32, h as f32), design.gap.min(200) as f32) {
                if cells.len() >= MAX_CONTAINERS {
                    return None;
                }
                cells.push((
                    part,
                    (
                        x + rect.x as u32,
                        y + rect.y as u32,
                        rect.w as u32,
                        rect.h as u32,
                    ),
                ));
            }
        }
        (!cells.is_empty()).then_some(Self { cells, primary })
    }

    fn insert(
        &self,
        divider: &mut Divider,
        parts: &mut Vec<Part>,
        primary: &mut usize,
        plan: Option<&Plan>,
        design: Design,
        delta: Point,
        lock: Option<(Rect, Point)>,
    ) -> bool {
        let start = parts.len();
        if start + self.cells.len() > MAX_CONTAINERS || (start > 0 && plan.is_none()) {
            return false;
        }
        let mut next = parts.clone();
        let mut tiles = plan.map(|p| p.tiles.clone()).unwrap_or_default();
        for (part, tile) in &self.cells {
            next.push(part.clone());
            tiles.push(*tile);
        }
        let selected = start + self.primary;
        let mut copy = Divider::default();
        copy.extra = (start..next.len()).filter(|&i| i != selected).collect();
        let all = Plan {
            size: plan.map_or((1, 1), |p| p.size),
            tiles,
            axes: Default::default(),
        };
        if let Some((image, point)) = lock
            && let Some(flow) = Flow::new(&copy, selected, &all, image, point, design)
        {
            if !flow.apply(&mut copy, &mut next, &all, design) {
                return false;
            }
        } else {
            // Freeze the previous template's positions before adding cells.
            // Otherwise a paste into a grid can move all existing containers.
            for (i, p) in next.iter_mut().enumerate() {
                let (x, y, w, h) = all.tiles[i];
                let (dx, dy) = if i < start { (0., 0.) } else { delta };
                let frame = Rect::new(
                    x as f32 + dx.round(),
                    y as f32 + dy.round(),
                    w as f32,
                    h as f32,
                );
                p.placement = Some(partition::Placement::new(frame, p, design));
            }
            if design.plan(&next).is_err() {
                return false;
            }
        }
        divider.remember(parts);
        divider.leave();
        *parts = next;
        divider.extra = copy.extra;
        divider.no_selection = false;
        *primary = selected;
        divider.sources = Divider::source_ids(parts);
        true
    }
}

impl Divider {
    pub(in crate::desktop::studio::collage) fn insert_pasted(
        &mut self,
        parts: &mut Vec<Part>,
        primary: &mut usize,
        design: Design,
        incoming: Vec<Part>,
        point: Point,
    ) -> bool {
        let Some((canvas, image)) = self.viewport else {
            return false;
        };
        let Ok(plan) = design.plan(parts) else {
            return false;
        };
        let scale = image.w / plan.size.0 as f32;
        if scale <= 0. || !scale.is_finite() || incoming.is_empty() {
            return false;
        }
        let (x, y) = (point.0 - canvas.x, point.1 - canvas.y);
        let mut cells = Vec::with_capacity(incoming.len());
        for (i, p) in incoming.into_iter().enumerate() {
            let (w, h) = p.size();
            let offset = i as f32 * 24.;
            let px = |v: f32, origin: f32, max: f32, size: u32| {
                (((v + offset).min(max - 2.) - origin) / scale - size as f32 * 0.5)
                    .round()
                    .clamp(0., 32768.) as u32
            };
            cells.push((
                p,
                (
                    px(x, image.x, canvas.w, w),
                    px(y, image.y, canvas.h, h),
                    w,
                    h,
                ),
            ));
        }
        Bundle { cells, primary: 0 }.insert(
            self,
            parts,
            primary,
            Some(&plan),
            design,
            (0., 0.),
            None,
        )
    }

    pub(in super::super) fn take_clipboard_handled(&mut self) -> bool {
        std::mem::take(&mut self.clipboard.handled)
    }

    pub(super) fn duplicate(
        &mut self,
        parts: &mut Vec<Part>,
        primary: &mut usize,
        plan: &Plan,
        design: Design,
        image: Rect,
        point: Point,
        delta: Point,
    ) -> bool {
        let Some(copy) = Bundle::snapshot(self, parts, *primary, plan, design) else {
            return false;
        };
        let lock = self.locked.then_some((image, point));
        copy.insert(self, parts, primary, Some(plan), design, delta, lock)
    }

    fn paste_cells(&mut self, parts: &mut Vec<Part>, selected: &mut usize, design: Design) -> bool {
        let Some(copy) = self.clipboard.contents.take() else {
            return false;
        };
        let plan = design.plan(parts).ok();
        let count = self.clipboard.pastes.saturating_add(1);
        let offset = 24. * count as f32;
        let inset = design.border.min(400) as f32;
        let dx = copy
            .cells
            .iter()
            .map(|(_, r)| inset - r.0 as f32)
            .fold(offset, f32::max);
        let dy = copy
            .cells
            .iter()
            .map(|(_, r)| inset - r.1 as f32)
            .fold(offset, f32::max);
        let inserted = copy.insert(self, parts, selected, plan.as_ref(), design, (dx, dy), None);
        self.clipboard.contents = Some(copy);
        if inserted {
            self.clipboard.pastes = count;
        }
        inserted
    }

    pub(super) fn clipboard_input(
        &mut self,
        parts: &mut Vec<Part>,
        selected: &mut usize,
        design: Design,
        ui: &mut Ui<'_>,
    ) -> bool {
        if !self.canvas_focus
            || self.drag.is_some()
            || self.table.is_some()
            || self.motion.is_some()
        {
            return false;
        }
        if !self.no_selection
            && !parts.is_empty()
            && (ui.key_pressed(Key::Copy) || ui.shortcut_pressed(cpui::Shortcut::command('c')))
        {
            ui.take_key(Key::Copy);
            self.clipboard.contents = design
                .plan(parts)
                .ok()
                .and_then(|plan| Bundle::snapshot(self, parts, *selected, &plan, design));
            self.clipboard.pastes = 0;
            self.clipboard.handled = true;
        } else if self.clipboard.contents.is_some()
            && ui.shortcut_pressed(cpui::Shortcut::command('v'))
        {
            self.clipboard.handled = true;
            return self.paste_cells(parts, selected, design);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo() -> Part {
        Part::new(
            "source".into(),
            RgbaImage::from_fn(120, 120, |x, y| Rgba([x as u8, y as u8, 19, 255])),
        )
    }

    struct Canvas {
        divider: Divider,
        parts: Vec<Part>,
        selected: usize,
        keys_handled: usize,
    }
    impl cpui::App for Canvas {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.divider.clipboard_input(
                &mut self.parts,
                &mut self.selected,
                Design::default(),
                ui,
            );
            if self.divider.take_clipboard_handled() {
                self.keys_handled += 1;
            }
        }
    }

    #[test]
    fn copy_and_paste_use_a_snapshot_and_increment_offsets_once_per_key() -> Result<()> {
        let mut app = Canvas {
            divider: Divider {
                canvas_focus: true,
                ..Default::default()
            },
            parts: vec![photo()],
            selected: 0,
            keys_handled: 0,
        };
        let mut context = cpui::Context::new(cpui::Theme::dark());
        let mut view = cpui::Offscreen::new_transparent(200., 200., 1.).unwrap();
        context.input.push_shortcut(cpui::Shortcut::command('c'));
        context.frame(&mut view, &mut app);
        let mut fill = app.parts[0].photo(0);
        fill.frame.x = 0.25;
        app.parts[0].set_photo(fill);
        for n in 1..=2 {
            context.input.push_shortcut(cpui::Shortcut::command('v'));
            context.frame(&mut view, &mut app);
            assert_eq!(app.parts.len(), n + 1);
            assert_eq!(app.selected, n);
            let plan = Design::default().plan(&app.parts)?;
            let offset = 24 * n as u32;
            assert_eq!(plan.tiles[n], (offset, offset, 120, 120));
            assert_eq!(app.parts[n].photo(0).frame.x, 0.);
        }
        assert_eq!(app.keys_handled, 3);
        assert!(app.divider.undo(&mut app.parts));
        assert_eq!(app.parts.len(), 2);
        Ok(())
    }

    #[test]
    fn alt_drag_detaches_a_grid_without_decoding_or_stretching_each_copy() -> Result<()> {
        let mut original = photo();
        assert!(
            original
                .group
                .layout(Grid::new(Kind::Free, [6, 6]), (120., 120.), 0.)
        );
        let mut parts = vec![original];
        let design = Design::default();
        let image = Rect::new(0., 0., 120., 120.);
        let plan = design.plan(&parts)?;
        let mut selected = 0;
        let mut divider = Divider::default();
        assert!(divider.duplicate(
            &mut parts,
            &mut selected,
            &plan,
            design,
            image,
            (130., 30.),
            (120., 0.)
        ));
        assert_eq!(parts.len(), 37);
        assert!(parts[0].group.grid.is_some());
        assert!(
            parts[1..]
                .iter()
                .all(|p| p.group.grid.is_none() && p.group.lines.is_empty())
        );
        assert_eq!(divider.extra.len(), 35);
        assert_eq!(partition::source_pixels(&parts, None), 120 * 120);
        let output = compose(&parts, design, false)?;
        for (x, y) in [(0, 0), (19, 19), (59, 34), (106, 24), (119, 119)] {
            assert_eq!(output[(x, y)], output[(x + 120, y)]);
        }
        assert!(divider.undo(&mut parts));
        assert_eq!(parts.len(), 1);
        assert!(!divider.can_undo());
        Ok(())
    }

    #[test]
    fn detached_slice_keeps_its_own_hit_mask_crop_and_editable_edges() -> Result<()> {
        let mut source = photo();
        let size = (120., 120.);
        assert!(source.group.recut(vec![Line((0., 0.), (1., 1.))], size, 0.));
        let mut parts = vec![source];
        let mut selected = 0;
        let mut divider = Divider::default();
        let design = Design::default();
        let plan = design.plan(&parts)?;
        let image = Rect::new(0., 0., 120., 120.);
        assert!(divider.duplicate(
            &mut parts,
            &mut selected,
            &plan,
            design,
            image,
            (150., 20.),
            (120., 0.)
        ));
        assert_eq!(parts.len(), 3);
        let plan = design.plan(&parts)?;
        let image = Rect::new(0., 0., 240., 120.);
        assert_eq!(
            Divider::hit(&parts, &plan, image, (140., 90.), 0.),
            Some((1, 0))
        );
        assert_eq!(
            Divider::hit(&parts, &plan, image, (210., 20.), 0.),
            Some((2, 0))
        );
        let group = &mut parts[1].group;
        assert!(group.lines.is_empty());
        let cut = group.crossing(Line((-10., 60.), (80., 60.)), size).unwrap();
        assert!((cut.1.0 - 0.5).abs() < 0.0001);
        assert!(group.recut(vec![cut], size, 0.));
        assert_eq!(group.cells(size, 0.).len(), 2);
        let output = compose(&parts, design, false)?;
        assert_eq!(output[(140, 90)], output[(20, 90)]);
        assert_eq!(output[(210, 20)], output[(90, 20)]);
        Ok(())
    }

    #[test]
    fn paste_survives_deleting_the_source_and_rejects_an_overflow_atomically() -> Result<()> {
        let mut parts = vec![photo()];
        let design = Design::default();
        let mut selected = 0;
        let mut divider = Divider::default();
        divider.clipboard.contents =
            Bundle::snapshot(&divider, &parts, 0, &design.plan(&parts)?, design);
        divider.remove_selected(&mut parts, 0);
        assert!(parts.is_empty());
        assert!(divider.paste_cells(&mut parts, &mut selected, design));
        assert_eq!(parts.len(), 1);
        let copy = parts[0].clone();
        parts.resize(MAX_CONTAINERS, copy);
        let steps = divider.undo.len();
        assert!(!divider.paste_cells(&mut parts, &mut selected, design));
        assert_eq!(divider.undo.len(), steps);
        assert_eq!(parts.len(), MAX_CONTAINERS);
        Ok(())
    }
}
