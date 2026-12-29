//! A new connector starts only on the small edge handle. Dropping its
//! opposite end over a shape does not create an accidental second binding.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Link {
    source: usize,
    seed: u32,
    pin: Option<f32>,
}
fn cross(a: Point, b: Point) -> f32 {
    a.0 * b.1 - a.1 * b.0
}
fn direction(a: Point, b: Point) -> f32 {
    (b.1 - a.1).atan2(b.0 - a.0)
}
fn midpoint(m: &Mark) -> Point {
    let mut left = m.points.windows(2).map(|p| dist(p[0], p[1])).sum::<f32>() * 0.5;
    for segment in m.points.windows(2) {
        let l = dist(segment[0], segment[1]);
        if left <= l {
            return mix(segment[0], segment[1], left / l.max(0.001));
        }
        left -= l;
    }
    m.center()
}
impl Mark {
    // Intersect a ray with exactly the same rounded, rotated outline used
    // for export. The first intersection is also correct for concave stars.
    fn connector_edge(&self, angle: f32) -> Point {
        let center = self.center();
        let ray = radial(angle, 1.);
        let mut last = (0., 0.);
        let mut nearest = f32::INFINITY;
        self.path(|start, to| {
            let segment = sub(to, last);
            let d = cross(ray, segment);
            if !start && d.abs() > 0.00001 {
                let origin = sub(last, center);
                let t = cross(origin, segment) / d;
                let u = cross(origin, ray) / d;
                if t >= 0. && (-0.001..=1.001).contains(&u) {
                    nearest = nearest.min(t);
                }
            }
            last = to;
        });
        if nearest.is_finite() {
            add(center, mul(ray, nearest))
        } else {
            center
        }
    }
    fn new_connection(&self) -> bool {
        matches!(self.tool, Tool::Arrow | Tool::DoubleArrow)
    }
    pub(in crate::desktop::board) fn has_bends(&self) -> bool {
        self.points.len() >= 2 && self.new_connection() && self.style.geometry.form != Some(Fun)
    }
    pub(in crate::desktop::board) fn refresh_anchor(&mut self, edits: &[Edit]) {
        if let Some(link) = self.style.geometry.link
            && let Some(Edit::Mark(host)) = edits.get(link.source)
            && host.seed == link.seed
            && self.points.len() >= 2
        {
            self.points[0] = host.connector_edge(link.direction(self, host));
        }
    }
    pub(in crate::desktop::board) fn place_bend(
        &mut self,
        before: &Mark,
        handle: usize,
        at: Point,
        region: Region,
        shift: bool,
    ) {
        let count = before.points.len();
        let i = if handle >= count {
            handle - count + 1
        } else {
            handle
        };
        let base = if i == 0 {
            before.points[1]
        } else {
            before.points[i - 1]
        };
        let p = if shift {
            editing::snapped(self.tool, base, at, region)
        } else {
            at
        };
        self.points.clone_from(&before.points);
        if (handle == 0 || handle + 1 == count)
            && !before.style.geometry.free[usize::from(handle != 0)]
        {
            let pivot = if handle == 0 {
                before.points[count - 1]
            } else {
                before.points[0]
            };
            let angle = direction(pivot, p) - direction(pivot, before.points[handle]);
            for pt in &mut self.points[1..count - 1] {
                *pt = editing::rotate(*pt, pivot, angle);
            }
        }
        if handle >= count {
            self.points.insert(i, p);
        } else {
            self.points[i] = p;
        }
    }
    fn mid_grips(&self) -> impl Iterator<Item = (usize, Point)> + '_ {
        self.points
            .windows(2)
            .enumerate()
            .map(|(i, p)| (i, mix(p[0], p[1], 0.5)))
    }
}
impl Link {
    fn direction(self, line: &Mark, host: &Mark) -> f32 {
        self.pin.map_or_else(
            || direction(host.center(), *line.points.last().unwrap()),
            |a| a + host.angle,
        )
    }
}
impl Board {
    fn hover_link(&self, at: Point, view: View) -> Option<(usize, Point)> {
        if !matches!(self.tool, Tool::Arrow | Tool::DoubleArrow) {
            return None;
        }
        self.active_marks().rev().find_map(|(i, m)| {
            if m.tool.slot() != Tool::Box
                || m.points.len() < 2
                || !m.contains_area(at, 5. / view.scale.0)
            {
                return None;
            }
            let edge = m.connector_edge(direction(m.center(), at));
            Some((i, edge))
        })
    }
    pub(in crate::desktop::board) fn drawing_link(&self, at: Point, view: View) -> bool {
        self.hover_link(at, view)
            .is_some_and(|(_, p)| dist(p, at) * view.scale.0 <= 9.)
    }
    pub(in crate::desktop::board) fn init_link(&self, m: &mut Mark, at: Point, view: View) {
        let g = &mut m.style.geometry;
        g.link = None;
        g.tail = None;
        g.free = [false; 2];
        g.ccw = None;
        g.offset = (0., 0.);
        g.zoom = 1.5;
        g.lens_radius = 1.;
        g.lens_link = lens::Connector::Gradient;
        if let Some((i, edge)) = self.hover_link(at, view)
            && dist(edge, at) * view.scale.0 <= 9.
            && let Edit::Mark(source) = &self.edits[i]
        {
            g.link = Some(Link {
                source: i,
                seed: source.seed,
                pin: None,
            });
        }
    }
    pub(super) fn select_link_source(&mut self, m: &Mark) {
        if let Some(link) = m.style.geometry.link
            && let Some(Edit::Mark(host)) = self.edits.get(link.source)
        {
            self.focused = vec![link.source];
            self.group_angle = host.angle;
            self.tool = host.tool;
            self.style = host.style;
            self.width = host.width;
            self.colors.remember(host);
        }
    }
    pub(in crate::desktop::board) fn sync_links(&mut self) {
        if !self
            .edits
            .iter()
            .any(|e| matches!(e,Edit::Mark(m) if m.style.geometry.link.is_some()))
        {
            return;
        }
        // Link sources are earlier slots in this bounded undo stack. Avoid
        // rebuilding a tree of every annotation at each handle callback.
        let mut active = [false; MAX_EDITS];
        for (i, _) in self.active_marks() {
            active[i] = true;
        }
        for i in 0..self.edits.len() {
            if !active[i] {
                continue;
            }
            let (prior, rest) = self.edits.split_at_mut(i);
            if let Edit::Mark(m) = &mut rest[0]
                && let Some(link) = m.style.geometry.link
                && link.source < i
                && active[link.source]
            {
                m.refresh_anchor(prior);
            }
        }
    }
    pub(in crate::desktop::board) fn pin_link(
        &mut self,
        index: usize,
        at: Point,
        start: Point,
        view: View,
    ) {
        if dist(at, start) * view.scale.0 < 4. {
            return;
        }
        let (prior, rest) = self.edits.split_at_mut(index);
        if let Edit::Mark(m) = &mut rest[0]
            && let Some(link) = &mut m.style.geometry.link
            && let Some(Edit::Mark(host)) = prior.get(link.source)
        {
            link.pin = Some(direction(host.center(), at) - host.angle);
        }
    }
    fn delete_grip(&self, at: Point, view: View) -> Option<(usize, Point)> {
        if !matches!(
            self.tool,
            Tool::Arrow | Tool::DoubleArrow | Tool::Line | Tool::Move
        ) {
            return None;
        }
        self.active_marks().rev().find_map(|(i, m)| {
            let link = m.style.geometry.link?;
            if !matches!(self.edits.get(link.source),Some(Edit::Mark(host)) if host.seed==link.seed)
            {
                return None;
            }
            let p = midpoint(m);
            (dist(p, at) * view.scale.0 <= 11.).then_some((i, p))
        })
    }
    pub(super) fn link_press(&mut self, at: Point, view: View) -> bool {
        if let Some((i, _)) = self.delete_grip(at, view) {
            self.record(Edit::Erase(vec![i]));
            self.focused.clear();
            self.last_click = None;
            return true;
        }
        let prev = self.geometry.handle_click.take();
        let Some((i, m)) = self.focused_mark() else {
            return false;
        };
        if m.has_bends()
            && let Some(k) = [0, m.points.len() - 1]
                .into_iter()
                .position(|k| dist(m.points[k], at) * view.scale.0 <= 6.)
        {
            if prev.is_some_and(|(index, handle, time)| {
                index == i && handle == k && time.elapsed() < Duration::from_millis(450)
            }) {
                let before = m.clone();
                if let Edit::Mark(m) = &mut self.edits[i] {
                    m.style.geometry.free[k] = !m.style.geometry.free[k];
                    self.style = m.style;
                }
                self.change(i, before);
                return true;
            }
            self.geometry.handle_click = Some((i, k, Instant::now()));
            return false;
        }
        if !m.has_bends()
            || !m.ticks.is_empty()
            || m.points.len() >= 5
            || m.points.iter().any(|&p| dist(p, at) * view.scale.0 <= 6.5)
        {
            return false;
        }
        let mid = m
            .mid_grips()
            .find(|&(_, p)| dist(p, at) * view.scale.0 <= 6.);
        if let Some((j, _)) = mid {
            self.drag = Some(Drag::Annotation(i, m.clone(), at, Some(m.points.len() + j)));
            return true;
        }
        false
    }
    pub(in crate::desktop::board) fn finish_bend(
        &mut self,
        i: usize,
        before: Mark,
        origin: Point,
        handle: usize,
    ) {
        if let Edit::Mark(m) = &mut self.edits[i] {
            let n = before.points.len();
            let k = if handle >= n { handle - n + 1 } else { handle };
            if k > 0 && k + 1 < m.points.len() {
                let [a, b, c] = [m.points[k - 1], m.points[k], m.points[k + 1]];
                let d = dist(b, origin);
                if d < 3. && dist(a, b) + dist(b, c) <= dist(a, c) + 1.5 {
                    m.points.remove(k);
                    if k < m.ticks.len() {
                        m.ticks.remove(k);
                    }
                }
            }
        }
        self.change(i, before);
    }
    pub(super) fn paint_links(&self, view: View, p: &mut Painter<'_>) {
        let green = Color::hex(0x34c759);
        if let Some((_, m)) = self.focused_mark()
            && m.has_bends()
        {
            for (k, i) in [0, m.points.len() - 1].into_iter().enumerate() {
                if m.style.geometry.free[k] {
                    let (x, y) = view.screen(m.points[i]);
                    let mut ring = Path::new();
                    ring.rounded_rect(Rect::new(x - 7., y - 7., 14., 14.), 7.);
                    p.stroke_path(&ring, cpui::StrokeStyle::new(2.), green.alpha(0.55));
                }
            }
            for (_, pt) in m
                .mid_grips()
                .filter(|_| m.ticks.is_empty() && m.points.len() < 5 && self.drag.is_none())
            {
                let at = view.screen(pt);
                let hot = self
                    .geometry
                    .pointer
                    .is_some_and(|cursor| dist(cursor, pt) * view.scale.0 <= 6.);
                dot(p, at, 5., Color::hex(0).alpha(0.1));
                dot(p, at, 4.75, WHITE);
                dot(p, at, 3.25, if hot { green } else { green.alpha(0.38) });
            }
        }
        if let Some(Drag::Draw(m, _)) = &self.drag
            && m.style.geometry.link.is_some()
        {
            dot(p, view.screen(m.points[0]), 5., green);
        }
        if self.drag.is_some() {
            return;
        }
        let Some(at) = self.geometry.pointer else {
            return;
        };
        if let Some((_, pt)) = self.delete_grip(at, view) {
            let (x, y) = view.screen(pt);
            let red = Color::hex(0xff3b30);
            dot(p, (x, y), 10., red);
            dot(p, (x, y), 8.5, WHITE);
            for s in [-4., 4.] {
                p.line((x - s, y - 4.), (x + s, y + 4.), 1.6, red);
            }
        } else if let Some((_, pt)) = self.hover_link(at, view) {
            let (x, y) = view.screen(pt);
            dot(p, (x, y), 8., WHITE);
            dot(p, (x, y), 6.5, green);
            p.line((x - 3.5, y), (x + 3.5, y), 1.5, WHITE);
            p.line((x, y - 3.5), (x, y + 3.5), 1.5, WHITE);
        }
    }
}
impl Board {
    // Copying a whole group must not leave the copy bound to the original.
    pub(in crate::desktop::board) fn rebind_pasted(&mut self, first: usize) {
        let mut hosts = std::collections::BTreeMap::new();
        for (i, e) in self.edits.iter_mut().enumerate().skip(first) {
            if let Edit::Mark(m) = e {
                if m.tool.slot() == Tool::Box {
                    let seed = mosaic::next_seed();
                    hosts.insert(m.seed, (i, seed));
                    m.seed = seed;
                } else if let Some(link) = m.style.geometry.link {
                    m.style.geometry.link = hosts.get(&link.seed).map(|&(source, seed)| Link {
                        source,
                        seed,
                        ..link
                    });
                }
            }
        }
    }
}
