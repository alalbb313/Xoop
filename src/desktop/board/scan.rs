//! Automatic badges and manual QR recognition stay on the frozen capture.
//! A scan never writes to the clipboard or opens a link without a user action.
use super::*;
use crate::desktop::qr::{self, Code};
use std::sync::mpsc::{self, Receiver, TryRecvError};
mod card;
mod linear;
mod popup;
use card::Card;
pub(in crate::desktop) use popup::id as qr_window;

struct Request {
    region: Region,
    manual: bool,
    copy_when_ready: bool,
    results: Receiver<Vec<Code>>,
}

#[derive(Default)]
pub(super) struct Scan {
    wanted: Option<Region>,
    first_scan_done: bool,
    finish: bool,
    deadline: Option<Instant>,
    pending: Option<Request>,
    codes: Vec<Code>,
    card: Option<Card>,
    popup: Option<popup::Popup>,
    inline: bool,
    swallowed: bool,
}

fn area(code: &Code) -> f32 {
    code.bounds[2] * code.bounds[3]
}

impl Scan {
    fn dismiss(&mut self) {
        self.card = None;
        self.popup = None;
        self.inline = false;
        self.finish = false;
    }

    fn open(&mut self, region: Region, mut code: Option<Code>, index: Option<usize>) {
        self.dismiss();
        let anchor = code.as_ref().map_or_else(
            || {
                let x = region.x as f32 + region.w as f32 * 0.5;
                let y = region.y as f32 + region.h as f32 * 0.5;
                Rect::new(x - 1., y - 1., 2., 2.)
            },
            |c| {
                let [x, y, w, h] = c.bounds;
                Rect::new(x, y, w, h)
            },
        );
        let text = code.take().map(|c| c.text).unwrap_or_default();
        self.card = Some(Card::new(region, anchor, text, index));
    }

    fn result(&mut self, region: Region, manual: bool, mut codes: Vec<Code>) {
        if manual {
            let best = codes
                .into_iter()
                .rev()
                .max_by(|a, b| area(a).total_cmp(&area(b)));
            self.open(region, best, None);
        } else {
            // Preserve raster order. Some posters repeat the same code in every tile.
            let mut seen = std::collections::HashSet::new();
            codes.retain(|c| seen.insert(c.text.clone()));
            self.codes = codes;
        }
    }

    fn launch(
        &mut self,
        ui: &mut Ui<'_>,
        region: Region,
        manual: bool,
        decode: impl FnOnce() -> Vec<Code> + Send + 'static,
    ) {
        self.deadline = None;
        let (tx, rx) = mpsc::channel();
        let wake = ui.waker();
        if std::thread::Builder::new()
            .name("Xoop QR scan".into())
            .spawn(move || {
                if tx.send(decode()).is_ok() {
                    wake.wake();
                }
            })
            .is_ok()
        {
            self.pending = Some(Request {
                region,
                manual,
                copy_when_ready: false,
                results: rx,
            });
            ui.request_repaint_after(Duration::from_millis(25));
        } else if manual {
            self.open(region, None, None);
        }
    }

    pub(super) fn manual(&mut self, ui: &mut Ui<'_>, r: Region, pixels: RgbaImage) {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.manual && p.region == r)
        {
            return;
        }
        self.dismiss();
        self.launch(ui, r, true, move || {
            let (w, h) = pixels.dimensions();
            let mut codes = linear::detect(pixels.as_raw(), w, [0, 0, w, h], true);
            for c in &mut codes {
                c.center.0 += r.x as f32;
                c.center.1 += r.y as f32;
                c.bounds[0] += r.x as f32;
                c.bounds[1] += r.y as f32;
            }
            codes
        });
    }

    pub(super) fn poll(
        &mut self,
        ui: &mut Ui<'_>,
        source: &Bitmap,
        selected: Option<Region>,
        auto: bool,
    ) {
        let region = selected.filter(|_| auto);
        if selected.is_none() {
            self.first_scan_done = false;
        }
        if self
            .card
            .as_ref()
            .is_some_and(|c| Some(c.region) != selected || c.index.is_some() && !auto)
        {
            self.dismiss();
            ui.waker().wake();
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|p| Some(p.region) != selected || !auto && !p.manual)
        {
            self.pending = None;
        }
        if self.wanted != region {
            self.wanted = region;
            self.codes.clear();
            self.deadline = region.filter(|r| r.w >= 8 && r.h >= 8).map(|_| {
                Instant::now()
                    + if !self.first_scan_done {
                        Duration::ZERO
                    } else {
                        Duration::from_millis(140)
                    }
            });
        }
        if let Some(req) = &self.pending {
            match req.results.try_recv() {
                Err(TryRecvError::Empty) => {
                    ui.request_repaint_after(Duration::from_millis(25));
                    return;
                }
                result => {
                    let (r, manual, finish) = (req.region, req.manual, req.copy_when_ready);
                    self.pending = None;
                    if selected == Some(r) && (manual || self.wanted == Some(r)) {
                        self.result(r, manual, result.unwrap_or_default());
                        self.finish = finish;
                        self.deadline = None;
                    }
                }
            }
        }
        let (Some(r), Some(deadline)) = (region, self.deadline) else {
            return;
        };
        let delay = deadline.saturating_duration_since(Instant::now());
        if !delay.is_zero() {
            ui.request_repaint_after(delay);
            return;
        }
        self.first_scan_done = true;
        let pixels = source.clone();
        self.launch(ui, r, false, move || {
            linear::detect(pixels.rgba(), pixels.size().0, [r.x, r.y, r.w, r.h], false)
        });
    }

    fn badge(dock: &dock::Dock, view: View, code: &Code, size: Point) -> Rect {
        let (x, y) = view.screen(code.center);
        let screen = dock.screen(size, false, Rect::new(x, y, 1., 1.));
        let s = screen.scale;
        let work = screen.bounds.inset(2. * s, 2. * s);
        dock::Screen { work, ..screen }.fit((x - 18. * s, y - 18. * s), 36. * s, 36. * s)
    }

    pub(super) fn busy(&self) -> bool {
        self.card.is_some() || self.pending.as_ref().is_some_and(|p| p.manual)
    }

    pub(super) fn visible(&self) -> bool {
        !self.codes.is_empty()
    }

    pub(super) fn draw(
        &self,
        p: &mut Painter<'_>,
        dock: &dock::Dock,
        view: View,
        pointer: Option<Point>,
    ) {
        for (i, code) in self.codes.iter().enumerate() {
            let r = Self::badge(dock, view, code, p.size());
            let s = r.w / 36.;
            let hover = self.card.as_ref().is_some_and(|c| c.index == Some(i))
                || pointer.is_some_and(|pt| inside(r.inset(-2. * s, -2. * s), pt));
            let radius = r.w * 0.28;
            p.rounded(
                Rect::new(r.x, r.y + 2. * s, r.w, r.h),
                radius,
                Color::hex(0).alpha(0.35),
            );
            p.rounded(r, radius, WHITE);
            p.rounded(
                r.inset(2. * s, 2. * s),
                radius - 2. * s,
                Color::hex(if hover { 0x36c95a } else { 0x2fb24f }),
            );
            toolbar::icon(
                p,
                Tool::Qr,
                (r.x + r.w * 0.5, r.y + r.h * 0.5),
                21. * s,
                WHITE,
            );
        }
    }

    fn geometry(&self, dock: &dock::Dock, view: View, size: Point) -> Option<card::Geometry> {
        let card = self.card.as_ref()?;
        let anchor = if let Some(i) = card.index {
            Self::badge(dock, view, self.codes.get(i)?, size)
        } else {
            let r = card.anchor;
            let (x, y) = view.screen((r.x, r.y));
            Rect::new(x, y, r.w * view.scale.0, r.h * view.scale.1)
        };
        Some(card::Geometry::new(
            dock.screen(size, false, anchor),
            anchor,
        ))
    }

    pub(super) fn paint_card(
        &mut self,
        ui: &mut Ui<'_>,
        dock: &dock::Dock,
        view: View,
        pointer: Option<Point>,
        appearance: &crate::desktop::ToolbarStyle,
    ) {
        if let Some(geo) = self.geometry(dock, view, ui.window_size())
            && !self.detach_card(ui, geo)
            && let Some(card) = self.card.as_mut()
        {
            card.paint(ui, geo, pointer, appearance);
        }
    }
}

impl Board {
    #[cfg(windows)]
    pub(in crate::desktop) fn reader_badges(&self, size: Point) -> Vec<Rect> {
        if !self.scan.visible() {
            return vec![];
        }
        let bar = Toolbar::new(self, size);
        let view = View::new(size, self.full(), self.file, bar.panel.h);
        self.scan
            .codes
            .iter()
            .map(|code| Scan::badge(&self.dock, view, code, size))
            .collect()
    }
    fn qr_badge(&self, size: Point, view: View, pt: Point) -> Option<usize> {
        self.scan.codes.iter().position(|code| {
            let r = Scan::badge(&self.dock, view, code, size);
            let pad = r.w / 18.;
            inside(r.inset(-pad, -pad), pt)
        })
    }

    pub(in crate::desktop) fn over_qr_badge(&self, size: Point, pt: Point) -> bool {
        if !self.scan.visible() {
            return false;
        }
        let bar = Toolbar::new(self, size);
        let view = View::new(size, self.full(), self.file, bar.panel.h);
        !bar.contains(pt) && self.qr_badge(size, view, pt).is_some()
    }

    // The outer Option consumes the current pointer/key frame. An inner
    // Output is present only after an explicit "copy and finish" or link click.
    pub(super) fn qr_input(
        &mut self,
        ui: &mut Ui<'_>,
        view: View,
        bar: &Toolbar,
        pointer: Option<Point>,
    ) -> Option<Option<Output>> {
        let input = ui.input();
        let size = ui.window_size();
        if self.scan.swallowed {
            self.scan.swallowed = false;
            if input.down || input.released {
                self.scan.swallowed = input.down && !input.released;
                return Some(None);
            }
        }
        let geo = self.scan.geometry(&self.dock, view, size);
        let badge = pointer
            .filter(|&pt| !bar.contains(pt) && geo.is_none_or(|g| !inside(g.body, pt)))
            .and_then(|pt| self.qr_badge(size, view, pt));
        if (input.secondary || input.keys.contains(&Key::Escape))
            && (self.scan.card.is_some() || self.scan.pending.as_ref().is_some_and(|p| p.manual))
        {
            self.scan.dismiss();
            self.scan.pending = None;
            ui.waker().wake();
            return Some(None);
        }
        if self.scan.finish {
            self.scan.finish = false;
            return Some(self.apply_qr_action(ui, card::Action::Copy));
        }
        if let Some(i) = badge {
            if input.pressed
                && let Some(r) = self.selected
            {
                if self.scan.card.as_ref().is_some_and(|c| c.index == Some(i)) {
                    self.scan.dismiss();
                } else {
                    self.scan.open(r, Some(self.scan.codes[i].clone()), Some(i));
                }
                self.scan.pending = None;
                self.scan.swallowed = !input.released;
                self.last_click = None;
                ui.waker().wake();
                self.ocr_menu = false;
                self.tool_picker = None;
            }
            if input.pressed
                || (input.keys.is_empty()
                    && input.text.is_empty()
                    && input.shortcuts.is_empty()
                    && !input.secondary)
            {
                ui.set_cursor(CursorIcon::Pointer);
                return Some(None);
            }
        }
        // A toolbar action and keyboard shortcuts still act on the capture.
        // Consume an outside click through mouse-up so it cannot start a drag.
        let tool = pointer.and_then(|pt| bar.hit(pt));
        let copy = input
            .keys
            .iter()
            .any(|k| matches!(k, Key::Enter | Key::Copy))
            || input.shortcuts.contains(&cpui::Shortcut::command('c'));
        let on_bar = input.pressed && pointer.is_some_and(|pt| bar.contains(pt));
        let select_all = input.keys.contains(&Key::SelectAll)
            || input.shortcuts.contains(&cpui::Shortcut::command('a'));
        let shortcut =
            (!input.keys.is_empty() || !input.shortcuts.is_empty() || !input.text.is_empty())
                && !copy
                && !select_all;
        if let Some(req) = self.scan.pending.as_mut().filter(|p| p.manual) {
            // A fast Ctrl+C after Q must wait for the text. Falling through
            // here would send the screenshot to the clipboard instead.
            if copy || on_bar && tool == Some(Tool::Copy) {
                req.copy_when_ready = true;
                return Some(None);
            }
            if input.pressed || shortcut {
                self.scan.pending = None;
            }
        }
        let g = geo?;
        if on_bar && tool != Some(Tool::Copy) || shortcut && self.scan.popup.is_some() {
            self.scan.dismiss();
            ui.waker().wake();
            return None;
        }
        let action = if on_bar {
            card::Action::Copy
        } else if self.scan.popup.is_some() && input.pressed {
            card::Action::Dismiss
        } else if self.scan.popup.is_some() {
            // The host can receive a focus-loss or pointer-cancel event
            // during a drag on the child. Never cancel the child's selection.
            if !copy && !select_all {
                return Some(None);
            }
            if select_all {
                ui.waker().wake();
            }
            self.scan.card.as_mut()?.input(ui, g, None, None)
        } else {
            self.scan.card.as_mut()?.input(ui, g, pointer, tool)
        };
        if action == card::Action::Dismiss {
            self.last_click = None;
            self.scan.swallowed = ui.input().pressed && !ui.input().released;
        }
        Some(self.apply_qr_action(ui, action))
    }

    fn apply_qr_action(&mut self, ui: &mut Ui<'_>, action: card::Action) -> Option<Output> {
        let card = self.scan.card.as_ref()?;
        match action {
            card::Action::Dismiss => {
                self.scan.dismiss();
                ui.waker().wake();
            }
            card::Action::Copy | card::Action::Open | card::Action::Selection => {
                let text = if action == card::Action::Selection {
                    card.selection()
                } else {
                    &card.text
                };
                let result = if text.is_empty() {
                    Ok(())
                } else {
                    super::super::history::copy_text(ui, text)
                };
                if let Err(e) = result {
                    self.copy_error = Some(format!("{} · {}", tr("操作失败"), tr(&e.to_string())));
                    ui.waker().wake();
                } else if action != card::Action::Selection {
                    let url = if action == card::Action::Open {
                        card.link().cloned()
                    } else {
                        None
                    };
                    self.scan.dismiss();
                    return Some(Output::QrComplete(url));
                }
            }
            card::Action::None => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn code(text: &str, x: f32, w: f32) -> Code {
        Code {
            text: text.into(),
            center: (x + w * 0.5, 50.),
            bounds: [x, 10., w, 80.],
        }
    }

    #[test]
    fn automatic_discovery_deduplicates_but_manual_uses_largest_symbol() {
        let mut scan = Scan::default();
        let region = Region {
            x: 60,
            y: 10,
            w: 400,
            h: 250,
        };
        let found = vec![
            code("repeat", 70., 75.),
            code("large", 150., 110.),
            code("repeat", 290., 60.),
        ];
        scan.result(region, false, found.clone());
        assert_eq!(scan.codes.len(), 2);
        assert!(scan.card.is_none());
        scan.result(region, true, found);
        let card = scan.card.as_ref().unwrap();
        assert_eq!(card.text, "large");
        assert_eq!(card.anchor.x, 150.);
        assert_eq!(card.anchor.w, 110.);
        assert!(card.index.is_none());
        scan.result(
            region,
            true,
            vec![code("first", 70., 75.), code("second", 175., 75.)],
        );
        assert_eq!(scan.card.as_ref().unwrap().text, "first");
    }

    #[test]
    fn empty_manual_scan_anchors_a_notice_at_selection_center() {
        let mut scan = Scan::default();
        let region = Region {
            x: 100,
            y: 140,
            w: 520,
            h: 240,
        };
        scan.result(region, true, vec![]);
        let card = scan.card.as_ref().unwrap();
        assert!(card.text.is_empty());
        assert_eq!((card.anchor.x + 1., card.anchor.y + 1.), (360., 260.));
    }
}
