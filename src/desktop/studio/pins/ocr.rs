//! WinPin keeps selection and hover controls above the image in an owned
//! transparent window. The owner handles hit testing so a drag can cross
//! from text to bare pixels without switching capture or keyboard focus.
use super::{Behavior, Frame, PinText, Pins, panel};
use super::{Duration, Instant, Key, Payload, Pin, Point, Shortcut, Ui, View, history, tr};
use crate::desktop::{
    capture,
    studio::reader::lines::{Caret, Document},
};
use anyhow::Result;
use cpui::{AppControl, Color, CursorIcon, Painter, Rect, Style, Window};
use std::sync::mpsc::{self, Receiver, TryRecvError};

const HINT: &str = "识别完成，文字可直接拖选复制，图片保持原样";

#[derive(Default)]
pub(super) struct Layer {
    queued: bool,
    on_pin: bool,
    copy_on_open: Option<String>,
    pending: Option<Receiver<Result<Document>>>,
    requested_model: Option<u8>,
    doc: Option<Document>,
    drag: Option<(Point, Option<Caret>)>,
    hint: Option<(Instant, String, bool)>,
    hidden_until: Option<Instant>,
    placement: Option<(Frame, bool)>,
    pointer: Option<Point>,
    unlock: Option<Instant>,
    tip: Option<Instant>,
}

pub(super) fn window(owner: Window) -> Window {
    Window::named(("xoop-pin-ocr", owner))
}

impl Pins {
    pub(super) fn sync_ocr(&mut self, app: &mut AppControl<'_>) {
        for (id, pin) in &self.open {
            let child = window(*id);
            let mounted = app.windows().contains(&child);
            let visible =
                !self.hidden && self.focus.is_none_or(|f| f == *id) && app.windows().contains(id);
            if let Some((frame, top)) = pin.view.text.placement.filter(|_| visible) {
                if !mounted {
                    app.open_window(
                        child,
                        panel("贴图", frame.size.0, frame.size.1)
                            .parent(*id)
                            .position(frame.origin.0, frame.origin.1)
                            .min_size(1., 1.)
                            .decorations(false)
                            .transparent(true)
                            .focused(false)
                            .click_through(true)
                            .always_on_top(top)
                            .resizable(false)
                            .skip_taskbar(true),
                    );
                }
            } else if mounted {
                app.close_window(child);
            }
        }
    }

    pub(super) fn ocr_ui(&mut self, ui: &mut Ui<'_>) -> bool {
        let Some((_, pin)) = self
            .open
            .iter_mut()
            .find(|(id, _)| window(*id) == ui.window())
        else {
            return false;
        };
        let Some((frame, top)) = pin.view.text.placement else {
            return true;
        };
        let moved = |(x, y): Point, (a, b): Point| (x - a).abs() >= 1. || (y - b).abs() >= 1.;
        if ui
            .window_position()
            .is_none_or(|pt| moved(pt, frame.origin))
        {
            ui.set_window_position(frame.origin.0, frame.origin.1);
        }
        if moved(ui.window_size(), frame.size) {
            ui.set_window_size(frame.size.0, frame.size.1);
        }
        if ui.local_mut(
            "ocr-top",
            || top,
            |value| std::mem::replace(value, top) != top,
        ) {
            ui.set_always_on_top(top);
        }
        if pin.view.unlock_started.is_some() {
            ui.request_repaint_after(Duration::from_millis(32));
        }
        let now = Instant::now();
        let pad = pin.view.shadow.map_or(0., |s| s.padding());
        let (w, h) = pin.size;
        ui.stack().fill().children(|ui| {
            if let Some(shadow) = pin.view.shadow {
                ui.container(Style::stack().fill().opacity(shadow.alpha))
                    .children(|ui| {
                        ui.canvas(frame.size.0, frame.size.1)
                            .pointer_events_none()
                            .paint(|p| {
                                let r = shadow.bounds;
                                crate::desktop::board::paint_drop_shadow(
                                    p,
                                    Rect::new(pad + r.x, pad + r.y, r.w, r.h),
                                    shadow.radius,
                                    shadow.scale,
                                    Color::hex(shadow.color),
                                );
                            });
                    });
            }
            if pin.view.text.ready() && pin.view.original.is_none() && !pin.ink.editing() {
                ui.container(Style::row().absolute().left(pad).top(pad).size(w, h))
                    .children(|ui| {
                        ui.canvas(w, h).pointer_events_none().paint(|p| {
                            pin.view.text.paint(p, now);
                            pin.view
                                .paint_chrome(p, pin.size, pin.view.text.pointer, now);
                        });
                    });
            }
        });
        true
    }
}

impl Pin {
    pub(super) fn position_ocr(&mut self, ui: &mut Ui<'_>) {
        let visible = self.view.text.ready() && self.view.original.is_none() && !self.ink.editing();
        // Share the click-through overlay with the shadow so its transparent
        // margin never extends the interactive bounds or offsets OCR hits.
        let placement = (visible || self.view.shadow.is_some()).then(|| {
            let mut frame = self.frame();
            if let Some(shadow) = self.view.shadow {
                let pad = shadow.padding();
                frame.origin = (frame.origin.0 - pad, frame.origin.1 - pad);
                frame.size = (frame.size.0 + 2. * pad, frame.size.1 + 2. * pad);
            }
            (frame, self.view.top)
        });
        if self.view.text.placement != placement {
            self.view.text.placement = placement;
            ui.waker().wake();
        }
    }

    pub(super) fn toggle_ocr(&mut self, ui: &mut Ui<'_>) {
        self.start_ocr(ui, false);
    }

    fn start_ocr(&mut self, ui: &mut Ui<'_>, automatic: bool) {
        let Payload::Image(b) = &self.payload else {
            return;
        };
        if self.view.text.active() {
            self.view.text = Layer::default();
            return;
        }
        if self.motion.playing().is_some() || self.view.original.is_some() || self.ink.editing() {
            return;
        }
        // The text geometry describes the full bitmap, never a cropped view.
        self.view.crop = None;
        let source = self.ink.content_bitmap(b);
        let (send, receive) = mpsc::channel();
        let wake = ui.waker();
        let task = std::thread::Builder::new()
            .name("Xoop pin OCR".into())
            .spawn(move || {
                let (w, h) = source.size();
                let image = image::RgbaImage::from_raw(w, h, source.rgba().to_vec())
                    .expect("validated CPUI bitmap");
                let result = capture::mapped_ocr(&image, automatic)
                    .map(|layout| Document::from_regions(&image, layout));
                if send.send(result).is_ok() {
                    wake.wake();
                }
            });
        self.view.text = Layer::default();
        if task.is_ok() {
            self.view.text.on_pin = automatic;
            self.view.text.pending = Some(receive);
            self.view.text.requested_model = (!automatic)
                .then(capture::ocr_preference)
                .filter(|&p| p != 1 || cfg!(target_os = "linux"));
        } else {
            self.view.text.status(ui, "操作失败");
        }
    }

    pub(super) fn poll_ocr(&mut self, ui: &mut Ui<'_>) {
        if let Some(text) = self.view.text.copy_on_open.take()
            && self.view.behavior.copy_ocr
            && history::copy_text(ui, &text).is_err()
        {
            self.view.text.status(ui, "操作失败");
        }
        // PNG and WebP files may be animated. Wait for the decoder before
        // treating a still poster as the source for an automatic request.
        if self.view.text.queued && !self.motion.loading() {
            self.view.text.queued = false;
            self.start_ocr(ui, true);
        }
        let layer = &mut self.view.text;
        if let Some(rx) = &layer.pending {
            let result = match rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    if layer.requested_model.is_some() {
                        ui.request_repaint_after(Duration::from_millis(100));
                    }
                    return;
                }
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("操作失败")),
                Ok(result) => result,
            };
            layer.pending = None;
            match result {
                Ok(doc) => {
                    let text = doc.all_text();
                    if text.trim().is_empty() {
                        layer.status(ui, "未识别到文字");
                    } else {
                        let copied = layer
                            .should_copy(self.view.behavior)
                            .then(|| history::copy_text(ui, &text).is_ok());
                        if !layer.on_pin || self.view.behavior.auto_ocr {
                            layer.doc = Some(doc);
                        }
                        if copied == Some(false) {
                            layer.status(ui, "操作失败");
                        } else if layer.doc.is_some() {
                            layer.status(ui, HINT);
                        }
                    }
                }
                Err(error) => layer.status(ui, &error.to_string()),
            }
        }
        if let Some(until) = layer.hidden_until {
            if let Some(wait) = until.checked_duration_since(Instant::now()) {
                ui.request_repaint_after(wait);
            } else {
                layer.hidden_until = None;
            }
        }
        if let Some((end, _, _)) = layer.hint.as_ref() {
            if let Some(wait) = end.checked_duration_since(Instant::now()) {
                ui.request_repaint_after(wait);
            } else {
                layer.hint = None;
                ui.waker().wake();
            }
        }
    }
}

impl View {
    pub(super) fn ocr_input(&mut self, ui: &mut Ui<'_>, size: Point) -> bool {
        let pos = ui.pointer();
        let control = pos.is_some_and(|p| self.hit(size, p).is_some());
        let layer = &mut self.text;
        let Some(doc) = layer.doc.as_mut() else {
            return false;
        };
        if ui.key_pressed(Key::Enter) {
            return true;
        }
        if ui.key_pressed(Key::SelectAll) || ui.shortcut_pressed(Shortcut::command('a')) {
            layer.drag = None;
            doc.marquee = None;
            doc.select_all();
            ui.waker().wake();
            return true;
        }
        if ui.key_pressed(Key::Copy) || ui.shortcut_pressed(Shortcut::command('c')) {
            if pos.is_some_and(|(x, y)| (0.0..size.0).contains(&x) && (0.0..size.1).contains(&y)) {
                let text = doc.output();
                if !text.is_empty() {
                    let ok = history::copy_text(ui, &text).is_ok();
                    layer.status(ui, if ok { "已复制" } else { "操作失败" });
                }
            }
            return true;
        }
        if layer.hidden_until.is_some() {
            return false;
        }
        let input = ui.input();
        if input.pressed || input.released || input.cancel {
            ui.waker().wake();
        }
        if input.cancel || self.drag.is_some() {
            doc.marquee = None;
            layer.drag = None;
            return false;
        }
        if input.pressed
            && !control
            && let Some(p) = pos
        {
            if !input.command && !doc.near_text(p) {
                doc.select_box(p, p);
                return false;
            }
            layer.drag = Some((p, doc.hit(p, false)));
        }
        let Some((from, anchor)) = layer.drag else {
            if !control
                && pos.is_some_and(|p| doc.hit(p, false).is_some())
                && input.scroll == 0.
                && self.wheel.delta.is_none()
                && input.pinch.is_none()
            {
                ui.set_cursor(CursorIcon::Text);
                return true;
            }
            return false;
        };
        if let Some(p) = pos {
            if let Some(start) = anchor {
                if let Some(end) = doc.hit(p, true) {
                    doc.select(start, end);
                }
            } else {
                doc.select_box_scaled(from, p, ui.scale_factor());
            }
        }
        if !input.down || input.released {
            layer.drag = None;
            doc.marquee = None;
        }
        if anchor.is_some() {
            ui.set_cursor(CursorIcon::Text);
        }
        true
    }
}

impl Layer {
    fn should_copy(&self, behavior: Behavior) -> bool {
        if self.on_pin {
            behavior.copy_ocr
        } else {
            behavior.ocr_auto_copy
        }
    }

    pub(super) fn reconfigure(&mut self, behavior: Behavior) {
        // Turning off automatic recognition must not dismiss a manually
        // opened OCR layer, or let a late pin job overwrite the clipboard.
        if !self.on_pin {
            return;
        }
        if !behavior.copy_ocr {
            self.copy_on_open = None;
        }
        if !behavior.auto_ocr {
            if !behavior.copy_ocr {
                *self = Self::default();
            } else {
                self.doc = None;
                self.drag = None;
                self.placement = None;
                self.hint = None;
            }
        }
    }

    pub(super) fn on_open(behavior: Behavior, cached: Option<PinText>) -> Self {
        // Copying on pin does not require the selectable text overlay. A
        // cached result (including a translation) is consumed only once.
        if !behavior.auto_ocr && !behavior.copy_ocr {
            return Self::default();
        }
        let mut layer = Self {
            on_pin: true,
            ..Self::default()
        };
        match cached {
            Some(PinText::Pending(rx)) => layer.pending = Some(rx),
            Some(PinText::Ready { document, text }) => {
                layer.copy_on_open = behavior.copy_ocr.then_some(text);
                layer.doc = behavior.auto_ocr.then_some(document);
            }
            None => layer.queued = true,
        }
        layer
    }

    pub(super) fn ready(&self) -> bool {
        self.doc.is_some() && self.hidden_until.is_none()
    }
    pub(super) fn track(
        &mut self,
        ui: &Ui<'_>,
        pointer: Option<Point>,
        unlock: Option<Instant>,
        tip: Option<Instant>,
    ) {
        if self.placement.is_some()
            && (self.pointer != pointer || self.unlock != unlock || self.tip != tip)
        {
            ui.waker().wake();
        }
        self.pointer = pointer;
        self.unlock = unlock;
        self.tip = tip;
    }

    pub fn active(&self) -> bool {
        self.doc.is_some() || self.pending.is_some()
    }

    // WinPin::deferOcrRelayout keeps the recognized document and selection
    // but waits until resizing settles before recomputing text geometry.
    pub fn defer_resize(&mut self, ui: &mut Ui<'_>) {
        if let Some(doc) = &mut self.doc {
            self.drag = None;
            doc.marquee = None;
            let delay = Duration::from_millis(200);
            self.hidden_until = Some(Instant::now() + delay);
            ui.request_repaint_after(delay);
        }
    }

    fn status(&mut self, ui: &mut Ui<'_>, text: &str) {
        let duration = Duration::from_millis(if text == "已复制" { 1500 } else { 2600 });
        let success = text == HINT || text == "已复制";
        self.hint = Some((Instant::now() + duration, tr(text).to_owned(), success));
        ui.waker().wake();
        ui.request_repaint_after(duration);
    }

    pub fn paint(&mut self, p: &mut Painter<'_>, now: Instant) {
        if self.hidden_until.is_some_and(|until| now < until) {
            return;
        }
        if let Some(doc) = self.doc.as_mut() {
            doc.draw_pin_selection(p);
        }
        if self.pending.is_some()
            && let Some(message) = self.requested_model.and_then(capture::downloading_ocr)
        {
            let (w, h) = p.size();
            super::super::reader::banner(p, Rect::new(0., 0., w, h), tr(message), true);
            return;
        }
        let Some((until, text, ok)) = &self.hint else {
            return;
        };
        let (w, h) = p.size();
        if *until > now && w >= 32. && h >= 24. {
            super::super::reader::banner(p, Rect::new(0., 0., w, h), text, *ok);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copying_pin_text_does_not_require_a_selectable_overlay_or_repeat_cached_ocr() {
        for auto_ocr in [false, true] {
            for copy_ocr in [false, true] {
                let behavior = Behavior {
                    auto_ocr,
                    copy_ocr,
                    ..Default::default()
                };
                let fresh = Layer::on_open(behavior, None);
                assert_eq!(fresh.queued, auto_ocr || copy_ocr);
                if fresh.queued {
                    assert_eq!(fresh.should_copy(behavior), copy_ocr);
                }
                let image = image::RgbaImage::new(32, 32);
                let mut cached = Layer::on_open(
                    behavior,
                    Some(PinText::Ready {
                        document: Document::from_ocr(&image, ("original".into(), vec![])),
                        text: "translation".into(),
                    }),
                );
                assert!(!cached.queued && cached.pending.is_none());
                assert_eq!(cached.ready(), auto_ocr);
                assert_eq!(
                    cached.copy_on_open.take().as_deref(),
                    copy_ocr.then_some("translation")
                );
                assert!(cached.copy_on_open.is_none());
            }
        }
    }

    #[test]
    fn manual_ocr_uses_recognition_preferences_and_retains_its_layer() {
        for copy_ocr in [true, false] {
            let behavior = Behavior {
                copy_ocr,
                ocr_auto_copy: !copy_ocr,
                ..Default::default()
            };
            let mut layer = Layer {
                doc: Some(Document::default()),
                ..Default::default()
            };
            layer.reconfigure(behavior);
            assert!(layer.ready());
            assert_eq!(layer.should_copy(behavior), !copy_ocr);
        }
    }

    #[test]
    fn disabling_pin_ocr_disconnects_its_reply_only_when_copy_is_also_off() {
        let (send, receive) = mpsc::channel();
        let mut behavior = Behavior {
            auto_ocr: true,
            copy_ocr: true,
            ..Default::default()
        };
        let mut layer = Layer::on_open(behavior, Some(PinText::Pending(receive)));
        behavior.auto_ocr = false;
        layer.reconfigure(behavior);
        assert!(layer.active() && layer.should_copy(behavior));
        behavior.copy_ocr = false;
        layer.reconfigure(behavior);
        assert!(!layer.active());
        assert!(send.send(Ok(Document::default())).is_err());
    }

    #[test]
    fn overlay_is_owned_per_pin_and_resize_preserves_the_document() {
        let a = Window::named(("xoop-pin", 1_u64));
        let b = Window::named(("xoop-pin", 2_u64));
        assert_ne!(window(a), window(b));
        assert_ne!(window(a), super::super::tools::window(a));
        let mut layer = Layer::default();
        let image = image::RgbaImage::new(32, 32);
        layer.doc = Some(Document::from_ocr(&image, ("copy".into(), vec![])));
        assert!(layer.ready());
        layer.hidden_until = Some(Instant::now() + Duration::from_millis(200));
        assert!(!layer.ready() && layer.active());
        layer.hidden_until = None;
        assert_eq!(layer.doc.unwrap().all_text(), "copy");
    }
}
