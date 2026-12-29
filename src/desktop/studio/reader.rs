//! OCR tool edits the letters in place over the frozen selection.
//! Leaving OCR preserves the original pixels, annotation stack and crop.
#[cfg(windows)]
mod compare;
pub(super) mod lines;
#[cfg(windows)]
mod overlay;
use super::translate::inline::Inline;
use super::*;
use crate::desktop::board::toolbar::symbol;
use cpui::{Color, CursorIcon, Font, Painter, Rect, Shortcut, Style};
use lines::{Caret, Document, Point};
use std::sync::Arc;

const ACCENT: Color = Color::hex(0x34c759);
const SCAN: Duration = Duration::from_millis(550);
const HOLD: Duration = Duration::from_millis(250);
const TIP: Duration = Duration::from_millis(1500);

pub(super) enum Response {
    None,
    Clear,
    Copied,
    Board(Output),
    Translate(String),
}

struct Drag {
    start: Point,
    caret: Option<Caret>,
    time: Instant,
    moved: bool,
    focused: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Button {
    Compare,
    Copy,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CopyIntent {
    Automatic,
    Confirm,
    Shortcut,
    Button,
}

pub(super) enum PinText {
    Pending(Receiver<Result<Document>>),
    Ready { document: Document, text: String },
}

#[derive(Default)]
pub(super) struct Reader {
    #[cfg(windows)]
    overlay: overlay::Overlay,
    pending: Option<(Arc<RgbaImage>, Receiver<Result<Document>>)>,
    recognition: capture::OcrOptions,
    pristine: Document,
    inline: Option<Inline>,
    targets: translate::target::Picker,
    pub hidden: bool,
    pub(super) reflow: bool,
    applied_reflow: bool,
    translation_text: Option<String>,
    pub(super) auto_copy: bool,
    fresh: bool,
    showing_source: bool,
    pub(super) translate_image: bool,
    scan: Option<Instant>,
    revealed: Option<Instant>,
    original: Option<Bitmap>,
    pub comparing: bool,
    #[cfg(windows)]
    compare_bounds: Option<Rect>,
    doc: Document,
    error: Option<String>,
    banner: Option<(Instant, bool)>,
    drag: Option<Drag>,
    pressed: Option<Button>,
    last_press: Option<(Instant, Point)>,
}

impl Reader {
    pub fn start(
        pixels: RgbaImage,
        recognition: capture::OcrOptions,
        wake: cpui::Waker,
    ) -> Result<Self> {
        let (send, pending) = mpsc::channel();
        let source = Arc::new(pixels);
        let pixels = Arc::clone(&source);
        thread::Builder::new()
            .name("Xoop OCR".into())
            .spawn(move || {
                let result = capture::ocr_regions(&pixels, recognition)
                    .map(|layout| Document::from_regions(&pixels, layout));
                drop(pixels);
                if send.send(result).is_ok() {
                    wake.wake();
                }
            })?;
        Ok(Self {
            pending: Some((source, pending)),
            recognition,
            scan: Some(Instant::now()),
            ..Self::default()
        })
    }

    // Keep only the last crop in this board's lifetime. A change to pixels
    // (including annotations) invalidates it even if the rectangle is identical.
    fn matches(&self, pixels: &RgbaImage, recognition: capture::OcrOptions) -> bool {
        self.recognition == recognition
            && self.original.as_ref().is_some_and(|image| {
                image.size() == pixels.dimensions() && image.rgba() == pixels.as_raw()
            })
    }

    pub fn cached_text(
        &self,
        pixels: &RgbaImage,
        recognition: capture::OcrOptions,
    ) -> Option<String> {
        self.matches(pixels, recognition)
            .then(|| self.pristine.output())
    }

    pub fn translate_inline(&mut self, preferred: Option<(usize, usize)>) {
        self.showing_source = false;
        self.translation_text = None;
        self.inline = Some(Inline::new(preferred));
    }

    pub fn take_pair(&mut self) -> Option<(usize, usize)> {
        self.targets.take_pair()
    }
    pub fn hide(&mut self) {
        #[cfg(windows)]
        {
            self.overlay = Default::default();
        }
        self.targets = Default::default();
        self.inline = None;
        self.translation_text = None;
        self.comparing = false;
        self.showing_source = false;
        self.hidden = true;
        self.fresh = false;
        self.doc = Document::default();
        self.pressed = None;
        self.last_press = None;
        self.drag = None;
        self.banner = None;
        self.revealed = None;
    }

    pub fn resume(&mut self, pixels: &RgbaImage, recognition: capture::OcrOptions) -> bool {
        if self.recognition != recognition {
            return false;
        }
        if self.matches(pixels, recognition) {
            self.doc = self.pristine.clone();
            self.revealed = Some(Instant::now());
        } else if !self
            .pending
            .as_ref()
            .is_some_and(|(image, _)| image.as_ref() == pixels)
        {
            return false;
        }
        self.hidden = false;
        self.fresh = true;
        self.showing_source = false;
        self.targets = Default::default();
        self.inline = None;
        self.translation_text = None;
        self.drag = None;
        self.pressed = None;
        self.last_press = None;
        self.error = None;
        self.banner = None;
        true
    }

    fn poll(&mut self, ui: &mut Ui<'_>) {
        if let Some((source, rx)) = &self.pending {
            if self.scan.is_some_and(|t| t.elapsed() >= SCAN) {
                let result = match rx.try_recv() {
                    Ok(v) => Some(v),
                    Err(mpsc::TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!("操作失败"))),
                    Err(mpsc::TryRecvError::Empty) => None,
                };
                if let Some(result) = result {
                    let source = Arc::clone(source);
                    self.pending = None;
                    self.scan = None;
                    match result {
                        Ok(mut doc) => {
                            doc.fit_source_at(ui.font_system(), screen_scale(ui));
                            self.fresh = true;
                            self.pristine = doc.clone();
                            self.doc = doc;
                            self.original = Some(bitmap(Arc::unwrap_or_clone(source)));
                            self.revealed = Some(Instant::now());
                        }
                        Err(e) => self.error = Some(tr(&e.to_string()).to_owned()),
                    }
                }
            }
            ui.request_repaint();
        }
        if let Some(task) = self.inline.as_mut() {
            if task.waiting_for_ocr() && self.revealed.take().is_some() {
                task.start(self.pristine.translation_input(), ui.waker());
            }
            if task.running() && self.showing_source {
                self.showing_source = false;
                self.revealed = None;
            }
            if task.translating() {
                ui.request_repaint();
            }
            if let Some(text) = task.poll() {
                if let Some(doc) =
                    self.pristine
                        .translated_with_fonts(&text, ui.font_system(), self.reflow)
                {
                    self.doc = doc;
                    self.translation_text = Some(text);
                    self.fresh = true;
                    self.revealed = Some(Instant::now());
                } else {
                    self.doc = self.pristine.clone();
                    self.showing_source = true;
                    self.fresh = true;
                    self.revealed = Some(Instant::now());
                    self.error = Some(tr("翻译失败").to_owned());
                }
            } else if self.revealed.is_none() && !task.waiting_for_ocr() && self.original.is_some()
            {
                // Keep recognized text selectable if the service fails or
                // needs explicit setup. Never publish it as a translation.
                if !task.running() {
                    self.doc = self.pristine.clone();
                    self.showing_source = true;
                    self.fresh = true;
                    self.revealed = Some(Instant::now());
                }
            }
        }
        // The source shown while waiting for setup or after an error uses
        // the same layout as OCR, but must never auto-copy as a translation.
        let scale = screen_scale(ui);
        if self.revealed.is_some()
            && (self.fresh
                || (self.reflow != self.applied_reflow || self.pristine.needs_scale(scale))
                    && ui.input().preedit.is_empty())
            && self.apply_layout(scale, ui.font_system())
        {
            self.copy(ui, CopyIntent::Automatic);
        }
        if self
            .revealed
            .is_some_and(|t| t.elapsed() < Duration::from_millis(480))
        {
            ui.request_repaint();
        }
        if let Some((when, _)) = self.banner {
            if let Some(delay) = TIP.checked_sub(when.elapsed()) {
                ui.request_repaint_after(delay);
            } else {
                self.banner = None;
            }
        }
    }
    // Rebuild from source geometry, never from wrapped rows. Only the first
    // layout of a new result may write to the clipboard. Edited text belongs
    // to the current session and must survive preference changes.
    fn apply_layout(&mut self, scale: f32, fonts: &cpui::FontSystem) -> bool {
        let fresh = std::mem::take(&mut self.fresh);
        let resized = self.pristine.needs_scale(scale);
        if !fresh || resized {
            if self.doc.edited || self.drag.is_some() {
                return false;
            }
            if resized {
                self.pristine.fit_source_at(fonts, scale);
            }
            self.doc = if !self.showing_source
                && let Some(text) = &self.translation_text
            {
                let Some(doc) = self
                    .pristine
                    .translated_with_fonts(text, fonts, self.reflow)
                else {
                    return false;
                };
                doc
            } else {
                self.pristine.clone()
            };
        }
        if self.reflow {
            self.doc.reflow(scale, fonts, Some(&self.pristine));
        }
        self.applied_reflow = self.reflow;
        fresh
    }

    // Both the toolbar and quick-pin shortcut arrive here at dispatch. Transfer
    // the running job or its result before the board and reader are dropped.
    pub(super) fn take_pin_text(&mut self, pixels: &RgbaImage) -> Option<PinText> {
        if self.hidden {
            return None;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|(image, _)| image.as_ref() == pixels)
        {
            return self.pending.take().map(|(_, rx)| PinText::Pending(rx));
        }
        let original = self.original.as_ref()?;
        if original.size() != pixels.dimensions() {
            return None;
        }
        let source = original.rgba() == pixels.as_raw();
        if !source && !self.copy_translation_image() {
            return None;
        }
        // When pinning the original image, keep its original hit boxes, but
        // copy the full visible (possibly translated or edited) text.
        let text = if self.revealed.is_none() {
            self.pristine.all_text()
        } else {
            self.doc.all_text()
        };
        if text.trim().is_empty() {
            return None;
        }
        let mut document = if source && (self.applied_reflow || self.inline.is_some()) {
            std::mem::take(&mut self.pristine)
        } else {
            std::mem::take(&mut self.doc)
        };
        document.select_box((0., 0.), (0., 0.));
        Some(PinText::Ready { document, text })
    }

    pub(super) fn copy_translation_image(&self) -> bool {
        self.translate_image
            && !self.hidden
            && !self.showing_source
            && self.inline.is_some()
            && self.revealed.is_some()
    }
    pub(super) fn translated_pixels(&self) -> Option<RgbaImage> {
        if !self.copy_translation_image() {
            return None;
        }
        self.doc.composite(self.original.as_ref()?)
    }

    fn copy_payload(&self, intent: CopyIntent) -> Option<Content> {
        if intent == CopyIntent::Automatic && (!self.auto_copy || self.showing_source) {
            return None;
        }
        let whole = matches!(intent, CopyIntent::Automatic | CopyIntent::Confirm);
        if (whole || !self.doc.selected()) && self.copy_translation_image() {
            return self.translated_pixels().map(Content::Image);
        }
        let text = if whole {
            self.doc.all_text()
        } else {
            self.doc.output()
        };
        (!text.is_empty()).then_some(Content::Text(text))
    }

    fn copy(&mut self, ui: &mut Ui<'_>, intent: CopyIntent) -> Response {
        let response = self.copy_with(intent, |payload| {
            crate::desktop::window_hwnd(ui)
                .is_some_and(|owner| history::copy_content(owner as usize, payload).is_ok())
        });
        if self.banner.is_some() {
            ui.request_repaint();
        }
        response
    }

    fn copy_with(
        &mut self,
        intent: CopyIntent,
        publish: impl FnOnce(&Content) -> bool,
    ) -> Response {
        let Some(payload) = self.copy_payload(intent) else {
            return Response::None;
        };
        // Only confirmation applies the capture's save/copy-file policy.
        // An explicit copy shortcut always publishes the translated image.
        if intent == CopyIntent::Confirm
            && let Content::Image(image) = payload
        {
            return Response::Board(Output::Copy(image));
        }
        let ok = publish(&payload);
        if ok
            && (intent == CopyIntent::Confirm
                || intent == CopyIntent::Shortcut
                    && (self.doc.selected() || matches!(payload, Content::Image(_))))
        {
            return Response::Copied;
        }
        if intent != CopyIntent::Automatic || !ok {
            self.banner = Some((Instant::now(), ok));
        }
        Response::None
    }

    fn toggle_compare(&mut self, ui: &mut Ui<'_>, area: Rect) {
        let Some(original) = &self.original else {
            return;
        };
        self.comparing = !self.comparing;
        if self.comparing {
            let (w, h) = original.size();
            let scale = screen_scale(ui);
            let origin = ui.window_position().unwrap_or_default();
            let sel = Rect::new(origin.0 + area.x, origin.1 + area.y, area.w, area.h);
            let work = ui.window_monitor().map_or(sel, |m| m.work_area);
            let frame = compare_frame(sel, work, (w as f32 / scale, h as f32 / scale), 8.);
            #[cfg(unix)]
            let frame = comparison_placement(ui, area, (w as f32, h as f32)).unwrap_or(frame);
            // The capture HWND can span several monitors. Place the original
            // against the selection's work area at its physical image size.
            #[cfg(windows)]
            let frame = if let Some((physical, dpi)) = compare::placement(ui, area, (w, h)) {
                self.compare_bounds = Some(physical);
                Rect::new(
                    physical.x / dpi,
                    physical.y / dpi,
                    physical.w / dpi,
                    physical.h / dpi,
                )
            } else {
                self.compare_bounds = None;
                frame
            };
            ui.open_window(
                win("ocr-compare"),
                Options::new(format!("Xoop · {}", tr("对比原图")))
                    .parent(ui.window())
                    .transparent(true)
                    .min_size(1., 1.)
                    .size(frame.w, frame.h)
                    .position(frame.x, frame.y)
                    .resizable(false)
                    .focused(false)
                    .decorations(false)
                    .always_on_top(true)
                    .skip_taskbar(true),
            );
        }
        ui.waker().wake();
        ui.request_repaint();
    }

    pub fn compare_ui(&mut self, ui: &mut Ui<'_>) {
        let Some(image) = &self.original else {
            ui.close_window();
            return;
        };
        if !self.comparing || ui.key_pressed(Key::Escape) {
            self.comparing = false;
            ui.close_window();
            ui.waker().wake();
            return;
        }
        #[cfg(windows)]
        compare::mount(ui, self.compare_bounds.take());
        let (w, h) = ui.window_size();
        ui.set_cursor(CursorIcon::Move);
        ui.row().fill().drag_window().children(|ui| {
            ui.image(image).size(w, h);
        });
    }

    fn keyboard(&mut self, ui: &mut Ui<'_>) -> Response {
        let input = ui.input();
        let key = |k| input.keys.contains(&k);
        let ctrl = |ch| input.shortcuts.contains(&Shortcut::command(ch));
        if input.preedit.is_empty() {
            if key(Key::Enter) {
                return self.copy(ui, CopyIntent::Confirm);
            }
            if key(Key::Copy) || ctrl('c') {
                return self.copy(ui, CopyIntent::Shortcut);
            }
            if key(Key::SelectAll) || ctrl('a') {
                self.drag = None;
                self.doc.marquee = None;
                self.doc.select_all();
                return Response::None;
            }
            if key(Key::Cut) || ctrl('x') {
                return Response::None;
            }
            for &key in &input.keys {
                if matches!(
                    key,
                    Key::Home
                        | Key::End
                        | Key::Left
                        | Key::Right
                        | Key::Up
                        | Key::Down
                        | Key::Delete
                        | Key::Backspace
                ) {
                    self.doc.edit(Some(key), "");
                }
            }
        }
        self.doc.edit(None, &input.text);
        Response::None
    }
    fn pointer(
        &mut self,
        ui: &mut Ui<'_>,
        area: Rect,
        point: Option<Point>,
        hover: Option<Button>,
    ) -> Response {
        let input = ui.input();
        let focused = ui.window_focused();
        if input.cancel || self.drag.as_ref().is_some_and(|d| d.focused && !focused) {
            self.last_press = None;
            self.drag = None;
            self.doc.marquee = None;
            self.pressed = None;
            return Response::None;
        }
        if !input.down && !input.pressed && !input.released {
            self.drag = None;
            self.doc.marquee = None;
            self.pressed = None;
        }
        if input.pressed
            && let Some(pt) = point
        {
            self.pressed = hover;
            if hover.is_none() && Rect::new(0., 0., area.w, area.h).contains(pt.0, pt.1) {
                let now = Instant::now();
                if let Some((then, prev)) = self.last_press.take()
                    && crate::desktop::board::double_press(now.duration_since(then), prev, pt)
                {
                    return self.copy(ui, CopyIntent::Confirm);
                }
                self.last_press = Some((now, pt));
                let caret = self.doc.hit(pt, false);
                // Defer a plain click until release. Holding to inspect the
                // original should not destroy an existing text selection.
                self.drag = Some(Drag {
                    focused,
                    start: pt,
                    caret,
                    time: now,
                    moved: false,
                });
            }
        }
        if let Some(drag) = &mut self.drag
            && let Some(pt) = point
        {
            drag.focused |= focused;
            let (dx, dy) = ((pt.0 - drag.start.0).abs(), (pt.1 - drag.start.1).abs());
            drag.moved |= if drag.caret.is_none() {
                dx.hypot(dy) * ui.scale_factor() >= 4.
            } else {
                (dx + dy) * ui.scale_factor() > 6.
            };
            if drag.moved {
                self.last_press = None;
                if let Some(from) = drag.caret {
                    if let Some(to) = self.doc.hit(pt, true) {
                        self.doc.select(from, to);
                    }
                } else {
                    self.doc.select_box_scaled(
                        drag.start,
                        (pt.0.clamp(0., area.w), pt.1.clamp(0., area.h)),
                        ui.scale_factor(),
                    );
                }
            }
        }
        if input.released {
            if let Some(drag) = self.drag.take()
                && !drag.moved
            {
                if drag.time.elapsed() >= HOLD {
                    self.last_press = None;
                } else if let Some(caret) = drag.caret {
                    self.doc.select(caret, caret);
                } else {
                    self.doc.select_box(drag.start, drag.start);
                }
            }
            self.doc.marquee = None;
            if let Some(button) = self.pressed.take()
                && Some(button) == hover
            {
                match button {
                    Button::Compare => self.toggle_compare(ui, area),
                    Button::Copy => return self.copy(ui, CopyIntent::Button),
                }
            }
        }
        if let Some(drag) = &self.drag
            && !drag.moved
            && let Some(delay) = HOLD.checked_sub(drag.time.elapsed())
        {
            ui.request_repaint_after(delay);
        }
        Response::None
    }

    pub fn ui(&mut self, ui: &mut Ui<'_>, board: &mut Board) -> Response {
        #[cfg(windows)]
        if ui.window() == win("ocr-result") {
            return self.result_window(ui, board);
        }
        let size = ui.window_size();
        let Some(area) = board.selected_bounds(size) else {
            return Response::Clear;
        };
        let confirming = board.capture_prompt().is_some();
        if !confirming
            && !self.targets.active()
            && (ui.input().secondary
                || (ui.input().preedit.is_empty() && ui.key_pressed(Key::Escape)))
        {
            return Response::Clear;
        }
        #[cfg(windows)]
        let mounted = self.overlay.mounted();
        #[cfg(not(windows))]
        let mounted = false;
        if !mounted {
            self.poll(ui);
        }
        board.language_widths = self
            .inline
            .as_ref()
            .map(|task| self.targets.widths(ui, task.pair()));
        let mut picking = confirming;
        if !confirming
            && self.revealed.is_some()
            && self.drag.is_none()
            && self.pressed.is_none()
            && let Some(anchor) = board.translate_control(size)
        {
            let pair = self.inline.as_ref().and_then(Inline::pair);
            let (handled, change) = self.targets.input(ui, anchor, pair);
            picking = handled;
            if let Some(pair) = change {
                self.error = None;
                self.doc = self.pristine.clone();
                self.translate_inline(Some(pair));
                board.language_widths = Some(self.targets.widths(ui, Some(pair)));
                if self.pending.is_none() {
                    self.revealed = None;
                    if let Some(task) = self.inline.as_mut() {
                        task.start(self.pristine.translation_input(), ui.waker());
                    }
                }
                ui.waker().wake();
                ui.request_repaint();
            }
        } else {
            self.targets.escape();
        }
        if !picking
            && self.drag.is_none()
            && ui.input().pressed
            && ui.pointer().is_some_and(|pt| board.over_qr_badge(size, pt))
        {
            let _ = board.ui_in_reader(ui, true);
            return Response::Clear;
        }
        let pointer = ui.pointer();
        let toolbar = confirming
            || board.is_selecting()
            || (self.drag.is_none()
                && !picking
                && self.pressed.is_none()
                && pointer.is_some_and(|pt| board.over_toolbar(size, pt))
                && ui.input().keys.is_empty()
                && ui.input().text.is_empty()
                && ui.input().shortcuts.is_empty());
        let mut response = Response::None;
        ui.container(Style::stack().fill()).children(|ui| {
            if let Some(output) = board.ui_in_reader(ui, toolbar) {
                response = match output {
                    // Clicking the active mode closes it. Switching from an
                    // inline translation to OCR reuses the original crop.
                    Output::Ocr(_) if self.inline.is_none() => Response::Clear,
                    Output::InlineTranslate(_) if self.inline.is_some() => Response::Clear,
                    // A click during the scan must never replace the clipboard
                    // with an image or start a second recognition job.
                    Output::Copy(_) | Output::Translate(_) | Output::InlineTranslate(_)
                        if self.revealed.is_none() =>
                    {
                        Response::None
                    }
                    Output::Pin(image) => {
                        Response::Board(Output::Pin(self.translated_pixels().unwrap_or(image)))
                    }
                    Output::Copy(_) => self.copy(ui, CopyIntent::Confirm),
                    Output::Translate(_) => Response::Translate(self.doc.output()),
                    other => Response::Board(other),
                };
                return;
            }
            // The release on × can open a prompt during this very frame.
            let prompt = board.capture_prompt().is_some();
            if !prompt && !picking
                && ui.input().preedit.is_empty()
                && ui.shortcut_pressed(Shortcut::command('s'))
                // Manual Save uses WinCap::exportSelection even when
                // translate-as-image is enabled for copy and pin.
                && let Some(image) = board.pin_selection()
            {
                response = Response::Board(Output::Save(image));
                return;
            }
            if !prompt && toolbar && board.editing_tool() {
                response = Response::Clear;
                return;
            }
            let bar = board.active_toolbar(size);
            // Hovering another tool can change the popup rows during this frame.
            // Paint and cut out the very same field/list in the native OCR host.
            let anchor = if self.revealed.is_some()
                && self.drag.is_none()
                && self.pressed.is_none()
                && let Some(anchor) = board.translate_control(size)
            {
                self.targets.hover(ui, anchor, bar).then_some(anchor)
            } else {
                self.targets.escape();
                None
            };
            #[cfg(windows)]
            let detached = self.plan_window(ui, board, area, bar, anchor);
            #[cfg(not(windows))]
            let detached = false;
            if detached {
                // Until the first click in the result window, keyboard focus
                // stays with the selection host (also after using its toolbar).
                let input = ui.input();
                if !toolbar
                    && !picking
                    && self.revealed.is_some()
                    && (!input.keys.is_empty()
                        || !input.text.is_empty()
                        || !input.shortcuts.is_empty())
                {
                    response = self.keyboard(ui);
                    ui.waker().wake();
                }
            } else {
                response = self.result_content(ui, board, area, toolbar || picking);
            }
            let overlap = bar.intersect(area);
            if !detached && overlap.w > 0. && overlap.h > 0. {
                board.redraw_toolbar(ui, pointer.filter(|_| !picking));
            }
            if prompt {
                board.media_paint(ui, pointer);
                return;
            }
            if !picking && let Some(task) = self.inline.as_mut() {
                task.controls(ui, area, bar, || self.pristine.translation_input());
            }
            if let Some(anchor) = anchor {
                let dark = board.appearance.dark(ui.theme().is_dark());
                self.targets.draw(
                    ui,
                    anchor,
                    self.inline.as_ref().and_then(Inline::pair),
                    dark,
                );
            }
        });
        response
    }

    fn result_content(
        &mut self,
        ui: &mut Ui<'_>,
        board: &Board,
        area: Rect,
        blocked: bool,
    ) -> Response {
        let size = ui.window_size();
        let pointer = ui.pointer();
        let mut response = Response::None;
        ui.container(Style::stack().fill()).children(|ui| {
            let point = pointer.map(|(x, y)| (x - area.x, y - area.y));
            let inside =
                point.is_some_and(|(x, y)| Rect::new(0., 0., area.w, area.h).contains(x, y));
            let controls = buttons(area);
            let visible = self.revealed.is_some() && inside && !blocked && self.drag.is_none();
            let hover = point.filter(|_| visible).and_then(|(x, y)| {
                controls
                    .iter()
                    .find(|(_, r)| r.contains(x, y))
                    .map(|(b, _)| *b)
            });
            if self.revealed.is_some() {
                if !blocked {
                    if inside
                        && (self.inline.is_some() || self.applied_reflow)
                        && self.drag.is_none()
                        && ui.input().scroll != 0.
                    {
                        self.doc.scroll_translation(ui.input().scroll, area.h);
                        ui.request_repaint();
                    }
                    response = self.keyboard(ui);
                    if !matches!(response, Response::None) {
                        return;
                    }
                    response = self.pointer(ui, area, point, hover);
                    if hover.is_some() {
                        ui.set_cursor(CursorIcon::Pointer);
                    } else if self.drag.as_ref().is_some_and(|d| d.caret.is_some())
                        || self.doc.selected() && inside
                        || point.and_then(|pt| self.doc.hit(pt, false)).is_some()
                    {
                        ui.set_cursor(CursorIcon::Text);
                    }
                }
                if self
                    .drag
                    .as_ref()
                    .is_some_and(|d| !d.moved && d.time.elapsed() >= HOLD)
                {
                    return;
                }
            }
            let preedit = ui.input().preedit.clone();
            let density = ui.scale_factor();
            ui.container(
                Style::row()
                    .absolute()
                    .left(area.x)
                    .top(area.y)
                    .size(area.w, area.h),
            )
            .children(|ui| {
                let canvas = ui.canvas(area.w, area.h).track_pointer();
                let canvas = if self.doc.caret.is_some() || self.doc.selected() {
                    canvas.ime()
                } else {
                    canvas
                };
                canvas.paint(|p| {
                    if let Some(start) = self.scan {
                        scan(p, start.elapsed());
                    }
                    if let Some(elapsed) = self.inline.as_ref().and_then(Inline::sweep) {
                        self.pristine.draw_wait(p, elapsed);
                    }
                    if let Some(start) = self.revealed {
                        self.doc
                            .draw(p, start.elapsed().as_secs_f32() * 1000., &preedit, density);
                    }
                });
            });
            if visible {
                let dark = board.appearance.dark(ui.theme().is_dark());
                for (button, rect) in controls {
                    let (active, label) = match button {
                        Button::Compare => (self.comparing, tr("对比原图")),
                        Button::Copy => (false, tr("复制")),
                    };
                    ui.container(
                        Style::row()
                            .absolute()
                            .left(area.x + rect.x)
                            .top(area.y + rect.y)
                            .size(rect.w, rect.h),
                    )
                    .children(|ui| {
                        let response = ui.canvas(rect.w, rect.h).track_pointer().paint(|p| {
                            draw_button(p, button, hover == Some(button), active, dark);
                        });
                        ui.tooltip_with(&response, label)
                            .delay(Duration::from_secs(1));
                    });
                }
            }
            let tip = if self.pending.is_some()
                && let Some(message) = capture::downloading_ocr(self.recognition.preference)
            {
                Some((tr(message), true))
            } else if let Some(error) = self.error.as_deref() {
                Some((error, false))
            } else if let Some((_, ok)) = self.banner {
                Some((
                    tr(if ok {
                        "已复制到剪切板"
                    } else {
                        "操作失败"
                    }),
                    ok,
                ))
            } else {
                None
            };
            if let Some((message, ok)) = tip {
                ui.container(
                    Style::row()
                        .absolute()
                        .left(0.)
                        .top(0.)
                        .size(size.0, size.1),
                )
                .children(|ui| {
                    ui.canvas(size.0, size.1)
                        .pointer_events_none()
                        .paint(|p| banner(p, area, message, ok));
                });
            }
        });
        response
    }
}

fn buttons(area: Rect) -> [(Button, Rect); 2] {
    let factor = (area.w / 96.).min(area.h / 54.).clamp(0., 1.);
    let side = 34. * factor;
    [(Button::Compare, 52.), (Button::Copy, 10.)].map(|(btn, right)| {
        (
            btn,
            Rect::new(area.w - right * factor - side, 10. * factor, side, side),
        )
    })
}

fn draw_button(p: &mut Painter<'_>, button: Button, hover: bool, active: bool, dark: bool) {
    let (w, h) = p.size();
    let rect = Rect::new(0., 0., w, h);
    let (idle, hot, fg) = if dark {
        (0x1e1e1f, 0x333333, 0xe0e0e5)
    } else {
        (0xffffff, 0xe5e5e5, 0x515151)
    };
    let color = Color::hex(fg);
    let bg = if hover {
        Color::hex(hot).alpha(0.60)
    } else {
        Color::hex(idle).alpha(0.45)
    };
    p.rounded(rect, 8., bg);
    let mut path = cpui::Path::new();
    path.rounded_rect(rect.inset(0.5, 0.5), 8.);
    p.stroke_path(&path, cpui::StrokeStyle::new(1.), color.alpha(0.15));
    let code = match button {
        Button::Compare => '\u{e677}',
        Button::Copy => '\u{e647}',
    };
    symbol(
        p,
        code,
        (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5),
        rect.w * 18. / 34.,
        if active { ACCENT } else { color },
    );
}

fn scan(p: &mut Painter<'_>, time: Duration) {
    let (w, h) = p.size();
    let pos = (time.as_secs_f32() / 0.3).fract();
    // ToolOcr::layoutScanLine uses a single fading trail, without a
    // bright extra scanline. A continuous gradient avoids visible banding.
    let trail = (h * 0.45).min(100.);
    let y = pos * (h + trail) - 2. * trail;
    p.fill_gradient(
        Rect::new(0., y, w, trail),
        0.,
        cpui::GradientShape::Linear(180.),
        &[
            cpui::ColorStop::new(ACCENT.alpha(0.), 0.),
            cpui::ColorStop::new(ACCENT.alpha(0.12), 1.),
        ],
    );
}

fn outline(p: &mut Painter<'_>, rect: Rect, alpha: f32) {
    let mut path = cpui::Path::new();
    path.rounded_rect(rect, 3.);
    p.rounded(rect, 3., ACCENT.alpha(26. / 255. * alpha));
    p.stroke_path(&path, cpui::StrokeStyle::new(1.), ACCENT.alpha(0.8 * alpha));
}

fn marquee(p: &mut Painter<'_>, rect: Rect) {
    if rect.w < 1. || rect.h < 1. {
        return;
    }
    let mut path = cpui::Path::new();
    path.rounded_rect(rect, 0.);
    p.stroke_path(
        &path,
        cpui::StrokeStyle::new(1.).dash(&[2., 2.], 0.),
        Color::hex(0x22c55e),
    );
}

pub(super) fn banner(p: &mut Painter<'_>, area: Rect, text: &str, success: bool) {
    let (w, h) = p.size();
    let font = Font::ui(12.);
    let width = (p.measure(font, text) + 16.).min(w);
    let x = (area.x + 8.).clamp(0., w - width);
    let y = (area.y + 8.).clamp(0., (h - 24.).max(0.));
    let bg = if success {
        Color::hex(0x333333)
    } else {
        Color::hex(0xe81123)
    };
    p.rounded(Rect::new(x, y, width, 24.), 4., bg.alpha(0.8));
    p.text(font, (x + 8., y + 6.), text, Color::hex(0xffffff));
}

// The capture window may span the desktop. Match the monitor containing
// most of the selection, accounting for AppKit points and X11 pixels.
#[cfg(unix)]
fn comparison_placement(ui: &Ui<'_>, area: Rect, size: Point) -> Option<Rect> {
    let (x, y) = ui.window_position()?;
    let scale = screen_scale(ui);
    #[cfg(target_os = "linux")]
    let (x, y) = {
        let (w, h) = ui.window_size();
        let parent =
            crate::platform::refresh::physical_frame(ui, crate::layout::Rect::new(x, y, w, h));
        (parent.x, parent.y)
    };
    let sel = Rect::new(
        x + area.x * scale,
        y + area.y * scale,
        area.w * scale,
        area.h * scale,
    );
    let work = comparison_work_area(sel, &crate::platform::screens().ok()?)?;
    let frame = compare_frame(sel, work, size, 8. * scale);
    #[cfg(target_os = "linux")]
    let frame = crate::platform::refresh::logical_frame(
        ui,
        crate::layout::Rect::new(frame.x, frame.y, frame.w, frame.h),
    );
    Some(Rect::new(frame.x, frame.y, frame.w, frame.h))
}

#[cfg(unix)]
fn comparison_work_area(area: Rect, screens: &[crate::platform::Screen]) -> Option<Rect> {
    let rect = |r: crate::layout::Rect| Rect::new(r.x, r.y, r.w, r.h);
    screens
        .iter()
        .filter_map(|s| {
            let hit = rect(s.bounds).intersect(area);
            (hit.w > 0. && hit.h > 0. && s.work.w > 0. && s.work.h > 0.)
                .then(|| (hit.w * hit.h, rect(s.work)))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, work)| work)
}

// CPUI monitor bounds and window origins use logical pixels. Preserve source
// resolution whenever it fits, even if the board is showing a scaled file.
fn compare_frame(area: Rect, work: Rect, (w, h): Point, gap: f32) -> Rect {
    let fit = ((work.w - 2. * gap).max(1.) / w)
        .min((work.h - 2. * gap).max(1.) / h)
        .min(1.);
    let (w, h) = ((w * fit).max(1.), (h * fit).max(1.));
    let centered = area.y + (area.h - h) * 0.5;
    let (x, y) = if area.x - gap - w >= work.x {
        (area.x - gap - w, centered)
    } else if area.right() + gap + w <= work.right() {
        (area.right() + gap, centered)
    } else {
        (area.x + (area.w - w) * 0.5, area.y - gap - h)
    };
    Rect::new(
        x.clamp(work.x, (work.right() - w).max(work.x)),
        y.clamp(work.y, (work.bottom() - h).max(work.y)),
        w,
        h,
    )
}

#[cfg(test)]
mod tests;
