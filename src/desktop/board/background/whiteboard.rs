//! WinCap demoBoard mode. Positions are stored in native pixels so
//! a page can be revisited and captured at its original resolution.
use super::*;

#[derive(Clone)]
pub(in crate::desktop::board) struct Layout {
    generation: u64,
    page: usize,
    rect: Rect,
}

#[derive(Default)]
pub(super) struct State {
    pub generation: u64,
    pub color: Option<u32>,
    pub opacity: u8,
    pub adjust: bool,
    pub image: Option<Bitmap>,
    rects: Vec<Option<Rect>>,
    drag: Option<(u8, Layout)>,
    view: Option<View>,
}
impl State {
    pub(super) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub(super) fn new_deck(&mut self, n: usize) {
        self.generation = self.generation.wrapping_add(1);
        self.rects = vec![None; n];
        self.image = None;
        self.color = None;
        self.adjust = false;
        self.drag = None;
    }
    pub(super) fn set_image(&mut self, index: usize, image: Bitmap, (w, h): (u32, u32)) {
        let (a, b) = image.size();
        self.rects[index].get_or_insert(Rect::new(
            (w as f32 - a as f32) * 0.5,
            (h as f32 - b as f32) * 0.5,
            a as f32,
            b as f32,
        ));
        self.image = Some(image);
        self.drag = None;
    }
}

fn edge(r: Rect, (x, y): Point) -> u8 {
    if !inside(r.inset(-10., -10.), (x, y)) {
        return 0;
    }
    let hit = |v: f32| u8::from(v.abs() <= 10.);
    hit(x - r.x) | hit(y - r.y) << 1 | hit(x - r.right()) << 2 | hit(y - r.bottom()) << 3
}
fn resize(r: Rect, edges: u8, (x, y): Point, (w, h): Point) -> Rect {
    let (a, b, c, d) = (
        if edges & 1 != 0 {
            x.min(r.right() - 80.)
        } else {
            r.x
        },
        if edges & 2 != 0 {
            y.min(r.bottom() - 80.)
        } else {
            r.y
        },
        if edges & 4 != 0 {
            x.max(r.x + 80.)
        } else {
            r.right()
        },
        if edges & 8 != 0 {
            y.max(r.y + 80.)
        } else {
            r.bottom()
        },
    );
    let (l, t) = (a.clamp(0., w), b.clamp(0., h));
    Rect::new(
        l,
        t,
        (c.clamp(0., w) - l).max(1.),
        (d.clamp(0., h) - t).max(1.),
    )
}
fn logical(v: View, r: Rect) -> Rect {
    let (x, y) = v.screen((r.x, r.y));
    Rect::new(x, y, r.w * v.scale.0, r.h * v.scale.1)
}

fn chip((w, h): Point, index: usize, n: usize) -> Rect {
    let width = ((w * 0.8 + 4.) / n as f32 - 4.).clamp(14., 26.);
    let start = (w - ((width + 4.) * n as f32 - 4.)) * 0.5;
    Rect::new(start + (width + 4.) * index as f32, h - 34., width, 20.)
}

fn page_at(size: Point, count: usize, p: Point) -> Option<usize> {
    if count < 2 {
        return None;
    }
    let first = chip(size, 0, count);
    let i = ((p.0 - first.x) / (first.w + 4.)).floor() as usize;
    (i < count && inside(chip(size, i, count), p)).then_some(i)
}

impl Board {
    pub(in crate::desktop) fn initial_whiteboard(&mut self, white: bool) {
        self.board_color(if white { 0xffffff } else { 0 });
    }
    pub(in crate::desktop::board) fn whiteboard_active(&self) -> bool {
        self.backdrop.state.color.is_some()
            || self.backdrop.state.image.is_some()
            || self.showing_deck()
    }
    pub(in crate::desktop::board) fn whiteboard_adjusting(&self) -> bool {
        self.backdrop.state.adjust && !self.showing_deck()
    }
    pub(in crate::desktop::board) fn toggle_whiteboard(&mut self) {
        self.media_live();
        if self.backdrop.open {
            self.close_whiteboard_panel();
            return;
        }
        if !self.whiteboard_active() {
            self.initial_whiteboard(true);
        }
        self.backdrop.open = true;
        self.backdrop.panel = Default::default();
        // Keep the fading pen off the background resize handles, then
        // restore it only when the whiteboard properties are dismissed.
        if self.tool == Tool::Laser {
            self.tool = Tool::Move;
            self.backdrop.restore_laser = true;
        }
    }
    pub(in crate::desktop::board) fn close_whiteboard_panel(&mut self) {
        self.backdrop.open = false;
        self.backdrop.panel = Default::default();
        if std::mem::take(&mut self.backdrop.restore_laser) && self.tool == Tool::Move {
            self.tool = Tool::Laser;
        }
    }
    pub(super) fn board_color(&mut self, rgb: u32) {
        self.media_live();
        self.stop_presentation();
        self.backdrop.pending = None;
        self.backdrop.paths.clear();
        self.backdrop.page = 0;
        let b = &mut self.backdrop.state;
        if b.color.is_none() {
            b.new_deck(1);
            let (w, h) = self.source.size();
            b.rects[0] = Some(Rect::new(0., 0., w as f32, h as f32));
            if b.opacity == 0 {
                b.opacity = 100;
            }
        }
        b.color = Some(rgb);
        self.copy_error = None;
    }
    pub(in crate::desktop::board) fn swap_backdrop(&mut self, layout: &mut Layout) {
        let b = &mut self.backdrop.state;
        if b.generation == layout.generation
            && let Some(Some(current)) = b.rects.get_mut(layout.page)
        {
            std::mem::swap(current, &mut layout.rect);
        }
    }
    fn board_rect(&self) -> Option<Rect> {
        if self.showing_deck() || self.media.snapshot_active() {
            return None;
        }
        self.backdrop
            .state
            .rects
            .get(self.backdrop.page)
            .copied()
            .flatten()
    }
    pub(in crate::desktop::board) fn background_contains(&self, p: Point) -> bool {
        let Some((r, view)) = self.board_rect().zip(self.backdrop.state.view) else {
            return false;
        };
        // A page indicator may lie over bare desktop for a small image.
        // Likewise, the outer half of a resize handle must remain clickable.
        // Keep ownership through release even when dragging beyond the edge.
        let r = logical(view, r);
        self.backdrop.state.dragging()
            || inside(r, p)
            || if self.whiteboard_adjusting() {
                edge(r, p) != 0
            } else {
                page_at((view.bounds.w, view.bounds.h), self.backdrop.paths.len(), p).is_some()
            }
    }

    pub(super) fn whiteboard_input(&mut self, ui: &mut Ui<'_>) -> bool {
        if self.media.snapshot_active() {
            return false;
        }
        if !self.backdrop.state.dragging() && self.backdrop.open && self.board_panel_input(ui) {
            return true;
        }
        if ui.input().secondary {
            if self.whiteboard_adjusting() {
                self.backdrop.state.adjust = false;
                self.backdrop.state.drag = None;
                return true;
            }
            if self.backdrop.open {
                self.close_whiteboard_panel();
                return true;
            }
        }
        let Some(rect) = self.board_rect() else {
            return false;
        };
        let size = ui.window_size();
        let pointer = ui.pointer();
        let view = View::new(size, self.full(), false, 0.);
        let input = ui.input();
        let page = self.backdrop.page;
        let b = &mut self.backdrop.state;
        if let Some((edges, layout)) = &b.drag {
            if input.cancel || !(input.down || input.pressed || input.released) {
                b.rects[page] = Some(layout.rect);
                b.drag = None;
                return true;
            }
            if let Some(pos) = pointer {
                let r = resize(logical(view, layout.rect), *edges, pos, size);
                let (x, y) = view.pixel((r.x, r.y));
                b.rects[page] = Some(Rect::new(x, y, r.w / view.scale.0, r.h / view.scale.1));
            }
            if input.released {
                let (_, layout) = b.drag.take().unwrap();
                if Some(layout.rect) != b.rects[page] {
                    self.record(Edit::Backdrop(layout));
                }
            }
            return true;
        }

        let Some(pos) = pointer else { return false };
        if Toolbar::new(self, size).contains(pos) || self.media.contains(pos, size) {
            return false;
        }
        if self.whiteboard_adjusting() {
            let edges = edge(logical(view, rect), pos);
            if edges != 0 {
                let icon = match edges {
                    1 | 4 => CursorIcon::ResizeHorizontal,
                    2 | 8 => CursorIcon::ResizeVertical,
                    3 | 12 => CursorIcon::ResizeNwse,
                    _ => CursorIcon::ResizeNesw,
                };
                if input.pressed {
                    let b = &mut self.backdrop.state;
                    b.drag = Some((
                        edges,
                        Layout {
                            generation: b.generation,
                            page,
                            rect,
                        },
                    ));
                }
                ui.set_cursor(icon);
                return true;
            }
        } else if let Some(i) = page_at(size, self.backdrop.paths.len(), pos) {
            if input.pressed && i != page && self.backdrop.pending.is_none() {
                self.load_slide(ui, i, None);
            }
            ui.set_cursor(CursorIcon::Pointer);
            return true;
        }
        if input.pressed && self.backdrop.open && !self.whiteboard_adjusting() {
            self.close_whiteboard_panel();
        }
        false
    }

    pub(in crate::desktop::board) fn paint_background(
        &mut self,
        ui: &mut Ui<'_>,
        view: View,
    ) -> bool {
        self.backdrop.state.view = Some(view);
        let Some(area) = self.board_rect() else {
            return false;
        };
        let r = logical(view, area);
        let b = &self.backdrop.state;
        let size = ui.window_size();
        let (w, h) = size;
        // A minimally opaque canvas remains interactive in the uncovered area.
        ui.canvas(w, h)
            .paint(|p| p.rect(view.bounds, Color::hex(0).alpha(1. / 255.)));
        if let Some(color) = b.color {
            overlay(ui, r, |p| {
                p.rect(
                    Rect::new(0., 0., r.w, r.h),
                    Color::hex(color).alpha(b.opacity as f32 / 100.),
                )
            });
        } else if let Some(image) = &b.image {
            ui.container(Style::row().absolute().left(r.x).top(r.y).size(r.w, r.h))
                .children(|ui| {
                    ui.image(image).size(r.w, r.h);
                });
        }
        if b.adjust {
            let bw = 2.;
            for side in [
                Rect::new(r.x, r.y, r.w, bw),
                Rect::new(r.x, r.bottom() - bw, r.w, bw),
                Rect::new(r.x, r.y, bw, r.h),
                Rect::new(r.right() - bw, r.y, bw, r.h),
            ] {
                overlay(ui, side, |p| {
                    p.rect(Rect::new(0., 0., side.w, side.h), Color::hex(0x34c759))
                });
            }
        }
        let n = self.backdrop.paths.len();
        if n > 1 {
            let page = self.backdrop.page;
            overlay(ui, Rect::new(0., h - 34., w, 20.), |p| {
                for i in 0..n {
                    let mut r = chip(size, i, n);
                    r.y = 0.;
                    if r.right() < 0. || r.x > w {
                        continue;
                    }
                    p.rounded(
                        r,
                        10.,
                        if i == page {
                            Color::hex(0x34c759)
                        } else {
                            Color::hex(0).alpha(0.55)
                        },
                    );
                    let f = Font::ui(11.);
                    let t = (i + 1).to_string();
                    let tw = p.measure(f, &t);
                    p.text(f, (r.x + (r.w - tw) * 0.5, 3.), t, WHITE);
                }
            });
        }
        true
    }

    // Used by video and still export. The editor chrome and page indicators
    // are intentionally absent. Ordinary pointer movement never allocates this.
    pub(in crate::desktop::board) fn whiteboard_frame(&self) -> Option<Bitmap> {
        let r = self.board_rect()?;
        let (w, h) = self.source.size();
        let b = &self.backdrop.state;
        let (x, y) = (r.x.round() as i64, r.y.round() as i64);
        let mut frame = RgbaImage::new(w, h);
        let (a, d) = (r.w.round().max(1.) as u32, r.h.round().max(1.) as u32);
        if let Some(rgb) = b.color {
            let [_, red, green, blue] = rgb.to_be_bytes();
            let color = Rgba([
                red,
                green,
                blue,
                ((b.opacity as u32 * 255 + 50) / 100) as u8,
            ]);
            for row in frame.rows_mut().skip(y.max(0) as usize).take(d as usize) {
                for px in row.skip(x.max(0) as usize).take(a as usize) {
                    *px = color;
                }
            }
        } else if let Some(image) = &b.image {
            let (iw, ih) = image.size();
            let src = image::ImageBuffer::<Rgba<u8>, _>::from_raw(iw, ih, image.rgba())?;
            if (a, d) == (iw, ih) {
                image::imageops::overlay(&mut frame, &src, x, y);
            } else {
                let scaled =
                    image::imageops::resize(&src, a, d, image::imageops::FilterType::Triangle);
                image::imageops::overlay(&mut frame, &scaled, x, y);
            }
        }
        Bitmap::from_rgba(w, h, frame.into_raw())
    }

    pub(in crate::desktop::board) fn compose_background(&mut self) {
        let Some(layer) = self.whiteboard_frame() else {
            return;
        };
        let original = if self.live {
            &self.source
        } else {
            &self
                .backdrop
                .original
                .get_or_insert_with(|| (self.source.clone(), false))
                .0
        };
        let (w, h) = original.size();
        let mut frame = RgbaImage::from_raw(w, h, original.rgba().to_vec()).unwrap();
        let pixels = image::ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, layer.rgba()).unwrap();
        image::imageops::overlay(&mut frame, &pixels, 0, 0);
        self.source = Bitmap::from_rgba(w, h, frame.into_raw()).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn demo() -> Board {
        Board::new(
            Shot {
                x: -200,
                y: 0,
                rgba: RgbaImage::from_pixel(200, 200, Rgba([40, 24, 16, 255])),
            },
            Action::Demo,
            false,
        )
        .unwrap()
    }
    #[test]
    fn native_slide_size_alpha_and_page_positions_survive_round_trip() {
        let mut b = demo();
        b.backdrop.state.new_deck(2);
        let bitmap = Bitmap::from_rgba(
            100,
            50,
            RgbaImage::from_pixel(100, 50, Rgba([32, 94, 160, 255])).into_raw(),
        )
        .unwrap();
        b.backdrop.state.set_image(0, bitmap.clone(), (200, 200));
        assert_eq!(b.board_rect(), Some(Rect::new(50., 75., 100., 50.)));
        b.compose_background();
        let pixels = b.source.rgba();
        let at = |x: usize, y: usize| &pixels[4 * (y * 200 + x)..4 * (y * 200 + x + 1)];
        assert_eq!(at(49, 75), [40, 24, 16, 255]);
        assert_eq!(at(50, 75), [32, 94, 160, 255]);
        assert_eq!(at(149, 124), [32, 94, 160, 255]);
        assert_eq!(at(150, 124), [40, 24, 16, 255]);
        b.backdrop.state.rects[0] = Some(Rect::new(20., 40., 110., 90.));
        b.backdrop.state.set_image(1, bitmap.clone(), (200, 200));
        b.backdrop.page = 1;
        assert_eq!(b.board_rect(), Some(Rect::new(50., 75., 100., 50.)));
        b.backdrop.state.set_image(0, bitmap, (200, 200));
        b.backdrop.page = 0;
        assert_eq!(b.board_rect(), Some(Rect::new(20., 40., 110., 90.)));
        b.reset_backdrop();
        assert!(!b.whiteboard_active());
        assert_eq!(
            &b.source.rgba()[4 * (80 * 200 + 60)..4 * (80 * 200 + 61)],
            &[40, 24, 16, 255]
        );
    }
    #[test]
    fn temporary_color_and_adjustments_leave_the_original_untouched() {
        let mut b = demo();
        b.toggle_whiteboard();
        assert!(b.backdrop.open);
        assert!(b.whiteboard_active());
        b.backdrop.state.opacity = 50;
        b.board_color(0x274c43);
        let rect = b.board_rect().unwrap();
        let edges = edge(rect, (198., 198.));
        assert_eq!(edges, 12);
        b.backdrop.state.rects[0] = Some(resize(rect, edges, (110., 40.), (200., 200.)));
        assert_eq!(b.board_rect(), Some(Rect::new(0., 0., 110., 80.)));
        b.record(Edit::Backdrop(Layout {
            generation: b.backdrop.state.generation,
            page: 0,
            rect,
        }));
        let layer = b.whiteboard_frame().unwrap();
        assert_eq!(&layer.rgba()[..4], [39, 76, 67, 128]);
        assert_eq!(&layer.rgba()[4 * 110..4 * 111], [0; 4]);
        b.undo(false);
        assert_eq!(b.board_rect(), Some(rect));
        b.undo(true);
        assert_eq!(b.board_rect(), Some(Rect::new(0., 0., 110., 80.)));
        b.toggle_whiteboard();
        assert!(!b.backdrop.open);
        assert!(b.whiteboard_active());
        b.reset_backdrop();
        b.initial_whiteboard(false);
        b.undo(false);
        assert_eq!(b.board_rect(), Some(rect));
        assert_eq!(b.backdrop.state.color, Some(0));
    }
    #[test]
    fn page_indicators_are_centered_and_never_exceed_nominal_size() {
        assert_eq!(chip((900., 600.), 0, 3), Rect::new(407., 566., 26., 20.));
        assert_eq!(chip((900., 600.), 2, 3).right(), 493.);
        assert_eq!(chip((900., 600.), 0, 100).w, 14.);
    }

    #[test]
    fn pass_through_preserves_page_clicks_and_background_resize_capture() {
        let mut b = demo();
        let size = (200., 200.);
        b.backdrop.state.new_deck(2);
        b.backdrop.paths = vec!["a.png".into(), "b.png".into()];
        b.backdrop.state.view = Some(View::new(size, b.full(), false, 0.));
        let r = Rect::new(50., 50., 100., 100.);
        b.backdrop.state.rects[0] = Some(r);
        assert!(b.background_contains((75., 171.)));
        assert!(!b.background_contains((100., 171.))); // gap between chips
        assert!(b.background_contains((110., 171.)));
        assert!(!b.background_contains((48., 100.)));
        b.backdrop.state.adjust = true;
        assert!(b.background_contains((48., 100.)));
        assert!(!b.background_contains((15., 100.)));
        b.backdrop.state.drag = Some((
            1,
            Layout {
                generation: b.backdrop.state.generation,
                page: 0,
                rect: r,
            },
        ));
        assert!(b.background_contains((15., 100.)));
    }
}
