//! Transient annotations on the presentation canvas. Keep these out of the
//! edit/undo stack and composite the same trails into recorded frames.
use super::*;
use std::collections::VecDeque;
mod lens;
mod trail;
use lens::Lens;
use trail::Trail;

const RIPPLE: Duration = Duration::from_millis(520);
const ZOOM: Duration = Duration::from_millis(320);
const NONE: u8 = 2;

pub(super) struct Laser {
    lines: VecDeque<Trail>,
    drawing: bool,
    clicks: VecDeque<(Point, Instant)>,
    follow: Option<Trail>,
    trail: u8,
    click: u8,
    rgb: u32,
    pressed: u8,
    pos: Option<Point>,
    cursor: Option<(Point, RgbaImage)>,
    cursor_offset: Point,
    #[cfg(unix)]
    cursor_sample: Option<Instant>,
    #[cfg(windows)]
    cursor_shape: usize,
    lens: Lens,
    recording: bool,
    scale: f32,
}

impl Default for Laser {
    fn default() -> Self {
        Self {
            lines: Default::default(),
            drawing: false,
            clicks: Default::default(),
            follow: None,
            trail: NONE,
            click: NONE,
            rgb: 0x0fdc78,
            pressed: 0,
            pos: None,
            cursor: None,
            cursor_offset: (0., 0.),
            #[cfg(unix)]
            cursor_sample: None,
            #[cfg(windows)]
            cursor_shape: 0,
            lens: Default::default(),
            recording: false,
            scale: 1.,
        }
    }
}
impl Laser {
    // Cache the opaque cursor bounds for each native shape. A marker
    // should stay centred under the glyph, not under its upper-left hotspot.
    #[cfg(windows)]
    fn update_cursor(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CURSORINFO, GetCursorInfo};
        let mut info = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetCursorInfo(&mut info) } == 0
            || info.hCursor.is_null()
            || info.flags != windows_sys::Win32::UI::WindowsAndMessaging::CURSOR_SHOWING
        {
            self.cursor_shape = 0;
            self.cursor = None;
            return;
        }
        if info.hCursor as usize == self.cursor_shape {
            return;
        }
        if let Some((x, y, image)) = capture::cursor_image() {
            let hotspot = (
                (info.ptScreenPos.x - x) as f32 / self.scale,
                (info.ptScreenPos.y - y) as f32 / self.scale,
            );
            if let Some((x, y)) = opaque_center(&image) {
                self.cursor_offset = (x / self.scale - hotspot.0, y / self.scale - hotspot.1);
                self.cursor_shape = info.hCursor as usize;
                self.cursor = Some((hotspot, image));
            }
        }
    }

    #[cfg(unix)]
    fn update_cursor(&mut self) {
        let now = Instant::now();
        if self
            .cursor_sample
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(100))
        {
            return;
        }
        self.cursor_sample = Some(now);
        self.cursor = None;
        self.cursor_offset = (0., 0.);
        if let Some((x, y, image)) = capture::cursor_image()
            && let Some((px, py)) = crate::desktop::pointer()
            && let Some((cx, cy)) = opaque_center(&image)
        {
            let hotspot = (
                ((px - x) as f32).clamp(0., image.width() as f32) / self.scale,
                ((py - y) as f32).clamp(0., image.height() as f32) / self.scale,
            );
            self.cursor_offset = (cx / self.scale - hotspot.0, cy / self.scale - hotspot.1);
            self.cursor = Some((hotspot, image));
        }
    }

    pub fn begin(&mut self, pos: Point, width: f32, rgb: u32, opacity: f32) {
        let now = Instant::now();
        self.lines.retain(|line| line.alive(now));
        if self.lines.len() >= 64 {
            self.lines.pop_front();
        }
        let mut line = Trail::new(width, rgb, 600, opacity);
        line.sample(pos, now);
        self.lines.push_back(line);
        self.drawing = true;
    }
    pub fn clear(&mut self) {
        self.lines.clear();
        self.drawing = false;
    }
    fn sample_follow(&mut self, pos: Point, now: Instant) {
        // Laser is the default demo tool, even during click-through.
        // Suppress a second trail only while drawing a fading stroke.
        if self.trail == 1 && !self.drawing {
            self.follow
                .get_or_insert_with(|| Trail::new(5., self.rgb, 240, 0.5))
                .sample(pos, now);
        } else {
            self.follow = None;
        }
    }
    pub fn toggle_magnifier(&mut self) {
        self.lens.override_on = Some(!self.magnifying());
    }
    pub(super) fn magnifying(&self) -> bool {
        self.lens
            .override_on
            .unwrap_or(self.recording && self.trail == 3)
    }
    fn zoom(&self, now: Instant) -> f32 {
        if !matches!(self.click, 1 | 3) {
            return 1.;
        }
        let Some((_, at)) = self.clicks.back() else {
            return 1.;
        };
        let k = fraction(now, *at, ZOOM);
        if k >= 1. {
            1.
        } else {
            1. + 0.8 * (k * std::f32::consts::PI).sin()
        }
    }
    fn ripples(&self, now: Instant) -> impl Iterator<Item = (Point, f32, f32, f32)> + '_ {
        self.clicks.iter().filter_map(move |&(pos, at)| {
            let k = fraction(now, at, RIPPLE);
            (k < 1. && matches!(self.click, 0 | 3)).then_some((
                pos,
                8. + 42. * k,
                5. - 3. * k,
                (1. - k) * 0.5,
            ))
        })
    }
    fn highlight(&self) -> Option<Point> {
        self.pos
            .filter(|_| self.recording && self.trail == 0)
            .map(|(x, y)| (x + self.cursor_offset.0, y + self.cursor_offset.1))
    }
    fn pointer(&self, now: Instant) -> Option<(Rect, &RgbaImage)> {
        let zoom = self.zoom(now);
        let (offset, image) = self.cursor.as_ref()?;
        let (x, y) = self.pos?;
        self.recording.then_some((
            Rect::new(
                x - offset.0 * zoom,
                y - offset.1 * zoom,
                image.width() as f32 * zoom / self.scale,
                image.height() as f32 * zoom / self.scale,
            ),
            image,
        ))
    }
}

fn opaque_center(image: &RgbaImage) -> Option<Point> {
    let (mut l, mut t) = image.dimensions();
    let (mut r, mut b) = (0, 0);
    for (x, y, p) in image.enumerate_pixels() {
        if p.0[3] != 0 {
            l = l.min(x);
            t = t.min(y);
            r = r.max(x);
            b = b.max(y);
        }
    }
    (l <= r && t <= b).then_some(((l + r) as f32 * 0.5, (t + b) as f32 * 0.5))
}

fn fraction(now: Instant, start: Instant, life: Duration) -> f32 {
    (now.saturating_duration_since(start).as_secs_f32() / life.as_secs_f32()).min(1.)
}

impl Board {
    pub(in crate::desktop) fn set_demo_effects(&mut self, trail: u8, click: u8, rgb: u32) {
        let fx = &mut self.laser;
        // The F3 startup lens is independent of the recording trail.
        if fx.trail != trail || fx.rgb != rgb {
            fx.follow = None;
        }
        if fx.click != click {
            fx.clicks.clear();
        }
        fx.trail = trail;
        fx.click = click;
        fx.rgb = rgb & 0x00ff_ffff;
    }

    fn demo_input(&self, ui: &Ui<'_>, view: View, pointer: Option<Point>) -> (Option<Point>, u8) {
        #[cfg(windows)]
        if self.mounted != 0 {
            use windows_sys::Win32::{
                Foundation::POINT,
                UI::{
                    Input::KeyboardAndMouse::{
                        GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
                    },
                    WindowsAndMessaging::GetCursorPos,
                },
            };
            let mut cursor = POINT::default();
            if unsafe { GetCursorPos(&mut cursor) } != 0 {
                let pos = view.screen((
                    (cursor.x - self.origin.0) as f32,
                    (cursor.y - self.origin.1) as f32,
                ));
                let buttons = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
                    .into_iter()
                    .enumerate()
                    .fold(0, |mask, (i, key)| {
                        if unsafe { GetAsyncKeyState(key as i32) } < 0 {
                            mask | (1 << i)
                        } else {
                            mask
                        }
                    });
                return (Some(pos), buttons);
            }
        }
        #[cfg(unix)]
        if self.mounted != 0
            && let Some((x, y, left, right, middle)) = crate::platform::desktop_pointer()
        {
            let point = view.screen(((x - self.origin.0) as f32, (y - self.origin.1) as f32));
            return (
                Some(point),
                u8::from(left) | (u8::from(right) << 1) | (u8::from(middle) << 2),
            );
        }
        (
            pointer,
            u8::from(ui.input().pressed || ui.input().down) | u8::from(ui.input().secondary) << 1,
        )
    }

    pub(super) fn demo_fx(&mut self, ui: &mut Ui<'_>, view: View, pointer: Option<Point>) {
        let now = Instant::now();
        let recording = self.media.recording();
        let active = recording && (self.laser.trail != NONE || self.laser.click != NONE);
        let (pos, buttons) = if recording || self.laser.magnifying() || self.laser.drawing {
            self.demo_input(ui, view, pointer)
        } else {
            (pointer, 0)
        };
        let fx = &mut self.laser;
        fx.scale = 1. / view.scale.0.max(0.01);
        fx.pos = pos;
        fx.recording = recording;
        if (recording || fx.magnifying()) && self.mounted != 0 {
            fx.update_cursor();
        }
        let body = pos.map(|(x, y)| (x + fx.cursor_offset.0, y + fx.cursor_offset.1));
        // A cancelled stroke must not join its last point to a later
        // toolbar grab, including when click-through took pointer capture.
        if self.tool != Tool::Laser || self.drag.is_some() || self.dock.through || ui.input().cancel
        {
            fx.drawing = false;
        }
        if fx.drawing {
            if let Some(line) = fx.lines.back_mut()
                && let Some(p) = pos
            {
                line.sample(p, now);
            }
            if ui.input().released || !ui.input().down {
                fx.drawing = false;
            }
        }
        // Keep the live stroke even when the pointer rests long enough
        // for its last sample to expire. Movement resumes with a new tail.
        while fx.lines.len() > usize::from(fx.drawing) && !fx.lines[0].alive(now) {
            fx.lines.pop_front();
        }
        if active {
            if let Some(p) = pos {
                fx.sample_follow(body.unwrap_or(p), now);
                if fx.click != NONE && buttons & !fx.pressed != 0 {
                    fx.clicks.push_back((p, now));
                    if fx.clicks.len() > 8 {
                        fx.clicks.pop_front();
                    }
                }
            }
            fx.clicks
                .retain(|(_, t)| now.saturating_duration_since(*t) < RIPPLE);
        } else {
            fx.clicks.clear();
            fx.follow = None;
        }
        fx.pressed = buttons;
        // CPUI schedules animation frames at the active display's refresh
        // rate. A separate 16 ms timeout can halve the lens and cursor rate.
        if active
            || fx.magnifying()
            || fx.lines.iter().any(|line| line.alive(now))
            || !fx.clicks.is_empty()
            || fx.follow.as_ref().is_some_and(|t| t.alive(now))
        {
            ui.request_repaint();
        }
        for line in fx.lines.iter().chain(&fx.follow) {
            line.paint(ui, now);
        }
        if let Some((x, y)) = fx.highlight() {
            overlay(ui, Rect::new(x - 25., y - 25., 50., 50.), |p| {
                dot(p, (25., 25.), 25., Color::hex(fx.rgb).alpha(0.2))
            });
        }
        let magnify = fx.magnifying();
        // Selection video frames are already cropped to the recorded region.
        // Shift the sample origin without moving the on-screen lens.
        let (lens_view, lens_bitmap) = match &self.media.frame {
            Some((area, bitmap))
                if self.primary == Tool::Record && Some(*area) == self.selected =>
            {
                (
                    View {
                        bounds: view.rect(*area),
                        ..view
                    },
                    bitmap,
                )
            }
            _ => (view, &self.source),
        };
        // X11 recordings already contain the visible marks and therefore
        // never populate media.frame. Read the current desktop, including
        // for an F1 selection which began as a frozen screenshot.
        #[cfg(target_os = "linux")]
        let (lens_view, lens_origin, lens_live) = if self.mounted != 0
            && self.primary == Tool::Record
            && let Some(area) = self.selected
        {
            (
                View {
                    bounds: view.rect(area),
                    ..view
                },
                (self.origin.0 + area.x as i32, self.origin.1 + area.y as i32),
                true,
            )
        } else {
            (lens_view, self.origin, self.live)
        };
        #[cfg(not(target_os = "linux"))]
        let (lens_origin, lens_live) = (self.origin, self.live && !recording);
        fx.lens.update(
            ui,
            if magnify { body } else { None },
            lens_view,
            lens_origin,
            lens_live,
            lens_bitmap,
        );
        for ((x, y), r, width, alpha) in fx.ripples(now) {
            let pad = r + width * 0.5 + 1.;
            overlay(ui, Rect::new(x - pad, y - pad, pad * 2., pad * 2.), |p| {
                let mut path = Path::new();
                path.rounded_rect(Rect::new(pad - r, pad - r, r * 2., r * 2.), r);
                p.stroke_path(
                    &path,
                    cpui::StrokeStyle::new(width),
                    Color::hex(fx.rgb).alpha(alpha),
                );
            });
        }
        if fx.zoom(now) > 1.
            && let Some((r, img)) = fx.pointer(now)
        {
            lens::show(ui, r, img);
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn composite_system_pointer(&self, image: &mut RgbaImage) {
        let now = Instant::now();
        if self.laser.zoom(now) > 1. {
            return;
        }
        if let Some((mut rect, cursor)) = self.laser.pointer(now) {
            let region = if self.primary == Tool::Record {
                self.selected.unwrap_or_else(|| self.full())
            } else {
                self.full()
            };
            let scale = self.laser.scale * image.width() as f32 / region.w.max(1) as f32;
            rect.x -= region.x as f32 / scale;
            rect.y -= region.y as f32 / scale;
            lens::blit(image, scale, rect, cursor);
        }
    }

    pub(super) fn composite_demo_fx(&self, image: &mut RgbaImage) {
        let fx = &self.laser;
        let now = Instant::now();
        let (w, h) = image.dimensions();
        let region = if self.primary == Tool::Record {
            self.selected.unwrap_or_else(|| self.full())
        } else {
            self.full()
        };
        let scale = fx.scale * w as f32 / region.w.max(1) as f32;
        let origin = (region.x as f32, region.y as f32);
        // Captured frames are opaque RGBA, so they already have the byte
        // representation required by tiny-skia's premultiplied surface.
        if let Some(mut dst) = sk::PixmapMut::from_bytes(image.as_mut(), w, h) {
            for line in fx.lines.iter().chain(&fx.follow) {
                line.composite(&mut dst, now, scale, origin);
            }
            if let Some((x, y)) = fx.highlight()
                && let Some(path) = sk::PathBuilder::from_circle(
                    x * scale - origin.0,
                    y * scale - origin.1,
                    25. * scale,
                )
            {
                dst.fill_path(
                    &path,
                    &paint(fx.rgb, 0.2),
                    sk::FillRule::Winding,
                    sk::Transform::identity(),
                    None,
                );
            }
        }
        fx.lens.composite(image, scale, origin);
        if let Some(mut dst) = sk::PixmapMut::from_bytes(image.as_mut(), w, h) {
            for ((x, y), r, width, alpha) in fx.ripples(now) {
                if let Some(path) = sk::PathBuilder::from_circle(
                    x * scale - origin.0,
                    y * scale - origin.1,
                    r * scale,
                ) {
                    let stroke = sk::Stroke {
                        width: width * scale,
                        ..Default::default()
                    };
                    dst.stroke_path(
                        &path,
                        &paint(fx.rgb, alpha),
                        &stroke,
                        sk::Transform::identity(),
                        None,
                    );
                }
            }
        }
        // The screen already has a system pointer. The recorded frame
        // needs exactly one cursor, always above the magnified content.
        if let Some((mut r, cursor)) = fx.pointer(now) {
            r.x -= origin.0 / scale;
            r.y -= origin.1 / scale;
            lens::blit(image, scale, r, cursor);
        }
    }
}

fn paint(rgb: u32, alpha: f32) -> sk::Paint<'static> {
    let mut paint = sk::Paint::default();
    let [_, r, g, b] = rgb.to_be_bytes();
    paint.set_color_rgba8(r, g, b, (alpha * 255.).round() as u8);
    paint
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_laser_only_suppresses_the_follow_effect_during_a_stroke() {
        let mut fx = Laser {
            trail: 1,
            ..Laser::default()
        };
        let now = Instant::now();
        let pos = (5., 8.);
        fx.sample_follow(pos, now);
        assert!(fx.follow.is_some());
        fx.begin(pos, 4., 0xff0000, 1.);
        fx.sample_follow(pos, now);
        assert!(fx.follow.is_none());
        fx.clear();
        fx.sample_follow(pos, now);
        assert!(fx.follow.is_some());
        fx.trail = NONE;
        fx.sample_follow(pos, now);
        assert!(fx.follow.is_none());
    }
    #[test]
    fn startup_lens_survives_recording_trail_selection() {
        for trail in 0..=3 {
            let mut board = Board::new(
                Shot {
                    x: 0,
                    y: 0,
                    rgba: RgbaImage::new(128, 96),
                },
                Action::Demo,
                false,
            )
            .unwrap();
            board.laser.toggle_magnifier();
            board.set_demo_effects(trail, 2, 0x0fdc78);
            assert!(board.laser.magnifying());
            assert!(!board.laser.recording);
        }
    }

    #[test]
    fn cursor_offset_ignores_transparent_padding() {
        let mut cursor = RgbaImage::new(32, 32);
        assert!(opaque_center(&cursor).is_none());
        cursor.put_pixel(1, 2, Rgba([255; 4]));
        cursor.put_pixel(14, 19, Rgba([255; 4]));
        assert_eq!(opaque_center(&cursor), Some((7.5, 10.5)));
    }
    #[test]
    fn click_combination_and_session_override() {
        let mut fx = Laser {
            click: 3,
            trail: 3,
            ..Default::default()
        };
        assert!(!fx.magnifying());
        fx.recording = true;
        assert!(fx.magnifying());
        fx.toggle_magnifier();
        assert!(!fx.magnifying());
        let t = Instant::now();
        fx.clicks.push_back(((52., 32.), t));
        assert_eq!(fx.ripples(t).next(), Some(((52., 32.), 8., 5., 0.5)));
        assert_eq!(fx.zoom(t + ZOOM / 2), 1.8);
        assert_eq!(fx.zoom(t + ZOOM), 1.);
        assert!(fx.ripples(t + RIPPLE).next().is_none());
    }
}
