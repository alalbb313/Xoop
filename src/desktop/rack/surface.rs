//! CPUI owns the rack window and every hit target. PNG encoding and image
//! loading and edge detection run off the UI thread. The strip is destroyed
//! at the end of retraction. All positions inside a frame are in logical pixels.
mod assets;
pub(in crate::desktop) use assets::cover;
mod commands;
#[cfg(windows)]
mod dropfiles;
mod frame;
mod motion;
mod view;

use super::{
    Event, Mailbox, RackConfig, Work, art,
    entries::cards::{Card, Deck},
    history::{self, Content},
    prepare,
};
use crate::{
    desktop::{studio::win, window_hwnd},
    i18n::tr,
    layout::Rect,
};
use anyhow::{Context, Result, ensure};
use assets::Images;
use commands::{Editor, Menu, Pending, Press};
use cpui::{AppControl, Bitmap, Color, Font, Key, Options, Style, Ui};
use frame::{Line, Slot};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    UI::WindowsAndMessaging::*,
};

const STRIP: &str = "rack";
const NOTE: &str = "rack-note";
const PREVIEW: &str = "rack-preview";
const STEP: Duration = Duration::from_millis(50);
const FALL_TIME: Duration = Duration::from_millis(550);
const FALL_DISTANCE: f32 = 520.;

#[cfg(windows)]
fn strip_style(old: u32, pass: bool) -> u32 {
    let style = (old | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
    if pass {
        style | WS_EX_TRANSPARENT
    } else {
        style & !WS_EX_TRANSPARENT
    }
}

// Keep winit's click-through configuration fixed. Switching it off through
// set_cursor_hittest rewrites the extended style and removes the layered
// bitmap until the renderer gets a chance to restore it.
#[cfg(windows)]
fn pass_pointer(ui: &Ui<'_>, pass: bool) {
    let Some(hwnd) = window_hwnd(ui) else { return };
    unsafe {
        let old = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next = strip_style(old, pass);
        if next != old {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next as i32);
        }
    }
}

#[cfg(unix)]
fn pass_pointer(ui: &mut Ui<'_>, pass: bool) {
    ui.set_click_through(pass);
}
#[cfg(unix)]
fn cursor() -> (f32, f32) {
    crate::desktop::pointer()
        .map(|(x, y)| (x as f32, y as f32))
        .unwrap_or((-1e8, -1e8))
}

fn fall_progress(elapsed: Duration) -> f32 {
    (elapsed.as_secs_f32() / FALL_TIME.as_secs_f32())
        .min(1.)
        .powi(3)
}

#[cfg(windows)]
fn cursor() -> (f32, f32) {
    let mut pt = POINT::default();
    unsafe {
        GetCursorPos(&mut pt);
    }
    (pt.x as f32, pt.y as f32)
}

#[derive(Clone, Copy)]
struct Display {
    rect: Rect,
    dpi: f32,
}
impl Display {
    fn choose(index: i32) -> Option<Self> {
        let mut screens = crate::platform::screens().ok()?;
        screens.sort_by(|a, b| {
            a.bounds
                .x
                .total_cmp(&b.bounds.x)
                .then(a.bounds.y.total_cmp(&b.bounds.y))
        });
        let (x, y) = cursor();
        let screen = screens
            .get(index as usize)
            .or_else(|| screens.iter().find(|s| s.bounds.contains(x, y)))
            .or_else(|| screens.first())?;
        let dpi = crate::platform::refresh::scale(screen.bounds).max(0.5);
        Some(Self {
            rect: screen.bounds,
            dpi,
        })
    }
    fn width(self) -> f32 {
        self.rect.w / self.dpi
    }
    fn height(self) -> f32 {
        (self.rect.h / self.dpi).min(520.)
    }
    // Reserve the entire flight on takeoff. Resizing per animation frame
    // would reallocate the layered window and invalidate the whole strip.
    fn strip_pixels(self, falling: bool) -> f32 {
        let height = if falling {
            // Rope + maximum card diagonal about its clip, including a
            // caption and shadow at the largest rack setting.
            48. + FALL_DISTANCE + 230. * frame::scale(2)
        } else {
            self.height()
        };
        (height * self.dpi).ceil().min(self.rect.h)
    }
    fn pointer(self) -> (f32, f32) {
        let (x, y) = cursor();
        ((x - self.rect.x) / self.dpi, (y - self.rect.y) / self.dpi)
    }
    fn physical(self, x: f32, y: f32) -> (i32, i32) {
        (
            (self.rect.x + x * self.dpi).round() as i32,
            (self.rect.y + y * self.dpi).round() as i32,
        )
    }
    fn origin(self) -> (f32, f32) {
        #[cfg(target_os = "linux")]
        {
            let frame = crate::platform::refresh::initial_frame(self.rect, self.dpi);
            (frame.x, frame.y)
        }
        #[cfg(not(target_os = "linux"))]
        {
            (self.rect.x / self.dpi, self.rect.y / self.dpi)
        }
    }
    fn options(self, name: &str, r: Rect) -> Options {
        let (x, y) = self.origin();
        Options::new(format!("Xoop · {}", tr(name)))
            .position(x + r.x, y + r.y)
            .size(r.w, r.h)
            .min_size(1., 1.)
            .always_on_top(true)
            .skip_taskbar(true)
            .decorations(false)
            .resizable(false)
            .transparent(true)
            .focused(false)
    }
    #[cfg(unix)]
    fn fullscreen(self) -> bool {
        // AppKit AX and X11 properties should not be queried at the display rate.
        thread_local! { static LAST:std::cell::Cell<Option<(Rect,Instant,bool)>>=const{std::cell::Cell::new(None)}; }
        LAST.with(|state| {
            if let Some((r, t, hidden)) = state.get()
                && r == self.rect
                && t.elapsed() < Duration::from_millis(400)
            {
                return hidden;
            }
            let hidden = crate::platform::foreground_target().is_ok_and(|t| {
                let (x, y) = t.frame.center();
                self.rect.contains(x, y) && crate::platform::is_fullscreen(&t)
            });
            state.set(Some((self.rect, Instant::now(), hidden)));
            hidden
        })
    }

    #[cfg(windows)]
    fn fullscreen(self) -> bool {
        let mut r = RECT::default();
        unsafe {
            let foreground = GetForegroundWindow();
            if foreground.is_null()
                || foreground == GetShellWindow()
                || foreground == GetDesktopWindow()
                || crate::platform::window_pid(foreground) == std::process::id()
                || GetWindowLongW(foreground, GWL_STYLE) as u32 & WS_CAPTION != 0
                || GetWindowRect(foreground, &mut r) == 0
            {
                return false;
            }
        }
        let b = self.rect;
        r.left as f32 <= b.x + 1.
            && r.top as f32 <= b.y + 1.
            && r.right as f32 >= b.x + b.w - 1.
            && r.bottom as f32 >= b.y + b.h - 1.
    }
}

#[derive(Default)]
struct Motion {
    current: f32,
    start: f32,
    goal: f32,
    since: Option<Instant>,
}
impl Motion {
    fn slide(&mut self, showing: bool, now: Instant) -> f32 {
        if showing {
            self.approach(1., now, 0.17)
        } else {
            // Same smoothstep as the compatibility backend's RackMotion.h.
            self.animate(0., now, 0.17, |t| t * t * (3. - 2. * t))
        }
    }

    fn approach(&mut self, goal: f32, now: Instant, seconds: f32) -> f32 {
        self.animate(goal, now, seconds, |t| 1. - (1. - t).powi(3))
    }

    fn animate(&mut self, goal: f32, now: Instant, seconds: f32, curve: fn(f32) -> f32) -> f32 {
        if goal != self.goal {
            self.start = self.current;
            self.goal = goal;
            self.since = Some(now);
        }
        if let Some(at) = self.since {
            let t = now.saturating_duration_since(at).as_secs_f32() / seconds;
            if t >= 1. {
                self.current = goal;
                self.since = None
            } else {
                self.current = self.start + (goal - self.start) * curve(t)
            }
        }
        self.current
    }
}

#[derive(Default)]
struct Spring {
    value: f32,
    velocity: f32,
    last: Option<Instant>,
    moving: bool,
}
impl Spring {
    fn step(&mut self, target: f32, now: Instant, response: f32, damping: f32) -> f32 {
        let dt = self
            .last
            .replace(now)
            .map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f32())
            .min(0.05);
        let omega = std::f32::consts::TAU / response;
        let decay = omega * damping;
        let freq = omega * (1. - damping * damping).sqrt();
        let delta = self.value - target;
        let c = (self.velocity + decay * delta) / freq;
        let (sin, cos) = (freq * dt).sin_cos();
        let envelope = (-decay * dt).exp();
        self.value = target + envelope * (delta * cos + c * sin);
        self.velocity = envelope * (self.velocity * cos - (decay * c + freq * delta) * sin);
        self.moving = (self.value - target).abs() >= 0.003 || self.velocity.abs() >= 0.01;
        if !self.moving {
            self.value = target;
            self.velocity = 0.;
        }
        self.value
    }
}

pub(super) struct Shelf {
    pub pipe: Arc<Mailbox>,
    pub counts: (usize, usize),
    pub preview: bool,
    preview_hidden: bool,
    pub suspended: bool,
    fullscreen_hidden: bool,
    bubble: Option<Rect>,
    config: RackConfig,
    hover_enabled: bool,
    deck: Deck,
    encoder: prepare::Worker,
    svg: Option<(Arc<str>, bool)>,
    images: Images,
    display: Display,
    checked: Instant,
    mounted: Option<(usize, Rect)>,
    visible: bool,
    hotkey: bool,
    leave: Instant,
    reveal: Motion,
    size: Motion,
    envelope: Spring,
    envelope_x: Option<Spring>,
    basket: Spring,
    scroll: Motion,
    target: f32,
    slots: HashMap<i32, Slot>,
    sprites: motion::Sprites,
    hover: Option<(i32, Instant)>,
    hover_lost: Option<Instant>,
    flyout: Option<(i32, Rect)>,
    press: Option<Press>,
    menu: Option<Menu>,
    editor: Option<Editor>,
    pending: Pending,
    color_scroll: HashMap<i32, usize>,
    message: Option<(i32, &'static str, Instant)>,
}

impl Shelf {
    pub fn new(config: RackConfig, wake: cpui::Waker) -> Result<Self> {
        let dir = super::directory(true)?;
        let deck = Deck::load(dir.clone())?;
        let display = Display::choose(config.display_screen).context("rack monitor")?;
        let pipe = Mailbox::new(wake.clone());
        let receiver = pipe.clone();
        let encoder =
            prepare::Worker::new(dir.join("cards"), move |output| receiver.complete(output))?;
        let images = Images::new(wake, config.display_mode == 0, dir.join("cards"))?;
        let now = Instant::now();
        pipe.ready.store(true, Ordering::Release);
        let scale = frame::scale(config.size);
        Ok(Self {
            pipe,
            counts: (0, 0),
            preview: false,
            preview_hidden: false,
            suspended: false,
            fullscreen_hidden: false,
            bubble: None,
            config,
            hover_enabled: false,
            deck,
            encoder,
            svg: None,
            images,
            display,
            checked: now,
            mounted: None,
            visible: config.display_mode == 2,
            hotkey: false,
            leave: now,
            reveal: Motion::default(),
            size: Motion {
                goal: scale,
                current: scale,
                ..Default::default()
            },
            envelope: Spring::default(),
            envelope_x: None,
            basket: Spring::default(),
            scroll: Motion::default(),
            target: f32::MAX,
            slots: HashMap::new(),
            sprites: Default::default(),
            hover: None,
            hover_lost: None,
            flyout: None,
            press: None,
            menu: None,
            editor: None,
            pending: Pending::default(),
            color_scroll: HashMap::new(),
            message: None,
        })
    }

    pub fn configure(&mut self, cfg: RackConfig, hover: bool) {
        if cfg.display_mode != self.config.display_mode {
            self.visible = cfg.display_mode == 2;
            self.hotkey = false;
            self.images.monitor(cfg.display_mode == 0);
        }
        if cfg.display_screen != self.config.display_screen
            && let Some(d) = Display::choose(cfg.display_screen)
        {
            self.display = d;
        }
        self.config = cfg;
        if self.hover_enabled && !hover {
            // The pointer can still be over the old preview. Clear it now,
            // without waiting for another hit on its originating card.
            self.flyout = None;
            self.hover = None;
            self.hover_lost = None;
        }
        self.hover_enabled = hover;
    }

    fn hide(&mut self) {
        if self.preview {
            self.preview_hidden = true;
        } else {
            self.visible = false;
            self.hotkey = false;
        }
        self.menu = None;
        self.flyout = None;
    }

    fn toggle(&mut self) {
        if self.preview {
            self.preview_hidden = !self.preview_hidden;
            return;
        }
        self.visible = !self.visible;
        self.hotkey = self.visible && self.config.display_mode == 0;
        self.menu = None;
        self.flyout = None;
        if self.visible
            && let Some(d) = Display::choose(self.config.display_screen)
        {
            self.display = d
        }
    }

    fn insert(&mut self, card: Card, origin: Option<[i32; 4]>) -> Result<()> {
        if let Some(d) = Display::choose(self.config.display_screen) {
            self.display = d
        }
        let line = Line::new(
            self.config,
            self.display.width(),
            frame::scale(self.config.size),
            &self.deck.cards,
        );
        let capacity = if self.config.max_mode == 1 {
            usize::MAX
        } else {
            line.capacity
        };
        let id = self.deck.add(card, capacity)?;
        // Adding a card may retire older, unlocked cards at capacity.
        self.images.retain_deck(&self.deck);
        let now = Instant::now();
        if self.config.display_mode == 0 {
            self.visible = true;
            self.leave = now + Duration::from_secs(3);
        }
        if let Some(slot) = self.slots.get_mut(&id) {
            slot.shake(now)
        } else {
            self.slots
                .entry(id)
                .or_default()
                .arrive(now, origin, self.display);
        }
        self.target = f32::MAX;
        Ok(())
    }

    fn drain(&mut self) {
        if self.flyout.is_none() {
            self.images.stop_preview();
        }
        self.images.collect(&mut self.deck);
        if self.images.entered()
            && self.config.display_mode == 0
            && !self.suspended
            && !self.preview
            && let Some(d) = Display::choose(self.config.display_screen)
        {
            let (x, y) = d.pointer();
            if x >= 18. && x <= d.width() - 18. && (0.0..=10.).contains(&y) && !d.fullscreen() {
                self.display = d;
                self.visible = true;
                self.leave = Instant::now() + Duration::from_millis(500);
            }
        }
        while let Some(work) = self.pipe.next() {
            match work {
                Work::Toggle => self.toggle(),
                Work::Capture(bitmap, rect) => {
                    self.encoder.submit(prepare::Input::Capture(bitmap, rect))
                }
                Work::Hang(Content::Image(image), fallback) => {
                    self.encoder.submit(prepare::Input::Manual(image, fallback))
                }
                Work::Hang(Content::Text(text), fallback)
                    if text.len() <= 1 << 20
                        && (text.trim_start().starts_with("<svg")
                            || text.trim_start().starts_with("<?xml") && text.contains("<svg")) =>
                {
                    let source: Arc<str> = text.into();
                    self.pipe.rendering_svg(source.len());
                    self.svg = Some((source.clone(), fallback));
                    self.encoder.submit(prepare::Input::Svg(source));
                }
                Work::Prepared(output) => {
                    if let Some((source, fallback)) = self.svg.take() {
                        let c = output
                            .path
                            .as_deref()
                            .and_then(|p| Card::image(p, output.width, output.height).ok())
                            .map(|mut c| {
                                c.card_type = 1;
                                c.svg = source.to_string();
                                c
                            })
                            .unwrap_or_else(|| Card::text(source.to_string(), false));
                        if self.insert(c, None).is_err() {
                            self.pipe.emit(if fallback {
                                Event::Pin(Content::Text(source.to_string()), None)
                            } else {
                                Event::HangFailed
                            });
                        }
                        continue;
                    }
                    let result = output
                        .path
                        .as_deref()
                        .context("rack PNG")
                        .and_then(|p| Card::image(p, output.width, output.height))
                        .and_then(|card| self.insert(card, output.rect));
                    if result.is_err() {
                        self.pipe
                            .emit(output.fallback.map_or(Event::HangFailed, |img| {
                                Event::Pin(Content::Image(img), None)
                            }));
                    }
                }
                Work::Recording(path) => {
                    if Card::files(vec![path.to_string_lossy().into_owned()], true)
                        .and_then(|c| self.insert(c, None))
                        .is_err()
                    {
                        self.pipe.emit(Event::HangFailed)
                    }
                }
                Work::Hang(content, fallback) => {
                    let card = match &content {
                        Content::Text(t) => Ok(Card::text(t.clone(), false)),
                        Content::Files(files) => Card::files(files.clone(), false),
                        Content::Image(_) => unreachable!(),
                    };
                    if card.and_then(|c| self.insert(c, None)).is_err() {
                        self.pipe.emit(if fallback {
                            Event::Pin(content, None)
                        } else {
                            Event::HangFailed
                        });
                    }
                }
            }
        }
    }

    fn expanded(&self) -> bool {
        if self.preview {
            !self.preview_hidden
        } else {
            self.visible
        }
    }

    fn showing(&self) -> bool {
        self.expanded() || self.editor.is_some() || self.pending.busy()
    }
    #[cfg(unix)]
    fn mount(&mut self, ui: &mut Ui<'_>, falling: bool) {
        let Some(id) = window_hwnd(ui) else {
            return;
        };
        #[cfg(target_os = "linux")]
        {
            let target = crate::platform::refresh::logical_frame(ui, self.display.rect);
            let dpi = self.display.rect.w / target.w;
            if (self.display.dpi - dpi).abs() > 0.001 {
                self.display.dpi = dpi;
                self.mounted = None;
            }
        }
        let mut b = self.display.rect;
        b.h = self.display.strip_pixels(falling);
        let scale = self.display.dpi;
        let (x, y) = self.display.origin();
        let target = Rect::new(x, y, b.w / scale, b.h / scale);
        if self.mounted == Some((id, target)) {
            return;
        }
        ui.set_window_position(target.x, target.y);
        ui.set_window_size(target.w, target.h);
        #[cfg(target_os = "macos")]
        {
            // The token comes from the live CPUI frame's NSView.
            let window = unsafe { &*(id as *const objc2_app_kit::NSWindow) };
            window.setHasShadow(false);
            window.setLevel(objc2_app_kit::NSPopUpMenuWindowLevel);
            window.setAnimationBehavior(objc2_app_kit::NSWindowAnimationBehavior::None);
            window.setCollectionBehavior(
                objc2_app_kit::NSWindowCollectionBehavior::CanJoinAllSpaces
                    | objc2_app_kit::NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
        }
        self.mounted = Some((id, target));
        ui.request_repaint();
    }

    #[cfg(windows)]
    fn mount(&mut self, ui: &mut Ui<'_>, falling: bool) {
        use windows_sys::Win32::Graphics::Dwm::{
            DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute,
        };
        let Some(hwnd) = window_hwnd(ui) else { return };
        let mut b = self.display.rect;
        b.h = self.display.strip_pixels(falling);
        let key = (hwnd as usize, b);
        if self.mounted == Some(key) {
            return;
        }
        let new_window = self.mounted.is_none_or(|(id, _)| id != hwnd as usize);
        unsafe {
            if new_window {
                pass_pointer(ui, true);
                let disabled = 1_i32;
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_TRANSITIONS_FORCEDISABLED as _,
                    (&raw const disabled).cast(),
                    size_of::<i32>() as _,
                );
            }
            if SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                b.x as i32,
                b.y as i32,
                b.w as i32,
                b.h as i32,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOREDRAW | SWP_NOCOPYBITS,
            ) == 0
            {
                ui.request_repaint_after(STEP);
                return;
            }
        }
        self.mounted = Some(key);
        ui.request_repaint();
    }

    fn update_display(&mut self, now: Instant) {
        if self.sprites.animated()
            || self.pending.falling()
            || now.duration_since(self.checked) < Duration::from_millis(400)
        {
            return;
        }
        self.checked = now;
        if self.press.is_none()
            && self.menu.is_none()
            && self.editor.is_none()
            && self.bubble.is_none()
            && let Some(d) = Display::choose(self.config.display_screen)
        {
            if self.display.rect != d.rect || self.display.dpi != d.dpi {
                self.flyout = None;
                self.display = d;
                #[cfg(unix)]
                {
                    self.mounted = None;
                }
            }
        }
    }

    fn reset_strip(&mut self) {
        self.fullscreen_hidden = false;
        self.bubble = None;
        self.images.close();
        self.mounted = None;
        self.reveal = Motion::default();
        self.sprites = Default::default();
        self.flyout = None;
        self.menu = None;
        self.hover = None;
        self.hover_lost = None;
        self.press = None;
    }

    fn render(&mut self, ui: &mut Ui<'_>, envelope_editing: bool) {
        let now = Instant::now();
        self.update_display(now);
        self.finish_pending(ui, now);
        let hidden = !self.preview && self.display.fullscreen();
        if hidden && !self.fullscreen_hidden {
            ui.waker().wake();
        }
        self.fullscreen_hidden = hidden;
        if hidden {
            if !self.showing() {
                self.reset_strip();
                ui.close_window();
                return;
            }
            self.images.close();
            self.sprites = Default::default();
            self.mount(ui, false);
            if self.flyout.take().is_some() {
                ui.waker().wake();
            }
            self.press = None;
            self.menu = None;
            pass_pointer(ui, true);
            ui.request_repaint_after(Duration::from_millis(250));
            return;
        }
        let d = self.display;
        let mode = self.config.display_mode;
        let pointer = d.pointer();
        let scale = self
            .size
            .approach(frame::scale(self.config.size), now, 0.22);
        let line = Line::new(self.config, d.width(), scale, &self.deck.cards);
        let inside = (pointer.0 >= 18.
            && pointer.0 <= d.width() - 18.
            && pointer.1 >= 0.
            && pointer.1 <= line.bottom)
            || self
                .flyout
                .is_some_and(|(_, r)| r.contains(pointer.0, pointer.1))
            || self.menu.is_some()
            || envelope_editing
            || self.bubble.is_some_and(|r| {
                let (x, y) = d.physical(pointer.0, pointer.1);
                r.contains(x as f32, y as f32)
            })
            || self.press.is_some()
            || self.pending.dragging.is_some();
        if inside {
            self.hotkey = false;
            self.leave = self.leave.max(now + Duration::from_millis(500));
        } else if mode == 0
            && !self.hotkey
            && self.visible
            && now >= self.leave
            && !self.preview
            && !self.sprites.animated()
        {
            self.visible = false;
            ui.waker().wake();
        }
        let showing = self.showing() && !self.suspended;
        let expand = self.reveal.slide(showing, now);
        if expand <= 0. && !showing {
            // The final frame is empty. Close the layered window without
            // changing its styles or resizing it on the way out.
            self.reset_strip();
            ui.close_window();
            return;
        }
        self.target = self.target.clamp(0., line.scroll);
        if self.scroll.since.is_none() && self.scroll.goal == 0. && self.slots.is_empty() {
            self.scroll.current = self.target;
            self.scroll.goal = self.target;
        }
        let offset = self.scroll.approach(self.target, now, 0.19);
        let mut frame = line.frame(&self.deck.cards, offset, expand, self.display.dpi);
        let mut moving = self.motion(&mut frame, now);
        if let Some(cx) = frame.line.envelope {
            let slot = self.envelope_x.get_or_insert_with(|| Spring {
                value: cx,
                ..Default::default()
            });
            let x = slot.step(cx, now, 0.55, 0.78);
            moving |= slot.moving;
            frame.line.envelope = Some(x);
            let y = frame.rope(x);
            if let Some(envelope) = frame.envelope.as_mut() {
                envelope.x = x - envelope.w / 2.;
                envelope.y = y + 8. * scale;
            }
        }
        self.sprites.sync(&frame, &self.deck, now);
        self.mount(ui, self.sprites.falling() || self.pending.falling());
        self.paint(ui, &frame, now);
        let expanded = self.expanded();
        self.interact(ui, &frame, pointer, now);
        if expanded && !self.expanded() {
            ui.waker().wake();
        }
        let animated = moving
            || self.pending.falling()
            || self.sprites.animated()
            || self.envelope.moving
            || self.basket.moving
            || [&self.reveal, &self.size, &self.scroll]
                .iter()
                .any(|m| m.since.is_some());
        if animated || self.press.is_some() {
            ui.request_repaint()
        } else {
            ui.request_repaint_after(STEP)
        }
    }
}

impl Drop for Shelf {
    fn drop(&mut self) {
        self.pipe.ready.store(false, Ordering::Release);
        self.pipe.stop();
    }
}

pub(in crate::desktop) fn surface_open(app: &AppControl<'_>) -> bool {
    [STRIP, NOTE, PREVIEW]
        .iter()
        .any(|name| app.windows().contains(&win(name)))
}

/// Return whether a popup still has a visible anchor. The strip window
/// itself can outlive that anchor for the entire exit animation.
pub(super) fn sync(shelf: Option<&mut Shelf>, app: &mut AppControl<'_>) -> bool {
    let Some(s) = shelf else {
        for name in [STRIP, NOTE, PREVIEW] {
            if app.windows().contains(&win(name)) {
                app.close_window(win(name))
            }
        }
        return false;
    };
    if !s.preview {
        s.preview_hidden = false;
    }
    s.drain();
    let d = s.display;
    let open = app.windows().contains(&win(STRIP));
    if s.suspended {
        if open {
            app.close_window(win(STRIP))
        }
        s.reset_strip();
    } else if s.showing() && !open {
        s.mounted = None;
        app.open_window(
            win(STRIP),
            d.options("晾衣架", Rect::new(0., 0., d.width(), d.height()))
                .click_through(true),
        );
    }
    let child_visible = open && !s.suspended && s.showing();
    let rack_available = child_visible
        && s.expanded()
        && !s.fullscreen_hidden
        && s.bubble
            .is_none_or(|r| d.rect.contains(r.center().0, r.center().1));
    if !rack_available
        || !["rack-envelope", "rack-basket"]
            .iter()
            .any(|id| app.windows().contains(&win(id)))
    {
        s.bubble = None;
    }
    for (name, title, area) in [
        (NOTE, "编辑便签", s.editor.as_ref().map(|ed| ed.rect)),
        (PREVIEW, "晾衣架", s.flyout.map(|(_, r)| r)),
    ] {
        let shown = app.windows().contains(&win(name));
        if let Some(r) = area.filter(|_| child_visible) {
            if !shown {
                app.open_window(
                    win(name),
                    d.options(title, r)
                        .parent(win(STRIP))
                        .focused(name == NOTE)
                        .click_through(name == PREVIEW),
                );
            }
        } else if shown {
            app.close_window(win(name))
        }
    }
    rack_available
}

pub(super) fn ui(shelf: Option<&mut Shelf>, ui: &mut Ui<'_>, envelope_editing: bool) -> bool {
    let id = ui.window();
    #[cfg(target_os = "macos")]
    if [NOTE, PREVIEW, "rack-envelope", "rack-basket"]
        .iter()
        .any(|name| id == win(name))
        && let Some(handle) = window_hwnd(ui)
    {
        // The strip floats over the menu bar. A plain always-on-top panel
        // sits below it on AppKit, even if the panel was opened afterwards.
        ui.local(("rack-popup-level", handle), || {
            let window = unsafe { &*(handle as *const objc2_app_kit::NSWindow) };
            window.setHasShadow(false);
            window.setLevel(objc2_app_kit::NSPopUpMenuWindowLevel + 1);
            window.setAnimationBehavior(objc2_app_kit::NSWindowAnimationBehavior::None);
            window.setCollectionBehavior(
                objc2_app_kit::NSWindowCollectionBehavior::CanJoinAllSpaces
                    | objc2_app_kit::NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
            handle
        });
    }
    if id == win("rack-envelope") || id == win("rack-basket") {
        // The popup is drawn by Studio. Keep only its physical bounds for
        // the strip's live cursor check, even when the popup stops repainting.
        #[cfg(unix)]
        if let Some(s) = shelf
            && let Some((x, y)) = ui.window_position()
        {
            let (w, h) = ui.window_size();
            let bounds = Rect::new(x, y, w, h);
            #[cfg(target_os = "linux")]
            let bounds = crate::platform::refresh::physical_frame(ui, bounds);
            s.bubble = Some(bounds);
        }
        #[cfg(windows)]
        if let Some(s) = shelf
            && let Some(hwnd) = window_hwnd(ui)
        {
            let mut r = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut r) } != 0 {
                s.bubble = Some(Rect::new(
                    r.left as f32,
                    r.top as f32,
                    (r.right - r.left) as f32,
                    (r.bottom - r.top) as f32,
                ));
            }
        }
        return false;
    }
    if [STRIP, NOTE, PREVIEW].iter().all(|n| id != win(n)) {
        return false;
    }
    if let Some(s) = shelf.filter(|s| !s.suspended) {
        if id == win(STRIP) {
            s.render(ui, envelope_editing)
        } else if id == win(NOTE) {
            s.edit(ui)
        } else {
            s.preview_ui(ui)
        }
    } else {
        ui.close_window()
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn hit_testing_keeps_the_layered_nonactivating_style() {
        let dragging = strip_style(WS_EX_APPWINDOW | WS_EX_TOPMOST, true);
        let interactive = strip_style(dragging, false);
        assert_eq!(dragging ^ interactive, WS_EX_TRANSPARENT);
        assert_eq!(
            interactive,
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST
        );
        assert_eq!(strip_style(interactive, true), dragging);
        assert_eq!(strip_style(interactive, false), interactive);
    }

    #[test]
    fn retraction_finishes_at_zero_and_reverses_without_jumping() {
        let mut motion = Motion::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(motion.slide(true, start), 0.);
        assert_eq!(motion.slide(true, at(170)), 1.);
        assert_eq!(motion.slide(false, at(170)), 1.);
        assert!(motion.slide(false, at(187)) > 0.97);
        let half = motion.slide(false, at(255));
        assert!((half - 0.5).abs() < 0.001);
        assert_eq!(motion.slide(true, at(255)), half);
        assert_eq!(motion.slide(true, at(425)), 1.);
        assert_eq!(motion.slide(false, at(425)), 1.);
        assert_eq!(motion.slide(false, at(595)), 0.);
        assert!(motion.since.is_none());
    }
}
