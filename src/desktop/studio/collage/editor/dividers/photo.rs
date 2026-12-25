//! The image frame is independent of the container's clipping polygon.
use super::partition::Fill;
use super::*;
use std::f32::consts::PI;

#[derive(Clone, Copy)]
enum Action {
    Move,
    Rotate,
    Resize(Grip),
}
impl Action {
    fn cursor(self) -> CursorIcon {
        match self {
            Self::Move => CursorIcon::Move,
            Self::Rotate => CursorIcon::Crosshair,
            Self::Resize(g) => g.cursor(),
        }
    }
}
pub(super) struct Motion {
    origin: Point,
    base: Fill,
    action: Action,
    previous: Point,
    saved: bool,
}
fn rotate((x, y): Point, a: f32) -> Point {
    let (s, c) = a.sin_cos();
    (x * c - y * s, x * s + y * c)
}
pub(super) struct Frame {
    center: Point,
    half: Point,
    angle: f32,
}
impl Frame {
    pub fn new(tile: Tile, f: &Fill) -> Self {
        let r = f.frame;
        let t = tile.bounds;
        Self {
            center: (t.x + (r.x + r.w * 0.5) * t.w, t.y + (r.y + r.h * 0.5) * t.h),
            half: (r.w * t.w * 0.5, r.h * t.h * 0.5),
            angle: f.angle,
        }
    }
    fn local(&self, p: Point) -> Point {
        rotate((p.0 - self.center.0, p.1 - self.center.1), -self.angle)
    }
    fn corners(&self) -> [Point; 4] {
        [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, y)| {
            let d = rotate((self.half.0 * x, self.half.1 * y), self.angle);
            (self.center.0 + d.0, self.center.1 + d.1)
        })
    }
    pub fn bounds(&self) -> Rect {
        partition::bounds(&self.corners())
    }
    fn hit(&self, p: Point, inside_cell: bool) -> Option<Action> {
        let (x, y) = self.local(p);
        let (w, h) = self.half;
        let grab = Grip(if x < 0. { -1 } else { 1 }, if y < 0. { -1 } else { 1 });
        let (dx, dy) = (x.abs() - w, y.abs() - h);
        if dx.abs() <= 6. && dy.abs() <= 6. {
            return Some(Action::Resize(grab));
        }
        if (dx > 0. || dy > 0.) && dx.hypot(dy) <= 18. {
            return Some(Action::Rotate);
        }
        if dx <= 0. && dy <= 0. {
            if dx >= -6. {
                return Some(Action::Resize(Grip(grab.0, 0)));
            }
            if dy >= -6. {
                return Some(Action::Resize(Grip(0, grab.1)));
            }
        }
        inside_cell.then_some(Action::Move)
    }
    pub fn paint(&self, p: &mut cpui::Painter<'_>) {
        let corners = self.corners();
        let mut path = cpui::Path::new();
        path.move_to(corners[0].0, corners[0].1);
        for &(x, y) in &corners[1..] {
            path.line_to(x, y);
        }
        path.close();
        p.stroke_path(
            &path,
            cpui::StrokeStyle::new(1.).dash(&[4., 3.], 0.),
            chrome::ACTIVE,
        );
        for corner in corners {
            chrome::dot(p, corner);
        }
    }
}

fn scale(f: &mut Fill, k: f32, l: f32) {
    let frame = &mut f.frame;
    let (w, h) = (frame.w * k, frame.h * l);
    frame.x += (frame.w - w) * 0.5;
    frame.y += (frame.h - h) * 0.5;
    frame.w = w;
    frame.h = h;
}
fn zoom(f: &mut Fill, k: f32, min: f32, max: f32) {
    let next = (f.zoom * k).clamp(min, max);
    let factor = next / f.zoom;
    scale(f, factor, factor);
    f.zoom = next;
}
impl Motion {
    fn update(&self, tile: Tile, at: Point, shift: bool, cell: Rect) -> Fill {
        let mut next = self.base.clone();
        let frame = Frame::new(tile, &next);
        let (x0, y0) = frame.local(self.origin);
        let (x1, y1) = frame.local(at);
        match self.action {
            Action::Move => {
                next.frame.x += (at.0 - self.origin.0) / tile.bounds.w;
                next.frame.y += (at.1 - self.origin.1) / tile.bounds.h;
                if !shift && next.angle.abs() < 0.0001 {
                    let r = Frame::new(tile, &next).bounds();
                    let snap = |a: f32, b: f32| {
                        if a.abs() <= 6. && a.abs() <= b.abs() {
                            a
                        } else if b.abs() <= 6. {
                            b
                        } else {
                            0.
                        }
                    };
                    next.frame.x += snap(cell.x - r.x, cell.right() - r.right()) / tile.bounds.w;
                    next.frame.y += snap(cell.y - r.y, cell.bottom() - r.bottom()) / tile.bounds.h;
                }
            }
            Action::Rotate => {
                let mut angle = next.angle + y1.atan2(x1) - y0.atan2(x0);
                if shift {
                    let unit = PI / 12.;
                    angle = (angle / unit).round() * unit;
                }
                next.angle = angle % (PI * 2.);
            }
            Action::Resize(Grip(dx, dy)) => {
                let ratio = |old: f32, new: f32| {
                    if old.abs() <= 1. {
                        1.
                    } else {
                        (new / old).abs()
                    }
                };
                if shift {
                    let stretch = |old: f32, k: f32| (old * k).clamp(0.05, 12.) / old;
                    let k = if dx != 0 {
                        stretch(next.frame.w, ratio(x0, x1))
                    } else {
                        1.
                    };
                    let l = if dy != 0 {
                        stretch(next.frame.h, ratio(y0, y1))
                    } else {
                        1.
                    };
                    scale(&mut next, k, l);
                } else {
                    let k = if dx == 0 {
                        ratio(y0, y1)
                    } else if dy == 0 {
                        ratio(x0, x1)
                    } else {
                        ratio(x0.hypot(y0), x1.hypot(y1))
                    };
                    zoom(&mut next, k, 0.05, 10.);
                }
            }
        }
        next
    }
}
impl Divider {
    pub(in super::super) fn uses_wheel(&self) -> bool {
        self.photo.is_some()
    }
    pub(super) fn adjust_photo(
        &mut self,
        parts: &mut [Part],
        selected: usize,
        cell: usize,
        tile: Tile,
        target: Option<(usize, usize)>,
        point: Option<Point>,
        gap: f32,
        ui: &mut Ui<'_>,
        response: &cpui::Response,
    ) -> bool {
        let inside = target == Some((selected, cell));
        let base = parts[selected].photo(cell);
        let hot = point
            .filter(|_| response.hovered())
            .and_then(|pt| Frame::new(tile, &base).hit(pt, inside));
        if response.hovered()
            && self.motion.is_none()
            && ui.input().scroll != 0.
            && !ui.input().command
        {
            let mut next = base;
            zoom(
                &mut next,
                if ui.input().scroll > 0. { 1.1 } else { 0.9 },
                0.2,
                5.,
            );
            self.remember(parts);
            parts[selected].set_photo(next);
            return true;
        }
        if let Some(action) = hot {
            ui.set_cursor(action.cursor());
        }
        if self.motion.is_none()
            && ui.input().pressed
            && (response.pressed() || response.clicked())
            && let Some(pt) = point
        {
            if let Some(action) = hot {
                self.motion = Some(Motion {
                    origin: pt,
                    previous: pt,
                    base,
                    action,
                    saved: false,
                });
            } else {
                self.photo = None;
                self.photo_preview = None;
                ui.request_repaint();
            }
        }
        let mut changed = false;
        if let Some(mut motion) = self.motion.take() {
            ui.set_cursor(motion.action.cursor());
            if let Some(pt) = point
                && pt != motion.previous
                && let Some(poly) = parts[selected].group.cells(tile.size, gap).get(cell)
            {
                let r = partition::bounds(poly);
                let a = tile.screen((r.x, r.y));
                let b = tile.screen((r.right(), r.bottom()));
                let next = motion.update(
                    tile,
                    pt,
                    ui.input().shift,
                    Rect::new(a.0, a.1, b.0 - a.0, b.1 - a.1),
                );
                if !motion.saved {
                    self.remember(parts);
                    motion.saved = true;
                }
                motion.previous = pt;
                parts[selected].set_photo(next);
                changed = true;
            }
            if ui.input().down && !ui.input().released {
                self.motion = Some(motion);
            }
        }
        changed
    }
}

#[derive(PartialEq)]
struct PreviewKey {
    source: (usize, u8, bool),
    cell: usize,
    frame: Rect,
    origin: Rect,
    region: Rect,
    angle: f32,
    moving: bool,
    gap: u32,
    radius: u32,
    background: u32,
    opacity: u32,
}
pub(super) struct Preview {
    key: PreviewKey,
    image: Bitmap,
}

impl Divider {
    pub(super) fn show_photo(
        &mut self,
        ui: &mut Ui<'_>,
        part: &Part,
        cell: usize,
        tile: Tile,
        design: Design,
        canvas: Rect,
    ) {
        let photo = part.photo(cell);
        let frame = Frame::new(tile, &photo);
        let moving = self.motion.is_some();
        let mut region = frame.bounds();
        if moving {
            region = partition::bounds(&[
                (region.x, region.y),
                (region.right(), region.bottom()),
                (tile.bounds.x, tile.bounds.y),
                (tile.bounds.right(), tile.bounds.bottom()),
            ]);
        }
        let region = region.intersect(Rect::new(0., 0., canvas.w, canvas.h));
        if region.w <= 0. || region.h <= 0. {
            return;
        }
        let key = PreviewKey {
            source: photo.preview_key(),
            cell,
            frame: photo.frame,
            origin: tile.bounds,
            region,
            angle: photo.angle,
            moving,
            gap: design.gap,
            radius: design.radius,
            background: design.background,
            opacity: design.opacity,
        };
        if !self.photo_preview.as_ref().is_some_and(|p| p.key == key) {
            let t = tile.bounds;
            let uv = Rect::new(
                (region.x - t.x) / t.w,
                (region.y - t.y) / t.h,
                region.w / t.w,
                region.h / t.h,
            );
            let Some(poly) = part
                .group
                .cells(tile.size, design.gap as f32)
                .into_iter()
                .nth(cell)
            else {
                return;
            };
            self.photo_preview = photo
                .preview(uv, tile.size, poly, design, (region.w, region.h), moving)
                .map(|image| Preview { key, image });
        }
        if let Some(preview) = &self.photo_preview {
            ui.container(
                Style::row()
                    .absolute()
                    .left(region.x)
                    .top(region.y)
                    .size(region.w, region.h),
            )
            .children(|ui| {
                ui.image(&preview.image).size(region.w, region.h);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translating_a_photo_does_not_move_its_mask_or_its_neighbours() -> Result<()> {
        let tile = Tile {
            bounds: Rect::new(10., 20., 160., 80.),
            size: (160., 80.),
        };
        let mut part = Part::new(
            "source".into(),
            RgbaImage::from_fn(160, 80, |x, y| Rgba([x as u8, y as u8, 0, 255])),
        );
        assert!(
            part.group
                .recut(vec![Line((0.5, 0.), (0.5, 1.))], tile.size, 0.)
        );
        let motion = Motion {
            origin: (40., 50.),
            previous: (40., 50.),
            base: part.photo(0),
            action: Action::Move,
            saved: false,
        };
        part.set_photo(motion.update(tile, (56., 50.), true, tile.bounds));
        assert_eq!(
            partition::source_pixels(std::slice::from_ref(&part), None),
            160 * 80
        );
        for preview in [false, true] {
            let img = compose(std::slice::from_ref(&part), Design::default(), preview)?;
            assert_eq!(img[(40, 30)].0, [24, 30, 0, 255]);
            assert_eq!(img[(120, 30)].0, [120, 30, 0, 255]);
        }
        Ok(())
    }

    #[test]
    fn wheel_zoom_stays_centered_and_rotation_snaps_in_fifteen_degree_steps() {
        let tile = Tile {
            bounds: Rect::new(0., 0., 160., 80.),
            size: (160., 80.),
        };
        let part = Part::new("source".into(), RgbaImage::new(160, 80));
        let mut fill = part.photo(0);
        zoom(&mut fill, 100., 0.2, 5.);
        assert_eq!(fill.zoom, 5.);
        zoom(&mut fill, 0.001, 0.2, 5.);
        assert_eq!(fill.zoom, 0.2);
        let center = Frame::new(tile, &fill).center;
        assert!((center.0 - 80.).abs() < 0.001 && (center.1 - 40.).abs() < 0.001);
        let motion = Motion {
            origin: (160., 40.),
            previous: (160., 40.),
            base: fill,
            action: Action::Rotate,
            saved: false,
        };
        let next = motion.update(tile, (160., 64.), true, tile.bounds);
        assert!((next.angle - PI / 12.).abs() < 0.001);
    }
}
