//! CPUI owns the selector, pins, and floating tool windows. Only a deliberate
//! action starts a capture. The rack stores its cards independently.
mod actions;
mod collage;
mod floating;
pub(super) mod long;
pub(super) mod picture;
mod pins;
mod reader;
mod recent;
#[cfg_attr(unix, path = "studio/selection_unix.rs")]
mod selection;
mod snapshot;
mod toast;
pub(super) mod translate;
#[cfg_attr(unix, path = "studio/visibility_unix.rs")]
mod visibility;

use super::{
    Action, RackPopup,
    board::{
        Board, Output,
        background::load_image,
        ink::{Ink, PinLayers},
    },
    capture::{self, Recorder, Shot},
    history::{self, Content, History},
};
use crate::i18n::tr;
use anyhow::{Context, Result, ensure};
use cpui::{AppControl, Bitmap, Key, Options, Sizing, Ui, Window};
use image::RgbaImage;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn tool_theme(theme: cpui::Theme) -> cpui::Theme {
    let mut theme = theme
        .with_radius(9.)
        .with_accent(cpui::Color::hex(0x34c759));
    theme.accent_foreground = cpui::Color::hex(0x092e13);
    theme
}
pub(super) fn win(name: &str) -> Window {
    Window::named(("xoop-desktop", name))
}
pub(crate) fn clipboard_target() -> (usize, usize) {
    floating::foreground()
}
// AppKit captures, monitor geometry and pointer positions share point
// coordinates. Windows and X11 report physical pixels for those APIs.
fn screen_scale(ui: &Ui<'_>) -> f32 {
    if cfg!(target_os = "macos") {
        1.
    } else {
        ui.scale_factor().max(0.1)
    }
}
fn panel(title: &str, w: f32, h: f32) -> Options {
    Options::new(format!("Xoop · {}", tr(title)))
        .size(w, h)
        .centered()
        .always_on_top(true)
}

// WinClipboard's opening transition has two 8 ms steps. Use elapsed
// time so a delayed frame finishes the reveal without an extra timer.
fn clipboard_reveal(elapsed: Duration) -> (f32, Option<Duration>) {
    let mid = Duration::from_millis(8);
    if elapsed < mid {
        (0., Some(mid - elapsed))
    } else if elapsed < mid * 2 {
        (0.5, Some(mid * 2 - elapsed))
    } else {
        (1., None)
    }
}

fn bitmap(image: RgbaImage) -> Bitmap {
    let (w, h) = image.dimensions();
    Bitmap::from_rgba(w, h, image.into_raw()).expect("RGBA image holds four bytes per pixel")
}
fn file_stem() -> String {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("Xoop-{stamp}")
}
fn file_name(ext: &str) -> String {
    format!("{}.{ext}", file_stem())
}
fn capture_dir() -> Result<PathBuf> {
    let dir = crate::config::Config::path()?.with_file_name("captures");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}
fn recording_path(mp4: bool, animation: super::AnimationFormat) -> Result<PathBuf> {
    let ext = if mp4 { "mp4" } else { animation.extension() };
    Ok(capture_dir()?.join(file_name(ext)))
}

// Floating tool panels can use the compositor's native move loop. The live
// preview, elapsed time and capture worker don't drive their position.
fn panel_grip(ui: &mut Ui<'_>) {
    let color = ui.theme().foreground.alpha(0.5);
    let grip = ui.canvas(21., 20.).aria_label(tr("移动")).paint(|p| {
        super::board::toolbar::symbol(p, '\u{e640}', (10.5, 10.), 20., color);
    });
    if grip.hovered() {
        ui.set_cursor(cpui::CursorIcon::Grab);
    }
    if grip.pressed() {
        ui.drag_window();
    }
}

// Keep the control visible even when the selection reaches the bottom of
// the monitor. On recent Windows versions, omit our own panel from captured frames.
// Returns whether overlapping pixels can safely be captured.
fn place_panel(ui: &mut Ui<'_>, region: [i32; 4], size: (f32, f32)) -> bool {
    #[cfg(windows)]
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    #[cfg(windows)]
    let Some(hwnd) = super::window_hwnd(ui) else {
        return false;
    };
    let [x, y, w, h] = region.map(|v| v as f32);
    // SAFETY: this is the current CPUI recording panel on its owner thread.
    #[cfg(windows)]
    let excluded = capture::exclude_overlay(hwnd);
    #[cfg(unix)]
    let excluded = super::window_hwnd(ui).is_some_and(capture::exclude_overlay);
    let Ok(screens) = crate::platform::screens() else {
        return excluded;
    };
    let Some(s) = screens
        .iter()
        .find(|s| s.bounds.contains(x + w / 2., y + h / 2.))
    else {
        return excluded;
    };
    let scale = crate::platform::refresh::scale(s.bounds);
    let (pw, ph) = (size.0 * scale, size.1 * scale);
    let work = s.work.inset(8.);
    let (px, py) = if y + h + 8. + ph <= work.y + work.h {
        (x, y + h + 8.)
    } else if y - ph - 8. >= work.y {
        (x, y - ph - 8.)
    } else if x + w + 8. + pw <= work.x + work.w {
        (x + w + 8., y)
    } else if x - pw - 8. >= work.x {
        (x - pw - 8., y)
    } else {
        (work.x + work.w - pw, work.y)
    };
    let pos = crate::layout::Rect::new(px, py, pw, ph).bounded(work);
    #[cfg(windows)]
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            pos.x as i32,
            pos.y as i32,
            0,
            0,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE,
        );
    }
    #[cfg(windows)]
    {
        excluded || long::outside(hwnd, region)
    }
    #[cfg(unix)]
    {
        #[cfg(target_os = "linux")]
        let logical = crate::platform::refresh::logical_frame(ui, pos);
        #[cfg(target_os = "macos")]
        let logical = pos;
        ui.set_window_position(logical.x, logical.y);
        excluded || pos.x + pos.w <= x || pos.y + pos.h <= y || x + w <= pos.x || y + h <= pos.y
    }
}

struct QuickRequest {
    action: Action,
    selection: Receiver<Option<Content>>,
    // The selection worker can finish after the pointer has changed monitors.
    cursor: Option<(i32, i32)>,
}

#[derive(Default)]
pub(super) struct Studio {
    history: History,
    rack_popup: Option<RackPopup>,
    floats: floating::Sizes,
    history_enabled: bool,
    history_config: Option<super::ClipboardConfig>,
    recall_enabled: bool,
    recallable: bool,
    owner: usize,
    delay_seconds: u8,
    last_rect: Option<[i32; 4]>,
    recent: recent::Recent,
    trail: recent::Trail,
    toast: Option<(Instant, bool)>,
    recording_toast: Option<toast::Saving>,
    collage: collage::Collage,
    quick: Option<QuickRequest>,
    pub(super) shortcuts: [Option<super::Binding>; 3],
    mp4: bool,
    gif_format: super::AnimationFormat,
    hide_settings: bool,
    silent_capture: bool,
    still: super::StillFormat,
    on_finish: super::Finish,
    demo_background: super::CanvasBackground,
    demo_options: super::ToolsConfig,
    settings_hold: Option<visibility::SettingsHold>,
    quick_pin_to_rack: bool,
    snapshot: Option<snapshot::Pending>,
    drawing: Option<super::board::DrawingSession>,
    board: Option<Board>,
    qr_link: Option<url::Url>,
    pins: pins::Pins,
    request: Option<Request>,
    picker: Option<picture::Picker>,
    reader: Option<reader::Reader>,
    ocr: Option<Receiver<Result<String>>>,
    text: String,
    translate: bool,
    translation: translate::Panel,
    recording: Option<(Recorder, Instant, PathBuf)>,
    ink: Option<Ink>,
    position_recorder: Option<[i32; 4]>,
    delayed: Option<(Instant, Delayed)>,
}
#[derive(Clone, Copy)]
enum Origin {
    Edited,
    Capture(Option<[i32; 4]>),
}
enum Request {
    Pin(Content),
    Edit(RgbaImage),
    EditPin(RgbaImage, PinLayers),
    Open(PathBuf),
    Output(Output),
    TranslateText(String),
    Stop,
    Draw,
    Error(String),
}
fn copy_failed() -> Request {
    Request::Error(format!("{} · {}", tr("剪切板"), tr("操作失败")))
}
enum Delayed {
    Capture(Action),
    #[cfg(unix)]
    Prepare([i32; 4], crate::desktop::runtime::ffmpeg::Pending, bool),
    Start([i32; 4], bool),
}

impl Studio {
    pub fn set_owner(&mut self, owner: usize) {
        self.owner = owner;
    }
    pub(super) fn take_tool_style(&mut self) -> Option<(bool, super::board::ToolStyle)> {
        if let Some(board) = &mut self.board
            && let Some(style) = board.take_tool_style()
        {
            return Some((board.demo, style));
        }
        self.collage.take_tool_style().map(|style| (false, style))
    }

    pub(super) fn take_tool_color(&mut self) -> Option<(super::ToolbarKind, u32)> {
        use super::ToolbarKind::{Capture, Demo};
        if let Some(board) = &mut self.board
            && let Some(rgb) = board.take_tool_color()
        {
            return Some((if board.demo { Demo } else { Capture }, rgb));
        }
        self.ink
            .as_mut()
            .and_then(Ink::take_tool_color)
            .or_else(|| self.collage.take_tool_color())
            .or_else(|| self.pins.take_tool_color())
            .map(|rgb| (Capture, rgb))
    }

    fn close_rack_popup(&mut self, app: &mut AppControl<'_>) {
        if let Some(popup) = self.rack_popup.take() {
            self.history.envelope_close();
            app.close_window(popup.window());
        }
    }

    pub(super) fn envelope_editing(&self) -> bool {
        self.rack_popup.is_some() && self.history.envelope_editing()
    }

    pub(super) fn sync_history(&mut self, app: &mut AppControl<'_>, rack_available: bool) {
        // The shelf has consumed toggles and suspension for this update.
        // Drop its bubble before reconciling its preview and tag editor.
        if self
            .rack_popup
            .is_some_and(|popup| !rack_available || popup.hidden(self.demo_options.rack))
        {
            self.close_rack_popup(app);
        }
        self.history.sync_windows(app);
    }

    pub(super) fn toggle_rack_popup(
        &mut self,
        popup: RackPopup,
        pos: (i32, i32),
        app: &mut AppControl<'_>,
    ) {
        if !self.demo_options.capture_enabled
            || popup.hidden(self.demo_options.rack)
            || self.suspend_rack()
        {
            return;
        }
        // The basket and the history shortcut share the same list. Switch
        // views without leaving a second editor open on the same captures.
        if popup == RackPopup::Basket && app.windows().contains(&win("recent")) {
            app.close_window(win("recent"));
        }
        let target = if let Some(previous) = self.rack_popup {
            self.close_rack_popup(app);
            if previous == popup {
                return;
            }
            (self.history.paste_target, self.history.paste_focus)
        } else if app.windows().contains(&win("history")) {
            let original = (self.history.paste_target, self.history.paste_focus);
            self.history.close_panel();
            app.close_window(win("history"));
            original
        } else {
            floating::foreground()
        };
        let (options, anchor) = floating::rack_popup(pos, popup.title());
        (self.history.paste_target, self.history.paste_focus) = target;
        self.history.rack_open(popup, anchor);
        self.rack_popup = Some(popup);
        app.open_window(popup.window(), options);
    }

    pub(super) fn rack_counts(&self) -> (usize, usize) {
        let (captured, total) = self.history.rack_counts();
        let recent = self.recent.len();
        (recent, recent + total.saturating_sub(captured))
    }
    pub(super) fn take_translation_provider(&mut self) -> Option<u8> {
        self.translation.take_provider()
    }
    pub(super) fn take_translation_pair(&mut self) -> Option<(usize, usize)> {
        self.translation.take_preference()
    }

    pub fn options(&mut self, mut cfg: super::ToolsConfig) {
        if self.picker.is_some() {
            cfg.demo_hotkeys.fill(None);
        }
        self.translation.use_dictionary(cfg.translation_dictionary);
        self.translation.apply_provider(cfg.translation_provider);
        self.translation.apply_preference(cfg.translation);
        self.translation
            .configure_history(cfg.capture_enabled && cfg.translation_history);
        self.delay_seconds = cfg.delay_seconds.clamp(1, 13);
        self.mp4 = cfg.mp4;
        self.gif_format = cfg.gif_format;
        self.hide_settings = cfg.hide_settings;
        self.silent_capture = cfg.silent_capture;
        self.still = cfg.still;
        self.on_finish = cfg.on_finish.supported();
        self.demo_background = cfg.demo_background;
        self.demo_options = cfg;
        self.quick_pin_to_rack = cfg.rack.enabled && cfg.rack.quick_pin;
        self.pins.configure(&cfg);
        self.recall_enabled = cfg.allows(Action::Recall);
        if !self.recall_enabled {
            self.recent.clear();
            self.trail.reset(self.board.as_mut());
        }
        if let Some(board) = &mut self.board {
            board.configure_capture(&cfg);
        }
    }

    fn origin(&self) -> Origin {
        if self.recallable && !self.trail.browsing() {
            Origin::Capture(self.board.as_ref().and_then(Board::screen_rect))
        } else {
            Origin::Edited
        }
    }

    // One completion path for copy, save and pin. Only a physical crop can
    // update Repeat. Imports and edits of recalled images never re-enter it.
    fn confirmed(&mut self, image: RgbaImage, source: Origin) -> Bitmap {
        let pixels = bitmap(image);
        if let Origin::Capture(rect) = source {
            if let Some(value) = rect {
                self.last_rect = Some(value);
            }
            super::rack::capture(&pixels, rect);
        }
        if self.recall_enabled && matches!(source, Origin::Capture(_)) {
            self.recent.push(pixels.clone());
        }
        pixels
    }

    fn complete_capture(
        &mut self,
        image: RgbaImage,
        origin: Origin,
        copy_image: impl FnOnce(&RgbaImage) -> Result<()>,
    ) -> Result<()> {
        use super::Finish;
        // An imported picture or a recalled image is never auto-saved.
        let action = if matches!(origin, Origin::Capture(_)) {
            self.on_finish
        } else {
            Finish::CopyOnly
        };
        let save = || {
            let path = capture_dir()?.join(file_name(self.still.extension()));
            self.still.save(&path, &image, false)
        };
        match action {
            Finish::CopyOnly => copy_image(&image)?,
            Finish::SaveAndCopy => {
                copy_image(&image)?;
                save()?;
            }
            Finish::CopyFile | Finish::CutFile => {
                let file = save()?;
                if history::captured_file(self.owner, &file, action == Finish::CutFile).is_err() {
                    copy_image(&image)?;
                }
            }
        }
        if matches!(origin, Origin::Capture(_)) {
            self.history.capture_copied();
        }
        self.confirmed(image, origin);
        Ok(())
    }

    fn board_request(
        &mut self,
        output: Output,
        copy: impl FnOnce(&RgbaImage) -> Result<()>,
    ) -> Request {
        if matches!(&output, Output::Cancel)
            && self.demo_options.auto_save_on_close
            && let origin @ Origin::Capture(_) = self.origin()
            && let Some(image) = self.board.as_mut().and_then(Board::closing_image)
        {
            // Esc and the toolbar close button respect the user's no-disk
            // choice. A cancelled Save As never produces Output::Cancel.
            if self.on_finish == super::Finish::CopyOnly {
                if copy(&image).is_err() {
                    return copy_failed();
                }
                self.history.capture_copied();
            } else if let Err(e) = capture_dir().and_then(|dir| {
                self.still
                    .save(&dir.join(file_name(self.still.extension())), &image, false)
            }) {
                return Request::Error(format!("{} · {}", tr("导出失败"), tr(&e.to_string())));
            }
            self.confirmed(image, origin);
            return Request::Output(Output::Cancel);
        }
        if let Output::Copy(image) = output {
            if let Err(e) = self.complete_capture(image, self.origin(), copy) {
                if self.on_finish == super::Finish::CopyOnly {
                    return copy_failed();
                }
                return Request::Error(format!("{} · {}", tr("操作失败"), tr(&e.to_string())));
            }
            return Request::Output(Output::Cancel);
        }
        Request::Output(output)
    }

    pub(super) fn suspend_rack(&self) -> bool {
        self.busy()
            || self.recording.is_some()
            || self
                .delayed
                .as_ref()
                .is_some_and(|(_, job)| !matches!(job, Delayed::Capture(_)))
    }

    pub(super) fn tap_binding(&self) -> Option<super::Binding> {
        self.board.as_ref()?.tap_binding()
    }

    pub(super) fn picker_lens(&self) -> Option<cpui::Rect> {
        self.board.as_ref()?.picker_lens
    }

    pub(super) fn pointer_scene(&self) -> (bool, bool) {
        self.board
            .as_ref()
            .map_or((false, false), |board| board.pointer_scene())
    }

    pub fn busy(&self) -> bool {
        self.board.is_some() || self.snapshot.is_some()
    }

    // Keep the session exclusive for capture commands while allowing the
    // window manager to run alongside an active or paused recording.
    pub(super) fn blocks_window_management(&self) -> bool {
        self.snapshot.is_some()
            || self.board.as_ref().is_some_and(|board| {
                self.picker.is_some()
                    || self.reader.as_ref().is_some_and(|r| !r.hidden)
                    || !board.allows_window_management()
            })
    }

    #[cfg(target_os = "macos")]
    pub(super) fn recording_handle(&self) -> Option<usize> {
        self.board.as_ref()?.recording_handle()
    }
    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn recording_window(&self) -> Option<(usize, [i32; 4])> {
        self.board.as_ref()?.recording_window()
    }
    pub fn take_layout(&mut self, cfg: super::ClipboardConfig) -> Option<super::ClipboardConfig> {
        let mut next = cfg;
        if let Some((pinned, order, hidden)) = self.history.layout.take() {
            next.pinned = pinned;
            next.order = order;
            next.hidden = hidden;
        }
        if let Some(sizes) = self.floats.take_resized()
            && cfg.remember_size
        {
            next.sizes = sizes;
        }
        (cfg != next).then_some(next)
    }

    pub fn clipboard_error(&self) -> Option<&'static str> {
        self.history.storage_error()
    }
    pub fn clipboard_retrying(&self) -> bool {
        self.history.watch_failed()
    }
    pub fn set_history(&mut self, enabled: bool, cfg: super::ClipboardConfig, retry: bool) {
        if self.history_enabled == enabled && self.history_config == Some(cfg) && !retry {
            return;
        }
        self.history_config = Some(cfg);
        self.floats.configure(cfg);
        if !enabled {
            self.history.set_enabled(false);
        }
        self.history.configure(cfg);
        self.history_enabled = enabled;
        if enabled {
            self.history.set_enabled(true);
        }
    }

    pub fn clear(&mut self, app: &mut AppControl<'_>) {
        self.snapshot = None;
        for name in [
            "board",
            "text",
            "history",
            "rack-envelope",
            "rack-basket",
            "record",
            "ink",
            "collage",
            "recent",
            "key-toast",
            "recording-toast",
            "key-overlay",
            "video-surface",
            "tool-strip",
            "ocr-compare",
            "ocr-result",
            "history-tags",
            "history-preview",
        ] {
            app.close_window(win(name));
        }
        self.floats.closed(true);
        self.floats.closed(false);
        self.pins.clear(app);
        self.history.set_enabled(false);
        if let Some((rec, _, _)) = self.recording.take() {
            let _ = rec.stop();
        }
        self.restore_settings_if_needed(app);
        *self = Self::default();
    }

    pub(super) fn notify(&mut self, app: &mut AppControl<'_>, text: String) {
        let message = tr(&text);
        if let Some(board) = self.board.as_mut() {
            board.show_error(message.to_owned());
            app.waker().wake();
        } else {
            tool_notice(self.owner, message);
        }
    }

    fn board(
        &mut self,
        app: &mut AppControl<'_>,
        shot: Shot,
        action: Action,
        file: bool,
    ) -> Result<()> {
        let live = action == Action::Demo;
        let options = if file {
            panel("图片编辑", 980., 680.).min_size(560., 360.)
        } else {
            let bounds = crate::layout::Rect::new(
                shot.x as f32,
                shot.y as f32,
                shot.rgba.width() as f32,
                shot.rgba.height() as f32,
            );
            let scale = crate::platform::refresh::scale(bounds);
            #[cfg(target_os = "linux")]
            let origin = crate::platform::refresh::initial_frame(bounds, scale);
            #[cfg(not(target_os = "linux"))]
            let origin = bounds;
            Options::new("Xoop")
                .size(bounds.w / scale, bounds.h / scale)
                // A normal capture can switch to long capture in this same
                // window. CPUI chooses its alpha presenter at creation time.
                .transparent(true)
                .position(origin.x, origin.y)
                .resizable(false)
                .decorations(false)
                .always_on_top(true)
                .skip_taskbar(true)
        };
        let mut board = Board::new(shot, action, file)?;
        board.live = live;
        if !file && !live {
            board.previous_rect = self.last_rect;
        }
        board.configure_demo(&self.demo_options);
        if self.demo_options.remember_tool_style {
            board.restore_tool_style(self.demo_options.remembered_style(board.demo));
        }
        board.configure_initial();
        self.reader = None;
        self.trail = Default::default();
        self.board = Some(board);
        self.recallable = !file && action != Action::Demo;
        app.open_window(win("board"), options);
        Ok(())
    }

    fn dispatch(&mut self, app: &mut AppControl<'_>, request: Request) -> Result<()> {
        match request {
            // A second editor (e.g. from the collage window) must not replace
            // a selection waiting for a file picker to return.
            Request::Edit(_) | Request::EditPin(..) | Request::Open(_) if self.picker.is_some() => {
                self.focus_picker();
            }
            Request::Pin(item) => self.pin_content(item, None, app),
            Request::Error(e) => self.notify(app, e),
            Request::Edit(rgba) => {
                self.board(app, Shot { x: 0, y: 0, rgba }, Action::Edit, true)?
            }
            Request::EditPin(rgba, layers) => {
                self.board(app, Shot { x: 0, y: 0, rgba }, Action::Edit, true)?;
                if let Some(board) = &mut self.board {
                    board.restore_pin_layers(layers);
                }
            }
            Request::Open(path) => {
                let shot = Shot {
                    x: 0,
                    y: 0,
                    rgba: load_image(&path)?,
                };
                self.board(app, shot, Action::Edit, true)?;
            }
            Request::Output(output @ (Output::Ocr(_) | Output::InlineTranslate(_))) => {
                let (pixels, inline) = match output {
                    Output::Ocr(pixels) => (pixels, false),
                    Output::InlineTranslate(pixels) => (pixels, true),
                    _ => unreachable!(),
                };
                // A late OCR result must not reopen an editor after cancellation.
                if self.board.is_none() {
                    return Ok(());
                }
                let recognition = if inline {
                    self.translation.recognition_options()
                } else {
                    capture::OcrOptions::default()
                };
                if !self
                    .reader
                    .as_mut()
                    .is_some_and(|r| r.resume(&pixels, recognition))
                {
                    self.reader = Some(reader::Reader::start(pixels, recognition, app.waker())?);
                }
                if inline && let Some(reader) = self.reader.as_mut() {
                    reader.translate_inline(self.translation.preference());
                }
                app.waker().wake();
            }
            Request::TranslateText(text) => {
                self.reader = None;
                self.board = None;
                app.close_window(win("board"));
                self.ocr = None;
                self.translate = true;
                self.text = text;
                app.open_window(win("text"), self.floats.open(true));
            }
            Request::Output(output) => {
                if let Output::Translate(pixels) = &output
                    && let Some(text) = self
                        .reader
                        .as_ref()
                        .and_then(|r| r.cached_text(pixels, self.translation.recognition_options()))
                {
                    return self.dispatch(app, Request::TranslateText(text));
                }
                let origin = self.origin();
                let mut document = None;
                let pin_text = if let Output::Pin(pixels) = &output {
                    self.pins.reserve(pixels.len())?;
                    // A translated pin already has its own rendered text. Do
                    // not replace it with the source-language capture.
                    if !self
                        .reader
                        .as_ref()
                        .is_some_and(reader::Reader::copy_translation_image)
                    {
                        document = self.board.as_ref().and_then(Board::pin_document);
                    }
                    self.reader
                        .as_mut()
                        .filter(|_| {
                            self.demo_options.pin_auto_ocr || self.demo_options.pin_copy_ocr
                        })
                        .and_then(|reader| reader.take_pin_text(pixels))
                } else {
                    None
                };
                self.reader = None;
                self.board = None;
                app.close_window(win("board"));
                match output {
                    Output::Copy(_) | Output::Cancel => {}
                    Output::QrComplete(link) => {
                        self.qr_link = link;
                        app.waker().wake();
                    }
                    Output::Save(_) | Output::Qr(_) => unreachable!("handled in the active editor"),
                    Output::Pin(pixels) => {
                        let position = match origin {
                            Origin::Capture(rect) => rect,
                            Origin::Edited => None,
                        };
                        let picture = self.confirmed(pixels, origin);
                        let (source, layers) = match document {
                            Some((source, layers)) => (bitmap(source), Some(layers)),
                            None => (picture, None),
                        };
                        self.pins.image(app, source, position, pin_text, layers);
                    }
                    Output::Ocr(_) | Output::InlineTranslate(_) => {
                        unreachable!("OCR keeps the board open")
                    }
                    Output::Translate(pixels) => {
                        self.translate = true;
                        self.text.clear();
                        let (send, recv) = mpsc::channel();
                        let wake = app.waker();
                        let recognition = self.translation.recognition_options();
                        thread::Builder::new()
                            .name("Xoop recognition".into())
                            .spawn(move || {
                                let result = capture::ocr(&pixels, recognition);
                                let _ = send.send(result);
                                wake.wake();
                            })?;
                        self.ocr = Some(recv);
                        app.open_window(win("text"), self.floats.open(true));
                    }
                    Output::Record(rect) => {
                        #[cfg(unix)]
                        if self.mp4
                            && self.delayed.is_none()
                            && self.recording.is_none()
                            && let Some(pending) =
                                super::runtime::ffmpeg::Pending::begin(app.waker())?
                        {
                            self.schedule(
                                app,
                                Duration::from_millis(100),
                                Delayed::Prepare(rect, pending, false),
                            )?;
                            return Ok(());
                        }
                        self.schedule(
                            app,
                            Duration::from_millis(300),
                            Delayed::Start(rect, self.mp4),
                        )?;
                    }
                }
            }
            Request::Draw => {
                if let Some(ink) = &self.ink
                    && ink.active()
                    && !app.windows().contains(&win("ink"))
                {
                    let [x, y, w, h] = ink.rect().map(|n| n as f32);
                    let scale =
                        crate::platform::refresh::scale(crate::layout::Rect::new(x, y, w, h));
                    #[cfg(target_os = "linux")]
                    let (x, y) = {
                        let r = crate::platform::refresh::initial_frame(
                            crate::layout::Rect::new(x, y, w, h),
                            scale,
                        );
                        (r.x, r.y)
                    };
                    app.open_window(
                        win("ink"),
                        Options::new("Xoop")
                            .size(w / scale, h / scale)
                            .position(x, y)
                            .transparent(true)
                            .decorations(false)
                            .always_on_top(true)
                            .resizable(false)
                            .skip_taskbar(true)
                            .focused(false),
                    );
                }
            }
            Request::Stop => {
                if let Some((rec, _, file)) = self.recording.take() {
                    app.close_window(win("record"));
                    app.close_window(win("ink"));
                    self.ink = None;
                    self.position_recorder = None;
                    let stopped = rec.stop();
                    if stopped.is_ok() && file.is_file() {
                        super::rack::recording(&file);
                        self.history.recording(&file);
                    }
                    stopped?;
                    tool_notice(
                        self.owner,
                        &format!("{} · {}", tr("已保存"), file.display()),
                    );
                }
            }
        }
        Ok(())
    }

    fn delayed(&mut self, app: &mut AppControl<'_>, work: Delayed) -> Result<()> {
        match work {
            Delayed::Capture(action) => self.capture(app, action)?,
            #[cfg(unix)]
            Delayed::Prepare(rect, pending, mut visible) => {
                // A dismissed panel cannot initiate a recording later.
                if visible && !app.windows().contains(&win("record")) {
                    return Ok(());
                }
                if let Some(result) = pending.poll() {
                    if visible {
                        app.close_window(win("record"));
                    }
                    result?;
                    // Wait until the progress panel has left the compositor.
                    self.schedule(app, Duration::from_millis(300), Delayed::Start(rect, true))?;
                } else {
                    // A warm cache verification needs no transient window.
                    if !visible && pending.downloading() {
                        app.open_window(win("record"), panel("录屏", 352., 124.));
                        visible = true;
                    }
                    // The worker wakes CPUI on progress and completion.
                    self.delayed = Some((Instant::now(), Delayed::Prepare(rect, pending, visible)));
                }
            }
            Delayed::Start(rect, mp4) => {
                let file = recording_path(mp4, self.gif_format)?;
                let record = Recorder::start_with_options(rect, &file, self.demo_options)?;
                self.recording = Some((record, Instant::now(), file));
                self.ink = Some(Ink::new(rect, self.demo_options.toolbar));
                self.position_recorder = Some(rect);
                app.open_window(
                    win("record"),
                    panel("录制中", 352., 124.)
                        .min_size(340., 124.)
                        .focused(false),
                );
            }
        }
        Ok(())
    }

    pub fn update(&mut self, app: &mut AppControl<'_>) {
        if self
            .rack_popup
            .is_some_and(|popup| !app.windows().contains(&popup.window()))
        {
            self.history.envelope_close();
            self.rack_popup = None;
        }
        self.history.poll();
        let saving = self.board.as_ref().and_then(Board::recording_save_started);
        let recorded = self.board.as_mut().and_then(Board::take_demo_recording);
        self.sync_recording_toast(app, saving, recorded.is_some());
        if let Some(path) = recorded {
            super::rack::recording(&path);
            self.history.recording(&path);
        }
        self.pins.update(app);
        // Shell activation belongs after the capture and result HWNDs close.
        if !app.windows().contains(&win("board"))
            && !app.windows().contains(&super::board::qr_window())
            && let Some(link) = self.qr_link.take()
            && let Err(e) = self::open(link.as_str())
        {
            self.notify(app, e.to_string());
        }
        let open = |name| app.windows().contains(&win(name));
        let collage_open = open("collage");
        let board_open = open("board");
        if board_open || collage_open || open("ink") {
            self.drawing.get_or_insert_with(Default::default);
        } else {
            self.drawing = None;
        }
        if !collage_open {
            self.collage = Default::default();
        }
        if !board_open {
            self.trail = Default::default();
            self.board = None;
            self.reader = None;
        }
        if !open("history") {
            self.floats.closed(false);
        }
        if !open("ocr-compare")
            && let Some(reader) = self.reader.as_mut()
        {
            reader.comparing = false;
        }
        if !open("text") {
            self.floats.closed(true);
            self.translation.close();
            self.ocr = None;
            self.text = String::new();
        }
        let finish = self
            .recording
            .as_ref()
            .is_some_and(|(rec, _, _)| rec.finished() || !open("record"));
        let close_compare =
            open("ocr-compare") && !self.reader.as_ref().is_some_and(|reader| reader.comparing);
        let close_history = !self.history_enabled && open("history");
        if !self.recall_enabled && open("recent") {
            app.close_window(win("recent"));
        }
        if let Some(result) = self.picker.as_ref().and_then(picture::Picker::poll) {
            self.picker = None;
            if let Err(e) = self.picked(app, result) {
                self.notify(app, e.to_string());
            }
        }
        if let Err(e) = self.poll_snapshot(app) {
            self.notify(app, e.to_string());
        }
        self.poll_quick(app);
        if close_compare {
            app.close_window(win("ocr-compare"));
        }
        if close_history {
            app.close_window(win("history"));
        }
        if let Some(req) = self.request.take()
            && let Err(e) = self.dispatch(app, req)
        {
            self.notify(app, e.to_string());
        }
        if let Some(board) = &mut self.board {
            board.sync_qr_window(app);
            #[cfg(windows)]
            board.sync_video_surface(app);
            board.sync_key_window(app);
            #[cfg(windows)]
            board.sync_tool_window(app);
        } else if app.windows().contains(&super::board::qr_window()) {
            app.close_window(super::board::qr_window());
            app.waker().wake();
        }
        #[cfg(windows)]
        if let Some(reader) = self.reader.as_mut() {
            reader.sync_window(app);
        } else if app.windows().contains(&win("ocr-result")) {
            app.close_window(win("ocr-result"));
        }
        #[cfg(windows)]
        if self.board.is_none() {
            for name in ["tool-strip", "video-surface"] {
                if app.windows().contains(&win(name)) {
                    app.close_window(win(name));
                }
            }
        }
        if self.board.is_none() && app.windows().contains(&win("key-overlay")) {
            app.close_window(win("key-overlay"));
        }
        if finish && let Err(e) = self.dispatch(app, Request::Stop) {
            self.notify(app, e.to_string());
        }
        if self
            .delayed
            .as_ref()
            .is_some_and(|(deadline, _)| Instant::now() >= *deadline)
            && let Some((_, work)) = self.delayed.take()
            && let Err(e) = self.delayed(app, work)
        {
            self.notify(app, e.to_string());
        }
        if let Some(result) = self.ocr.as_ref().and_then(|rx| match rx.try_recv() {
            Ok(text) => Some(text),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!("OCR"))),
            Err(mpsc::TryRecvError::Empty) => None,
        }) {
            self.ocr = None;
            match result {
                Ok(text) => self.text = text,
                Err(e) => {
                    self.text.clear();
                    self.translation.recognition_failed(format!(
                        "{} · {}",
                        tr("操作失败"),
                        tr(&e.to_string())
                    ));
                }
            }
        }
    }

    fn focus_picker(&self) -> bool {
        if let Some(picker) = &self.picker {
            picker.focus();
            return true;
        }
        false
    }

    fn prepare_save(&self, image: RgbaImage) -> picture::Save {
        picture::Save {
            image,
            origin: self.origin(),
            format: self.still,
            close_editor: self.board.as_ref().is_some_and(|b| !b.demo),
            desktop: self.board.as_ref().is_none_or(Board::long_capture),
        }
    }

    fn from_editor(&mut self, ui: &mut Ui<'_>, request: Request) {
        if self.picker.is_some() {
            return;
        }
        match request {
            Request::Output(Output::Save(image)) => {
                let save = self.prepare_save(image);
                match picture::Picker::start(picture::owner(ui), Some(save), ui.waker()) {
                    Ok(picker) => self.picker = Some(picker),
                    Err(error) => self.request = Some(Request::Error(error.to_string())),
                }
            }
            Request::Output(Output::Qr(image)) => {
                if let Some(reader) = self.reader.as_mut() {
                    reader.hide();
                }
                if let Some(board) = self.board.as_mut() {
                    board.scan_selection(ui, image);
                }
            }
            request => self.request = Some(request),
        }
    }

    // Only a completed write can dismiss the editor or update capture history.
    // Cancelling leaves the live board, OCR result and undo stack intact.
    fn picked(&mut self, app: &mut AppControl<'_>, result: Result<picture::Outcome>) -> Result<()> {
        match result? {
            picture::Outcome::Cancelled => {}
            picture::Outcome::Open(path) => self.dispatch(app, Request::Open(path))?,
            picture::Outcome::Saved(save) => {
                if save.close_editor {
                    self.board = None;
                    self.reader = None;
                    app.close_window(win("board"));
                }
                self.confirmed(save.image, save.origin);
            }
        }
        Ok(())
    }

    fn text_ui(&mut self, ui: &mut Ui<'_>) {
        if self.translate && self.ocr.is_some() {
            self.translation.waiting(ui);
            return;
        }
        if self.translate {
            if let Err(e) = self.translation.ui(ui, &mut self.text) {
                self.request = Some(Request::Error(e.to_string()));
            }
            return;
        }
        self.translation.close();
        let (_, height) = ui.window_size();
        ui.column().p(14).gap(8).w_fill().children(|ui| {
            if self.ocr.is_some() {
                ui.text(tr(
                    capture::downloading_ocr(capture::ocr_preference()).unwrap_or("识别中…")
                ));
                ui.request_repaint_after(Duration::from_millis(100));
                return;
            }
            ui.textarea(&mut self.text)
                .w(Sizing::FILL)
                .h((height - 148.).max(60.));
            ui.row().gap(8).children(|ui| {
                if ui.button(tr("粘贴")).clicked()
                    && let Some(s) = ui.clipboard_text()
                {
                    self.text = s;
                }
                if ui
                    .button(tr("复制"))
                    .disabled(self.text.is_empty())
                    .clicked()
                {
                    if history::copy_text(ui, &self.text).is_ok() {
                        ui.close_window();
                    } else {
                        self.request = Some(copy_failed());
                    }
                }
                if ui.button(tr("翻译")).clicked() {
                    ui.set_title(format!("Xoop · {}", tr("翻译")));
                    self.translate = true;
                }
            });
        });
    }
    pub fn ui(&mut self, ui: &mut Ui<'_>) -> bool {
        // Keep tool palettes independent of the settings window's accent.
        if [
            "text",
            "history",
            "rack-envelope",
            "rack-basket",
            "history-tags",
            "history-preview",
            "collage",
            "recent",
            "record",
        ]
        .into_iter()
        .any(|name| win(name) == ui.window())
        {
            let theme = tool_theme(ui.theme());
            return ui.with_theme(theme, |ui| self.tool_ui(ui));
        }
        self.tool_ui(ui)
    }

    fn tool_ui(&mut self, ui: &mut Ui<'_>) -> bool {
        let id = ui.window();
        #[cfg(windows)]
        if id == win("video-surface") {
            if let Some(b) = self.board.as_mut() {
                b.video_surface_ui(ui);
            } else {
                ui.close_window();
            }
            return true;
        }
        #[cfg(windows)]
        if id == win("tool-strip") {
            if let Some(b) = self.board.as_ref() {
                b.tool_window_ui(ui);
            } else {
                ui.close_window();
            }
            return true;
        }
        if id == win("key-overlay") {
            if let Some(b) = self.board.as_mut() {
                b.key_window_ui(ui);
            } else {
                ui.close_window();
            }
            return true;
        }
        if id == win("key-toast") {
            self.toast_ui(ui);
            return true;
        }
        if id == win("recording-toast") {
            self.recording_toast_ui(ui);
            return true;
        }
        if id == super::board::qr_window() {
            if let Some(board) = &mut self.board {
                if let Some(output) = board.qr_window_ui(ui) {
                    self.request = Some(Request::Output(output));
                    ui.waker().wake();
                }
            } else {
                ui.close_window();
            }
            return true;
        }
        if id == win("ink") {
            if let Some(ink) = self.ink.as_mut() {
                ink.ui(ui);
            }
            return true;
        }
        if id == win("ocr-compare") {
            if let Some(reader) = &mut self.reader {
                reader.compare_ui(ui);
            } else {
                ui.close_window();
            }
            return true;
        }
        if id == win("board") || id == win("ocr-result") {
            if id == win("ocr-result")
                && (self.board.is_none() || self.reader.as_ref().is_none_or(|r| r.hidden))
            {
                ui.close_window();
                return true;
            }
            if self.recallable
                && self.recall_enabled
                && self.picker.is_none()
                && self.reader.as_ref().is_none_or(|r| r.hidden)
                && let Some(board) = self.board.as_mut()
                && let Some(older) = board.recall_direction(ui.input())
                && self
                    .trail
                    .navigate(board, older, &self.recent, &self.demo_options)
            {
                self.reader = None;
                ui.request_repaint();
            }
            if let Some(board) = &mut self.board {
                let response = if let Some(reader) = self.reader.as_mut().filter(|r| !r.hidden) {
                    reader.reflow = self.demo_options.ocr_reflow;
                    reader.auto_copy = self.demo_options.ocr_auto_copy;
                    reader.translate_image = self.demo_options.translate_copy_image;
                    let response = reader.ui(ui, board);
                    if let Some(pair) = reader.take_pair() {
                        self.translation.remember_inline(pair);
                        ui.waker().wake();
                    }
                    response
                } else {
                    board
                        .ui(ui)
                        .map_or(reader::Response::None, reader::Response::Board)
                };
                if self.picker.is_some() {
                    return true;
                }
                match response {
                    reader::Response::None => return true,
                    reader::Response::Copied => {
                        // Completing OCR already populated the clipboard. It isn't
                        // a user cancellation, even when auto-save is enabled.
                        self.request = Some(Request::Output(Output::Cancel));
                    }
                    reader::Response::Clear => {
                        if let Some(reader) = &mut self.reader {
                            reader.hide();
                        }
                    }
                    reader::Response::Translate(text) => {
                        self.request = Some(Request::TranslateText(text))
                    }
                    reader::Response::Board(Output::Copy(image)) if board.demo => {
                        if history::copy_image(ui, image.width(), image.height(), image.as_raw())
                            .is_err()
                        {
                            self.request = Some(copy_failed());
                        }
                    }
                    reader::Response::Board(output) => {
                        let request = self.board_request(output, |image| {
                            history::copy_image(ui, image.width(), image.height(), image.as_raw())
                        });
                        self.from_editor(ui, request);
                    }
                }
                ui.waker().wake();
                ui.request_repaint();
            }
            return true;
        }
        match self.pins.ui(ui, self.owner) {
            Ok(true) => {
                if let Some(request) = self.pins.take_request()
                    && self.board.is_none()
                    && self.request.is_none()
                    && self.picker.is_none()
                {
                    // A saved pin is an edit. It must not replace the last
                    // captured area or send a duplicate card to the rack.
                    self.recallable = false;
                    self.from_editor(ui, request);
                    ui.waker().wake();
                }
                return true;
            }
            Ok(false) => {}
            Err(_) => {
                self.request = Some(copy_failed());
                ui.waker().wake();
                return true;
            }
        }
        if self.history.popup_ui(ui) {
            return true;
        }
        if id == win("collage") {
            self.collage.configure_ink(&self.demo_options);
            if let Some(req) = self.collage.ui(ui) {
                self.request = Some(req);
            }
        } else if id == win("recent") {
            if let Some(req) = self.recent.ui(
                ui,
                self.history_config.is_some_and(|cfg| cfg.hover),
                &mut self.history,
            ) {
                self.request = Some(req);
            }
        } else if id == win("rack-envelope") || id == win("rack-basket") {
            if self.rack_popup.is_some_and(|popup| id == popup.window()) {
                if let Some(action) =
                    self.history
                        .envelope_ui(ui, &self.recent.snapshots(), self.recall_enabled)
                {
                    if let Some(req) = self.recent.apply(action) {
                        self.request = Some(req);
                    }
                    ui.waker().wake();
                }
                if let Some(item) = self.history.take_pin() {
                    self.request = Some(Request::Pin(item));
                }
            } else {
                ui.close_window();
            }
        } else if id == win("history") {
            self.floats.observe(ui, false);
            let opened = ui.local("clipboard-opened", Instant::now);
            let (opacity, next) = clipboard_reveal(opened.elapsed());
            if let Some(after) = next {
                ui.request_repaint_after(after);
            }
            ui.container(cpui::Style::stack().fill().opacity(opacity))
                .children(|ui| self.history.ui(ui));
            if let Some(item) = self.history.take_pin() {
                self.request = Some(Request::Pin(item));
            }
        } else if id == win("text") {
            if self.translate {
                self.floats.observe(ui, true);
            }
            self.text_ui(ui);
        } else if id == win("record") {
            if let Some(rect) = self.position_recorder.take() {
                place_panel(ui, rect, (368., 172.));
            }
            #[cfg(unix)]
            if let Some((_, Delayed::Prepare(_, pending, true))) = &self.delayed {
                let label = pending.label();
                ui.column().p(12).gap(10).children(|ui| {
                    ui.text(label);
                    if ui.button(tr("取消")).clicked() || ui.key_pressed(Key::Escape) {
                        self.delayed = None;
                        ui.close_window();
                    }
                });
            }
            if let Some((_, started, path)) = &self.recording {
                let format = match path.extension().and_then(|ext| ext.to_str()) {
                    Some("mp4") => "MP4",
                    Some("webp") => "WebP",
                    Some("png") => "APNG",
                    _ => "GIF",
                };
                let elapsed = started.elapsed().as_secs();
                ui.column().p(10).gap(6).children(|ui| {
                    ui.row().items_center().gap(6).children(|ui| {
                        panel_grip(ui);
                        ui.text(format!(
                            "●  {}  {:02}:{:02} · {format}",
                            tr("录制中"),
                            elapsed / 60,
                            elapsed % 60
                        ));
                    });
                    if let Some(ink) = &mut self.ink
                        && ink.controls(ui)
                    {
                        self.request = Some(Request::Draw);
                    }
                    let mut stop = tr("停止录屏").to_owned();
                    if let Some(chord) = self.shortcuts[1] {
                        stop.push_str(&format!("   {}", chord.platform_label()));
                    }
                    if ui.button(stop).clicked() {
                        self.request = Some(Request::Stop);
                    }
                });
                ui.request_repaint_after(Duration::from_millis(300));
            }
        } else {
            return false;
        }
        if ui.key_pressed(Key::Escape) {
            ui.close_window();
        }
        if self.request.is_some() {
            ui.waker().wake();
            ui.request_repaint();
        }
        true
    }
}

fn translation_url(text: &str, target: &str) -> Result<url::Url> {
    let mut url = url::Url::parse("https://translate.google.com/")?;
    url.query_pairs_mut()
        .append_pair("sl", "auto")
        .append_pair("tl", target)
        .append_pair("text", text)
        .append_pair("op", "translate");
    ensure!(url.as_str().len() < 8000, "翻译文字过长");
    Ok(url)
}

#[cfg(windows)]
fn tool_notice(owner: usize, message: &str) {
    crate::platform::Tray::tool_notice(owner, message);
}

#[cfg(unix)]
fn tool_notice(_owner: usize, message: &str) {
    let message = message.to_owned();
    let _ = thread::Builder::new()
        .name("Xoop notification".into())
        .spawn(move || {
            #[cfg(target_os = "macos")]
            let result = crate::desktop::command("osascript")
                .args([
                    "-e",
                    "on run argv",
                    "-e",
                    "display notification (item 1 of argv) with title \"Xoop\"",
                    "-e",
                    "end run",
                    "--",
                    &message,
                ])
                .output();
            #[cfg(target_os = "linux")]
            let result = crate::desktop::command("notify-send")
                .args(["--", "Xoop", &message])
                .output();
            if !result.is_ok_and(|r| r.status.success()) {
                eprintln!("Xoop: {message}");
            }
        });
}

#[cfg(unix)]
fn open(target: &str) -> Result<()> {
    ensure!(
        std::path::Path::new(target).is_absolute()
            || url::Url::parse(target)
                .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host()),
        "操作失败"
    );
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = crate::desktop::command(opener).arg(target).spawn()?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(windows)]
fn open(target: &str) -> Result<()> {
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let text: Vec<_> = target.encode_utf16().chain([0]).collect();
    // Translation links, the output folder, and explicitly clicked HTTP(S) codes.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::w!("open"),
            text.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    ensure!(result as usize > 32, "{}", tr("操作失败"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipboard_reveal_respects_elapsed_time_and_stops_repainting() {
        let ms = Duration::from_millis;
        assert_eq!(clipboard_reveal(ms(0)), (0., Some(ms(8))));
        assert_eq!(clipboard_reveal(ms(9)), (0.5, Some(ms(7))));
        assert_eq!(clipboard_reveal(ms(16)), (1., None));
        assert_eq!(clipboard_reveal(ms(100)), (1., None));
    }
    #[test]
    fn retracting_the_rack_dismisses_its_bubble_in_the_same_update() {
        let mut studio = Studio::default();
        cpui::doctest::update(|app| {
            studio.demo_options.rack.enabled = true;
            for popup in [RackPopup::Envelope, RackPopup::Basket] {
                studio.history.rack_open(popup, 40.);
                studio.rack_popup = Some(popup);
                studio.sync_history(app, true);
                assert_eq!(studio.rack_popup, Some(popup));
                studio.sync_history(app, false);
                assert!(studio.rack_popup.is_none());
            }
        });
    }

    #[test]
    fn basket_and_envelope_have_separate_settings_and_window_ids() {
        let mut cfg = super::super::RackConfig {
            enabled: true,
            hide_envelope: true,
            ..Default::default()
        };
        assert!(RackPopup::Envelope.hidden(cfg));
        assert!(!RackPopup::Basket.hidden(cfg));
        cfg.hide_envelope = false;
        cfg.hide_basket = true;
        assert!(!RackPopup::Envelope.hidden(cfg));
        assert!(RackPopup::Basket.hidden(cfg));
        assert!(RackPopup::Basket.window() != RackPopup::Envelope.window());
        assert!(RackPopup::Basket.window() != win("recent"));
        assert!(RackPopup::Envelope.window() != win("history"));
    }

    #[test]
    fn recall_only_retains_confirmed_crops_and_is_cleared_on_disable() {
        let mut studio = Studio {
            recallable: true,
            ..Default::default()
        };
        let sample = RgbaImage::new(72, 54);
        studio.board_request(Output::Copy(sample.clone()), |_| Ok(()));
        assert!(studio.recent.latest().is_none());
        let mut cfg = super::super::ToolsConfig {
            capture_enabled: true,
            recall: true,
            ..Default::default()
        };
        studio.options(cfg);
        for output in [
            Output::Ocr(sample.clone()),
            Output::InlineTranslate(sample.clone()),
            Output::Qr(sample.clone()),
            Output::Translate(sample.clone()),
        ] {
            studio.board_request(output, |_| unreachable!());
        }
        assert!(studio.recent.latest().is_none());
        studio.board_request(Output::Copy(sample.clone()), |_| Ok(()));
        studio.board_request(Output::Cancel, |_| unreachable!());
        assert_eq!(studio.recent.latest().as_ref(), Some(&sample));
        cfg.recall = false;
        studio.options(cfg);
        assert!(studio.recent.latest().is_none());
    }

    #[test]
    fn clipboard_failure_preserves_board_and_last_confirmed_crop() {
        let prior = RgbaImage::new(4, 3);
        let current = RgbaImage::from_pixel(9, 8, image::Rgba([1, 2, 3, 255]));
        let mut studio = Studio {
            recall_enabled: true,
            recallable: true,

            board: Some(
                Board::new(
                    Shot {
                        x: 0,
                        y: 0,
                        rgba: current.clone(),
                    },
                    Action::Edit,
                    true,
                )
                .unwrap(),
            ),
            ..Default::default()
        };
        studio.recent.push(bitmap(prior.clone()));
        let failure = studio.board_request(Output::Copy(current.clone()), |_| {
            anyhow::bail!("simulated busy clipboard")
        });
        assert!(matches!(failure, Request::Error(_)));
        assert!(studio.busy());
        assert_eq!(studio.recent.latest().as_ref(), Some(&prior));
        let success = studio.board_request(Output::Copy(current.clone()), |image| {
            assert_eq!(image, &current);
            Ok(())
        });
        assert!(matches!(success, Request::Output(Output::Cancel)));
        assert_eq!(studio.recent.latest().as_ref(), Some(&current));
    }

    #[test]
    fn qr_completion_never_runs_image_autosave_or_replaces_the_clipboard() {
        let mut board = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: RgbaImage::new(300, 220),
            },
            Action::Capture,
            false,
        )
        .unwrap();
        board.preselect([10, 10, 110, 120]);
        let mut studio = Studio {
            board: Some(board),
            recall_enabled: true,
            recallable: true,
            ..Default::default()
        };
        studio.demo_options.auto_save_on_close = true;
        studio.on_finish = super::super::Finish::CopyOnly;
        for link in [None, Some(url::Url::parse("https://example.org").unwrap())] {
            let request = studio.board_request(Output::QrComplete(link.clone()), |_| {
                panic!("clipboard overwritten")
            });
            assert!(matches!(request,Request::Output(Output::QrComplete(value)) if value==link));
            assert!(studio.recent.latest().is_none());
        }
    }

    #[test]
    fn cancelled_or_failed_save_preserves_the_current_editor_until_success() {
        let current = RgbaImage::from_pixel(120, 64, image::Rgba([1, 2, 3, 255]));
        let area = [-480, 36, 82, 45];
        let prior = [-240, 2, 80, 32];
        let mut board = Board::new(
            Shot {
                x: -500,
                y: 30,
                rgba: current,
            },
            Action::Capture,
            false,
        )
        .unwrap();
        board.preselect(area);
        let mut studio = Studio {
            board: Some(board),
            reader: Some(reader::Reader::default()),
            last_rect: Some(prior),
            recallable: true,
            recall_enabled: true,
            ..Default::default()
        };
        let crop = RgbaImage::from_pixel(82, 45, image::Rgba([1, 2, 3, 255]));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crop.png");
        cpui::doctest::update(|app| {
            for target in [
                None,
                Some(dir.path().join("missing/failed.png")),
                Some(path.clone()),
            ] {
                let save = studio.prepare_save(crop.clone());
                assert!(save.close_editor);
                let cancelled = target.is_none();
                let success = target.as_ref() == Some(&path);
                let outcome = picture::finish(Some(save), target.map(|p| (p, 1)));
                let result = studio.picked(app, outcome);
                assert_eq!(result.is_ok(), cancelled || success);
                if !success {
                    assert_eq!(studio.board.as_ref().unwrap().screen_rect(), Some(area));
                    assert!(studio.reader.is_some());
                    assert_eq!(studio.last_rect, Some(prior));
                    assert!(studio.recent.latest().is_none());
                }
            }
        });
        assert!(studio.board.is_none() && studio.reader.is_none());
        assert_eq!(studio.last_rect, Some(area));
        assert_eq!(studio.recent.latest().as_ref(), Some(&crop));
        assert_eq!(load_image(&path).unwrap(), crop);
    }

    #[test]
    fn translation_only_places_explicit_text_in_the_query() {
        let sample = "x # a&tl=de\n你好";
        let url = translation_url(sample, "de").unwrap();
        assert_eq!(url.host_str(), Some("translate.google.com"));
        assert_eq!(url.query_pairs().find(|p| p.0 == "text").unwrap().1, sample);
        assert_eq!(url.query_pairs().filter(|p| p.0 == "tl").count(), 1);
        assert!(translation_url(&"z".repeat(9000), "en").is_err());
    }
    #[test]
    fn exported_png_roundtrips_with_alpha() {
        let save_image =
            |p: &std::path::Path, i: &RgbaImage| crate::desktop::StillFormat::Png.save(p, i, true);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crop.png");
        let sample = RgbaImage::from_pixel(32, 19, image::Rgba([32, 94, 88, 123]));
        save_image(&path, &sample).unwrap();
        assert_eq!(load_image(&path).unwrap(), sample);
        assert!(save_image(&dir.path().join("crop"), &sample).is_err());
        let other = dir.path().join("draft.jpg");
        std::fs::write(&other, b"preserve").unwrap();
        save_image(&other, &sample).unwrap();
        assert_eq!(std::fs::read(other).unwrap(), b"preserve");
        assert_eq!(
            load_image(&dir.path().join("draft.jpg.png")).unwrap(),
            sample
        );
    }
}
