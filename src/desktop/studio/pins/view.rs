//! Geometry uses CPUI logical coordinates. A direct scale of 1.0 corresponds
//! to one screen pixel per source pixel, including on scaled Windows displays.
use super::{Command, PinInk, Point, View};
#[cfg(windows)]
use crate::desktop::window_hwnd;
use cpui::{Color, CursorIcon, Font, Painter, Rect, Style, Ui};
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::POINT,
    Graphics::Gdi::ScreenToClient,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
        WindowsAndMessaging::GetCursorPos,
    },
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    pub origin: Point,
    pub size: Point,
}

impl Frame {
    pub fn restored(self, mut work_areas: impl Iterator<Item = Rect>) -> Self {
        let Some(first) = work_areas.next() else {
            return self;
        };
        let bounds = Rect::new(self.origin.0, self.origin.1, self.size.0, self.size.1);
        if std::iter::once(first).chain(work_areas).any(|work| {
            let visible = bounds.intersect(work);
            visible.w >= self.size.0.min(16.) && visible.h >= self.size.1.min(16.)
        }) {
            return self;
        }
        // A detached display must not leave the restored pin unreachable.
        Self {
            origin: (
                first.x + (first.w - self.size.0).max(0.) * 0.5,
                first.y + (first.h - self.size.1).max(0.) * 0.5,
            ),
            ..self
        }
    }

    pub fn nearest_edge(self, (x, y): Point) -> Point {
        let (w, h) = self.size;
        let nearest = x.min(w - x).min(y).min(h - y);
        if nearest == x {
            (0., y)
        } else if nearest == w - x {
            (w, y)
        } else if nearest == y {
            (x, 0.)
        } else {
            (x, h)
        }
    }

    pub fn center(self) -> Point {
        (self.size.0 * 0.5, self.size.1 * 0.5)
    }

    pub fn rotated(self) -> Self {
        let (x, y) = self.origin;
        let delta = (self.size.0 - self.size.1) / 2.;
        Self {
            origin: (x + delta, y - delta),
            size: (self.size.1, self.size.0),
        }
    }

    pub fn thumbnail(self, anchor: Point, screen: Option<Rect>) -> Self {
        let (mut x, mut y) = (
            self.origin.0 + anchor.0 - 25.,
            self.origin.1 + anchor.1 - 25.,
        );
        if let Some(r) = screen {
            x = x.clamp(r.x, r.x + (r.w - 50.).max(0.));
            y = y.clamp(r.y, r.y + (r.h - 50.).max(0.));
        }
        Self {
            origin: (x, y),
            size: (50., 50.),
        }
    }

    pub fn scale(self, image: (u32, u32), dpi: f32) -> f32 {
        if image.0 >= image.1 {
            self.size.0 * dpi / image.0 as f32
        } else {
            self.size.1 * dpi / image.1 as f32
        }
    }

    pub fn zoom(self, anchor: Point, scale: f32, image: (u32, u32), dpi: f32) -> Self {
        let dpi = dpi.max(0.1);
        let max = (16000. / image.0.max(image.1) as f32).clamp(1., 10.);
        // Auto-fit can open a very long capture below 10%. The first wheel
        // or edge-resize gesture must not suddenly enlarge it to 10%.
        let min = self.scale(image, dpi).min(0.1);
        let scale = scale.clamp(min, max);
        let side = |n: u32| (n as f32 * scale).round().max(1.) / dpi;
        let size = (side(image.0), side(image.1));
        let shift = |old: f32, new: f32, a: f32| (old - new) * (a / old.max(0.01));
        Self {
            origin: (
                self.origin.0 + shift(self.size.0, size.0, anchor.0),
                self.origin.1 + shift(self.size.1, size.1, anchor.1),
            ),
            size,
        }
    }

    pub fn edge(self, (x, y): Point) -> (i8, i8) {
        let side = |p: f32, n: f32| {
            let border = 7_f32.min(n / 4.);
            if p < border {
                -1
            } else if p >= n - border {
                1
            } else {
                0
            }
        };
        (side(x, self.size.0), side(y, self.size.1))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Drag {
    pub start: Frame,
    pub cursor: Point,
    pub edge: (i8, i8),
    pub dpi: f32,
}

impl Drag {
    pub fn frame(self, pointer: Point, image: (u32, u32)) -> Frame {
        let (dx, dy) = (
            (pointer.0 - self.cursor.0) / self.dpi,
            (pointer.1 - self.cursor.1) / self.dpi,
        );
        let (ex, ey) = self.edge;
        let Frame {
            origin: (x, y),
            size: (w, h),
        } = self.start;
        if self.edge == (0, 0) {
            return Frame {
                origin: (x + dx, y + dy),
                ..self.start
            };
        }
        // WinPin::onMove uses horizontal motion at corners and fixes the opposite corner.
        let ratio = if ex != 0 {
            1. + dx * ex as f32 / w
        } else {
            1. + dy * ey as f32 / h
        };
        let anchor = (if ex < 0 { w } else { 0. }, if ey < 0 { h } else { 0. });
        self.start.zoom(
            anchor,
            self.start.scale(image, self.dpi) * ratio,
            image,
            self.dpi,
        )
    }
}

pub(super) fn cursor(edge: (i8, i8)) -> CursorIcon {
    match edge {
        (0, 0) => CursorIcon::Move,
        (0, _) => CursorIcon::ResizeVertical,
        (_, 0) => CursorIcon::ResizeHorizontal,
        (a, b) if a == b => CursorIcon::ResizeNwse,
        _ => CursorIcon::ResizeNesw,
    }
}

// Both the 50×50 thumbnail and internal zoom use a centered cover crop.
// The original bitmap stays shared, so the clipboard never gets a downsample.
pub(super) fn cover((w, h): Point, (iw, ih): (u32, u32), zoom: f32) -> Rect {
    let factor = (w / iw as f32).max(h / ih as f32) * zoom;
    let (width, height) = (iw as f32 * factor, ih as f32 * factor);
    Rect::new((w - width) / 2., (h - height) / 2., width, height)
}

const GREEN: Color = Color::hex(0x34c759);
const WHITE: Color = Color::hex(0xffffff);

/// A file, clipboard entry or recalled capture can already include a shadow.
/// Resolve its opaque footprint once, without changing any exported pixels.
#[derive(Clone, Copy)]
pub(super) struct BakedFrame {
    content: Rect,
    radius: u32,
}

impl BakedFrame {
    pub fn read(image: &cpui::Bitmap) -> Option<Self> {
        let (width, height) = image.size();
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 {
            return None;
        }
        let data = image.rgba();
        let opaque = |x: usize, y: usize| data[(y * w + x) * 4 + 3] >= 128;
        if opaque(0, 0) && opaque(w - 1, 0) && opaque(0, h - 1) && opaque(w - 1, h - 1) {
            return None;
        }
        let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
        let mut start = 0;
        for y in 0..h {
            if left == 0 && right == w && opaque(w / 2, y) {
                bottom = y + 1;
                continue;
            }
            let Some(x) = (0..w).find(|&x| opaque(x, y)) else {
                continue;
            };
            if top == h {
                top = y;
                start = x;
            }
            left = left.min(x);
            bottom = y + 1;
            right = right.max((x..w).rfind(|&x| opaque(x, y)).unwrap() + 1);
        }
        if right <= left || bottom <= top {
            return None;
        }
        let (cw, ch) = (right - left, bottom - top);
        let radius = ((start - left) * 2).min(cw.min(ch) / 2) as u32;
        (radius != 0 || cw != w || ch != h).then_some(Self {
            content: Rect::new(left as f32, top as f32, cw as f32, ch as f32),
            radius,
        })
    }

    fn scaled(self, origin: Rect, scale: f32) -> Rect {
        let r = self.content;
        Rect::new(
            origin.x + r.x * scale,
            origin.y + r.y * scale,
            r.w * scale,
            r.h * scale,
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Shadow {
    pub bounds: Rect,
    pub radius: f32,
    pub scale: f32,
    pub color: u32,
    pub alpha: f32,
}

impl Shadow {
    pub fn padding(self) -> f32 {
        (12. * self.scale).ceil()
    }
}

// CPUI supplies trackpad distance in logical pixels, not one wheel notch per
// frame. Keep the fractional remainder for slow drags and high refresh rates.
#[cfg(unix)]
fn trackpad_delta(pending: &mut f32, scroll: f32) -> Option<i16> {
    if !scroll.is_finite() || scroll == 0. {
        return None;
    }
    *pending = (*pending - scroll * (120. / 48.)).clamp(-1200., 1200.);
    let delta = pending.trunc();
    *pending -= delta;
    (delta != 0.).then_some(delta as i16)
}

impl View {
    fn appearance(
        &self,
        bounds: Rect,
        (source_radius, source_shadow): (u32, Option<u32>),
        zoom: f32,
        hover: bool,
        alpha: f32,
    ) -> (f32, Option<Shadow>) {
        let native = self.original.is_none() && self.crop.is_none();
        let source = if native {
            source_radius as f32 * zoom
        } else {
            0.
        };
        let border = if self.border {
            f32::from(self.behavior.radius)
        } else {
            0.
        };
        let radius = source.max(border).min(bounds.w.min(bounds.h) * 0.5);
        let hover_shadow = hover && !self.border && !self.locked && self.original.is_none();
        let shadow = source_shadow
            .filter(|_| native)
            .map(|color| Shadow {
                bounds,
                radius,
                scale: zoom,
                color,
                alpha,
            })
            .or_else(|| {
                hover_shadow.then_some(Shadow {
                    bounds,
                    radius,
                    scale: 1.,
                    color: 0,
                    alpha,
                })
            });
        (radius, shadow)
    }

    pub fn frame_wheel(&mut self, ui: &Ui<'_>) {
        #[cfg(windows)]
        if !self.wheel_mounted
            && let Some(hwnd) = window_hwnd(ui)
        {
            self.wheel.attach(hwnd as usize);
            self.wheel_mounted = true;
        }
        #[cfg(unix)]
        {
            let input = ui.input();
            if input.scroll_began || input.scroll_notches {
                self.pending_scroll = 0.;
            }
            if !input.scroll_notches {
                self.wheel.delta = trackpad_delta(&mut self.pending_scroll, input.scroll);
                return;
            }
        }
        self.wheel.frame(ui.input().scroll);
    }

    pub fn opacity_wheel(&self, modified: bool) -> bool {
        (self.behavior.wheel == 2) != modified
    }

    pub fn adjust_opacity(&mut self, delta: i16, modified: bool) {
        // Carry sub-percent notches, including high-resolution Windows wheels.
        let raw = self.opacity_remainder + i32::from(delta) * if modified { 10 } else { 5 };
        let target = i32::from(self.opacity) + raw / 120;
        self.opacity_remainder = if (5..=100).contains(&target) {
            raw % 120
        } else {
            0
        };
        if target == i32::from(self.opacity) {
            return;
        }
        self.opacity = target.clamp(5, 100) as u8;
        self.opacity_by_wheel = true;
        self.tip = Some((
            Instant::now() + Duration::from_millis(800),
            format!("{} {}%", super::tr("不透明度"), self.opacity),
        ));
    }

    fn buttons(&self, (w, h): Point) -> impl Iterator<Item = (Command, f32)> {
        let visible = self.original.is_none() && self.drag.is_none() && w >= 50. && h >= 50.;
        let full = visible && !self.locked && w >= 200. && h >= 120.;
        [
            visible.then_some((Command::Lock, 26.)),
            full.then_some((Command::Edit, w - 66.)),
            full.then_some((Command::Close, w - 26.)),
        ]
        .into_iter()
        .flatten()
    }

    pub fn hit(&self, size: Point, (x, y): Point) -> Option<Command> {
        self.buttons(size).find_map(|(cmd, cx)| {
            ((cx - 16. ..cx + 16.).contains(&x) && (10. ..42.).contains(&y)).then_some(cmd)
        })
    }

    pub fn through(&self, (w, h): Point) -> bool {
        // A window too small for the unlock control must never become unclickable.
        self.locked && self.opacity < 100 && self.original.is_none() && w >= 50. && h >= 50.
    }

    // A translucent locked reference passes mouse events to the window below.
    // WinPin::pollLockHold uses a two-second hold on the lock to get it back.
    fn lock_pointer(&mut self, ui: &mut Ui<'_>, size: Point, now: Instant) -> Option<Point> {
        if !self.through(size) {
            self.unlock_started = None;
            ui.set_click_through(false);
            return ui.pointer();
        }
        let Some(pos) = client_cursor(ui) else {
            self.locked = false;
            self.unlock_started = None;
            ui.set_click_through(false);
            return None;
        };
        let on_lock = self.hit(size, pos) == Some(Command::Lock);
        #[cfg(windows)]
        let down = on_lock && unsafe { GetAsyncKeyState(VK_LBUTTON.into()) } < 0;
        #[cfg(unix)]
        let down = on_lock && crate::desktop::key_down(1);
        if down {
            let start = *self.unlock_started.get_or_insert(now);
            if now.duration_since(start) >= Duration::from_secs(2) {
                self.locked = false;
                self.unlock_started = None;
                ui.set_click_through(false);
                ui.request_repaint();
                return Some(pos);
            }
        } else {
            self.unlock_started = None;
        }
        ui.set_click_through(true);
        ui.request_repaint_after(Duration::from_millis(if on_lock { 32 } else { 100 }));
        on_lock.then_some(pos)
    }

    pub fn paint(&mut self, ui: &mut Ui<'_>, image: &cpui::Bitmap, size: Point, ink: &mut PinInk) {
        let (w, h) = size;
        let now = Instant::now();
        let pointer = self
            .lock_pointer(ui, size, now)
            .filter(|&(x, y)| (0.0..w).contains(&x) && (0.0..h).contains(&y));
        if pointer.is_none() {
            self.opacity_by_wheel = false;
        }
        let alpha = if !ink.editing()
            && !self.opacity_by_wheel
            && (pointer.is_some() || self.drag.is_some())
            && !self.locked
        {
            1.
        } else {
            self.opacity as f32 / 100.
        };
        let r = cover(
            size,
            image.size(),
            if self.original.is_some() {
                1.
            } else {
                self.crop.unwrap_or(1.)
            },
        );
        let scale = r.w / image.size().0 as f32;
        let baked = self
            .baked
            .filter(|_| self.original.is_none() && self.crop.is_none());
        let bounds = baked.map_or(Rect::new(0., 0., w, h), |b| b.scaled(r, scale));
        let (source_radius, source_shadow) = ink.frame_style();
        let (radius, shadow) = self.appearance(
            bounds,
            (
                source_radius.max(baked.map_or(0, |b| b.radius)),
                source_shadow,
            ),
            scale,
            pointer.is_some(),
            alpha,
        );
        if self.shadow != shadow {
            self.shadow = shadow;
            ui.waker().wake();
        }
        let style = Style::stack()
            .fill()
            .overflow_hidden()
            .opacity(alpha)
            .rounded(if baked.is_none() { radius } else { 0. });
        if let Some((end, _)) = self.tip {
            if end > now {
                ui.request_repaint_after(end.duration_since(now));
            } else {
                self.tip = None;
            }
        }
        let overlay = ui.is_window_open(super::ocr::window(ui.window()))
            && self.original.is_none()
            && self.text.ready()
            && !ink.editing();
        self.text.track(
            ui,
            pointer,
            self.unlock_started,
            self.tip.as_ref().map(|(until, _)| *until),
        );
        ui.stack().fill().children(|ui| {
            ui.container(style).children(|ui| {
                ui.container(Style::row().absolute().left(r.x).top(r.y).size(r.w, r.h))
                    .children(|ui| {
                        ui.image(image).size(r.w, r.h);
                    });
                if ink.editing() || ink.has_marks() {
                    ink.paint(ui, r, image);
                }
                if self.border {
                    ui.container(
                        Style::row()
                            .absolute()
                            .left(bounds.x)
                            .top(bounds.y)
                            .size(bounds.w, bounds.h)
                            .border(2., GREEN)
                            .rounded(radius),
                    )
                    .children(|_| {});
                }
            });
            ui.canvas(w, h).track_pointer().paint(|p| {
                if !overlay {
                    if self.original.is_none() && !ink.editing() {
                        self.text.paint(p, now);
                    }
                    self.paint_chrome(p, size, if ink.editing() { None } else { pointer }, now);
                }
            });
        });
    }

    pub(super) fn paint_chrome(
        &self,
        p: &mut Painter<'_>,
        size: Point,
        pointer: Option<Point>,
        now: Instant,
    ) {
        let (w, h) = size;
        if let Some(pos) = pointer {
            let hit = self.hit(size, pos);
            for (cmd, x) in self.buttons(size) {
                draw_button(p, x, cmd, self.locked, hit == Some(cmd), self.through(size));
            }
            if let Some(start) = self.unlock_started {
                let progress =
                    (now.saturating_duration_since(start).as_secs_f32() / 2.).clamp(0., 0.999);
                let from = -std::f32::consts::FRAC_PI_2;
                let mut arc = cpui::Path::new();
                arc.arc(
                    (26., 26.),
                    13.,
                    from,
                    from + std::f32::consts::TAU * progress,
                );
                p.circle((26., 26.), 13., 2.5, Color::hex(0).alpha(0.35));
                p.stroke_path(&arc, cpui::StrokeStyle::new(2.5), GREEN);
            }
        }
        if let Some((_, label)) = &self.tip {
            let font = Font::ui(12.);
            let width = p.measure(font, label) + 14.;
            let height = 22.;
            if w >= width && h >= height {
                let x = 5_f32.min((w - width) / 2.);
                let y = (h - height - 5.).max(0.);
                p.rounded(
                    Rect::new(x, y, width, height),
                    height * 0.5,
                    Color::hex(0).alpha(0.46),
                );
                p.text(font, (x + 7., y + 3.), label.as_str(), WHITE);
            }
        }
    }

    pub fn tip(&mut self, scale: f32) {
        self.tip = Some((
            Instant::now() + Duration::from_millis(800),
            format!("{}%", (scale * 100.).round() as u32),
        ));
    }
}

#[cfg(windows)]
fn client_cursor(ui: &Ui<'_>) -> Option<Point> {
    let hwnd = window_hwnd(ui)?;
    let mut p = POINT::default();
    if unsafe { GetCursorPos(&mut p) == 0 || ScreenToClient(hwnd, &mut p) == 0 } {
        return None;
    }
    let dpi = ui.scale_factor();
    Some((p.x as f32 / dpi, p.y as f32 / dpi))
}

#[cfg(unix)]
fn client_cursor(ui: &Ui<'_>) -> Option<Point> {
    let (x, y) = super::screen_cursor()?;
    let (wx, wy) = ui.window_position()?;
    #[cfg(target_os = "linux")]
    {
        let (w, h) = ui.window_size();
        let r =
            crate::platform::refresh::physical_frame(ui, crate::layout::Rect::new(wx, wy, w, h));
        let scale = super::super::screen_scale(ui);
        Some(((x - r.x) / scale, (y - r.y) / scale))
    }
    #[cfg(target_os = "macos")]
    {
        Some((x - wx, y - wy))
    }
}

#[cfg(all(test, unix))]
#[test]
fn trackpad_distance_does_not_depend_on_the_number_of_frames() {
    let mut pending = 0.;
    let slow: i16 = (0..96)
        .filter_map(|_| trackpad_delta(&mut pending, -0.5))
        .sum();
    assert_eq!(slow, 120);
    assert_eq!(trackpad_delta(&mut pending, 48.), Some(-120));
    assert_eq!(trackpad_delta(&mut pending, f32::NAN), None);
}

fn draw_button(
    p: &mut Painter<'_>,
    x: f32,
    cmd: Command,
    locked: bool,
    hover: bool,
    through: bool,
) {
    let alpha = if through {
        0.88
    } else if hover {
        0.60
    } else {
        0.45
    };
    p.rounded(
        Rect::new(x - 16., 10., 32., 32.),
        16.,
        Color::hex(0).alpha(alpha),
    );
    // WinPin::refreshDpiResources and Native/Src/Tool/IconCodes.h
    let (glyph, ink) = match cmd {
        Command::Lock if locked => ('\u{e641}', GREEN),
        Command::Lock => ('\u{e643}', WHITE),
        Command::Edit => ('\u{e61a}', WHITE),
        Command::Close => ('\u{e624}', Color::hex(0xff383c)),
        _ => return,
    };
    crate::desktop::board::toolbar::symbol(p, glyph, (x, 26.), 18., ink);
}

#[cfg(test)]
mod tests {
    use super::*;
    const FRAME: Frame = Frame {
        origin: (-100., 20.),
        size: (300., 200.),
    };
    #[test]
    fn restore_preserves_a_negative_display_origin_until_it_disconnects() {
        let main = Rect::new(0., 0., 1000., 800.);
        let aux = Rect::new(-800., 0., 800., 800.);
        let frame = Frame {
            origin: (-650., 140.),
            ..FRAME
        };
        assert_eq!(frame.restored([main, aux].into_iter()), frame);
        assert_eq!(frame.restored([main].into_iter()).origin, (350., 300.));
        assert_eq!(frame.restored(std::iter::empty()), frame);
    }

    #[test]
    fn opposite_zoom_keeps_the_nearest_edge_and_opacity_uses_raw_wheel_units() {
        for (cursor, anchor) in [
            ((10., 50.), (0., 50.)),
            ((290., 60.), (300., 60.)),
            ((110., 5.), (110., 0.)),
            ((120., 190.), (120., 200.)),
        ] {
            assert_eq!(FRAME.nearest_edge(cursor), anchor);
            let resized = FRAME.zoom(anchor, 1.5, (600, 400), 2.);
            assert_eq!(resized.origin.0 + 1.5 * anchor.0, FRAME.origin.0 + anchor.0);
            assert_eq!(resized.origin.1 + 1.5 * anchor.1, FRAME.origin.1 + anchor.1);
        }
        let mut view = View::default();
        for (delta, alpha) in [(-120, 95), (-240, 85), (24, 86), (-3000, 5), (3000, 100)] {
            view.adjust_opacity(delta, false);
            assert_eq!(view.opacity, alpha);
            assert!(view.opacity_by_wheel);
        }
    }
    #[test]
    fn ctrl_reverses_the_wheel_action_and_accumulates_small_notches() {
        let mut view = View::default();
        for mode in 0..=2 {
            view.behavior.wheel = mode;
            assert_eq!(view.opacity_wheel(false), mode == 2);
            assert_eq!(view.opacity_wheel(true), mode != 2);
        }
        for _ in 0..120 {
            view.adjust_opacity(-1, true);
        }
        assert_eq!(view.opacity, 90);
        view.adjust_opacity(3000, true);
        view.adjust_opacity(-12, true);
        assert_eq!(view.opacity, 99);
    }
    #[test]
    fn cursor_pixel_is_fixed_at_high_dpi() {
        let z = FRAME.zoom((210., 110.), 1.5, (600, 400), 2.);
        assert_eq!(z.size, (450., 300.));
        assert_eq!((z.origin.0 + 315., z.origin.1 + 165.), (110., 130.));
        assert_eq!(FRAME.zoom((0., 0.), 0., (600, 400), 2.).size, (30., 20.));
        assert_eq!(FRAME.zoom((0., 0.), 25., (5000, 3000), 1.).size.0, 16000.);
        let tall = Frame {
            size: (36., 720.),
            ..FRAME
        };
        assert_eq!(tall.zoom((0., 0.), 0.04, (1000, 20000), 1.5), tall);
        assert_eq!(
            tall.zoom((0., 0.), 0.06, (1000, 20000), 1.5).size,
            (40., 800.)
        );
    }
    #[test]
    fn edge_resize_fixes_opposite_corner_and_drag_preserves_size() {
        let drag = Drag {
            start: FRAME,
            cursor: (0., 0.),
            edge: (-1, -1),
            dpi: 2.,
        };
        let moved = drag.frame((60., -20.), (600, 400));
        assert_eq!(
            moved,
            Frame {
                origin: (-70., 40.),
                size: (270., 180.)
            }
        );
        assert_eq!(
            Drag {
                edge: (0, 0),
                ..drag
            }
            .frame((-60., 50.), (600, 400)),
            Frame {
                origin: (-130., 45.),
                ..FRAME
            }
        );
    }
    #[test]
    fn thumbnail_clamps_to_screen_and_uses_cover_crop() {
        let t = FRAME.thumbnail((1., 1.), Some(Rect::new(-100., 0., 500., 500.)));
        assert_eq!(
            t,
            Frame {
                origin: (-100., 0.),
                size: (50., 50.)
            }
        );
        let r = cover(t.size, (200, 100), 1.);
        assert_eq!((r.x, r.y, r.w, r.h), (-25., 0., 100., 50.));
    }
    #[test]
    fn translucent_file_shadow_does_not_receive_a_second_border() {
        let mut rgba = [0, 0, 0, 80].repeat(20 * 16);
        for y in 4..12 {
            for x in 4..16 {
                rgba[(y * 20 + x) * 4 + 3] = 255;
            }
        }
        let image = cpui::Bitmap::from_rgba(20, 16, rgba).unwrap();
        let baked = BakedFrame::read(&image).unwrap();
        assert_eq!(baked.content, Rect::new(4., 4., 12., 8.));
        assert_eq!(
            baked.scaled(Rect::new(0., 0., 10., 8.), 0.5),
            Rect::new(2., 2., 6., 4.)
        );
        let clear = cpui::Bitmap::from_rgba(8, 8, vec![0; 8 * 8 * 4]).unwrap();
        assert!(BakedFrame::read(&clear).is_none());
    }
    #[test]
    fn border_radius_follows_captured_corners_and_hover_shadow_respects_lock() {
        let mut view = View::default();
        let shape = |v: &View, source, inside| {
            v.appearance(Rect::new(0., 0., 300., 200.), source, 0.5, inside, 0.75)
        };
        assert_eq!(shape(&view, (0, None), true).0, 6.);
        assert_eq!(shape(&view, (60, None), false).0, 30.);
        assert!(shape(&view, (0, None), true).1.is_none());
        view.border = false;
        assert!(shape(&view, (0, None), false).1.is_none());
        assert!(shape(&view, (0, None), true).1.is_some());
        view.locked = true;
        assert!(shape(&view, (0, None), true).1.is_none());
        let captured = shape(&view, (64, Some(0xffaa00)), true).1.unwrap();
        assert_eq!((captured.radius, captured.color), (32., 0xffaa00));
        view.original = Some(FRAME);
        view.locked = false;
        assert!(shape(&view, (0, None), true).1.is_none());
    }
    #[test]
    fn hover_controls_and_translucent_lock_use_the_same_minimum_size() {
        let mut v = View::default();
        assert_eq!(v.hit((200., 120.), (134., 26.)), Some(Command::Edit));
        assert_eq!(v.hit((200., 120.), (174., 26.)), Some(Command::Close));
        assert_eq!(v.hit((200., 119.), (174., 26.)), None);
        v.locked = true;
        v.opacity = 50;
        assert!(v.through((50., 50.)));
        assert_eq!(v.hit((50., 50.), (26., 26.)), Some(Command::Lock));
        assert_eq!(v.hit((200., 120.), (174., 26.)), None);
        assert!(!v.through((49., 50.)));
        v.original = Some(FRAME);
        assert!(!v.through((50., 50.)));
        assert_eq!(v.hit((50., 50.), (26., 26.)), None);
    }
}
