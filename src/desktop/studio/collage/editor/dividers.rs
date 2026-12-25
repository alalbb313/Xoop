//! Split and layout tools. All pointer coordinates are local to the same
//! canvas used for annotation. Only committed changes schedule new previews.
mod anchor;
mod chrome;
mod clipboard;
mod input;
mod photo;
mod selection;
use selection::Flow;
mod position;
use position::{Grip, Position};
mod table;
use super::super::partition::{self, Grid, Group, Kind, Line, Point, Seam};
use super::*;
use cpui::CursorIcon;
use table::Table;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Handle {
    Split(usize, Option<usize>),
    Seam(Seam),
}
enum Drag {
    Place(Position),
    Marquee {
        start: Point,
        add: bool,
    },
    Draw {
        start: Point,
        shift: bool,
        split: bool,
    },
    Adjust {
        tile: usize,
        base: Group,
        handle: Handle,
        start: Point,
    },
}
#[derive(Clone, Copy)]
struct Tile {
    bounds: Rect,
    size: Point,
}
impl Tile {
    fn new(image: Rect, plan: &Plan, index: usize) -> Self {
        let (x, y, w, h) = plan.tiles[index];
        let (sx, sy) = (image.w / plan.size.0 as f32, image.h / plan.size.1 as f32);
        Self {
            bounds: Rect::new(
                image.x + x as f32 * sx,
                image.y + y as f32 * sy,
                w as f32 * sx,
                h as f32 * sy,
            ),
            size: (w as f32, h as f32),
        }
    }
    fn local(self, p: Point) -> Point {
        let r = self.bounds;
        (
            (p.0 - r.x) * self.size.0 / r.w,
            (p.1 - r.y) * self.size.1 / r.h,
        )
    }
    fn screen(self, p: Point) -> Point {
        let r = self.bounds;
        (r.x + p.0 * r.w / self.size.0, r.y + p.1 * r.h / self.size.1)
    }
    fn segment(self, line: Line) -> Line {
        line.map(|p| self.screen(p))
    }
    fn hit(self, group: &Group, point: Point, gap: f32) -> Option<Handle> {
        for (i, &line) in group.lines.iter().enumerate() {
            let line = self.segment(line.scaled(self.size));
            for (end, p) in [line.0, line.1].into_iter().enumerate() {
                if (p.0 - point.0).hypot(p.1 - point.1) <= 10. {
                    return Some(Handle::Split(i, Some(end)));
                }
            }
            if line.distance(point) <= 6. {
                return Some(Handle::Split(i, None));
            }
        }
        group
            .grid
            .as_ref()?
            .layout(self.size, gap)
            .1
            .into_iter()
            .find(|seam| self.segment(seam.line).distance(point) <= 6.)
            .map(Handle::Seam)
    }
    fn slot(self, group: &Group, point: Point, gap: f32) -> Option<usize> {
        let p = self.local(point);
        if p.0 < 0. || p.1 < 0. || p.0 > self.size.0 || p.1 > self.size.1 {
            return None;
        }
        group
            .cells(self.size, gap)
            .iter()
            .position(|poly| partition::inside(poly, p))
    }
}
#[derive(Default)]
pub(in super::super) struct Divider {
    mode: Option<bool>,
    anchors: anchor::AnchorMode,
    anchor: Option<(usize, Point)>,
    pick_buttons: Vec<(usize, usize, Rect)>,
    no_selection: bool,
    extra: Vec<usize>,
    photo: Option<usize>,
    canvas_focus: bool,
    clipboard: clipboard::Clipboard,
    marquee_result: Option<(Rect, bool)>,
    photo_preview: Option<photo::Preview>,
    motion: Option<photo::Motion>,
    pub(super) locked: bool,
    kind: Kind,
    counts: Option<[u32; 2]>,
    drag: Option<Drag>,
    previous: Option<Point>,
    table: Option<Table>,
    viewport: Option<(Rect, Rect)>,
    pub(in super::super) pick: Option<Destination>,
    undo: Vec<Vec<Part>>,
    redo: Vec<Vec<Part>>,
    sources: Vec<(usize, u8)>,
}
impl Divider {
    pub(super) fn select_mode(&mut self, split: bool) {
        let next = (self.mode != Some(split)).then_some(split);
        self.leave();
        self.mode = next;
    }
    pub(super) fn mode(&self) -> Option<bool> {
        self.mode
    }
    pub(super) fn leave(&mut self) {
        self.mode = None;
        self.photo = None;
        self.photo_preview = None;
        self.motion = None;
        self.drag = None;
        self.previous = None;
        self.table = None;
    }
    pub(super) fn can_split(&self, parts: &[Part], selected: usize) -> bool {
        self.extra.is_empty()
            && !self.no_selection
            && parts.get(selected).is_some_and(|p| p.group.grid.is_none())
    }
    pub(super) fn reset(&mut self, parts: &mut [Part]) {
        *self = Self::default();
        if parts
            .iter()
            .any(|p| !p.group.plain() || p.placement.is_some())
        {
            self.sources = Self::source_ids(parts);
            self.remember(parts);
        }
        for p in parts {
            p.group = Default::default();
            p.placement = None;
        }
    }
    pub(in super::super) fn forget_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.sources.clear();
        self.extra.clear();
        self.photo = None;
        self.photo_preview = None;
        self.motion = None;
        self.no_selection = false;
    }
    fn remember(&mut self, parts: &[Part]) {
        if self.undo.len() >= 32 {
            self.undo.remove(0);
        }
        self.undo.push(parts.to_vec());
        self.redo.clear();
    }
    fn source_ids(parts: &[Part]) -> Vec<(usize, u8)> {
        parts
            .iter()
            .map(|p| (Arc::as_ptr(&p.image) as usize, p.turns))
            .collect()
    }
    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub(super) fn undo(&mut self, parts: &mut Vec<Part>) -> bool {
        let Some(old) = self.undo.pop() else {
            return false;
        };
        self.redo.push(std::mem::replace(parts, old));
        self.sources = Self::source_ids(parts);
        self.leave();
        self.extra.clear();
        true
    }
    pub(super) fn redo(&mut self, parts: &mut Vec<Part>) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(parts, next));
        self.sources = Self::source_ids(parts);
        self.leave();
        self.extra.clear();
        true
    }
    pub(in super::super) fn drop_target(
        &self,
        parts: &[Part],
        design: Design,
        point: Option<Point>,
        stretch: bool,
    ) -> Option<Destination> {
        let (viewport, image) = self.viewport?;
        let (x, y) = point?;
        if x < viewport.x || y < viewport.y || x >= viewport.right() || y >= viewport.bottom() {
            return None;
        }
        let plan = design.plan(parts).ok()?;
        let pt = (x - viewport.x, y - viewport.y);
        let (tile, cell) = Self::hit(parts, &plan, image, pt, design.gap as f32)?;
        Some(Destination {
            tile,
            cell,
            stretch,
        })
    }
    fn hit(
        parts: &[Part],
        plan: &Plan,
        image: Rect,
        pt: Point,
        gap: f32,
    ) -> Option<(usize, usize)> {
        parts.iter().enumerate().rev().find_map(|(i, p)| {
            let tile = Tile::new(image, plan, i);
            tile.slot(&p.group, pt, gap).map(|k| (i, k))
        })
    }
    fn commit_split(
        &mut self,
        parts: &mut [Part],
        plan: &Plan,
        image: Rect,
        line: Line,
        selected: &mut usize,
        gap: f32,
    ) -> bool {
        let mid = ((line.0.0 + line.1.0) * 0.5, (line.0.1 + line.1.1) * 0.5);
        let hit = Self::hit(parts, plan, image, mid, gap).map(|v| v.0);
        let first = (!self.no_selection).then_some(*selected);
        for i in first.into_iter().chain(hit).chain(0..parts.len()) {
            let Some(part) = parts.get(i) else {
                continue;
            };
            if part.group.grid.is_some() {
                continue;
            }
            let tile = Tile::new(image, plan, i);
            let Some(cut) = part.group.crossing(line.map(|p| tile.local(p)), tile.size) else {
                continue;
            };
            let mut group = part.group.clone();
            let mut lines = group.lines.clone();
            lines.push(cut);
            if !group.recut(lines, tile.size, gap) {
                return false;
            }
            self.remember(parts);
            parts[i].group = group;
            *selected = i;
            self.no_selection = false;
            return true;
        }
        false
    }
    fn create(
        &mut self,
        parts: &mut Vec<Part>,
        design: Design,
        rect: Rect,
        image: Rect,
        plan: Option<&Plan>,
        scale: f32,
        dark: bool,
    ) -> bool {
        let (w, h) = (
            (rect.w / scale).round() as u32,
            (rect.h / scale).round() as u32,
        );
        if w < 8 || h < 8 || parts.len() >= MAX_CONTAINERS || w as u64 * h as u64 > MAX_PIXELS {
            return false;
        }
        let tone = if dark { 35 } else { 242 };
        let mut p = Part::new(
            tr("布局").to_owned(),
            RgbaImage::from_pixel(1, 1, Rgba([tone, tone, tone, 255])),
        );
        p.blank = Some((w, h));
        let layout = Grid::new(self.kind, self.counts.unwrap_or_else(|| self.kind.counts()));
        p.group
            .layout(layout, (w as f32, h as f32), design.gap as f32);
        let index = parts.len();
        if !self.set_position(parts, design, plan, image, scale, index, rect, Some(p)) {
            return false;
        }
        self.clear_selection();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_stroke_crossing_multiple_images_chooses_selection_and_replays() {
        let mut parts = vec![Part::new("x".into(), RgbaImage::new(200, 100)); 2];
        let design = Design {
            layout: Layout::Horizontal,
            ..Default::default()
        };
        let plan = design.plan(&parts).unwrap();
        let image = Rect::new(3., 7., 200., 50.);
        let mut divider = Divider::default();
        let mut selected = 1;
        let line = Line((-20., 32.), (224., 32.));
        assert!(divider.commit_split(&mut parts, &plan, image, line, &mut selected, 0.));
        assert!(parts[0].group.plain());
        let tile = Tile::new(image, &plan, 1);
        assert_eq!(
            tile.hit(&parts[1].group, (103., 32.), 0.),
            Some(Handle::Split(0, Some(0)))
        );
        assert_eq!(
            tile.hit(&parts[1].group, (150., 32.), 0.),
            Some(Handle::Split(0, None))
        );
        assert_eq!(tile.slot(&parts[1].group, (150., 32.), 12.), None);
        assert!(divider.undo(&mut parts));
        assert!(parts[1].group.plain());
        assert!(divider.redo(&mut parts));
        assert_eq!(parts[1].group.lines.len(), 1);
    }
    #[test]
    fn a_local_band_seam_cannot_be_grabbed_from_the_opposite_band() {
        let tile = Tile {
            bounds: Rect::new(20., 40., 200., 100.),
            size: (400., 200.),
        };
        let mut group = Group::default();
        assert!(group.layout(Grid::new(Kind::TopBottom, [2, 1]), tile.size, 0.));
        assert!(matches!(tile.hit(&group,(120.,55.),0.),Some(Handle::Seam(s)) if s.vertical));
        assert_eq!(tile.hit(&group, (120., 115.), 0.), None);
        let mut parts = vec![Part::new("x".into(), RgbaImage::new(400, 200))];
        parts[0].group = group;
        assert!(!Divider::default().can_split(&parts, 0));
    }
}
