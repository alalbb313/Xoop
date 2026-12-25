use super::*;

impl Divider {
    pub(in super::super) fn dragging(&self) -> bool {
        self.drag.is_some() || self.motion.is_some() || self.table.is_some()
    }
    pub(in super::super) fn capturing(&self) -> bool {
        self.photo.is_some() || self.drag.is_some() || self.table.is_some() || self.mode.is_some()
    }
    pub(in super::super) fn interact(
        &mut self,
        parts: &mut Vec<Part>,
        selected: &mut usize,
        design: &mut Design,
        image: Rect,
        scale: f32,
        preview: Option<&Bitmap>,
        lock_aspect: bool,
        ui: &mut Ui<'_>,
        response: &cpui::Response,
    ) -> bool {
        let rect = response.rect();
        if ui.input().pressed {
            self.canvas_focus = response.hovered();
        }
        self.viewport = Some((rect, image));
        let point = ui.pointer().map(|(x, y)| (x - rect.x, y - rect.y));
        let gap = design.gap.min(200) as f32;
        let sources = Self::source_ids(parts);
        if self.sources != sources {
            if self.sources.is_empty() && !parts.is_empty() && !ui.input().pressed {
                self.canvas_focus = true;
            }
            self.forget_history();
            self.sources = sources;
            self.table = None;
            self.drag = None;
        }
        if self.mode == Some(true) && !self.can_split(parts, *selected) {
            self.leave();
        }
        if self.photo.is_some() && (response.secondary_clicked() || ui.take_key(Key::Escape)) {
            self.photo = None;
            self.photo_preview = None;
            self.motion = None;
            ui.request_repaint();
            return false;
        }
        if ui.input().cancel || (ui.input().keys.contains(&Key::Escape) && self.capturing()) {
            self.leave();
            ui.request_repaint();
            return false;
        }
        if self.clipboard_input(parts, selected, *design, ui) {
            ui.request_repaint();
            return true;
        }
        if self.canvas_focus && response.hovered() && self.drag.is_none() && self.motion.is_none() {
            if !self.no_selection
                && !parts.is_empty()
                && (ui.take_key(Key::Delete) || ui.take_key(Key::Backspace))
            {
                self.remove_selected(parts, *selected);
                return true;
            }
            if self.mode.is_none() && ui.take_key(Key::Escape) {
                self.clear_selection();
                ui.request_repaint();
                return false;
            }
            // The common ImageEdit handler routes undo/redo between
            // annotations and layout, even with the pointer off the canvas.
        }
        let plan = design.plan(parts).ok();
        let tile = plan
            .as_ref()
            .filter(|_| *selected < parts.len() && !self.no_selection)
            .map(|p| Tile::new(image, p, *selected));
        let hover = point.filter(|_| response.hovered());
        let target = hover.and_then(|pt| Self::hit(parts, plan.as_ref()?, image, pt, gap));
        if let (Some(cell), Some(tile), Some(plan)) = (self.photo, tile, &plan) {
            let mut changed = self.adjust_photo(
                parts, *selected, cell, tile, target, point, gap, ui, response,
            );
            if self.photo.is_some() {
                self.show_photo(ui, &parts[*selected], cell, tile, *design, rect);
                ui.canvas(rect.w, rect.h).pointer_events_none().paint(|p| {
                    self.paint(p, parts, *selected, image, plan, gap, None, hover);
                });
                if self.motion.is_none() {
                    changed |= self.quick(ui, parts, selected, plan, tile, *design, rect);
                }
                if changed {
                    ui.request_repaint();
                }
                return changed;
            }
        }
        let mut hot = hover.and_then(|pt| tile?.hit(&parts[*selected].group, pt, gap));
        let grip = hover
            .filter(|_| hot.is_none() && self.mode != Some(true))
            .and_then(|pt| Grip::hit(tile?.bounds, pt));
        let mut dirty = false;
        if response.secondary_clicked() {
            if self.mode == Some(true)
                && let (Some(pt), Some(plan)) = (point, &plan)
                && let Some(i) = target.map(|v| v.0).or_else(|| tile.map(|_| *selected))
            {
                let t = Tile::new(image, plan, i);
                let mut next = parts[i].group.clone();
                let nearest = next
                    .lines
                    .iter()
                    .enumerate()
                    .map(|(j, l)| (j, t.segment(l.scaled(t.size)).distance(pt)))
                    .filter(|&(_, d)| d <= 12.)
                    .min_by(|a, b| a.1.total_cmp(&b.1));
                if let Some((j, _)) = nearest {
                    let mut lines = next.lines.clone();
                    lines.remove(j);
                    if next.recut(lines, t.size, gap) {
                        self.remember(parts);
                        parts[i].group = next;
                        *selected = i;
                        ui.request_repaint();
                        return true;
                    }
                }
            }
            self.leave();
            self.clear_selection();
            ui.request_repaint();
        }
        if let Some((i, cell)) = target {
            let empty = parts[i].blank.is_some() && !parts[i].group.filled(cell);
            let on_pick = empty
                && self.pick_buttons.iter().any(|&(i0, c0, r)| {
                    i == i0
                        && cell == c0
                        && hover.is_some_and(|v| partition::inside(&partition::rectangle(r), v))
                });
            if on_pick || response.double_clicked() {
                ui.set_cursor(CursorIcon::Pointer);
            }
            if !ui.input().shift
                && (self.mode != Some(true) || empty)
                && hot.is_none()
                && (response.double_clicked() || (on_pick && response.clicked()))
            {
                self.select(selected, i, false);
                self.drag = None;
                if !empty {
                    // A populated layout keeps its slots selected as one unit.
                    // Ordinary containers and polygon slices edit only the photo.
                    if parts[i].group.grid.is_none() {
                        self.photo = Some(cell);
                    }
                    ui.request_repaint();
                    return false;
                }
                self.pick = Some(Destination {
                    tile: i,
                    cell,
                    stretch: ui.input().shift,
                });
                pick_files(ui);
                return false;
            }
        }
        if self.drag.is_none() && self.table.is_none() && response.hovered() {
            if let Some(grip) = grip {
                ui.set_cursor(grip.cursor());
            } else if self.mode == Some(true) || (self.mode == Some(false) && target.is_none()) {
                ui.set_cursor(CursorIcon::Crosshair);
            } else if let Some(handle) = hot {
                ui.set_cursor(match handle {
                    Handle::Split(_, _) => CursorIcon::Move,
                    Handle::Seam(s) if s.vertical => CursorIcon::ResizeHorizontal,
                    Handle::Seam(_) => CursorIcon::ResizeVertical,
                });
            }
        }
        // A pressed guide must own the drag before the empty canvas starts
        // a marquee. Once captured, keep receiving events across tile edges.
        if let Some(plan) = &plan
            && (self.table.is_some()
                || (self.mode.is_none()
                    && self.drag.is_none()
                    && hot.is_none()
                    && grip.is_none()
                    && !ui.input().shift
                    && parts.iter().all(|p| p.group.plain())))
        {
            dirty |= Table::interact(&mut self.table, design, plan, image, ui, response);
        }
        if self.drag.is_none()
            && self.table.is_none()
            && (response.pressed() || response.clicked())
            && ui.input().pressed
            && let Some(pt) = point
        {
            if let (Some(grip), Some(tile)) = (grip, tile) {
                self.drag = Some(Drag::Place(Position {
                    index: *selected,
                    grip,
                    duplicate: false,
                    start: pt,
                    bounds: tile.bounds,
                }));
            } else if self.mode == Some(true)
                || (self.mode == Some(false) && target.is_none() && hot.is_none())
            {
                self.drag = Some(Drag::Draw {
                    start: pt,
                    shift: ui.input().shift,
                    split: self.mode == Some(true),
                });
            } else if let (Some(handle), Some(tile)) = (hot, tile) {
                self.previous = Some(pt);
                self.drag = Some(Drag::Adjust {
                    tile: *selected,
                    base: parts[*selected].group.clone(),
                    handle,
                    start: tile.local(pt),
                });
            } else if let Some((index, _)) = target {
                if ui.input().shift && self.mode.is_none() {
                    self.select(selected, index, true);
                    ui.request_repaint();
                    return false;
                }
                if !self.selected(*selected, index) {
                    self.select(selected, index, false);
                }
                if let Some(plan) = &plan {
                    let tile = Tile::new(image, plan, *selected);
                    self.drag = Some(Drag::Place(Position {
                        index: *selected,
                        grip: Grip(0, 0),
                        duplicate: position::alt_down(),
                        start: pt,
                        bounds: tile.bounds,
                    }));
                }
                ui.request_repaint();
            } else {
                if !ui.input().shift {
                    self.clear_selection();
                }
                if plan.is_some() {
                    self.drag = Some(Drag::Marquee {
                        start: pt,
                        add: ui.input().shift,
                    });
                }
                ui.request_repaint();
            }
        }
        let released = ui.input().released || !ui.input().down;
        let mut draw = None;
        let mut ghost = None;
        let mut marquee = None;
        let mut caret = None;
        let mut lock_drag = false;
        if let Some(drag) = self.drag.take() {
            match &drag {
                Drag::Marquee { start, add } => {
                    if let (Some(plan), Some(pt)) = (&plan, point) {
                        let region = partition::bounds(&[*start, pt]);
                        if released {
                            self.marquee(selected, plan, image, region, *add);
                            self.marquee_result = Some((
                                Rect::new(region.x + rect.x, region.y + rect.y, region.w, region.h),
                                *add,
                            ));
                            ui.request_repaint();
                        } else {
                            marquee = Some(region);
                        }
                    }
                }
                Drag::Place(pos) => {
                    if let (Some(plan), Some(pt)) = (&plan, point) {
                        ui.set_cursor(pos.grip.cursor());
                        if (pos.start.0 - pt.0).hypot(pos.start.1 - pt.1) >= 2. {
                            if pos.duplicate && released {
                                let delta = if self.locked {
                                    ((pt.0 - pos.start.0) / scale, (pt.1 - pos.start.1) / scale)
                                } else {
                                    let r = pos.target(pt, plan, image, gap, false, &self.extra);
                                    ((r.x - pos.bounds.x) / scale, (r.y - pos.bounds.y) / scale)
                                };
                                if self.duplicate(parts, selected, plan, *design, image, pt, delta)
                                {
                                    ui.request_repaint();
                                    return true;
                                }
                                return false;
                            }
                            let lock = self.locked
                                && pos.grip == Grip(0, 0)
                                && (pos.duplicate || self.extra.len() + 1 < parts.len());
                            if lock {
                                lock_drag = !released;
                                if pos.duplicate {
                                    caret =
                                        Flow::copy_caret(self, *selected, plan, image, pt, *design);
                                } else if let Some(flow) =
                                    Flow::new(self, *selected, plan, image, pt, *design)
                                {
                                    if released {
                                        dirty |= flow.apply(self, parts, plan, *design);
                                    } else {
                                        caret = Some(flow.caret);
                                    }
                                }
                                if !released {
                                    ghost = Some(Rect::new(
                                        pos.bounds.x + pt.0 - pos.start.0,
                                        pos.bounds.y + pt.1 - pos.start.1,
                                        pos.bounds.w,
                                        pos.bounds.h,
                                    ));
                                }
                            } else {
                                let part = &parts[pos.index];
                                let photo = part.group.grid.is_none()
                                    && (part.blank.is_none() || part.group.has_image());
                                let rect = pos.target(
                                    pt,
                                    plan,
                                    image,
                                    gap,
                                    lock_aspect || (photo != ui.input().shift),
                                    &self.extra,
                                );
                                if released {
                                    dirty |= self.set_position(
                                        parts,
                                        *design,
                                        Some(plan),
                                        image,
                                        scale,
                                        pos.index,
                                        rect,
                                        None,
                                    );
                                } else {
                                    ghost = Some(rect);
                                }
                            }
                        }
                    }
                }
                Drag::Draw {
                    start,
                    shift,
                    split,
                } => {
                    if let Some(pt) = point {
                        let mut line = Line(*start, pt);
                        if *shift {
                            if *split {
                                line = line.snap();
                            } else {
                                let [a, b] = self.counts.unwrap_or_else(|| self.kind.counts());
                                let ratio = b as f32 / a as f32;
                                let (dx, dy) = (pt.0 - start.0, pt.1 - start.1);
                                if dx.abs() > dy.abs() * ratio {
                                    line.1.1 = start.1 + dy.signum() * dx.abs() / ratio;
                                } else {
                                    line.1.0 = start.0 + dx.signum() * dy.abs() * ratio;
                                }
                            }
                        }
                        if released {
                            if *split {
                                if let Some(plan) = &plan {
                                    dirty |=
                                        self.commit_split(parts, plan, image, line, selected, gap);
                                }
                            } else {
                                let bounds = partition::bounds(&[line.0, line.1]);
                                if self.create(
                                    parts,
                                    *design,
                                    bounds,
                                    image,
                                    plan.as_ref(),
                                    scale,
                                    ui.theme().is_dark(),
                                ) {
                                    *selected = parts.len() - 1;
                                    ui.request_repaint();
                                    return true;
                                }
                            }
                        } else {
                            draw = Some((line, *split));
                        }
                    }
                }
                Drag::Adjust {
                    tile: i,
                    base,
                    handle,
                    start,
                } => {
                    if let (Some(plan), Some(screen)) = (&plan, point)
                        && self.previous != point
                    {
                        if self
                            .previous
                            .is_some_and(|p| Tile::new(image, plan, *i).local(p) == *start)
                        {
                            self.remember(parts);
                        }
                        self.previous = point;
                        let tile = Tile::new(image, plan, *i);
                        let pt = tile.local(screen);
                        let mut group = base.clone();
                        let updated = match *handle {
                            Handle::Split(j, end) => {
                                let mut lines = group.lines.clone();
                                lines[j] = group.slide(lines[j], end, *start, pt, tile.size);
                                group.recut(lines, tile.size, gap)
                            }
                            Handle::Seam(s) => {
                                if let Some(grid) = &mut group.grid {
                                    grid.change(s, (pt.0 - start.0, pt.1 - start.1));
                                    true
                                } else {
                                    false
                                }
                            }
                        };
                        if updated {
                            hot = tile.hit(&group, screen, gap);
                            parts[*i].group = group;
                            dirty = true;
                        }
                    }
                }
            }
            if !released {
                self.drag = Some(drag);
            }
        }
        if let (Some(target), Some(Drag::Place(pos)), Some(bitmap), Some(plan)) =
            (ghost, &self.drag, preview, &plan)
        {
            Self::ghost(ui, bitmap, image, pos.bounds, target);
            if pos.grip == Grip(0, 0) {
                for &i in &self.extra {
                    let source = Tile::new(image, plan, i).bounds;
                    let moved = Rect::new(
                        source.x + target.x - pos.bounds.x,
                        source.y + target.y - pos.bounds.y,
                        source.w,
                        source.h,
                    );
                    Self::ghost(ui, bitmap, image, source, moved);
                }
            }
        }
        ui.canvas(rect.w, rect.h).pointer_events_none().paint(|p| {
            if let Some(plan) = &plan {
                self.paint(p, parts, *selected, image, plan, gap, hot, hover);
            }
            if let Some(r) = marquee {
                p.rect(r, chrome::ACTIVE.alpha(0.10));
                chrome::edge(p, &partition::rectangle(r), chrome::ACTIVE);
            }
            if let Some(Line(a, b)) = caret {
                p.line(a, b, 3., chrome::ACTIVE);
                chrome::dot(p, a);
                chrome::dot(p, b);
            }
            if !lock_drag && let Some(rect) = ghost {
                p.rect(rect, chrome::ACTIVE.alpha(0.10));
                chrome::frame(p, rect);
                p.text(
                    Font::ui(12.),
                    (rect.x, rect.y - 18.),
                    format!(
                        "{} × {}",
                        (rect.w / scale).round() as u32,
                        (rect.h / scale).round() as u32
                    ),
                    chrome::ACTIVE,
                );
            }
            if let Some((line, split)) = draw {
                if split {
                    p.line(line.0, line.1, 1.5, chrome::ACTIVE);
                } else {
                    let r = partition::bounds(&[line.0, line.1]);
                    chrome::edge(p, &partition::rectangle(r), chrome::ACTIVE);
                    let text = format!(
                        "{} × {}",
                        (r.w / scale).round() as u32,
                        (r.h / scale).round() as u32
                    );
                    p.text(Font::ui(12.), (r.x, r.y - 18.), text, chrome::ACTIVE);
                }
            }
        });
        if !dirty
            && self.drag.is_none()
            && self.table.is_none()
            && let (Some(plan), Some(tile)) = (&plan, tile)
            && !self.no_selection
        {
            dirty |= self.quick(ui, parts, selected, plan, tile, *design, rect);
        }
        if dirty {
            ui.request_repaint();
        }
        dirty
    }
}
