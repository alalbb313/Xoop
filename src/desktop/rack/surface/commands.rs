use super::*;
use cpui::{FileDialog, FileDialogOutcome};
use frame::{Frame, Place};
use history::DragOut;
#[cfg(windows)]
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::GetDoubleClickTime,
    Shell::{FO_DELETE, FOF_ALLOWUNDO, SHFILEOPSTRUCTW, SHFileOperationW, ShellExecuteW},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Body,
    Link,
    Chip(usize, bool),
    Close,
    Clip,
    Lock,
    Note,
    Envelope,
    Basket,
    Rope,
}
pub(super) struct Press {
    pub id: i32,
    part: Part,
    start: (f32, f32),
    left: f32,
    pub drag: Option<f32>,
}
#[derive(Clone, Copy)]
pub(super) struct Menu {
    id: i32,
    pos: (f32, f32),
    batch: bool,
}
pub(super) struct Editor {
    id: i32,
    pub rect: Rect,
    text: String,
    accent: u32,
    note_color: i32,
    text_like: bool,
    paper: bool,
    dirty_accent: bool,
    focused: bool,
}
struct Pin {
    id: i32,
    at: Instant,
    anchor: (i32, i32),
    content: Option<Content>,
}
#[derive(Default)]
pub(super) struct Pending {
    copy: Option<(i32, Instant)>,
    pin: Option<Pin>,
    awaiting: Option<(i32, Instant)>,
    copying: Option<i32>,
    pub(super) dragging: Option<i32>,
    save: Option<Card>,
}
impl Pending {
    pub fn busy(&self) -> bool {
        self.pin.is_some()
            || self.save.is_some()
            || self.copy.is_some()
            || self.awaiting.is_some()
            || self.copying.is_some()
            || self.dragging.is_some()
    }
    pub fn falling(&self) -> bool {
        self.pin.as_ref().is_some_and(|p| p.content.is_some())
    }
    pub fn fall(&self, id: i32, now: Instant) -> f32 {
        if let Some(p) = &self.pin
            && p.id == id
            && p.content.is_some()
        {
            return fall_progress(now.saturating_duration_since(p.at));
        }
        if self.awaiting.is_some_and(|(key, _)| id == key) {
            return 1.;
        }
        0.
    }
}

#[cfg(windows)]
fn shell(path: &str) -> Result<()> {
    ensure!(!path.is_empty() && !path.contains('\0'));
    let raw: Vec<_> = path.encode_utf16().chain([0]).collect();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::w!("open"),
            raw.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    ensure!(result as usize > 32);
    Ok(())
}

#[cfg(windows)]
fn recycle(owner: HWND, path: &str) -> Result<bool> {
    // Ask Explorer to perform the operation with undo and its standard
    // confirmation. Never substitute a filesystem delete on failure.
    ensure!(
        Path::new(path).is_absolute()
            && Path::new(path).is_file()
            && !path.contains(['*', '?', '\0'])
    );
    let from: Vec<_> = path.encode_utf16().chain([0, 0]).collect();
    let mut op = SHFILEOPSTRUCTW {
        hwnd: owner,
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        fFlags: FOF_ALLOWUNDO as u16,
        ..Default::default()
    };
    let result = unsafe { SHFileOperationW(&mut op) };
    if op.fAnyOperationsAborted != 0 {
        return Ok(false);
    }
    ensure!(result == 0);
    Ok(true)
}

#[cfg(unix)]
fn shell(path: &str) -> Result<()> {
    ensure!(
        Path::new(path).is_absolute()
            || url::Url::parse(path)
                .is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "mailto"))
    );
    let mut child = crate::desktop::command(if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    })
    .arg(path)
    .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
#[cfg(unix)]
fn recycle(_: usize, path: &str) -> Result<bool> {
    ensure!(Path::new(path).is_absolute() && Path::new(path).is_file() && !path.contains('\0'));
    #[cfg(target_os = "linux")]
    let status = crate::desktop::command("gio")
        .args(["trash", "--", path])
        .status()?;
    #[cfg(target_os = "macos")]
    let status = crate::desktop::command("osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            r#"tell application "Finder" to delete ((POSIX file (item 1 of argv)) as alias)"#,
            "-e",
            "end run",
            path,
        ])
        .status()?;
    ensure!(status.success());
    Ok(true)
}
fn save(card: &Card, path: &Path) -> Result<()> {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(path.parent().context("rack save")?)?;
    if card.text_like() {
        file.write_all(card.note.as_bytes())?
    } else {
        let mut source = std::fs::File::open(&card.path)?;
        std::io::copy(&mut source, &mut file)?;
    }
    file.flush()?;
    file.persist(path)?;
    Ok(())
}

fn body_hit(c: &Card, p: Place, at: (f32, f32), s: f32, offset: usize) -> Part {
    let x = (at.0 - p.rect.x) / s;
    let y = (at.1 - p.rect.y) / s;
    if c.is_link() && y > 33. {
        return Part::Link;
    }
    if !c.palette.is_empty() && (39.0..147.).contains(&y) {
        let index = ((y - 39.) / 36.) as usize + offset;
        let second = (y - 39.) % 36. >= 15.;
        let first_rgb = c.note.trim_ascii_start().starts_with(['r', 'R']);
        if index < c.palette.len() {
            return Part::Chip(index, x >= 44. && (second != first_rgb));
        }
    }
    Part::Body
}

impl Shelf {
    fn hit(&self, f: &Frame, at: (f32, f32)) -> Option<(i32, Part)> {
        let inside = |r: Rect| r.contains(at.0, at.1);
        let s = f.line.s;
        for &p in f.places.iter().rev() {
            if p.detached {
                continue;
            }
            let pt = p.unrotate(at);
            let c = self.deck.get(p.id)?;
            let hot = self.hover.is_some_and(|(id, _)| id == p.id);
            let part = if hot && inside(p.close(s)) {
                Part::Close
            } else if (hot || c.locked) && inside(p.lock(s)) {
                Part::Lock
            } else if inside(p.clip(s)) {
                Part::Clip
            } else if !c.text_like() && !c.note.is_empty() && p.note().contains(pt.0, pt.1) {
                Part::Note
            } else if p.rect.contains(pt.0, pt.1) {
                body_hit(
                    c,
                    p,
                    pt,
                    s,
                    self.color_scroll.get(&p.id).copied().unwrap_or_default(),
                )
            } else {
                continue;
            };
            return Some((p.id, part));
        }
        let accessory = |r: Rect| {
            inside(r)
                || inside(Rect::new(
                    r.center().0 - 14. * s,
                    f.badge_top(),
                    28. * s,
                    Frame::BADGE_HEIGHT * s,
                ))
        };
        if f.envelope.is_some_and(accessory) {
            return Some((0, Part::Envelope));
        }
        if f.basket.is_some_and(accessory) {
            return Some((0, Part::Basket));
        }
        if at.0 >= 18. && at.0 <= f.line.width - 18. && (at.1 - f.rope(at.0)).abs() <= 7. {
            return Some((0, Part::Rope));
        }
        None
    }

    fn feedback(&mut self, id: i32, text: &'static str) {
        self.message = Some((id, text, Instant::now() + Duration::from_millis(900)));
    }
    fn copy_card(&mut self, ui: &Ui<'_>, id: i32, part: Part) -> Result<()> {
        let card = self.deck.get(id).context("rack card")?;
        if card.card_type == 0 {
            ensure!(self.pending.pin.is_none() && self.pending.copying.is_none());
            self.images.pin(card)?;
            self.pending.copying = Some(id);
            return Ok(());
        }
        let data = if let Part::Chip(index, rgb) = part {
            let c = card.palette.get(index).context("rack palette")?;
            Content::Text(if rgb { c.rgb() } else { c.hex() })
        } else {
            card.copy()
        };
        history::copy_content(window_hwnd(ui).context("rack window")? as usize, &data)?;
        self.feedback(id, "复制成功");
        Ok(())
    }
    fn remove(&mut self, id: i32) -> Result<()> {
        self.deck.edit(|cards| cards.retain(|c| c.id != id))?;
        self.images.retain_deck(&self.deck);
        self.flyout = None;
        self.hover = None;
        if self.pending.copy.is_some_and(|(key, _)| key == id) {
            self.pending.copy = None
        }
        Ok(())
    }

    pub(in crate::desktop::rack) fn pin_confirmed(&mut self, id: i32) {
        if self.pending.awaiting.is_some_and(|(key, _)| key == id) {
            self.pending.awaiting = None;
            if self.remove(id).is_err() {
                self.feedback(id, "操作失败")
            } else {
                self.slots.remove(&id);
                self.sprites.discard(id);
            }
        }
    }

    pub(super) fn finish_pending(&mut self, ui: &mut Ui<'_>, now: Instant) {
        if let Some((id, due)) = self.pending.copy
            && now >= due
        {
            self.pending.copy = None;
            if self.copy_card(ui, id, Part::Body).is_err() {
                self.feedback(id, "操作失败")
            }
        }
        if let Some((id, data)) = self.images.pinned() {
            if self.pending.copying == Some(id) {
                self.pending.copying = None;
                let copied = data.as_ref().is_some_and(|item| {
                    window_hwnd(ui).is_some_and(|h| history::copy_content(h as usize, item).is_ok())
                });
                self.feedback(
                    id,
                    if copied {
                        "复制成功"
                    } else {
                        "操作失败"
                    },
                );
            } else if let Some(p) = &mut self.pending.pin
                && p.id == id
            {
                if let Some(item) = data {
                    p.content = Some(item);
                    p.at = now
                } else {
                    self.pending.pin = None;
                    self.feedback(id, "无法读取")
                }
            }
        }
        if let Some((id, deadline)) = self.pending.awaiting
            && now >= deadline
        {
            self.pending.awaiting = None;
            self.feedback(id, "操作失败");
        }
        if self.pending.pin.as_ref().is_some_and(|p| {
            p.content.is_some()
                && now.saturating_duration_since(p.at) >= FALL_TIME + Duration::from_millis(10)
        }) && let Some(pin) = self.pending.pin.take()
            && let Some(item) = pin.content
        {
            // The desktop owner acknowledges a successful pin. A failed
            // decode, window creation or full mailbox leaves the card intact.
            self.pending.awaiting = Some((pin.id, now + Duration::from_secs(2)));
            self.pipe
                .emit(Event::PinAck(item, Some(pin.anchor), pin.id));
        }
        if let Some(outcome) = ui.file_dialog_outcome("rack-save")
            && let Some(card) = self.pending.save.take()
        {
            let success = match outcome {
                FileDialogOutcome::Chosen([path]) => save(&card, path).is_ok(),
                FileDialogOutcome::Cancelled => true,
                _ => false,
            };
            if !success {
                self.feedback(card.id, "操作失败")
            }
        }
    }

    fn pin(&mut self, p: Place, now: Instant) -> Result<()> {
        if self.pending.pin.is_some()
            || self.pending.awaiting.is_some()
            || self.pending.copying.is_some()
        {
            return Ok(());
        }
        let c = self.deck.get(p.id).context("rack card")?;
        let image = c.kind == 0;
        let content = if image {
            self.images.pin(c)?;
            None
        } else {
            Some(c.copy())
        };
        let (x, y) = p.rect.center();
        let anchor = self
            .display
            .physical(x, y + if image { 130. } else { 200. });
        self.pending.pin = Some(Pin {
            id: p.id,
            at: now,
            anchor,
            content,
        });
        self.flyout = None;
        Ok(())
    }

    fn open(&mut self, id: i32, p: Place, ui: &Ui<'_>) -> Result<()> {
        let c = self.deck.get(id).context("rack card")?;
        if c.is_link() {
            shell(c.note.trim_ascii())
        } else if c.text_like() {
            self.begin_edit(id, p.rect.center(), ui);
            Ok(())
        } else {
            ensure!(Path::new(&c.path).exists());
            shell(&c.path)
        }
    }

    fn click(&mut self, ui: &mut Ui<'_>, f: &Frame, press: Press, now: Instant) -> Result<()> {
        let id = press.id;
        let p = f.find(id).context("rack card")?;
        match press.part {
            Part::Clip => self.pin(p, now)?,
            Part::Note => self.begin_edit(id, p.rect.center(), ui),
            Part::Link => self.open(id, p, ui)?,
            Part::Chip(..) => self.copy_card(ui, id, press.part)?,
            Part::Body => {
                if self
                    .pending
                    .copy
                    .is_some_and(|(i, due)| i == id && due > now)
                {
                    self.pending.copy = None;
                    self.open(id, p, ui)?;
                } else {
                    #[cfg(windows)]
                    let delay = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64 + 30);
                    #[cfg(unix)]
                    let delay = history::double_click_interval() + Duration::from_millis(30);
                    self.pending.copy = Some((id, now + delay));
                    ui.request_repaint_after(delay);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn reorder(&mut self, f: &Frame, id: i32, left: f32) -> Result<()> {
        let p = f.find(id).context("rack card")?;
        let center = left + p.rect.w / 2.;
        let hit = f.places.iter().rev().filter(|x| x.id != id).find(|x| {
            center >= x.rect.x - 12. * f.line.s && center <= x.rect.x + x.rect.w + 12. * f.line.s
        });
        let old = self
            .deck
            .cards
            .iter()
            .position(|c| c.id == id)
            .context("rack card")?;
        let dpi = self.display.dpi;
        let config = self.config;
        self.deck.edit(|cards| {
            let mut item = cards.remove(old);
            item.offset_x = 0.;
            if let Some(target) = hit
                && let Some(slot) = cards.iter().position(|c| c.id == target.id && !c.custom)
            {
                item.custom = false;
                item.custom_x = 0.;
                let after = usize::from(center > target.rect.center().0);
                cards.insert(slot + after, item);
            } else {
                item.custom = true;
                // Re-centering the snapped group changes its content origin.
                // Keep both the released card and earlier free cards at their
                // physical drop locations after that change.
                let next = Line::new(config, f.line.width, f.line.s, cards);
                let base = next.base - (f.line.base - f.base).clamp(0., next.scroll);
                for card in cards.iter_mut().filter(|c| c.custom) {
                    card.custom_x += (f.base - base) * dpi;
                }
                item.custom_x = (left - base) * dpi;
                cards.push(item);
            }
            if cards.iter().all(|c| !c.custom) {
                for c in cards {
                    c.offset_x = 0.
                }
            }
        })
    }

    fn hover_card(
        &mut self,
        ui: &mut Ui<'_>,
        f: &Frame,
        hit: Option<(i32, Part)>,
        pointer: (f32, f32),
        now: Instant,
    ) {
        let before = self.flyout;
        let over_preview = self
            .flyout
            .is_some_and(|(_, r)| r.contains(pointer.0, pointer.1));
        if self.press.is_some()
            || self.pending.dragging.is_some()
            || self.menu.is_some()
            || self.editor.is_some()
        {
            self.flyout = None;
            self.hover = None;
        } else if let Some((id, part)) = hit.filter(|(id, _)| *id != 0) {
            self.hover_lost = None;
            if self.hover.is_none_or(|(i, _)| i != id) {
                self.hover = Some((id, now));
                self.flyout = None;
                ui.request_repaint();
            }
            if !self.hover_enabled || matches!(part, Part::Close | Part::Lock | Part::Clip) {
                self.flyout = None;
            } else if self.hover.is_some_and(|(_, at)| {
                now.saturating_duration_since(at) >= Duration::from_millis(320)
            }) && let Some(place) = f.find(id)
                && let Some(c) = self.deck.get(id)
            {
                let (w, h) = if c.image_path().is_some() {
                    let aspect = c.aspect.clamp(0.1, 10.);
                    let width = (440. * aspect).clamp(150., 660.);
                    (width, (width / aspect).clamp(100., 440.))
                } else {
                    let lines = c
                        .note
                        .lines()
                        .take(24)
                        .count()
                        .max(c.note.chars().take(1200).count() / 28)
                        .max(c.paths.len());
                    (380., (lines as f32 * 20. + 48.).clamp(94., 410.))
                };
                let rect = Rect::new(
                    place.rect.center().0 - w / 2.,
                    place.rect.y + place.rect.h + 10.,
                    w,
                    h,
                )
                .bounded(Rect::new(
                    0.,
                    0.,
                    self.display.width(),
                    self.display.rect.h / self.display.dpi,
                ));
                self.flyout = Some((id, rect));
            }
        } else if !over_preview {
            let lost = self.hover_lost.get_or_insert(now);
            if now.saturating_duration_since(*lost) >= Duration::from_millis(180) {
                self.hover = None;
                self.flyout = None
            }
        }
        if before != self.flyout {
            ui.waker().wake()
        }
    }

    pub(super) fn interact(&mut self, ui: &mut Ui<'_>, f: &Frame, at: (f32, f32), now: Instant) {
        let hit = self.hit(f, at);
        self.hover_card(ui, f, hit, at, now);
        if self.menu.is_some()
            && (at.1 > self.display.height()
                || at.0 < 0.
                || at.0 > self.display.width()
                || at.1 < 0.)
        {
            self.menu = None;
            self.leave = now + Duration::from_millis(500);
        }
        let active = hit.is_some() || self.menu.is_some() || self.press.is_some();
        // Per-pixel alpha handles gaps between cards. Do not flip the
        // whole window's extended style on every hover boundary.
        pass_pointer(
            ui,
            (cfg!(unix) && !active)
                || self.reveal.current == 0.
                || self.editor.is_some()
                || self.pending.dragging.is_some(),
        );
        if active {
            ui.set_cursor(cpui::CursorIcon::Pointer)
        }
        if self.editor.is_some() {
            return;
        }
        if self.pending.pin.is_some() {
            ui.request_repaint()
        }
        if self.menu.is_some() {
            self.context(ui, f, at);
            return;
        }
        let input = ui.input();
        let (pressed, released, down, secondary, cancel) = (
            input.pressed,
            input.released,
            input.down,
            input.secondary,
            input.cancel,
        );
        let wheel = if input.scroll_x != 0. {
            input.scroll_x
        } else {
            input.scroll
        };
        if wheel != 0. && self.press.is_none() {
            if let Some((id, Part::Chip(..))) = hit
                && let Some(c) = self.deck.get(id)
                && c.palette.len() > 3
            {
                let offset = self.color_scroll.entry(id).or_default();
                *offset = offset
                    .saturating_add_signed(if wheel > 0. { 1 } else { -1 })
                    .min(c.palette.len() - 3);
            } else {
                self.target = (self.target + wheel * 1.6).clamp(0., f.line.scroll);
            }
            self.flyout = None;
            ui.request_repaint();
        }
        if secondary {
            self.menu = Some(Menu {
                id: hit.map_or(0, |(id, _)| id),
                pos: at,
                batch: false,
            });
            self.press = None;
            self.flyout = None;
            ui.waker().wake();
            return;
        }
        let (w, h) = ui.window_size();
        let response = ui.key("rack-native-drag", |ui| {
            ui.container(view::at(Rect::new(0., 0., w, h)))
                .children(|ui| ui.canvas(w, h).track_pointer().paint(|_| {}))
        });
        if pressed {
            // CPUI registers the pointer origin on the initial press, with
            // the very same canvas response used at the vertical threshold.
            let _ = ui.drag_out(&response, cpui::DragOut::default);
        }
        if let Some(id) = self.pending.dragging {
            if ui.drag_out(&response, cpui::DragOut::default).is_some() || !down {
                self.pending.dragging = None;
                if at.0 >= 0. && at.0 <= f.line.width && at.1 >= 0. && at.1 <= f.line.bottom {
                    self.slots.entry(id).or_default().shake(now);
                }
            }
            return;
        }
        if pressed && let Some((id, part)) = hit {
            self.flyout = None;
            match part {
                Part::Envelope => {
                    if let Some(r) = f.envelope {
                        self.pipe.emit(Event::Clipboard(
                            self.display.physical(r.center().0, f.popup_y()),
                        ))
                    }
                }
                Part::Basket => {
                    if let Some(r) = f.basket {
                        self.pipe.emit(Event::History(
                            self.display.physical(r.center().0, f.popup_y()),
                        ))
                    }
                }
                Part::Rope => self.hide(),
                Part::Close => {
                    if self.remove(id).is_err() {
                        self.feedback(id, "操作失败")
                    }
                }
                Part::Lock => {
                    if self
                        .deck
                        .edit(|cards| {
                            if let Some(c) = cards.iter_mut().find(|c| c.id == id) {
                                c.locked = !c.locked;
                            }
                        })
                        .is_err()
                    {
                        self.feedback(id, "操作失败")
                    }
                }
                _ => {
                    if let Some(p) = f.find(id) {
                        self.press = Some(Press {
                            id,
                            part,
                            start: at,
                            left: p.rect.x,
                            drag: None,
                        });
                    }
                }
            }
            ui.request_repaint();
        }
        if let Some(press) = &mut self.press {
            let id = press.id;
            let (dx, dy) = (at.0 - press.start.0, at.1 - press.start.1);
            if down
                && (press.drag.is_some()
                    || press.part == Part::Body && dx.abs() > 12. && dx.abs() >= dy.abs() * 1.3)
            {
                let max = f.line.width - 24. - f.find(id).map_or(150., |p| p.rect.w);
                press.drag = Some((press.left + dx).clamp(24., max.max(24.)));
                ui.set_cursor(cpui::CursorIcon::Grabbing);
            } else if down
                && dy.abs() > 20.
                && dy.abs() > dx.abs() * 1.3
                && press.part != Part::Clip
                && let Some(card) = self.deck.get(id)
            {
                self.pending.dragging = Some(id);
                pass_pointer(ui, true);
                history::drag_out(ui, &response, || {
                    if let Part::Chip(i, _) = press.part
                        && let Some(c) = card.palette.get(i)
                    {
                        return DragOut::text(c.drag_text());
                    }
                    if !card.svg.is_empty() {
                        DragOut::text(&card.svg)
                    } else if let [single] = card.palette.as_slice() {
                        DragOut::text(single.drag_text())
                    } else if card.text_like() {
                        DragOut::text(&card.note)
                    } else {
                        #[cfg(windows)]
                        {
                            dropfiles::drag(&card.paths, self.display, f.line.bottom)
                        }
                        #[cfg(unix)]
                        {
                            DragOut::files(card.paths.iter().map(PathBuf::from))
                        }
                    }
                });
                self.press = None;
                ui.request_repaint();
            } else if released || cancel || !down && !pressed {
                let Some(press) = self.press.take() else {
                    return;
                };
                let result = if cancel {
                    Ok(())
                } else if let Some(left) = press.drag {
                    self.reorder(f, id, left)
                } else if released
                    && hit.is_some_and(|(i, _)| i == id)
                    && dx.abs() <= 6.
                    && dy.abs() <= 6.
                {
                    self.click(ui, f, press, now)
                } else {
                    Ok(())
                };
                if result.is_err() {
                    self.feedback(id, "操作失败")
                }
                ui.request_repaint();
            }
        }
        if !ui.dropped_files().is_empty() {
            let paths = ui
                .dropped_files()
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            self.pipe.send(Work::Hang(Content::Files(paths), false));
        } else if let Some(s) = ui.dropped_text()
            && !s.trim().is_empty()
        {
            self.pipe.send(Work::Hang(Content::Text(s.into()), false));
        }
    }
    fn context(&mut self, ui: &mut Ui<'_>, f: &Frame, at: (f32, f32)) {
        let Some(mut menu) = self.menu else { return };
        let id = menu.id;
        let mut rows = Vec::new();
        if menu.batch {
            rows.extend(["取下左侧", "取下右侧", "保留当前", "全部取下"]);
        } else if let Some(card) = self.deck.get(id) {
            rows.push("打开");
            if card.card_type <= 1 {
                rows.extend(["图片编辑", "图片另存"])
            } else {
                rows.extend(["编辑", "另存为…"])
            }
            if !card.text_like() {
                rows.push("打开位置")
            }
            rows.extend(["取下内容", "批量取下"]);
            if !card.text_like() && card.paths.len() == 1 {
                rows.push("移至回收站")
            }
        } else {
            rows.extend(["关闭", "新建便签", "晾衣架设置"])
        }
        let width = (rows
            .iter()
            .map(|s| tr(s).chars().count())
            .max()
            .unwrap_or(4) as f32
            * 9.
            + 62.)
            .clamp(142., 320.);
        let box_ = Rect::new(menu.pos.0, menu.pos.1, width, rows.len() as f32 * 29. + 12.).bounded(
            Rect::new(0., 0., self.display.width(), self.display.height()),
        );
        let t = ui.theme();
        ui.container(
            view::at(box_)
                .bg(t.surface)
                .border(1., t.border)
                .rounded(9.),
        )
        .children(|_| {});
        let mut choice = None;
        for (i, key) in rows.into_iter().enumerate() {
            let row = Rect::new(box_.x + 5., box_.y + 6. + 29. * i as f32, width - 10., 28.);
            let active = row.contains(at.0, at.1);
            let ink = if active {
                Color::hex(0xFFFFFF)
            } else {
                t.foreground
            };
            let caption = if key == "批量取下" {
                format!("{}  ›", tr(key))
            } else {
                tr(key).to_string()
            };
            ui.container(
                view::at(row)
                    .rounded(5.)
                    .px(10.)
                    .items_center()
                    .when(active, |s| s.bg(Color::hex(0x337BE5))),
            )
            .children(|ui| {
                ui.text(caption).truncate().text_size(13.).text_color(ink);
            });
            if active {
                choice = Some(key)
            }
        }
        if ui.input().pressed || ui.input().secondary || ui.key_pressed(Key::Escape) {
            self.menu = None;
            self.leave = Instant::now() + Duration::from_millis(500);
            if ui.input().pressed
                && let Some(key) = choice
            {
                if key == "批量取下" {
                    menu.batch = true;
                    menu.pos = (box_.x + box_.w - 4., at.1 - 14.);
                    self.menu = Some(menu);
                } else if self.command(id, key, f, menu.pos, ui).is_err() {
                    self.feedback(id, "操作失败")
                }
            }
            ui.request_repaint();
        }
    }

    fn command(
        &mut self,
        id: i32,
        key: &str,
        f: &Frame,
        at: (f32, f32),
        ui: &mut Ui<'_>,
    ) -> Result<()> {
        match key {
            "新建便签" => self.begin_edit(0, at, ui),
            "晾衣架设置" => self.pipe.emit(Event::Settings),
            "关闭" => self.hide(),
            "编辑" => self.begin_edit(id, at, ui),
            "取下内容" => {
                self.remove(id)?;
                self.sprites.basket.insert(id);
            }
            "取下左侧" | "取下右侧" | "保留当前" | "全部取下" => {
                let index = self
                    .deck
                    .cards
                    .iter()
                    .position(|c| c.id == id)
                    .context("rack card")?;
                let before = self.deck.cards.iter().map(|c| c.id).collect::<Vec<_>>();
                self.deck.edit(|cards| {
                    let mut i = 0;
                    cards.retain(|c| {
                        let keep = c.locked
                            || match key {
                                "取下左侧" => i >= index,
                                "取下右侧" => i <= index,
                                "保留当前" => i == index,
                                _ => false,
                            };
                        i += 1;
                        keep
                    })
                })?;
                self.images.retain_deck(&self.deck);
                self.sprites
                    .basket
                    .extend(before.into_iter().filter(|id| self.deck.get(*id).is_none()));
            }
            "打开" => self.open(id, f.find(id).context("rack card")?, ui)?,
            _ => {
                let card = self.deck.get(id).context("rack card")?;
                match key {
                    "图片编辑" => self.pipe.emit(Event::Edit(card.path.clone().into())),
                    "图片另存" | "另存为…" => {
                        let name = if card.text_like() {
                            "Xoop.txt"
                        } else {
                            Path::new(&card.path)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .context("rack file")?
                        };
                        self.pending.save = Some(card.clone());
                        ui.show_file_dialog("rack-save", FileDialog::save_file().file_name(name));
                    }
                    "打开位置" => shell(
                        Path::new(&card.source_path)
                            .parent()
                            .and_then(|p| p.to_str())
                            .context("rack directory")?,
                    )?,
                    "移至回收站" if card.paths.len() == 1 => {
                        if recycle(window_hwnd(ui).context("rack window")?, &card.path)? {
                            self.remove(id)?
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn begin_edit(&mut self, id: i32, pos: (f32, f32), ui: &Ui<'_>) {
        let card = self.deck.get(id);
        let text_like = card.is_none_or(Card::text_like);
        let rect = Rect::new(pos.0 - 170., pos.1 + 18., 340., 268.).bounded(Rect::new(
            0.,
            0.,
            self.display.width(),
            self.display.rect.h / self.display.dpi,
        ));
        self.editor = Some(Editor {
            id,
            rect,
            text: card.map_or_else(String::new, |c| c.note.clone()),
            accent: card.map_or(0xF3CD5F, Card::color),
            note_color: card.map_or(0, |c| c.note_color),
            text_like,
            paper: card.is_none_or(|c| c.card_type == 3),
            dirty_accent: false,
            focused: false,
        });
        self.menu = None;
        self.flyout = None;
        ui.waker().wake();
    }
    pub(super) fn edit(&mut self, ui: &mut Ui<'_>) {
        let Some(ed) = self.editor.as_mut() else {
            ui.close_window();
            return;
        };
        let t = ui.theme();
        let mut save = ui.input().command && ui.key_pressed(Key::Enter);
        let mut cancel = ui.key_pressed(Key::Escape);
        let focused = ui.window_focused();
        if focused {
            ed.focused = true
        } else if ed.focused {
            cancel = true
        }
        ui.container(
            Style::column()
                .fill()
                .bg(t.surface)
                .rounded(14.)
                .border(1., t.border)
                .p(14.)
                .gap(10.),
        )
        .children(|ui| {
            ui.row().h(25.).gap(7.).items_center().children(|ui| {
                ui.text(tr(if ed.id == 0 {
                    "新建便签"
                } else {
                    "编辑便签"
                }))
                .text_size(14.)
                .w_fill()
                .truncate();
                let colors: &[u32] = if !ed.paper && ed.text_like {
                    &[
                        0xF3CD5F, 0xAC7F5E, 0x1677FF, 0xFF8D28, 0xFF383C, 0xCB30E0, 0x34C759,
                    ]
                } else {
                    &[0xFBF0CF, 0xCFF2DE, 0xE3DBFA]
                };
                for (i, &rgb) in colors.iter().enumerate() {
                    let selected = if !ed.paper && ed.text_like {
                        ed.accent == rgb
                    } else {
                        ed.note_color == i as i32
                    };
                    if ui
                        .canvas(16., 16.)
                        .paint(|p| {
                            p.rounded(cpui::Rect::new(1., 1., 14., 14.), 7., Color::hex(rgb));
                            if selected {
                                p.circle((8., 8.), 7., 1.4, t.foreground)
                            }
                        })
                        .clicked()
                    {
                        if !ed.paper && ed.text_like {
                            ed.accent = rgb;
                            ed.dirty_accent = true
                        } else {
                            ed.note_color = i as i32
                        }
                    }
                }
            });
            ui.textarea(&mut ed.text).autofocus().w_fill().h(150.);
            ui.row().w_fill().gap(10.).children(|ui| {
                cancel |= ui.button(tr("取消")).w_fill().clicked();
                save |= ui
                    .button(tr("保存"))
                    .disabled(ed.text_like && ed.text.trim().is_empty())
                    .w_fill()
                    .clicked();
            });
        });
        if cancel {
            self.editor = None;
        } else if save && (!ed.text_like || !ed.text.trim().is_empty()) {
            let Some(ed) = self.editor.take() else { return };
            let result = if ed.id == 0 {
                let mut c = Card::text(ed.text.clone(), true);
                c.note_color = ed.note_color;
                c.accent = ed.accent;
                c.accent_set = ed.dirty_accent;
                self.insert(c, None)
            } else {
                self.deck.edit(|cards| {
                    if let Some(c) = cards.iter_mut().find(|c| c.id == ed.id) {
                        c.note.clone_from(&ed.text);
                        c.note_color = ed.note_color;
                        if ed.dirty_accent {
                            c.accent = ed.accent;
                            c.accent_set = true
                        }
                        c.classify();
                    }
                })
            };
            if result.is_ok() {
                self.sprites.discard(ed.id);
            }
            if result.is_err() {
                self.editor = Some(ed);
                self.pipe.emit(Event::HangFailed)
            }
        }
        if self.editor.is_none() {
            self.leave = Instant::now() + Duration::from_millis(500);
            ui.close_window();
            ui.waker().wake();
        }
    }
}
