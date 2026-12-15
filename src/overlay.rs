pub(crate) mod motion;
mod refresh;
use crate::{config::Config, engine::Visual, gesture::Choice, layout::Rect, platform};
use anyhow::Result;
use gpui::{prelude::*, *};
use motion::{Appearance, Motion, RingMotion};
use raw_window_handle::HasWindowHandle;
pub(crate) use refresh::Cadence;
use refresh::{Entrance, Refresh};
use std::{f32::consts::TAU, time::Instant};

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

// The directional mask clips a single gradient covering the whole ring. GPUI
// maps gradients to the bounds of each individual path, so use the extent of
// the clipped segment to keep adjacent sectors on the same gradient.
#[derive(Clone, Copy)]
struct Accent {
    start: Rgba,
    end: Rgba,
}
impl Accent {
    fn new(cfg: &Config) -> Self {
        let start = rgb(cfg.accent_rgb());
        let end = if !cfg.gradient {
            start
        } else if cfg.system_accent {
            start.blend(rgba(0x00000080))
        } else {
            rgb(cfg.gradient_rgb())
        };
        Self { start, end }
    }

    fn diagonal(self, size: (f32, f32), offset: f32, span: f32, alpha: f32) -> Background {
        if self.start == self.end || alpha == 0. {
            return self.start.alpha(self.start.a * alpha).into();
        }
        let length = size.0.hypot(size.1) / size.0.max(size.1);
        let from = 0.5 - offset * length / span;
        linear_gradient(
            135.,
            linear_color_stop(self.start.alpha(alpha), from),
            linear_color_stop(self.end.alpha(alpha), from + length / span),
        )
    }
}

struct Ring {
    half: f32,
    radius: f32,
    thickness: f32,
}

impl Ring {
    // A box shadow shades the transparent hole in the middle as well. Blur the
    // annulus instead, using the integrated Gaussian on both sides of its edge.
    fn shadow(&self, window: &mut Window, bounds: Bounds<Pixels>, strength: f32) {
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
                let inset = if inner {
                    self.thickness + d - 0.5
                } else {
                    -d - 0.5
                };
                if inset >= self.half {
                    break;
                }
                let intensity = if inner { 0.22 } else { 0.185 };
                let opacity = strength * intensity * (cdf(d + self.thickness) - cdf(d));
                if opacity < 0.002 {
                    break;
                }
                window.paint_quad(quad(
                    bounds.inset(px(inset)),
                    px((self.radius - inset).max(0.)),
                    transparent_black(),
                    px(1.),
                    rgb(0).alpha(opacity),
                    BorderStyle::default(),
                ));
            }
        }
    }

    fn highlight(&self, window: &mut Window, bounds: Bounds<Pixels>) {
        for (inset, alpha) in [(0., 0.19), (self.thickness - 1., 0.06)] {
            window.paint_quad(quad(
                bounds.inset(px(inset)),
                px((self.radius - inset).max(0.)),
                transparent_black(),
                px(1.),
                rgb(0xe4f4ff).alpha(alpha),
                BorderStyle::default(),
            ));
        }
    }

    // Trace the two rounded rectangles in opposite directions. Curves keep
    // subpixel coordinates while scaling, without sampling a 770-point strip.
    fn paint_base(&self, window: &mut Window, origin: Point<Pixels>, color: Accent) {
        let mut path = PathBuilder::fill();
        for (inset, sign) in [(0., 1.), (self.thickness, -1.)] {
            let h = self.half - inset;
            let r = (self.radius - inset).max(0.);
            let k = h - r;
            let p = |x: f32, y| origin + point(px(sign * x), px(y));
            path.move_to(p(-k, -h));
            for (end, corner) in [
                (p(k, -h), p(h, -k)),
                (p(h, k), p(k, h)),
                (p(-k, h), p(-h, k)),
                (p(-h, -k), p(-k, -h)),
            ] {
                path.line_to(end);
                if r > 0. {
                    path.arc_to(point(px(r), px(r)), px(0.), false, sign > 0., corner);
                }
            }
            path.close();
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color.diagonal((self.half, self.half), 0.5, 1., 1.));
        }
    }

    fn paint_sector(&self, window: &mut Window, origin: Point<Pixels>, angle: f32, color: Accent) {
        let mut path = PathBuilder::fill();
        // A custom layout changes the angle between directions. The original
        // mask still covers exactly 45 degrees around each selected direction.
        let (first, count, arc) = (angle - TAU / 16., 48, TAU / 8.);
        let (mut x0, mut y0, mut x1, mut y1) = (self.half, self.half, -self.half, -self.half);
        for n in 0..=(2 * count + 1) {
            let inside = n > count;
            let i = if inside { 2 * count + 1 - n } else { n };
            let inset = if inside { self.thickness } else { 0. };
            let (x, y) = contour(
                first + (i as f32 / count as f32) * arc,
                self.half - inset,
                (self.radius - inset).max(0.),
            );
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
            let p = origin + point(px(x), px(y));
            if n == 0 {
                path.move_to(p)
            } else {
                path.line_to(p)
            }
        }
        path.close();
        if let Ok(p) = path.build() {
            let size = (x1 - x0, y1 - y0);
            let offset = 0.5 + (x0 + x1 + y0 + y1) / (8. * self.half);
            let span = size.0.hypot(size.1) / (2. * self.half * std::f32::consts::SQRT_2);
            window.paint_path(p, color.diagonal(size, offset, span, 1.));
        }
    }
}

// Loop uses a symbol only when there is no useful frame to show, or when
// the direction (e.g. grow vs shrink) would be ambiguous from the frame.
pub(crate) fn action_symbol(action: crate::layout::Action, color: u32, size: f32) -> Option<Img> {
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
    Some(crate::app::settings::symbol(name, fallback, color, size))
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

pub fn ring(
    cfg: &Config,
    choice: Choice,
    center: (f32, f32),
    animation: &mut Option<RingMotion>,
    now: Instant,
) -> (Div, bool) {
    draw_ring(cfg, choice, center, Appearance::SHOWN, animation, now, now)
}

fn draw_ring(
    cfg: &Config,
    choice: Choice,
    center: (f32, f32),
    appearance: Appearance,
    motion: &mut Option<RingMotion>,
    changed: Instant,
    now: Instant,
) -> (Div, bool) {
    let accent = Accent::new(cfg);
    let selected = ring_selection(cfg, choice);
    let state = motion.get_or_insert_with(|| RingMotion::new(selected, now));
    let (scale, angle, moving) = state.frame(selected, cfg.animation, changed, now);
    let scale = scale * appearance.scale;
    let filled = selected == Selection::Filled;
    let radius = if cfg.radius >= 48 {
        50.
    } else {
        cfg.radius as f32
    };
    let thickness = cfg.thickness as f32;
    let icon = choice
        .action
        .and_then(|a| action_symbol(a, cfg.accent_rgb(), if filled { 17. } else { 20. }));
    let material = if cfg.dark {
        rgba(0x46494cf5)
    } else {
        rgba(0xfafafade)
    };
    let view = div()
        .absolute()
        .left(px(center.0 - 50.))
        .top(px(center.1 - 50.))
        .size(px(100.))
        .opacity(appearance.opacity)
        .rounded(px(radius))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let ring = Ring {
                        half: 50. * scale,
                        radius: radius * scale,
                        thickness: thickness * scale,
                    };
                    let bounds = bounds.inset(px(50. - ring.half));
                    ring.shadow(window, bounds, appearance.shadow);
                    let o = bounds.center();
                    let base = if filled {
                        accent
                    } else {
                        Accent {
                            start: material,
                            end: material,
                        }
                    };
                    ring.paint_base(window, o, base);
                    if matches!(selected, Selection::Direction(_)) {
                        ring.paint_sector(window, o, angle, accent);
                    }
                    ring.highlight(window, bounds);
                },
            )
            .size_full(),
        )
        .when_some(icon, |view, icon| {
            view.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(icon),
            )
        });
    (view, moving)
}

pub fn preview(cfg: &Config, frame: Rect) -> Div {
    preview_panel(cfg, frame, false)
}

fn preview_panel(cfg: &Config, frame: Rect, native_blur: bool) -> Div {
    let r = frame.inset(cfg.inset as f32);
    let accent = Accent::new(cfg);
    let gradient = move |alpha| accent.diagonal((r.w, r.h), 0.5, 1., alpha);
    let width = (cfg.border as f32).min(r.w.min(r.h) / 2.);
    let radius = (cfg.corner as f32 + width / 2.).min(r.w.min(r.h) / 2.);
    // The full-screen overlay has an AppKit HUD material below it. In the
    // inspector and on other platforms use its translucent neutral tint.
    let material = if cfg.blur && !native_blur {
        if cfg.dark {
            rgba(0x110e0858)
        } else {
            rgba(0xffffff88)
        }
    } else {
        rgba(0)
    };
    let mut panel = div()
        .absolute()
        .top(px(r.y))
        .left(px(r.x))
        .w(px(r.w))
        .h(px(r.h))
        .rounded(px(radius))
        .bg(material)
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(radius))
                .bg(gradient(cfg.opacity as f32 / 100.))
                .border_1()
                .border_color(rgba(if cfg.dark { 0xffffff0d } else { 0x0000000d })),
        );
    if width == 0. {
        return panel;
    }
    panel = panel.child(
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                let mut path = PathBuilder::fill();
                for inset in [0., width] {
                    let radius = (radius - inset)
                        .max(0.)
                        .min((r.w.min(r.h) / 2. - inset).max(0.));
                    for step in 0..=4 * 17 {
                        let index = if inset > 0. { 4 * 17 - step } else { step };
                        let corner = (index / 17) % 4;
                        let angle = (corner as f32 - 1. + (index % 17) as f32 / 16.)
                            * std::f32::consts::FRAC_PI_2;
                        let x = if corner <= 1 {
                            r.w - inset - radius
                        } else {
                            inset + radius
                        };
                        let y = if corner == 0 || corner == 3 {
                            inset + radius
                        } else {
                            r.h - inset - radius
                        };
                        let pos = bounds.origin
                            + point(px(x + radius * angle.cos()), px(y + radius * angle.sin()));
                        if step == 0 {
                            path.move_to(pos)
                        } else {
                            path.line_to(pos)
                        }
                    }
                    path.close();
                }
                if let Ok(p) = path.build() {
                    w.paint_path(p, gradient(1.));
                }
            },
        )
        .size_full(),
    );
    panel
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
    pub error: Option<String>,
}

impl Overlay {
    pub fn cadence(&self) -> Cadence {
        self.refresh.cadence.clone()
    }

    pub fn set_visual(&mut self, visual: Visual, cx: &mut Context<Self>) {
        // A sleeping display link can resume several milliseconds after input.
        // Start both transitions at the input, so the first frame already moves.
        self.changed = Instant::now();
        self.visual = visual;
        // A faster desktop clock must not insert extra paints between two
        // deadlines of a slower output. Keep the latest input for that tick.
        if !self.refresh.pending() {
            cx.notify();
        }
    }
}
impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Opening, sector and preview use one timestamp and request at most
        // one follow-up frame, even when all three transitions are active.
        let now = Instant::now();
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
            window.scale_factor()
        };
        let mut view = div().relative().size_full().overflow_hidden();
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
        if let Some(frame) = frame {
            #[cfg(target_os = "macos")]
            let native_blur = self.material.is_some();
            #[cfg(not(target_os = "macos"))]
            let native_blur = false;
            view = view.child(preview_panel(&self.config, frame, native_blur));
        } else {
            self.motion = None;
        }
        if self.config.radial && v.ring {
            let at = (
                (v.anchor.0 - v.screen.x) / scale,
                (v.anchor.1 - v.screen.y) / scale,
            );
            let elapsed = now.duration_since(self.entrance.start);
            let appearance = if self.config.animation < 4 && !cx.reduce_motion() {
                let t = (elapsed + self.refresh.cadence.lead()).as_secs_f32();
                moving |= t < 0.1;
                Appearance::opening(t)
            } else {
                Appearance::SHOWN
            };
            let (ring, turning) = draw_ring(
                &self.config,
                v.choice,
                at,
                appearance,
                &mut self.ring_motion,
                self.changed,
                now,
            );
            moving |= turning;
            view = view.child(ring);
        } else {
            self.ring_motion = None;
        }
        self.refresh.request(moving, now, window, cx);
        view
    }
}

pub async fn show(visual: Visual, cfg: Config, cx: &mut AsyncApp) -> Result<WindowHandle<Overlay>> {
    let s = visual.screen;
    #[cfg(target_os = "macos")]
    let display = platform::overlay_display(s).and_then(|id| cx.update(|cx| cx.find_display(id)));
    #[cfg(target_os = "windows")]
    let display =
        platform::refresh::overlay_display(s).and_then(|id| cx.update(|cx| cx.find_display(id)));
    #[cfg(target_os = "linux")]
    let display: Option<std::rc::Rc<dyn PlatformDisplay>> = None;
    // MacDisplay bounds are screen-relative, WindowsDisplay bounds are in
    // target-DPI logical pixels. Native positioning below still uses global s.
    let bounds = display
        .as_ref()
        .map(|display| display.bounds())
        .unwrap_or_else(|| Bounds::new(point(px(s.x), px(s.y)), size(px(s.w), px(s.h))));
    let options = WindowOptions {
        display_id: display.map(|display| display.id()),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        // The global mouse listener bypasses GPUI's input rate detector.
        // A non-activating popup would otherwise be paced at just 30 Hz.
        inactive_frame_interval: None,
        // Follow the system display clock during this short interaction,
        // without imposing GPUI's additional 30/60 Hz policy on the popup.
        low_power_frame_interval: None,
        thermal_frame_interval: None,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        kind: WindowKind::PopUp,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let win = cx
        .update(|cx| {
            cx.open_window(options, move |w, cx| {
                // The raw view is borrowed synchronously for the life of this GPUI window.
                let error = HasWindowHandle::window_handle(&*w)
                    .map_err(|e| anyhow::anyhow!("{e}"))
                    .and_then(|h| platform::overlay(h.as_raw(), s))
                    .err()
                    .map(|e| e.to_string());
                #[cfg(target_os = "macos")]
                let material = if cfg.blur {
                    HasWindowHandle::window_handle(&*w)
                        .ok()
                        .and_then(|h| crate::material::Material::new(h.as_raw()))
                } else {
                    None
                };
                let opened = Instant::now();
                cx.new(|cx| Overlay {
                    refresh: Refresh::new(s, w, cx),
                    ring_motion: None,
                    entrance: Entrance::new(opened),
                    changed: opened,
                    motion: None,
                    #[cfg(target_os = "macos")]
                    material,
                    visual,
                    config: cfg,
                    error,
                })
            })
        })
        .await?;
    if let Some(e) = win.read_with(cx, |v, _| v.error.clone())? {
        win.update(cx, |_, w, _| w.remove_window())?;
        anyhow::bail!(e);
    }
    Ok(win)
}

#[cfg(test)]
mod tests {
    use super::{Accent, Choice, Config, Selection, contour, ring_selection};
    use crate::layout::Action;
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
        assert_eq!(custom.start, gpui::rgb(0x102030));
        assert_eq!(custom.end, gpui::rgb(0xabcdef));
        cfg.gradient = false;
        assert_eq!(Accent::new(&cfg).end, custom.start);
    }
}
