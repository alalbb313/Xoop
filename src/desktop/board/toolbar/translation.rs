//! Shared geometry for the native toolbar, capture hit tests and OCR overlay.
use super::{Board, POPUP_GAP, Point, Rect, Tool, Toolbar, View, center};

const PAD: f32 = 4.;
const ROW: f32 = 22.;
const STEP: f32 = ROW + 2.;
const FIELD: f32 = ROW + 2. * PAD;
const MAX_ROWS: usize = 6;

#[derive(Clone, Copy)]
pub(in crate::desktop) struct LanguageWidths {
    pub field: f32,
    pub menu: f32,
}

#[derive(Clone, Copy)]
pub(in crate::desktop) struct TranslateAnchor {
    pub button: Rect,
    pub bar: Rect,
    pub list: Rect,
    pub below: bool,
    pub scale: f32,
    pub capacity: usize,
}

impl Toolbar {
    pub(in crate::desktop::board) fn translate_control(
        &self,
        board: &Board,
        size: Point,
    ) -> Option<TranslateAnchor> {
        if board.dock.hidden
            || board.media.confirm_capture
            || board.drag.is_some()
            || board.demo
            || board.scroll.is_some()
            || board.pin.is_some()
            || self.picker.is_some()
        {
            return None;
        }
        let button = self.rect(Tool::Translate)?;
        let work = board
            .dock
            .screen(size, false, button)
            .work
            .intersect(Rect::new(0., 0., size.0, size.1));
        let view = View::new(size, board.full(), board.file, self.panel.h);
        TranslateAnchor::place(
            button,
            self.panel,
            work,
            view.rect(board.selected?),
            board.info.get().map(|b| b.body),
            board.language_widths?,
        )
    }
}

impl TranslateAnchor {
    // Match the OCR submenu: keep a continuous route from the owner to the
    // field even if the pointer crosses the gap or another toolbar row.
    pub fn bridge(self) -> Rect {
        let start = self.button.bottom().min(self.bar.bottom());
        let end = self.button.y.max(self.bar.y);
        let x = self.button.x.min(self.bar.x);
        Rect::new(
            x,
            start,
            self.button.right().max(self.bar.right()) - x,
            end - start,
        )
    }

    pub fn place(
        button: Rect,
        panel: Rect,
        work: Rect,
        crop: Rect,
        info: Option<Rect>,
        widths: LanguageWidths,
    ) -> Option<Self> {
        // Only consider the column of the actual Translate button. The
        // work-area edges are the only reason to shift a bubble horizontally.
        let nominal = (button.h / 42.).clamp(0.65, 2.);
        let cx = center(button).0;
        let width = widths.field.max(widths.menu);
        let offset = FIELD + 2. * POPUP_GAP;
        let crop = crop.inset(-4. * nominal, -4. * nominal);
        let mut best = None;
        let mut best_rank = None;
        for below in [true, false] {
            let edge = if below { panel.bottom() } else { panel.y };
            let room = if below {
                work.bottom() - edge
            } else {
                edge - work.y
            };
            let s = nominal
                .min(work.w / width)
                .min(room / (offset + FIELD + STEP));
            if s < nominal * 0.6 {
                continue;
            }
            let bubble = |w: f32, h: f32, gap: f32| {
                let x = (cx - w * s * 0.5).clamp(work.x, (work.right() - w * s).max(work.x));
                let y = if below {
                    edge + gap * s
                } else {
                    edge - (gap + h) * s
                };
                Rect::new(x, y, w * s, h * s)
            };
            let bar = bubble(widths.field, FIELD, POPUP_GAP);
            let limit = (((room / s - offset - FIELD) / STEP).floor() as usize).clamp(1, MAX_ROWS);
            for capacity in (1..=limit).rev() {
                let list = bubble(widths.menu, FIELD + STEP * capacity as f32, offset);
                let clear = |r: Rect, obstacle: Rect| {
                    let hit = r.intersect(obstacle);
                    hit.w <= 0. || hit.h <= 0.
                };
                // Prefer a shorter menu outside the image. A full-screen crop
                // has no outside space, so use the same anchored hover overlay.
                let rank = (
                    clear(bar, crop),
                    clear(list, crop),
                    info.is_none_or(|r| clear(bar, r) && clear(list, r)),
                    s,
                    capacity,
                );
                if best_rank.is_none_or(|old| rank > old) {
                    best_rank = Some(rank);
                    best = Some(Self {
                        button,
                        bar,
                        list,
                        below,
                        scale: s,
                        capacity,
                    });
                }
            }
        }
        best
    }

    // Keep the edge facing the toolbar fixed when filtering an upward list.
    pub fn with_rows(mut self, count: usize) -> Self {
        if count < self.capacity {
            self.capacity = count.max(1);
            let h = (FIELD + STEP * self.capacity as f32) * self.scale;
            if !self.below {
                self.list.y = self.list.bottom() - h;
            }
            self.list.h = h;
        }
        self
    }

    pub fn track(self) -> Rect {
        let s = self.scale;
        let y = self.row(0).y;
        Rect::new(
            self.list.right() - 8. * s,
            y,
            4. * s,
            (ROW + STEP * (self.capacity - 1) as f32) * s,
        )
    }

    // A one-row menu still needs a thumb large enough to grab.
    pub fn scroll_metrics(self, count: usize) -> (f32, f32) {
        let h = self.track().h;
        let thumb = (h * self.capacity as f32 / count.max(1) as f32).clamp(8. * self.scale, h);
        let step = (h - thumb) / count.saturating_sub(self.capacity).max(1) as f32;
        (thumb, step)
    }

    pub fn search(self) -> Rect {
        let s = self.scale;
        Rect::new(
            self.list.x + PAD * s,
            // Keep the search caret still as results shrink in either direction.
            if self.below {
                self.list.y + PAD * s
            } else {
                self.list.bottom() - (ROW + PAD) * s
            },
            self.list.w - 2. * PAD * s,
            ROW * s,
        )
    }

    pub fn row(self, i: usize) -> Rect {
        let s = self.scale;
        Rect::new(
            self.list.x + PAD * s,
            self.list.y + (PAD + STEP * (i + usize::from(self.below)) as f32) * s,
            self.list.w - (2. * PAD + 8.) * s,
            ROW * s,
        )
    }
}
