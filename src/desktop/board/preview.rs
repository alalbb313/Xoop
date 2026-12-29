//! CPUI compares complete canvas nodes. Isolate the moving mark so a small
//! change does not invalidate the frozen desktop, toolbar and all prior ink.
use super::*;

impl Board {
    pub(super) fn draw_preview(&self, ui: &mut Ui<'_>, view: View) {
        if let Some(Drag::Draw(mark, _)) = &self.drag
            && mark.tool != Tool::Highlight
        {
            mark.preview(ui, view);
        }
    }
}

impl Mark {
    pub(super) fn preview_bounds(&self, view: View, scale: f32) -> Rect {
        let ((mut x, mut y), (mut right, mut bottom)) = match self.tool {
            Tool::Number => {
                let r = self.badge_extent();
                ((r.x, r.y), (r.right(), r.bottom()))
            }
            // Freehand samples bound the line, including soft-pen centers.
            Tool::Pen | Tool::Marker if self.angle == 0. => self.bounds(),
            _ => {
                let mut a = self.points[0];
                let mut b = a;
                self.path(|_, (u, v)| {
                    a = (a.0.min(u), a.1.min(v));
                    b = (b.0.max(u), b.1.max(v));
                });
                (a, b)
            }
        };
        if let Some(label) = self.measurement() {
            let pad = label.width * 3. + 4.;
            let r = label.text_extent().inset(-pad, -pad);
            x = x.min(r.x);
            y = y.min(r.y);
            right = right.max(r.right());
            bottom = bottom.max(r.bottom());
        }
        let (x, y) = view.screen((x, y));
        let (right, bottom) = view.screen((right, bottom));
        let outset = if self.sharp_join() { 5. } else { 1. };
        let pad = self.stroke_width() * view.scale.0.max(view.scale.1) * outset + 3.;
        // Translate on the physical pixel grid, including at 125% / 150%.
        let lo = |n: f32| ((n - pad) * scale).floor() / scale;
        let hi = |n: f32| ((n + pad) * scale).ceil() / scale;
        Rect::new(lo(x), lo(y), hi(right) - lo(x), hi(bottom) - lo(y))
    }

    pub(super) fn preview(&self, ui: &mut Ui<'_>, mut view: View) {
        let bounds = self.preview_bounds(view, ui.scale_factor());
        if self.tool.slot() == Tool::Pen
            && self.angle == 0.
            && self.points.len() >= 3
            && !self.dashed()
            && !self.solid_shape()
            && bounds.w * bounds.h > 256. * 1024.
            && self.preview_tiles(ui, view)
        {
            return;
        }
        view.bounds.x -= bounds.x;
        view.bounds.y -= bounds.y;
        overlay(ui, bounds, |p| self.draw(view, p));
    }

    // One long diagonal can span an entire 4K monitor. Keep tiles in
    // first-visit order so adding a segment doesn't renumber old canvases.
    // Each tile owns one clipped path, including every return to that tile:
    // translucent markers must blend only once even at self-intersections.
    fn preview_tiles(&self, ui: &mut Ui<'_>, view: View) -> bool {
        let scale = ui.scale_factor();
        let side = (192. * scale).round() / scale;
        let margin = self.stroke_width() * view.scale.0 * 0.5 + 3.;
        let mut tiles: Vec<Tile> = Vec::new();
        let mut index = std::collections::HashMap::new();
        let cell = |v: f32| (v / side).floor() as i32;
        let mut a = view.screen(self.points[0]);
        let mut work = 0;
        for (i, &point) in self.points.iter().enumerate().skip(1) {
            let b = view.screen(point);
            let left = cell(a.0.min(b.0) - margin);
            let right = cell(a.0.max(b.0) + margin);
            let top = cell(a.1.min(b.1) - margin);
            let bottom = cell(a.1.max(b.1) + margin);
            // Bound memory for extremely zoomed images and repeated jumps.
            work +=
                (i64::from(right) - i64::from(left) + 1) * (i64::from(bottom) - i64::from(top) + 1);
            if work > 32768 {
                return false;
            }
            for row in top..=bottom {
                for col in left..=right {
                    let k = *index.entry((col, row)).or_insert_with(|| {
                        let key = tiles.len();
                        tiles.push(Tile {
                            bounds: Rect::new(col as f32 * side, row as f32 * side, side, side),
                            last: 0,
                            path: Path::new(),
                        });
                        key
                    });
                    if k >= 512 {
                        return false;
                    }
                    let tile = &mut tiles[k];
                    let (x, y) = (tile.bounds.x, tile.bounds.y);
                    if tile.last == 0 || tile.last + 1 != i {
                        tile.path.move_to(a.0 - x, a.1 - y);
                    }
                    tile.path.line_to(b.0 - x, b.1 - y);
                    tile.last = i;
                }
            }
            a = b;
        }
        let color = Color::hex(self.color).alpha(self.alpha() as f32 / 255.);
        for Tile {
            bounds: Rect { x, y, w, h },
            path,
            ..
        } in tiles
        {
            ui.container(
                Style::row()
                    .absolute()
                    .left(x)
                    .top(y)
                    .size(w, h)
                    .overflow_hidden(),
            )
            .children(|ui| {
                ui.canvas(w, h)
                    .pointer_events_none()
                    .paint(|p| self.paint_stroke(&path, view, p, color));
            });
        }
        true
    }
}

struct Tile {
    bounds: Rect,
    last: usize,
    path: Path,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_marker_is_continuous_across_tile_seams_at_fractional_scale() {
        struct Scene(Mark, bool);
        impl cpui::App for Scene {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let view = View {
                    bounds: Rect::new(0., 0., 960., 560.),
                    scale: (1., 1.),
                };
                if self.1 {
                    self.0.preview(ui, view);
                } else {
                    ui.canvas(960., 560.).paint(|p| self.0.draw(view, p));
                }
            }
        }
        let mut scene = Scene(
            Mark {
                tool: Tool::Marker,
                points: vec![
                    (20., 100.),
                    (895., 100.),
                    (895., 500.),
                    (350., 500.),
                    (350., 60.),
                ],
                opacity: Some(77),
                width: 5.,
                color: 0xff272c,
                style: Default::default(),
                type_style: Default::default(),
                highlight: Default::default(),
                angle: 0.,
                ticks: vec![],
                seed: 1,
                label: String::new(),
            },
            false,
        );
        for scale in [1., 1.25, 1.5, 2.] {
            let mut cx = cpui::Context::new(cpui::Theme::dark());
            let mut target = cpui::Offscreen::new_transparent(960., 560., scale).unwrap();
            scene.1 = false;
            cx.frame(&mut target, &mut scene);
            let original = target.snapshot().pixels.to_vec();
            scene.1 = true;
            cx.frame(&mut target, &mut scene);
            let tiled = target.snapshot();
            let pixel = |x: usize, y: usize| {
                (y as f32 * scale) as usize * (960. * scale) as usize + (x as f32 * scale) as usize
            };
            for x in 30..880 {
                assert_eq!(original[pixel(x, 100)], tiled.pixels[pixel(x, 100)]);
            }
            for y in 80..490 {
                assert_eq!(original[pixel(350, y)], tiled.pixels[pixel(350, y)]);
            }
        }
    }

    #[test]
    fn small_preview_bounds_contain_the_stroke_at_fractional_dpi() {
        let mut b = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: RgbaImage::new(800, 600),
            },
            Action::Capture,
            false,
        )
        .unwrap();
        b.select(b.full());
        let size = (640., 480.);
        let view = View::new(size, b.full(), false, 0.);
        for tool in [
            Tool::Pen,
            Tool::Marker,
            Tool::Box,
            Tool::Ellipse,
            Tool::Arrow,
            Tool::Number,
            Tool::Mosaic,
        ] {
            b.command(tool);
            b.begin(view, &Toolbar::new(&b, size), (178., 146.));
            b.motion(view, (222., 200.));
            let Some(Drag::Draw(m, _)) = &b.drag else {
                panic!("{tool:?}")
            };
            let r = m.preview_bounds(view, 1.25);
            assert!(r.w * r.h < size.0 * size.1 / 2.);
            assert!((r.x * 1.25 - (r.x * 1.25).round()).abs() < 0.001);
            m.path(|_, pt| assert!(inside(r, view.screen(pt))));
            b.cancel_drag();
        }
    }
}
