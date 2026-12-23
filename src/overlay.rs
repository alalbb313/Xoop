pub(crate) mod motion;
mod refresh;
use crate::app::settings::Symbol;
use crate::{config::Config, engine::Visual, gesture::Choice, layout::Rect, platform};
use cpui::{Color, ColorStop, FillRule, GradientShape, Painter, Path, Rect as BoxRect, Style, Ui};
use motion::{Appearance, Motion, RingMotion};
use raw_window_handle::HasWindowHandle;
use refresh::{Entrance, Refresh};
use std::{
    f32::consts::TAU,
    time::{Duration, Instant},
};

/// Intersect a ray with a rounded square. Tracing both contours lets the
/// highlighted wedge follow the ring even when its inner corners become square.
fn contour(angle: f32, half: f32, r: f32) -> (f32, f32) {
    let (x, cos) = angle.sin_cos();
    let y = -cos;
    if r == half {
        return (half * x, half * y);
    }
    let (a, b) = (x.abs(), y.abs());
    let side = half / a.max(b);
    let k = half - r;
    let distance = if side * a.min(b) <= k {
        side
    } else {
        let v = k * (a + b);
        v + (v * v - 2. * k * k + r * r).max(0.).sqrt()
    };
    (x * distance, y * distance)
}

// CPUI accepts an explicit gradient box. Use the same one for the entire
// ring and its highlighted sector to keep the colors fixed as it rotates.
#[derive(Clone, Copy)]
struct Accent {
    start: Color,
    end: Color,
}

impl Accent {
    fn new(cfg: &Config) -> Self {
        let start = Color::hex(cfg.accent_rgb());
        let end = if !cfg.gradient {
            start
        } else if cfg.system_accent {
            start.mix(Color::hex(0), 0.5)
        } else {
            Color::hex(cfg.gradient_rgb())
        };
        Self { start, end }
    }

    fn fill(self, painter: &mut Painter<'_>, path: &Path, bounds: BoxRect, alpha: f32) {
        let start = self.start.alpha(self.start.a * alpha);
        if self.start == self.end {
            painter.fill_path(path, FillRule::EvenOdd, start);
        } else {
            // CPUI interpolates in linear light. Sample the original sRGB
            // ramp, with closer stops near the ends where gamma matters most.
            let stops: [ColorStop; 17] = std::array::from_fn(|i| {
                let f = i.min(16 - i) as f32 / 8.;
                let edge = 0.5 * f * f;
                let t = if i <= 8 { edge } else { 1. - edge };
                ColorStop::new(self.start.mix(self.end, t).alpha(alpha), t)
            });
            // The color axis follows the corner-to-corner diagonal, which
            // is at 135 degrees only for a square.
            let angle = 90. + bounds.h.atan2(bounds.w).to_degrees();
            painter.fill_path_gradient(
                path,
                FillRule::EvenOdd,
                GradientShape::Linear(angle),
                &stops,
                bounds,
            );
        }
    }
}

fn inset(rect: BoxRect, d: f32) -> BoxRect {
    BoxRect::new(rect.x + d, rect.y + d, rect.w - d * 2., rect.h - d * 2.)
}

// Two concentric paths preserve the transparent cutout, including when
// the inner corner radius reaches zero.
fn border(path: &mut Path, rect: BoxRect, radius: f32, width: f32) {
    path.clear();
    path.rounded_rect(rect, radius);
    let inner = inset(rect, width);
    if inner.w > 0. && inner.h > 0. {
        path.rounded_rect(inner, (radius - width).max(0.));
    }
}

pub(crate) struct Ring {
    half: f32,
    radius: f32,
    thickness: f32,
    appearance: Appearance,
    accent: Accent,
    material: Color,
    selection: Selection,
    symbol: Option<Symbol>,
}

impl Ring {
    // A box shadow shades the transparent hole in the middle as well. Blur the
    // annulus instead, using the integrated Gaussian on both sides of its edge.
    fn shadow(&self, p: &mut Painter<'_>, path: &mut Path, bounds: BoxRect) {
        let strength = self.appearance.shadow * self.appearance.opacity;
        if strength <= 0. {
            return;
        }
        let sigma = self.half / 5.;
        let cdf = |d: f32| {
            let z = d / sigma;
            0.5 * (1. + (z * (0.797_885 + 0.035_677 * z * z)).tanh())
        };
        for inner in [false, true] {
            for step in 0..(2.5 * sigma).ceil() as usize {
                let d = step as f32 + 0.5;
                let d_inset = if inner {
                    self.thickness + d - 0.5
                } else {
                    -d - 0.5
                };
                if d_inset >= self.half {
                    break;
                }
                let intensity = if inner { 0.22 } else { 0.185 };
                let opacity = strength * intensity * (cdf(d + self.thickness) - cdf(d));
                if opacity < 0.002 {
                    break;
                }

                border(
                    path,
                    inset(bounds, d_inset),
                    (self.radius - d_inset).max(0.),
                    1.,
                );
                p.fill_path(path, FillRule::EvenOdd, Color::hex(0).alpha(opacity));
            }
        }
    }

    fn sector(&self, path: &mut Path, center: (f32, f32), angle: f32) {
        path.clear();
        // A custom layout changes the angle between directions. The original
        // mask still covers exactly 45 degrees around each selected direction.
        let (first, count, arc) = (angle - TAU / 16., 48, TAU / 8.);
        for n in 0..=(2 * count + 1) {
            let inside = n > count;
            let i = if inside { 2 * count + 1 - n } else { n };
            let inset = if inside { self.thickness } else { 0. };
            let (x, y) = contour(
                first + (i as f32 / count as f32) * arc,
                self.half - inset,
                (self.radius - inset).max(0.),
            );

            if n == 0 {
                path.move_to(center.0 + x, center.1 + y);
            } else {
                path.line_to(center.0 + x, center.1 + y);
            }
        }
        path.close();
    }

    pub(crate) fn show(&self, ui: &mut Ui<'_>, center: (f32, f32)) {
        // Keep the damage region small when only the angle changes.
        let rect = Rect::new(center.0 - 96., center.1 - 96., 192., 192.);
        canvas(ui, rect, |p, local| self.paint(p, local.center()));
        if let Some(symbol) = &self.symbol {
            let size = symbol.size(self.symbol_size());
            let bounds = BoxRect::new(center.0 - size / 2., center.1 - size / 2., size, size);
            let style = Style::row()
                .absolute()
                .left(bounds.x)
                .top(bounds.y)
                .size(size, size)
                .opacity(self.appearance.opacity);
            ui.container(style).children(|ui| symbol.show(ui, bounds));
        }
    }

    fn symbol_size(&self) -> f32 {
        if self.selection == Selection::Filled {
            17.
        } else {
            20.
        }
    }

    fn paint(&self, p: &mut Painter<'_>, center: (f32, f32)) {
        let bounds = BoxRect::new(
            center.0 - self.half,
            center.1 - self.half,
            self.half * 2.,
            self.half * 2.,
        );
        let opacity = self.appearance.opacity;
        let mut path = Path::new();
        self.shadow(p, &mut path, bounds);
        border(&mut path, bounds, self.radius, self.thickness);
        if self.selection == Selection::Filled {
            self.accent.fill(p, &path, bounds, opacity);
        } else {
            p.fill_path(
                &path,
                FillRule::EvenOdd,
                self.material.alpha(self.material.a * opacity),
            );
        }
        if let Selection::Direction(angle) = self.selection {
            self.sector(&mut path, center, angle);
            self.accent.fill(p, &path, bounds, opacity);
        }
        for (d, alpha) in [(0., 0.19), (self.thickness - 1., 0.06)] {
            border(&mut path, inset(bounds, d), (self.radius - d).max(0.), 1.);
            p.fill_path(
                &path,
                FillRule::EvenOdd,
                Color::hex(0xe4f4ff).alpha(alpha * opacity),
            );
        }
    }
}

// Loop uses a symbol only when there is no useful frame to show, or when
// the direction (e.g. grow vs shrink) would be ambiguous from the frame.
pub(crate) fn action_symbol(action: crate::layout::Action) -> Option<(&'static str, &'static str)> {
    use crate::layout::Action::*;
    const EXPAND: &str = "M3 10V3h7M3 3l7 7M21 14v7h-7M21 21l-7-7";
    const SHRINK: &str = "M3 10h7V3M3 3l7 7M21 14h-7v7M21 21l-7-7";
    const WIDE: &str = "M3 12h18M8 7l-5 5 5 5M16 7l5 5-5 5";
    const TALL: &str = "M12 3v18M7 8l5-5 5 5M7 16l5 5 5-5";
    let (name, fallback) = match action {
        NoAction => ("questionmark", "M7 7a5 5 0 1 1 7 4.5q-2 1-2 3.5M12 20v.2"),
        Undo => ("arrow.uturn.backward", "M8 3 3 8l5 5M3 8h12q6 0 6 6t-6 6H5"),
        Initial => ("backward.end.alt.fill", "M4 4v16M20 4 7 12l13 8Z"),
        Hide => (
            "eye.slash.fill",
            "M3 3l18 18M9 6q6-3 13 6l-3 4M15 18Q7 19 2 12l3-4",
        ),
        Minimize | MinimizeOthers | Smaller | ScaleDown => {
            ("arrow.down.right.and.arrow.up.left", SHRINK)
        }
        Tall => ("arrow.up.and.down", TALL),
        Wide => ("arrow.left.and.right", WIDE),
        Next => ("forward.fill", "M2 5l10 7L2 19ZM12 5l10 7-10 7Z"),
        Prev => ("backward.fill", "M22 5l-10 7 10 7ZM12 5 2 12l10 7Z"),
        LeftScreen => ("arrow.left.to.line", "M2 4v16M21 12H5l6-6M5 12l6 6"),
        RightScreen => ("arrow.right.to.line", "M22 4v16M3 12h16l-6-6M19 12l-6 6"),
        TopScreen => ("arrow.up.to.line", "M4 2h16M12 21V5l-6 6M12 5l6 6"),
        BottomScreen => ("arrow.down.to.line", "M4 22h16M12 3v16l-6-6M12 19l6-6"),
        FillAvailableSpace | Larger | ScaleUp => ("arrow.up.left.and.arrow.down.right", EXPAND),
        ShrinkTop | GrowBottom | MoveDown => ("arrow.down", "M12 3v18l-7-7M12 21l7-7"),
        ShrinkBottom | GrowTop | MoveUp => ("arrow.up", "M12 21V3l-7 7M12 3l7 7"),
        ShrinkRight | GrowLeft | MoveLeft => ("arrow.left", "M21 12H3l7-7M3 12l7 7"),
        ShrinkLeft | GrowRight | MoveRight => ("arrow.right", "M3 12h18l-7-7M21 12l-7 7"),
        ShrinkHorizontal => (
            "arrow.right.and.line.vertical.and.arrow.left",
            "M12 4v16M1 12h8l-4-4M9 12l-4 4M23 12h-8l4-4M15 12l4 4",
        ),
        GrowHorizontal => ("arrow.left.and.line.vertical.and.arrow.right", WIDE),
        ShrinkVertical => (
            "arrow.down.and.line.horizontal.and.arrow.up",
            "M4 12h16M12 1v8L8 5M12 9l4-4M12 23v-8l-4 4M12 15l4 4",
        ),
        GrowVertical => ("arrow.up.and.line.horizontal.and.arrow.down", TALL),
        FocusLeft => ("chevron.left", "M15 4l-8 8 8 8"),
        FocusRight => ("chevron.right", "M9 4l8 8-8 8"),
        FocusUp => ("chevron.up", "M4 15l8-8 8 8"),
        FocusDown => ("chevron.down", "M4 9l8 8 8-8"),
        FocusNextInStack => ("rectangle.stack", "M3 10h18v11H3ZM5 6h14M8 2h8"),
        _ => return None,
    };
    Some((name, fallback))
}

#[derive(Debug, Copy, Clone, PartialEq)]
enum Selection {
    Idle,
    Filled,
    Direction(f32),
}

fn ring_selection(cfg: &Config, choice: Choice) -> Selection {
    use crate::layout::Action::*;
    let center = cfg.slot_count() - 1;
    let slot = |i| {
        if i == center {
            Selection::Filled
        } else {
            Selection::Direction(TAU * i as f32 / center as f32)
        }
    };
    let Some(action) = choice.action else {
        return choice.slot.map_or(Selection::Idle, slot);
    };
    if cfg.custom_radial {
        if let Some(i) = choice
            .slot
            .filter(|&i| i <= center && cfg.cycle(i).contains(&action))
        {
            return slot(i);
        }
        if let Some(i) = (0..=center).find(|&i| cfg.cycle(i).contains(&action)) {
            return slot(i);
        }
    }
    match action {
        Maximize | Fullscreen | Almost | Tall | Wide | FillAvailableSpace | Center | MacCenter
        | MiddleX | MiddleY => Selection::Filled,
        _ => action.fraction().map_or(Selection::Idle, |frame| {
            let (x, y) = frame.center();
            Selection::Direction((x - 0.5).atan2(0.5 - y))
        }),
    }
}

impl Selection {
    fn scale(self) -> f32 {
        if self == Self::Filled { 0.85 } else { 1. }
    }
}

pub(crate) fn ring(
    cfg: &Config,
    choice: Choice,
    motion: &mut Option<RingMotion>,
    now: Instant,
) -> (Ring, bool) {
    draw_ring(cfg, choice, Appearance::SHOWN, motion, now, now)
}

fn draw_ring(
    cfg: &Config,
    choice: Choice,
    appearance: Appearance,
    motion: &mut Option<RingMotion>,
    changed: Instant,
    now: Instant,
) -> (Ring, bool) {
    let selected = ring_selection(cfg, choice);
    let state = motion.get_or_insert_with(|| RingMotion::new(selected, now));
    let (scale, angle, moving) = state.frame(selected, cfg.animation, changed, now);
    let scale = scale * appearance.scale;
    let radius = if cfg.radius >= 48 {
        50.
    } else {
        cfg.radius as f32
    };
    (
        Ring {
            half: 50. * scale,
            radius: radius * scale,
            thickness: cfg.thickness as f32 * scale,
            appearance,
            accent: Accent::new(cfg),
            material: if cfg.dark {
                Color::hex(0x46494c).alpha(245. / 255.)
            } else {
                Color::hex(0xfafafa).alpha(222. / 255.)
            },
            selection: match selected {
                Selection::Direction(_) => Selection::Direction(angle),
                other => other,
            },
            symbol: choice
                .action
                .and_then(action_symbol)
                .and_then(|(name, path)| Symbol::new(name, path, cfg.accent_rgb())),
        },
        moving,
    )
}

pub(crate) fn preview(p: &mut Painter<'_>, cfg: &Config, frame: Rect) {
    preview_panel(p, cfg, frame, false)
}

fn preview_panel(p: &mut Painter<'_>, cfg: &Config, frame: Rect, native_blur: bool) {
    let r = frame.inset(cfg.inset as f32);
    let bounds = BoxRect::new(r.x, r.y, r.w, r.h);
    let accent = Accent::new(cfg);
    let width = (cfg.border as f32).min(r.w.min(r.h) / 2.);
    let radius = (cfg.corner as f32 + width / 2.).min(r.w.min(r.h) / 2.);
    // Use AppKit's HUD material on the live macOS overlay and a translucent
    // tint in the inspector and on desktops without that backdrop.
    if cfg.blur && !native_blur {
        let material = if cfg.dark {
            Color::hex(0x110e08).alpha(88. / 255.)
        } else {
            Color::hex(0xffffff).alpha(136. / 255.)
        };
        p.rounded(bounds, radius, material);
    }
    let mut path = Path::new();
    if cfg.opacity > 0 {
        path.rounded_rect(bounds, radius);
        accent.fill(p, &path, bounds, cfg.opacity as f32 / 100.);
    }
    if width < 1. {
        border(&mut path, bounds, radius, 1.);
        let color = Color::hex(if cfg.dark { 0xffffff } else { 0 });
        p.fill_path(&path, FillRule::EvenOdd, color.alpha(0.05));
    }
    if width > 0. {
        border(&mut path, bounds, radius, width);
        accent.fill(p, &path, bounds, 1.);
    }
}

pub struct Overlay {
    visual: Visual,
    motion: Option<Motion>,
    ring_motion: Option<RingMotion>,
    refresh: Refresh,
    entrance: Entrance,
    changed: Instant,
    #[cfg(target_os = "macos")]
    material: Option<crate::material::Material>,
    config: Config,
    mounted: bool,
    pub error: Option<String>,
}

impl Overlay {
    pub fn new(visual: Visual, config: Config) -> Self {
        let now = Instant::now();
        Self {
            visual,
            motion: None,
            ring_motion: None,
            refresh: Refresh::new(visual.screen),
            entrance: Entrance::new(now),
            changed: now,
            #[cfg(target_os = "macos")]
            material: None,
            config,
            mounted: false,
            error: None,
        }
    }

    pub fn options(&self) -> cpui::Options {
        let s = self.visual.screen;
        #[cfg(target_os = "windows")]
        let scale = platform::refresh::scale(s);
        #[cfg(not(target_os = "windows"))]
        let scale = 1.;
        cpui::Options::new("Xoop")
            .size(s.w / scale, s.h / scale)
            .position(s.x, s.y)
            .resizable(false)
            .decorations(false)
            .always_on_top(true)
            .focused(false)
            .transparent(true)
            .skip_taskbar(true)
            .click_through(true)
    }

    pub fn pointer_interval(&self) -> Duration {
        self.refresh.cadence.pointer_interval()
    }

    pub fn set_visual(&mut self, visual: Visual) {
        if self.visual != visual {
            self.changed = Instant::now();
            self.visual = visual;
        }
    }

    fn mount(&mut self, ui: &Ui<'_>) -> anyhow::Result<()> {
        let handle = ui.window_handle()?.as_raw();
        platform::overlay(handle, self.visual.screen)?;
        #[cfg(target_os = "macos")]
        {
            if ui.window() == cpui::Window::MAIN {
                // Standalone --preview has no interactive window or Dock tile.
                use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
                if let Some(mtm) = objc2::MainThreadMarker::new() {
                    NSApplication::sharedApplication(mtm)
                        .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
                }
            }
            if self.config.blur {
                self.material = crate::material::Material::new(handle);
                if self.config.opacity == 0
                    && self.config.border == 0
                    && let Some(material) = &self.material
                {
                    material.outline(self.config.dark);
                }
            }
            if platform::reduce_motion() {
                self.config.animation = 4;
            }
        }
        Ok(())
    }

    pub fn ui(&mut self, ui: &mut Ui<'_>) {
        if !self.mounted {
            self.mounted = true;
            if let Err(e) = self.mount(ui) {
                self.error = Some(e.to_string());
                ui.close_window();
                return;
            }
        }
        // Opening, sector and preview use one timestamp and request at most
        // one follow-up frame, even when all three transitions are active.
        let wake = Instant::now();
        let now = self.refresh.frame_time(wake, self.changed);
        let opened = self.entrance.start;
        self.entrance.begin_frame(now, &self.refresh.cadence);
        if self.entrance.start != opened && self.changed == opened {
            // Rebase the initial preview together with the ring. Never rebase
            // a new gesture or a key command that has already changed it.
            self.changed = self.entrance.start;
            self.motion = None;
        }
        let mut moving = false;
        let v = self.visual;
        let scale = if cfg!(target_os = "macos") {
            1.
        } else {
            ui.scale_factor()
        };
        let frame = v.frame.filter(|_| self.config.preview || !v.ring).map(|f| {
            let dest = Rect::new(
                (f.x - v.screen.x) / scale,
                (f.y - v.screen.y) / scale,
                f.w / scale,
                f.h / scale,
            );
            let motion = self.motion.get_or_insert_with(|| {
                let (x, y) = dest.center();
                Motion::new(Rect::new(
                    x - dest.w * 0.39,
                    y - dest.h * 0.39,
                    dest.w * 0.78,
                    dest.h * 0.78,
                ))
            });
            let (current, animate) = motion.frame(dest, self.config.animation, self.changed, now);
            moving |= animate;
            current
        });
        self.config.corner = f64::from(v.corner);
        #[cfg(target_os = "macos")]
        if let Some(material) = &mut self.material {
            material.update(
                frame.map(|f| f.inset(self.config.inset as f32)),
                v.corner,
                v.screen.h,
            );
        }

        ui.row().fill().children(|ui| {
            if let Some(frame) = frame {
                #[cfg(target_os = "macos")]
                let native_blur = self.material.is_some();
                #[cfg(not(target_os = "macos"))]
                let native_blur = false;
                // With only the native blur and its hairline, the preview
                // animates entirely in AppKit. Keep CPUI damage local to
                // the 192 pt wheel even on a full-screen preview.
                if !native_blur || self.config.opacity != 0 || self.config.border != 0 {
                    canvas(ui, frame, |p, local| {
                        preview_panel(p, &self.config, local, native_blur)
                    });
                }
            } else {
                self.motion = None;
            }
            if self.config.radial && v.ring {
                let x = (v.anchor.0 - v.screen.x) / scale;
                let y = (v.anchor.1 - v.screen.y) / scale;
                let elapsed = now.duration_since(self.entrance.start);
                let appearance = if self.config.animation < 4 {
                    let t = (elapsed + self.refresh.cadence.lead()).as_secs_f32();
                    moving |= t < 0.1;
                    Appearance::opening(t)
                } else {
                    Appearance::SHOWN
                };
                let (ring, turning) = draw_ring(
                    &self.config,
                    v.choice,
                    appearance,
                    &mut self.ring_motion,
                    self.changed,
                    now,
                );
                moving |= turning;
                ring.show(ui, (x, y));
            } else {
                self.ring_motion = None;
            }
        });
        // On Windows a stationary, click-through wheel gets no pointer
        // events of its own. Keep the display clock until release so the
        // first turn after a pause needn't wait for an incidental repaint.
        #[cfg(target_os = "windows")]
        let moving = moving || (self.config.radial && v.ring);
        self.refresh.request(moving, wake, ui);
    }
}

// Use integer canvas bounds so the artwork inside keeps its fractional
// screen position, including when the pointer lies at a monitor edge.
fn canvas(ui: &mut Ui<'_>, frame: Rect, paint: impl FnOnce(&mut Painter<'_>, Rect)) {
    let (x, y) = (frame.x.floor(), frame.y.floor());
    let local = Rect::new(frame.x - x, frame.y - y, frame.w, frame.h);
    let (w, h) = ((local.x + local.w).ceil(), (local.y + local.h).ceil());
    let style = Style::row().absolute().left(x).top(y).size(w, h);
    ui.container(style).children(|ui| {
        ui.canvas(w, h)
            .pointer_events_none()
            .paint(|p| paint(p, local));
    });
}

#[cfg(test)]
mod tests {
    use super::{
        Accent, Choice, Config, Overlay, Rect, Selection, Visual, contour, ring_selection,
    };
    use crate::layout::Action;

    #[test]
    fn preview_gradient_tracks_the_diagonal_in_srgb() {
        struct TestPreview(Config);
        impl cpui::App for TestPreview {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                super::canvas(ui, Rect::new(0., 0., 200., 100.), |p, frame| {
                    super::preview(p, &self.0, frame);
                });
            }
        }
        let mut app = TestPreview(Config {
            blur: false,
            inset: 0,
            border: 0,
            opacity: 100,
            gradient: true,
            system_accent: false,
            custom_colors: [Some(0xff0000), Some(0x0000ff)],
            ..Config::default()
        });
        let mut target = cpui::Offscreen::new_transparent(200., 100., 1.).unwrap();
        let mut context = cpui::Context::new(cpui::Theme::dark());
        context.frame(&mut target, &mut app);
        // Pixel centers with the same projection on (200, 100) have equal color.
        // A red-to-blue ramp is purple #800080 at the midpoint.
        for (x, y, blue) in [
            (100, 50, 128u8),
            (115, 20, 128),
            (85, 80, 128),
            (50, 25, 64),
        ] {
            let pixel = target.snapshot().pixels[y * 200 + x];
            assert!((pixel as u8).abs_diff(blue) <= 2, "{x},{y}: {pixel:08x}");
            assert!(((pixel >> 16) as u8).abs_diff(255 - blue) <= 2);
        }
    }

    #[test]
    fn action_symbols_render_in_the_cutout_and_clear_on_switch() {
        struct TestRing(super::Ring);
        impl cpui::App for TestRing {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                ui.row().fill().children(|ui| self.0.show(ui, (90., 100.)));
            }
        }

        let cfg = Config {
            animation: 4,
            system_accent: false,
            gradient: false,
            custom_colors: [Some(0xff0000), None],
            ..Config::default()
        };
        let ring = |action| {
            let mut choice = Choice::default();
            choice.keyboard(action, false);
            super::ring(&cfg, choice, &mut None, std::time::Instant::now()).0
        };
        let mut app = TestRing(ring(Action::Next));
        #[cfg(target_os = "macos")]
        assert!(matches!(app.0.symbol, Some(super::Symbol::Native(_))));
        #[cfg(not(target_os = "macos"))]
        assert!(matches!(app.0.symbol, Some(super::Symbol::Vector(_))));
        let mut target = cpui::Offscreen::new_transparent(200., 200., 2.).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let marked = |target: &cpui::Offscreen| {
            let frame = target.snapshot();
            frame
                .pixels
                .chunks_exact(frame.width as usize)
                .skip(176)
                .take(48)
                .flat_map(|row| &row[156..204])
                .any(|&pixel| pixel >> 24 > 128 && (pixel >> 16) & 255 > 128)
        };
        ctx.frame(&mut target, &mut app);
        assert!(marked(&target));
        app.0 = ring(Action::Right);
        ctx.frame(&mut target, &mut app);
        assert!(!marked(&target));
    }

    #[test]
    fn transparent_popup_paints_the_selected_wedge_and_inset_preview() {
        struct TestOverlay(Overlay);
        impl cpui::App for TestOverlay {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                self.0.ui(ui);
            }
        }

        // Model a screen to the left of the primary, with a different origin.
        let cfg = Config {
            animation: 4,
            gradient: false,
            system_accent: false,
            custom_colors: [Some(0xff0000), None],
            blur: false,
            border: 3,
            opacity: 25,
            ..Config::default()
        };
        let mut visual = Visual {
            screen: Rect::new(-320., 60., 320., 220.),
            anchor: (-210., 170.),
            choice: Choice::default(),
            frame: Some(Rect::new(-120., 60., 120., 220.)),
            ring: true,
            corner: 10.,
        };
        visual.choice.keyboard(Action::Right, false);
        let mut overlay = Overlay::new(visual, cfg);
        let options = overlay.options();
        assert!(options.click_through && options.transparent && options.always_on_top);
        assert!(!options.focused && !options.decorations && options.skip_taskbar);
        overlay.mounted = true; // Offscreen rendering has no OS window handle.
        let mut app = TestOverlay(overlay);
        let mut target = cpui::Offscreen::new_transparent(320., 220., 1.).unwrap();
        let mut context = cpui::Context::new(cpui::Theme::dark());
        context.frame(&mut target, &mut app);
        let pixel = |x: usize, y: usize| target.snapshot().pixels[y * 320 + x];
        assert_eq!(pixel(110, 110), 0);
        assert_eq!(pixel(155, 110), 0xffff0000);
        assert_ne!(pixel(65, 110), 0xffff0000);
        assert_eq!(pixel(205, 110), 0);
        assert_eq!(pixel(211, 110), 0xffff0000);
        assert!((60..=65).contains(&(pixel(250, 110) >> 24)));
        assert_eq!(context.frame(&mut target, &mut app).damaged, 0.);

        visual.choice.keyboard(Action::Left, false);
        visual.frame = None;
        app.0.set_visual(visual);
        context.frame(&mut target, &mut app);
        assert_eq!(target.snapshot().pixels[110 * 320 + 65], 0xffff0000);
        assert_eq!(target.snapshot().pixels[110 * 320 + 211], 0);

        // Moving the anchor to a screen edge clips the wheel. The sector
        // must still sample its original position in the whole-ring gradient.
        app.0.config.gradient = true;
        app.0.config.custom_colors = [Some(0xff0000), Some(0x0000ff)];
        visual.anchor.0 = -4.;
        app.0.set_visual(visual);
        context.frame(&mut target, &mut app);
        let left = target.snapshot().pixels[110 * 320 + 271];
        assert_eq!(left >> 24, 255);
        assert!((left >> 16) & 255 > left & 255);
        visual.anchor.0 = -316.;
        visual.choice.keyboard(Action::Right, false);
        app.0.set_visual(visual);
        context.frame(&mut target, &mut app);
        let right = target.snapshot().pixels[110 * 320 + 49];
        assert_eq!(right >> 24, 255);
        assert!((right >> 16) & 255 < right & 255);
        assert_eq!(target.snapshot().pixels[110 * 320 + 271], 0);
    }

    #[test]
    fn a_center_action_fills_the_ring_but_an_explicit_sector_takes_priority() {
        let mut cfg = Config::default();
        let mut choice = Choice::default();
        choice.keyboard(Action::Center, false);
        assert_eq!(ring_selection(&cfg, choice), Selection::Filled);
        cfg.custom_radial = true;
        cfg.cycles = vec![
            vec![Action::Center],
            vec![Action::Right],
            vec![Action::Maximize],
        ];
        assert_eq!(ring_selection(&cfg, choice), Selection::Direction(0.));
        choice.pointer(Some(2), false, false, &cfg);
        assert_eq!(ring_selection(&cfg, choice), Selection::Filled);
    }

    #[test]
    fn rounded_square_meets_the_axes_and_retains_a_circular_outer_contour() {
        let (x, y) = contour(0., 50., 30.);
        assert!(x.abs() < 0.001 && (y + 50.).abs() < 0.001);
        for i in 0..360 {
            let (x, y) = contour((i as f32).to_radians(), 50., 50.);
            assert!((x.hypot(y) - 50.).abs() < 0.001);
        }
    }

    #[test]
    fn gradient_mode_does_not_replace_the_saved_custom_colors() {
        let mut cfg = Config {
            gradient: true,
            system_accent: true,
            wallpaper_accent: false,
            custom_colors: [Some(0x102030), Some(0xabcdef)],
            ..Config::default()
        };
        let system = Accent::new(&cfg);
        assert!((system.end.b - system.start.b / 2.).abs() < 0.004);
        cfg.system_accent = false;
        let custom = Accent::new(&cfg);
        assert_eq!(custom.start, cpui::Color::hex(0x102030));
        assert_eq!(custom.end, cpui::Color::hex(0xabcdef));
        cfg.gradient = false;
        assert_eq!(Accent::new(&cfg).end, custom.start);
    }
}
