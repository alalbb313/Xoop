//! Pinned windows outlive the selector. Hide/show uses native window visibility,
//! so re-showing does not duplicate pins or lose positions and scale.
mod animation;
mod menu;
mod ocr;
mod tools;
mod view;

use super::{
    Output, PinLayers, Request, bitmap,
    history::{self, Content},
    load_image, panel,
    reader::PinText,
};
use crate::{
    desktop::{
        ToolbarStyle, ToolsConfig,
        board::ink::{PinAction, PinInk},
    },
    i18n::tr,
};
use anyhow::{Context, Result, ensure};
use cpui::{AppControl, Bitmap, CursorIcon, Key, Shortcut, Ui, Window};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use view::{Drag, Frame};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::POINT,
    UI::{
        Input::KeyboardAndMouse::{GetDoubleClickTime, GetKeyState, VK_CONTROL},
        WindowsAndMessaging::{GetCursorPos, GetSystemMetrics, SM_CXDOUBLECLK, SM_CYDOUBLECLK},
    },
};

type Point = (f32, f32);
const MAX_BYTES: usize = 256 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Command {
    Copy,
    CopyClose,
    CopyFile,
    Save,
    Ocr,
    Edit,
    Import,
    Rotate(bool),
    Flip(bool),
    Play,
    Thumbnail,
    Focus,
    Top,
    Border,
    Lock,
    Opacity(u8),
    Crop(bool),
    Reset,
    Destroy,
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Behavior {
    wheel: u8,
    double_click: Command,
    radius: u8,
    fit: bool,
    auto_ocr: bool,
    copy_ocr: bool,
    ocr_auto_copy: bool,
}

impl Default for Behavior {
    fn default() -> Self {
        Self::from(&ToolsConfig::default())
    }
}

impl From<&ToolsConfig> for Behavior {
    fn from(cfg: &ToolsConfig) -> Self {
        Self {
            wheel: cfg.pin_wheel_action.min(2),
            double_click: match cfg.pin_double_click {
                1 => Command::Close,
                2 => Command::Destroy,
                _ => Command::Thumbnail,
            },
            radius: cfg.pin_border_radius.min(24),
            fit: cfg.pin_auto_fit,
            auto_ocr: cfg.pin_auto_ocr,
            copy_ocr: cfg.pin_copy_ocr,
            ocr_auto_copy: cfg.ocr_auto_copy,
        }
    }
}

struct View {
    behavior: Behavior,
    wheel: crate::desktop::board::Wheel,
    #[cfg(windows)]
    wheel_mounted: bool,
    #[cfg(unix)]
    pending_scroll: f32,
    #[cfg(target_os = "linux")]
    initial_pixels: Option<crate::layout::Rect>,
    opacity_by_wheel: bool,
    opacity_remainder: i32,
    discard_on_close: bool,
    text: ocr::Layer,
    original: Option<Frame>,
    restore_frame: Option<Frame>,
    drag: Option<Drag>,
    click: Option<(Instant, Point)>,
    tip: Option<(Instant, String)>,
    crop: Option<f32>,
    locked: bool,
    unlock_started: Option<Instant>,
    top: bool,
    border: bool,
    baked: Option<view::BakedFrame>,
    shadow: Option<view::Shadow>,
    opacity: u8,
}
impl Default for View {
    fn default() -> Self {
        Self {
            behavior: Behavior::default(),
            wheel: Default::default(),
            #[cfg(windows)]
            wheel_mounted: false,
            #[cfg(unix)]
            pending_scroll: 0.,
            #[cfg(target_os = "linux")]
            initial_pixels: None,
            opacity_by_wheel: false,
            opacity_remainder: 0,
            discard_on_close: false,
            text: Default::default(),
            original: None,
            restore_frame: None,
            drag: None,
            click: None,
            tip: None,
            crop: None,
            locked: false,
            unlock_started: None,
            top: true,
            border: true,
            baked: None,
            shadow: None,
            opacity: 100,
        }
    }
}

#[derive(Clone)]
enum Payload {
    Image(Bitmap),
    Note(Content),
}

impl Payload {
    fn bytes(&self) -> usize {
        match self {
            Self::Image(b) => b.rgba().len(),
            Self::Note(c) => c.bytes(),
        }
    }

    fn from_content(content: Content) -> (Self, Option<animation::Source>) {
        match content {
            Content::Image(image) => (Self::Image(bitmap(image)), None),
            Content::Files(ref paths) if paths.len() == 1 => {
                let path = Path::new(&paths[0]);
                if local_image(path)
                    && let Ok(img) = load_image(path)
                {
                    let source = animation::Source::open(path, img.dimensions());
                    return (Self::Image(bitmap(img)), source);
                }
                (Self::Note(content), None)
            }
            other => (Self::Note(other), None),
        }
    }
}

// A file-list clipboard entry can be supplied by another application.
// Never auto-open UNC paths, device paths or remote drives for a preview.
fn local_image(path: &Path) -> bool {
    #[cfg(windows)]
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let Some(ext) = path.extension().and_then(|v| v.to_str()) else {
        return false;
    };
    if !matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "apng" | "webp" | "bmp" | "jpg" | "jpeg" | "gif" | "tiff" | "tif"
    ) {
        return false;
    }
    #[cfg(unix)]
    {
        path.is_absolute()
            && !path.starts_with("/dev")
            && !path.starts_with("/proc")
            && path
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES as u64)
    }
    #[cfg(windows)]
    {
        let Some(std::path::Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        let std::path::Prefix::Disk(letter) = prefix.kind() else {
            return false;
        };
        let root = [letter as u16, 58, 92, 0];
        path.is_absolute() && matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6)
    }
}

struct Pin {
    payload: Payload,
    motion: animation::Motion,
    ink: PinInk,
    palette: tools::Palette,
    position: Option<Point>,
    size: Point,
    view: View,
}
#[derive(Default)]
pub(super) struct Pins {
    appearance: Option<ToolbarStyle>,
    behavior: Behavior,
    open: Vec<(Window, Pin)>,
    last: Option<Pin>,
    hidden: bool,
    next: u64,
    focus: Option<Window>,
    visibility_dirty: bool,
    request: Option<Request>,
    menu: menu::State,
    decoder: Option<animation::Decoder>,
}

impl Pins {
    pub(super) fn take_tool_color(&mut self) -> Option<u32> {
        self.open
            .iter_mut()
            .find_map(|(_, pin)| pin.ink.take_tool_color())
    }

    pub(super) fn configure(&mut self, cfg: &ToolsConfig) {
        let mut style = cfg.pin_toolbar;
        style.initial = cfg.toolbar.initial;
        let behavior = Behavior::from(cfg);
        if self.appearance.replace(style) == Some(style) && self.behavior == behavior {
            return;
        }
        self.behavior = behavior;
        for (_, pin) in &mut self.open {
            pin.ink.configure(style);
            pin.view.behavior = behavior;
            pin.view.text.reconfigure(behavior);
        }
    }

    pub(super) fn reserve(&self, bytes: usize) -> Result<()> {
        ensure!(
            bytes > 0 && self.open.len() < 16 && bytes <= self.available(),
            "贴图数量或内存已达上限"
        );
        Ok(())
    }

    pub(super) fn content(
        &mut self,
        app: &mut AppControl<'_>,
        content: Content,
        anchor: Option<(i32, i32)>,
    ) -> Result<()> {
        let (payload, source) = Payload::from_content(content);
        self.reserve(payload.bytes())?;
        self.add(app, payload, None, source, anchor, (None, None));
        Ok(())
    }
    pub(super) fn image(
        &mut self,
        app: &mut AppControl<'_>,
        image: Bitmap,
        selection: Option<[i32; 4]>,
        text: Option<PinText>,
        layers: Option<PinLayers>,
    ) {
        self.add(
            app,
            Payload::Image(image),
            selection,
            None,
            None,
            (text, layers),
        );
    }

    fn add(
        &mut self,
        app: &mut AppControl<'_>,
        payload: Payload,
        selection: Option<[i32; 4]>,
        source: Option<animation::Source>,
        anchor: Option<(i32, i32)>,
        (text, layers): (Option<PinText>, Option<PinLayers>),
    ) {
        let baked = match &payload {
            Payload::Image(image) if layers.is_none() && source.is_none() => {
                view::BakedFrame::read(image)
            }
            _ => None,
        };
        let ink = match (&payload, layers) {
            (Payload::Image(b), Some(layers)) => PinInk::from_layers(b, layers),
            _ => PinInk::default(),
        };
        let (size, position, _dpi) = placement(&payload, selection, anchor, self.behavior.fit);
        #[cfg(target_os = "linux")]
        let initial_pixels = position.map(|(x, y)| {
            crate::layout::Rect::new(x * _dpi, y * _dpi, size.0 * _dpi, size.1 * _dpi)
        });
        #[cfg(target_os = "linux")]
        let position = initial_pixels.map(|pixels| {
            let r = crate::platform::refresh::initial_frame(pixels, _dpi);
            (r.x, r.y)
        });
        self.show(
            app,
            Pin {
                payload,
                motion: animation::Motion::new(source),
                ink,
                palette: Default::default(),
                position,
                size,
                view: View {
                    baked,
                    #[cfg(target_os = "linux")]
                    initial_pixels,
                    ..View::default()
                },
            },
            text,
        );
    }
    fn show(&mut self, app: &mut AppControl<'_>, mut pin: Pin, text: Option<PinText>) {
        pin.view.behavior = self.behavior;
        if matches!(pin.payload, Payload::Image(_)) {
            pin.view.text = ocr::Layer::on_open(self.behavior, text);
        }
        if let Some(style) = self.appearance {
            pin.ink.configure(style);
        }
        if self.hidden || self.focus.is_some() {
            self.focus = None;
            self.hidden = false;
            self.visibility(app);
        }
        self.next = self.next.wrapping_add(1);
        let id = Window::named(("xoop-pin", self.next));
        let mut options = panel("贴图", pin.size.0, pin.size.1)
            .always_on_top(pin.view.top)
            .decorations(false)
            .skip_taskbar(true);
        if matches!(&pin.payload, Payload::Image(_)) {
            // CPUI normally resizes a transparent window from inside its
            // edges. WinPin instead resizes proportionally from those edges.
            options = options.transparent(true).resizable(false).min_size(1., 1.);
        }
        if let Some((x, y)) = pin.position {
            options = options.position(x, y);
        }
        app.open_window(id, options);
        self.open.push((id, pin));
        self.load_animations(app);
    }
    pub(super) fn restore(&mut self, app: &mut AppControl<'_>) -> Result<()> {
        let pin = self.last.as_ref().context("没有可恢复的贴图")?;
        self.reserve(pin.bytes())?;
        let mut pin = self.last.take().unwrap();
        pin.view.restore_frame = pin.position.map(|origin| Frame {
            origin,
            size: pin.size,
        });
        self.show(app, pin, None);
        Ok(())
    }
    pub(super) fn toggle(&mut self, app: &mut AppControl<'_>) {
        if self.open.is_empty() {
            return;
        }
        self.hidden = !self.hidden;
        self.visibility(app);
    }
    fn visibility(&mut self, app: &mut AppControl<'_>) {
        self.visibility_dirty = false;
        for (id, pin) in &mut self.open {
            let id = *id;
            if self.hidden || self.focus.is_some_and(|focused| focused != id) {
                pin.motion.suspend();
                pin.ink.interrupt();
                if pin.palette.mounted {
                    app.hide_window(tools::window(id));
                }
                pin.view.drag = None;
                pin.view.click = None;
                pin.view.unlock_started = None;
                app.hide_window(id)
            } else {
                app.show_window(id);
                if pin.palette.mounted {
                    app.show_window(tools::window(id));
                }
            }
        }
    }
    pub(super) fn update(&mut self, app: &mut AppControl<'_>) {
        self.sync_palettes(app);
        self.sync_ocr(app);
        self.sync_closed(app.windows());
        self.menu.update(app, self.hidden, self.focus);
        self.load_animations(app);
        if self.visibility_dirty {
            self.visibility(app);
        }
    }
    fn sync_closed(&mut self, ids: &[Window]) {
        for (_, mut pin) in self.open.extract_if(.., |(id, _)| !ids.contains(id)) {
            // Only a regular close enters the restore slot. A destroyed pin
            // owns neither its original file nor a previous pin's history.
            if pin.view.discard_on_close {
                continue;
            }
            pin.view.drag = None;
            pin.view.click = None;
            pin.view.tip = None;
            pin.view.text = Default::default();
            pin.view.shadow = None;
            #[cfg(windows)]
            {
                pin.view.wheel_mounted = false;
            }
            pin.view.opacity_by_wheel = false;
            pin.view.opacity_remainder = 0;
            pin.view.unlock_started = None;
            pin.motion.suspend();
            pin.ink.finish(false);
            pin.palette = Default::default();
            self.last = Some(pin);
        }
        if self.focus.is_some_and(|id| !ids.contains(&id)) {
            self.focus = None;
            self.visibility_dirty = true;
        }
        if self.open.is_empty() {
            self.hidden = false;
        }
    }
    pub(super) fn clear(&mut self, app: &mut AppControl<'_>) {
        self.menu.clear(app);
        for (window, pin) in self.open.drain(..) {
            if app.windows().contains(&ocr::window(window)) {
                app.close_window(ocr::window(window));
            }
            if pin.palette.mounted {
                app.close_window(tools::window(window));
            }
            app.close_window(window);
        }
        self.last = None;
        self.decoder = None;
        self.request = None;
        self.focus = None;
        self.visibility_dirty = false;
        self.hidden = false;
    }

    pub(super) fn take_request(&mut self) -> Option<Request> {
        self.request.take()
    }

    pub(super) fn ui(&mut self, ui: &mut Ui<'_>, owner: usize) -> Result<bool> {
        if self.menu.draw(ui) || self.ocr_ui(ui) {
            return Ok(true);
        }
        if let Some((_, pin)) = self
            .open
            .iter_mut()
            .find(|(w, p)| p.palette.mounted && tools::window(*w) == ui.window())
        {
            if let Some(cmd) = pin.palette_ui(ui) {
                self.request = pin.execute(ui, owner, cmd)?;
                ui.waker().wake();
            }
            return Ok(true);
        }
        let Some((_, pin)) = self.open.iter_mut().find(|(w, _)| *w == ui.window()) else {
            return Ok(false);
        };
        pin.size = ui.window_size();
        if let Some(position) = ui.window_position() {
            pin.position = Some(position)
        }
        if let Some(saved) = pin.view.restore_frame.take() {
            let screens = ui.monitors().iter().map(|m| m.work_area);
            if let Some(large) = &mut pin.view.original {
                *large = large.restored(screens.clone());
            }
            let target = saved.restored(screens);
            pin.set_frame(ui, target);
        }
        #[cfg(target_os = "linux")]
        if let Some(pixels) = pin.view.initial_pixels.take() {
            // Correct only a newly created pin. Restoring a pin must retain a
            // user drag, zoom or thumbnail size from its previous lifetime.
            let r = crate::platform::refresh::logical_frame(ui, pixels);
            let size = if matches!(&pin.payload, Payload::Image(_)) {
                (r.w.max(1.), r.h.max(1.))
            } else {
                pin.size
            };
            if pin
                .position
                .is_none_or(|(x, y)| (r.x - x).abs() >= 1. || (r.y - y).abs() >= 1.)
                || (pin.size.0 - size.0).abs() >= 1.
                || (pin.size.1 - size.1).abs() >= 1.
            {
                pin.set_frame(
                    ui,
                    Frame {
                        origin: (r.x, r.y),
                        size,
                    },
                );
                ui.request_repaint();
            }
        }
        let id = ui.window();
        let image = matches!(&pin.payload, Payload::Image(_));
        if image {
            pin.view.frame_wheel(ui);
            pin.poll_ocr(ui);
        }
        let focused = self.focus == Some(id);
        if pin.motion.playing() == Some(true)
            && let Payload::Image(current) = &mut pin.payload
        {
            let active = !self.hidden
                && self.focus.is_none_or(|f| f == id)
                && pin.view.original.is_none()
                && pin.view.crop.is_none()
                && !pin.ink.editing()
                && !ui.is_window_open(super::win("board"));
            pin.motion.advance(ui, current, active);
        }
        let mut command = if let Some(cmd) = self.menu.command(id) {
            Some(cmd)
        } else if self.menu.intercept(ui) || pin.view.through(pin.size) {
            None
        } else if pin.ink.editing() {
            pin.edit_input(ui)
        } else if ui.input().secondary {
            pin.view.drag = None;
            pin.view.click = None;
            if image && let Some(cmd) = ui.pointer().and_then(|pt| pin.view.hit(pin.size, pt)) {
                Some(cmd)
            } else {
                if !pin.view.locked {
                    self.menu.open(ui, pin, focused);
                }
                None
            }
        } else if ui.key_pressed(Key::Escape) && ui.window_focused() && ui.pointer().is_some() {
            Some(Command::Close)
        } else if pin.view.original.is_none() && pin.view.ocr_input(ui, pin.size) {
            None
        } else if ui.key_pressed(Key::Enter) {
            Some(Command::CopyClose)
        } else if ui.key_pressed(Key::Copy) || ui.shortcut_pressed(Shortcut::command('c')) {
            Some(Command::Copy)
        } else if image && ui.shortcut_pressed(Shortcut::command('s')) {
            Some(Command::Save)
        } else if image && !pin.view.locked && ui.shortcut_pressed(Shortcut::command('e')) {
            Some(Command::Edit)
        } else if image && ui.shortcut_pressed(Shortcut::command('0')) && !pin.view.locked {
            Some(Command::Reset)
        } else if pin.motion.playing().is_some() && ui.key_pressed(Key::Space) {
            Some(Command::Play)
        } else {
            pin.pointer(ui)
        };
        match &pin.payload {
            Payload::Image(b) => pin.view.paint(ui, b, pin.size, &mut pin.ink),
            Payload::Note(note) => {
                let text = match note {
                    Content::Text(value) => value.clone(),
                    Content::Files(paths) => paths.join("\n"),
                    Content::Image(_) => unreachable!(),
                };
                ui.column().fill().p(10).gap(8).children(|ui| {
                    ui.row().w_fill().items_center().children(|ui| {
                        ui.row().w_fill().drag_window().children(|ui| {
                            ui.text(tr("贴图")).muted().text_sm();
                        });
                        if ui.button(tr("复制")).small().ghost().clicked() {
                            command = Some(Command::Copy);
                        }
                        if ui.button(tr("关闭")).small().ghost().clicked() {
                            command = Some(Command::Close);
                        }
                    });
                    ui.scroll().fill().children(|ui| {
                        ui.text(text.chars().take(16384).collect::<String>())
                            .w_fill();
                    });
                });
            }
        }
        if let Some(cmd) = command {
            pin.view.drag = None;
            pin.view.click = None;
            if cmd == Command::Focus {
                self.focus = (!focused).then_some(id);
                self.visibility_dirty = true;
            } else {
                self.request = pin.execute(ui, owner, cmd)?;
            }
            ui.waker().wake();
            ui.request_repaint();
        }
        pin.position_ocr(ui);
        pin.position_tools(ui);
        Ok(true)
    }
}

impl Pin {
    fn edit_input(&mut self, ui: &mut Ui<'_>) -> Option<Command> {
        if (self.view.wheel.delta.is_some() && wheel_modifier(ui)) || ui.input().pinch.is_some() {
            self.ink.interrupt();
            return self.pointer(ui);
        } else if let Payload::Image(image) = &self.payload {
            if !self.ink.drawing()
                && !self.ink.has_marks()
                && ui.input().scroll == 0.
                && (ui.input().pressed || self.view.drag.is_some())
            {
                return self.pointer(ui);
            }
            let bounds = view::cover(self.size, image.size(), 1.);
            return match self.ink.pointer(ui, bounds, image) {
                Some(PinAction::Save) => Some(Command::Save),
                Some(PinAction::Copy) => Some(Command::Copy),
                _ => None,
            };
        }
        None
    }

    fn bytes(&self) -> usize {
        self.payload.bytes() + self.motion.extra_bytes()
    }

    fn frame(&self) -> Frame {
        Frame {
            origin: self.position.unwrap_or_default(),
            size: self.size,
        }
    }

    fn set_frame(&mut self, ui: &mut Ui<'_>, frame: Frame) {
        if self.size != frame.size {
            self.view.text.defer_resize(ui);
            self.size = frame.size;
            ui.set_window_size(frame.size.0, frame.size.1);
        }
        if self.position != Some(frame.origin) {
            self.position = Some(frame.origin);
            ui.set_window_position(frame.origin.0, frame.origin.1);
        }
    }

    fn thumbnail(&mut self, ui: &mut Ui<'_>, anchor: Point) {
        self.view.locked = false;
        self.view.tip = None;
        let new_frame = match self.view.original.take() {
            Some(frame) => frame,
            None => {
                let frame = self.frame();
                self.view.original = Some(frame);
                frame.thumbnail(anchor, ui.window_monitor().map(|m| m.bounds))
            }
        };
        self.set_frame(ui, new_frame);
    }

    fn zoom(&mut self, ui: &mut Ui<'_>, anchor: Point, factor: f32, direct: bool) {
        let Payload::Image(b) = &self.payload else {
            return;
        };
        if self.view.locked || self.view.original.is_some() || !factor.is_finite() {
            return;
        }
        if let Some(crop) = self.view.crop.as_mut()
            && !direct
        {
            *crop = (*crop * factor).clamp(1., 10.);
        } else {
            let frame = self.frame();
            let dpi = super::screen_scale(ui);
            let scale = frame.scale(b.size(), dpi) * factor;
            let target = frame.zoom(anchor, scale, b.size(), dpi);
            self.view.tip(target.scale(b.size(), dpi));
            self.set_frame(ui, target);
        }
        ui.request_repaint();
    }

    fn pointer(&mut self, ui: &mut Ui<'_>) -> Option<Command> {
        let Payload::Image(b) = &self.payload else {
            return None;
        };
        let pixels = b.size();
        if ui.input().cancel || !ui.window_focused() {
            self.view.drag = None;
        }
        if let Some(drag) = self.view.drag {
            // Moving is owned by Win32. Only a proportional edge resize needs
            // application frames, sampled from the current physical pointer.
            let mut changed = false;
            if drag.edge != (0, 0)
                && let Some(cursor) = screen_cursor()
            {
                let frame = drag.frame(cursor, pixels);
                changed = frame.size != self.size;
                if changed {
                    self.view.tip(frame.scale(pixels, drag.dpi));
                }
                self.set_frame(ui, frame);
            }
            ui.set_cursor(view::cursor(drag.edge));
            if ui.input().released || !ui.input().down {
                self.view.drag = None;
            } else if changed {
                ui.request_repaint();
            }
            return None;
        }
        let pos = ui.pointer()?;
        let hover = if self.ink.editing() {
            None
        } else {
            self.view.hit(self.size, pos)
        };
        if hover.is_some() {
            ui.set_cursor(CursorIcon::Pointer);
            if ui.input().pressed {
                return hover;
            }
        }
        if self.view.locked {
            return None;
        }
        let frame = self.frame();
        let edge = if self.view.original.is_some() {
            (0, 0)
        } else {
            frame.edge(pos)
        };
        if hover.is_none() {
            ui.set_cursor(view::cursor(edge));
        }
        if ui.input().pressed {
            let cursor = screen_cursor()?;
            let now = Instant::now();
            if !self.ink.editing()
                && let Some((then, prev)) = self.view.click.take()
                && double_click(now.duration_since(then), prev, cursor)
            {
                if self.view.behavior.double_click != Command::Thumbnail {
                    return Some(self.view.behavior.double_click);
                }
                self.thumbnail(ui, pos);
                return None;
            }
            self.view.click = Some((now, cursor));
            if ui.input().down {
                if edge == (0, 0) {
                    // CPUI defers native movement until the pointer leaves
                    // its click threshold, preserving double-click thumbnails.
                    ui.drag_window();
                }
                self.view.drag = Some(Drag {
                    start: frame,
                    cursor,
                    edge,
                    dpi: super::screen_scale(ui),
                });
            }
        } else if let Some(pinch) = ui.input().pinch {
            self.zoom(ui, pinch.center, pinch.factor, true);
        } else if let Some(delta) = self.view.wheel.delta
            && self.view.original.is_none()
        {
            let modified = wheel_modifier(ui);
            if self.view.opacity_wheel(modified) {
                self.view.adjust_opacity(delta, modified);
            } else {
                let anchor = if !modified && self.view.behavior.wheel == 1 {
                    frame.nearest_edge(pos)
                } else {
                    pos
                };
                let steps = delta as f32 / 120.;
                #[cfg(windows)]
                let steps = steps * super::screen_scale(ui);
                self.zoom(ui, anchor, 1.1_f32.powf(steps), modified);
            }
        }
        None
    }

    fn execute(&mut self, ui: &mut Ui<'_>, owner: usize, cmd: Command) -> Result<Option<Request>> {
        use Command::*;
        match cmd {
            Edit => {
                if !self.view.locked && matches!(self.payload, Payload::Image(_)) {
                    if self.view.original.is_some() {
                        self.thumbnail(ui, (0., 0.));
                    }
                    self.view.crop = None;
                    self.view.tip = None;
                    self.view.text = Default::default();
                    self.motion.suspend();
                    if let Payload::Image(image) = &self.payload {
                        self.ink.start(image, self.view.border, self.view.opacity);
                    }
                }
            }
            Copy | CopyClose => {
                match &self.payload {
                    Payload::Image(b) => {
                        if self.ink.needs_export() {
                            let pixels = self.ink.pixels(b);
                            history::copy_image(
                                ui,
                                pixels.width(),
                                pixels.height(),
                                pixels.as_raw(),
                            )?;
                        } else {
                            let (w, h) = b.size();
                            history::copy_image(ui, w, h, b.rgba())?;
                        }
                    }
                    Payload::Note(note) => history::copy_content(owner, note)?,
                }
                // Failed copies leave the pin available for another try.
                if cmd == CopyClose {
                    ui.close_window();
                }
            }
            Close | Destroy => {
                self.view.discard_on_close = cmd == Destroy;
                ui.close_window();
            }
            Top => {
                self.view.top = !self.view.top;
                ui.set_always_on_top(self.view.top);
            }
            Thumbnail => self.thumbnail(ui, self.frame().center()),
            Lock => self.view.locked = !self.view.locked,
            Border => self.view.border = !self.view.border,
            Opacity(percent) => {
                self.view.opacity = percent;
                self.view.opacity_by_wheel = false;
                self.view.opacity_remainder = 0;
            }
            Play => self.motion.toggle(),
            Crop(crop) => {
                if crop != self.view.crop.is_some() {
                    if crop {
                        self.view.text = Default::default();
                    }
                    self.view.crop = crop.then_some(1.);
                }
            }
            Reset => {
                if self.view.original.is_some() {
                    self.thumbnail(ui, (0., 0.));
                }
                if self.view.crop.is_some() {
                    self.view.crop = Some(1.);
                }
                let Payload::Image(b) = &self.payload else {
                    return Ok(None);
                };
                let frame = self.frame();
                let dpi = super::screen_scale(ui);
                self.set_frame(ui, frame.zoom(frame.center(), 1., b.size(), dpi));
                self.view.tip(1.);
            }
            Rotate(_) | Flip(_) => {
                let Payload::Image(b) = &self.payload else {
                    return Ok(None);
                };
                self.motion.stop();
                self.view.text = Default::default();
                let transformed = transform(&self.ink.content_bitmap(b), cmd);
                self.ink.transformed(&transformed);
                self.view.baked = view::BakedFrame::read(&transformed);
                self.payload = Payload::Image(transformed);
                if matches!(cmd, Rotate(_)) {
                    if let Some(frame) = &mut self.view.original {
                        *frame = frame.rotated();
                    } else {
                        self.set_frame(ui, self.frame().rotated());
                    }
                }
            }
            Ocr => self.toggle_ocr(ui),
            CopyFile | Save | Import => {
                let Payload::Image(b) = &self.payload else {
                    return Ok(None);
                };
                if cmd != CopyFile && ui.is_window_open(super::win("board")) {
                    // The shared editor and save dialog each own one pending action.
                    return Ok(Some(Request::Error(format!(
                        "{} · {}",
                        tr("贴图"),
                        tr("操作失败")
                    ))));
                }
                if cmd == CopyFile {
                    let file = match copy_file(&self.ink.composite(b)) {
                        Ok(path) => path,
                        Err(err) => {
                            return Ok(Some(Request::Error(format!(
                                "{} · {err}",
                                tr("以文件复制")
                            ))));
                        }
                    };
                    #[cfg(unix)]
                    history::captured_file(owner, &file, false)?;
                    #[cfg(windows)]
                    history::copy_content(
                        owner,
                        &Content::Files(vec![file.to_string_lossy().into_owned()]),
                    )?;
                } else {
                    let request = if cmd == Import {
                        let request = match self.ink.document() {
                            Some((source, layers)) => Request::EditPin(source, layers),
                            None => Request::Edit(self.ink.pixels(b)),
                        };
                        if self.view.original.is_some() {
                            self.thumbnail(ui, (0., 0.));
                        }
                        request
                    } else {
                        Request::Output(Output::Save(self.ink.pixels(b)))
                    };
                    return Ok(Some(request));
                }
            }
            Focus => unreachable!("focus is coordinated across pins"),
        }
        Ok(None)
    }
}

fn transform(image: &Bitmap, cmd: Command) -> Bitmap {
    use image::imageops;
    let (w, h) = image.size();
    let src = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(w, h, image.rgba())
        .expect("validated CPUI bitmap");
    bitmap(match cmd {
        Command::Rotate(true) => imageops::rotate90(&src),
        Command::Rotate(false) => imageops::rotate270(&src),
        Command::Flip(true) => imageops::flip_horizontal(&src),
        Command::Flip(false) => imageops::flip_vertical(&src),
        _ => unreachable!("expected a pixel transform"),
    })
}

// A file on the clipboard must survive the pin and process. Create it only
// for the explicit copy-as-file command, never for a normal copy or preview.
fn copy_file(image: &Bitmap) -> Result<std::path::PathBuf> {
    use image::ImageEncoder;
    let (w, h) = image.size();
    let mut tmp = tempfile::Builder::new()
        .prefix("Xoop-")
        .suffix(".png")
        .tempfile_in(super::capture_dir()?)?;
    image::codecs::png::PngEncoder::new(&mut tmp).write_image(
        image.rgba(),
        w,
        h,
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(tmp.keep()?.1)
}

#[cfg(windows)]
fn screen_cursor() -> Option<Point> {
    let mut p = POINT::default();
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x as f32, p.y as f32))
}

#[cfg(windows)]
fn wheel_modifier(ui: &Ui<'_>) -> bool {
    // An unfocused pin may receive the wheel without a modifier key event.
    ui.input().command || unsafe { GetKeyState(VK_CONTROL.into()) } < 0
}

#[cfg(windows)]
fn double_click(elapsed: Duration, prev: Point, now: Point) -> bool {
    unsafe {
        elapsed <= Duration::from_millis(GetDoubleClickTime() as u64)
            && (prev.0 - now.0).abs() <= GetSystemMetrics(SM_CXDOUBLECLK) as f32
            && (prev.1 - now.1).abs() <= GetSystemMetrics(SM_CYDOUBLECLK) as f32
    }
}

#[cfg(unix)]
fn screen_cursor() -> Option<Point> {
    crate::desktop::pointer().map(|(x, y)| (x as f32, y as f32))
}

#[cfg(unix)]
fn wheel_modifier(ui: &Ui<'_>) -> bool {
    if ui.input().command {
        return true;
    }
    let down = crate::platform::recording_keys();
    down("left-control")
        || down("right-control")
        || cfg!(target_os = "macos") && (down("left-command") || down("right-command"))
}

#[cfg(unix)]
fn double_click(elapsed: Duration, prev: Point, now: Point) -> bool {
    elapsed <= history::double_click_interval()
        && (prev.0 - now.0).abs() <= 4.
        && (prev.1 - now.1).abs() <= 4.
}

// WinPin starts at one physical pixel per source pixel. The monitor
// work area supersedes the former fixed 760 x 560 logical-pixel cap.
fn placement(
    payload: &Payload,
    selection: Option<[i32; 4]>,
    anchor: Option<(i32, i32)>,
    fit: bool,
) -> (Point, Option<Point>, f32) {
    let area = selection
        .map(|[x, y, w, h]| crate::layout::Rect::new(x as f32, y as f32, w as f32, h as f32));
    let anchor = anchor.map(|(x, y)| (x as f32, y as f32));
    let at = area.map(|r| r.center()).or(anchor).or_else(screen_cursor);
    let screens = crate::platform::screens().unwrap_or_default();
    let screen = at
        .and_then(|(x, y)| screens.iter().find(|s| s.bounds.contains(x, y)))
        .or_else(|| screens.first());
    let dpi = screen
        .map(|s| s.bounds)
        .or(area)
        .map(crate::platform::refresh::scale)
        .unwrap_or(1.)
        .max(0.1);
    let work = screen.map(|s| s.work);
    let size = match payload {
        Payload::Image(b) => image_size(b.size(), dpi, work.filter(|_| fit)),
        Payload::Note(_) => (384., 220.),
    };
    let position = if let Some(area) = area {
        let origin = (area.x / dpi, area.y / dpi);
        Some(
            work.filter(|_| fit)
                .map_or(origin, |w| fit_origin(origin, size, w, dpi)),
        )
    } else {
        work.map(|work| {
            if let Some(at) = anchor {
                anchor_origin(size, at, work, dpi)
            } else {
                let (x, y) = work.center();
                (x / dpi - size.0 / 2., y / dpi - size.1 / 2.)
            }
        })
    };
    (size, position, dpi)
}

fn image_size((w, h): (u32, u32), dpi: f32, work: Option<crate::layout::Rect>) -> Point {
    let (w, h) = (w as f32, h as f32);
    // A stitched image can be more than ten work areas tall.
    let scale = work.map_or(1., |r| (r.w / w).min(r.h / h).min(1.));
    let side = |n: f32| ((n * scale).round() / dpi).max(1.);
    (side(w), side(h))
}

fn anchor_origin(size: Point, at: Point, work: crate::layout::Rect, scale: f32) -> Point {
    let origin = (at.0 / scale - size.0 / 2., at.1 / scale);
    fit_origin(origin, size, work, scale)
}

fn fit_origin((x, y): Point, size: Point, work: crate::layout::Rect, scale: f32) -> Point {
    let left = work.x / scale;
    let top = work.y / scale;
    (
        x.clamp(left, left + (work.w / scale - size.0).max(0.)),
        y.clamp(top, top + (work.h / scale - size.1).max(0.)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_edit_honors_lock_and_exports_native_pixels_before_or_after_confirmation() {
        struct TestPin(Pin, Option<Command>, Option<image::RgbaImage>);
        impl cpui::App for TestPin {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if let Some(cmd) = self.1.take() {
                    if let Some(Request::Output(Output::Save(image))) =
                        self.0.execute(ui, 0, cmd).unwrap()
                    {
                        self.2 = Some(image);
                    }
                } else if self.0.ink.editing() {
                    self.0.edit_input(ui);
                }
                if let Payload::Image(b) = &self.0.payload {
                    self.0.view.paint(ui, b, self.0.size, &mut self.0.ink);
                }
            }
        }
        let poster = Bitmap::from_rgba(600, 360, [238, 246, 255, 255].repeat(600 * 360)).unwrap();
        let pin = Pin {
            payload: Payload::Image(poster),
            motion: Default::default(),
            ink: Default::default(),
            palette: Default::default(),
            position: None,
            size: (300., 180.),
            view: View {
                locked: true,
                crop: Some(2.),
                ..View::default()
            },
        };
        let mut view = TestPin(pin, Some(Command::Edit), None);
        let mut out = cpui::Offscreen::new_transparent(300., 180., 1.).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        ctx.frame(&mut out, &mut view);
        assert!(!view.0.ink.editing());
        assert_eq!(view.0.view.crop, Some(2.));
        view.0.view.locked = false;
        view.1 = Some(Command::Edit);
        ctx.frame(&mut out, &mut view);
        assert!(view.0.ink.drawing());
        assert_eq!(view.0.view.crop, None);
        for (x, pressed) in [(25., true), (200., false)] {
            ctx.input.pointer = Some((x, 70.));
            ctx.input.pressed = pressed;
            ctx.input.down = pressed;
            ctx.input.released = !pressed;
            ctx.frame(&mut out, &mut view);
        }
        view.1 = Some(Command::Save);
        ctx.frame(&mut out, &mut view);
        let saved = view.2.take().unwrap();
        assert_eq!(saved.dimensions(), (600, 360));
        assert_eq!(saved.get_pixel(250, 140).0, [255, 39, 44, 255]);
        assert_eq!(saved.get_pixel(250, 70).0, [238, 246, 255, 255]);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut out, &mut view);
        assert!(!view.0.ink.editing());
        view.1 = Some(Command::Save);
        ctx.frame(&mut out, &mut view);
        assert_eq!(view.2.unwrap(), saved);
    }

    #[test]
    fn default_behavior_and_auto_fit_respect_the_target_work_area() {
        let settings = Behavior::default();
        assert!(settings.fit);
        assert!(!settings.auto_ocr && !settings.copy_ocr);
        assert_eq!(settings.double_click, Command::Thumbnail);
        assert_eq!(settings.radius, 6);
        assert_eq!(settings.wheel, 0);
        let cfg = ToolsConfig {
            pin_double_click: 2,
            pin_border_radius: 40,
            ..Default::default()
        };
        let custom = Behavior::from(&cfg);
        assert_eq!(custom.double_click, Command::Destroy);
        assert_eq!(custom.radius, 24);
        let work = Some(crate::layout::Rect::new(-1920., 0., 1920., 1080.));
        assert_eq!(image_size((4000, 2000), 1.5, work), (1280., 640.));
        assert_eq!(image_size((2000, 4000), 1.5, work), (360., 720.));
        assert_eq!(image_size((600, 300), 1.5, work), (400., 200.));
        assert_eq!(image_size((4000, 2000), 2., None), (2000., 1000.));
        assert_eq!(image_size((1000, 20000), 1.5, work), (36., 720.));
        assert_eq!(image_size((1000, 20000), 1.5, None).0, 1000. / 1.5);
        // Even a small selection may cross a monitor boundary or a taskbar.
        assert_eq!(
            fit_origin((-80., 700.), (120., 80.), work.unwrap(), 1.5),
            (-120., 640.)
        );
    }
    #[test]
    fn rack_pin_uses_top_center_on_the_display_that_owns_the_clip() {
        let work = crate::layout::Rect::new(-1920., 0., 1920., 1080.);
        assert_eq!(
            anchor_origin((200., 120.), (-900., 195.), work, 1.5),
            (-700., 130.)
        );
        assert_eq!(
            anchor_origin((200., 120.), (-6., 1072.), work, 1.5),
            (-200., 600.)
        );
        assert_eq!(
            anchor_origin((2000., 1800.), (-900., 195.), work, 1.5),
            (-1280., 0.)
        );
    }
    #[test]
    fn hidden_pins_remain_live_and_only_closed_pin_is_restorable() {
        let mut pins = Pins::default();
        for n in 1..=2 {
            pins.open.push((
                Window::named(n),
                Pin {
                    payload: Payload::Note(Content::Text(n.to_string())),
                    motion: Default::default(),
                    ink: Default::default(),
                    palette: Default::default(),
                    size: (100., 90.),
                    position: Some((25., 40.)),
                    view: View::default(),
                },
            ));
        }
        pins.hidden = true;
        pins.sync_closed(&[Window::named(1), Window::named(2)]);
        assert!(pins.last.is_none());
        pins.hidden = false;
        pins.focus = Some(Window::named(2));
        pins.sync_closed(&[Window::named(1)]);
        assert!(pins.focus.is_none() && pins.visibility_dirty);
        assert_eq!(pins.open.len(), 1);
        assert!(
            matches!(pins.last.as_ref().map(|p|&p.payload), Some(Payload::Note(Content::Text(s))) if s=="2")
        );
        assert!(pins.reserve(256 << 20).is_err());
        // Closing the first pin with Destroy must not replace or clear the
        // second pin that can still be restored at its last position.
        pins.open[0].1.view.discard_on_close = true;
        pins.sync_closed(&[]);
        assert!(pins.open.is_empty());
        let last = pins.last.unwrap();
        assert_eq!(last.position, Some((25., 40.)));
        assert!(matches!(last.payload, Payload::Note(Content::Text(s)) if s == "2"));
    }

    #[test]
    fn transformed_pixels_keep_resolution_and_alpha() {
        let b = Bitmap::from_rgba(2, 1, vec![255, 0, 0, 123, 0, 200, 0, 208]).unwrap();
        let rotated = transform(&b, Command::Rotate(true));
        assert_eq!(rotated.size(), (1, 2));
        assert_eq!(rotated.rgba(), b.rgba());
        let flipped = transform(&b, Command::Flip(true));
        assert_eq!(flipped.rgba(), &[0, 200, 0, 208, 255, 0, 0, 123]);
        assert_eq!(transform(&rotated, Command::Rotate(false)).rgba(), b.rgba());
    }
}
