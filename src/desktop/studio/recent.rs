//! Only explicitly confirmed captures enter this memory-only list.
use super::{Request, copy_failed, history};
use crate::i18n::tr;
use cpui::{Bitmap, Ui};
use image::RgbaImage;
use std::collections::VecDeque;

use crate::desktop::{BasketAction, board::Board};

// Keep the live editor and any visited pages intact for this capture only.
// Bitmap clones share storage with Recent. Never retain the surrounding
// desktop in the history list or the application's settings.
#[derive(Default)]
pub(super) struct Trail {
    newer: Vec<Board>,
    older: Vec<Board>,
}
impl Trail {
    pub(super) fn browsing(&self) -> bool {
        !self.newer.is_empty()
    }

    pub(super) fn reset(&mut self, board: Option<&mut Board>) {
        if let Some(current) = board
            && self.browsing()
        {
            *current = self.newer.swap_remove(0);
            current.resume_lookup();
        }
        *self = Self::default();
    }

    pub(super) fn navigate(
        &mut self,
        current: &mut Board,
        back: bool,
        history: &Recent,
        cfg: &crate::desktop::ToolsConfig,
    ) -> bool {
        let mut fresh = false;
        if back {
            let page = if let Some(page) = self.older.pop() {
                page
            } else if let Some(row) = history.0.get(self.newer.len()) {
                fresh = true;
                Board::from_recall(row.image.clone())
            } else {
                return false;
            };
            self.newer.push(std::mem::replace(current, page));
        } else if let Some(page) = self.newer.pop() {
            self.older.push(std::mem::replace(current, page));
        } else {
            return false;
        }
        // A cached page may have missed changes while another page was open.
        // Refresh live preferences but keep its current tool and edits.
        current.configure_capture(cfg);
        current.resume_lookup();
        if fresh {
            if cfg.remember_tool_style {
                current.restore_tool_style(cfg.tool_style);
            }
            current.configure_initial();
        }
        true
    }
}

struct Row {
    image: Bitmap,
    preview: Bitmap,
}
#[derive(Default)]
pub(super) struct Recent(VecDeque<Row>);

fn preview(image: &Bitmap) -> Bitmap {
    let (w, h) = image.size();
    let side = w.max(h);
    let pw = (96 * w / side).max(1);
    let ph = (96 * h / side).max(1);
    let rgba = image.rgba();
    super::bitmap(RgbaImage::from_fn(pw, ph, |x, y| {
        let i = ((y * h / ph) * w + x * w / pw) as usize * 4;
        image::Rgba([rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]])
    }))
}
fn pixels(b: &Bitmap) -> RgbaImage {
    let (w, h) = b.size();
    RgbaImage::from_raw(w, h, b.rgba().to_vec()).unwrap()
}

impl Recent {
    pub(super) fn apply(&mut self, action: BasketAction) -> Option<Request> {
        match action {
            BasketAction::Edit(i) => return Some(Request::Edit(pixels(&self.0.get(i)?.image))),
            BasketAction::Pin(i) => {
                return Some(Request::Pin(history::Content::Image(pixels(
                    &self.0.get(i)?.image,
                ))));
            }
            BasketAction::Remove(i) => {
                self.0.remove(i);
            }
            BasketAction::Clear => self.clear(),
        }
        None
    }

    pub(super) fn snapshots(&self) -> Vec<Bitmap> {
        self.0.iter().map(|row| row.image.clone()).collect()
    }
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }
    pub(super) fn latest(&self) -> Option<RgbaImage> {
        self.0.front().map(|r| pixels(&r.image))
    }
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
    pub(super) fn push(&mut self, image: Bitmap) {
        if self
            .0
            .front()
            .is_some_and(|r| r.image.size() == image.size() && r.image.rgba() == image.rgba())
        {
            return;
        }
        self.0.push_front(Row {
            preview: preview(&image),
            image,
        });
        let mut bytes = 0;
        self.0.retain(|r| {
            bytes += r.image.rgba().len() + r.preview.rgba().len();
            bytes <= 256 << 20
        });
        self.0.truncate(20);
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut Ui<'_>,
        hover: bool,
        history: &mut history::History,
    ) -> Option<Request> {
        let mut result = None;
        let mut remove = None;
        let mut hovered = None;
        ui.column().fill().p(14).gap(10).children(|ui| {
            ui.row().w_fill().items_center().gap(10).children(|ui| {
                ui.heading(tr("截图历史"));
                ui.text(self.0.len()).muted().text_sm();
                ui.spacer();
                if ui
                    .button(tr("清空"))
                    .ghost()
                    .small()
                    .disabled(self.0.is_empty())
                    .clicked()
                {
                    self.clear();
                }
            });
            ui.scroll().fill().gap(6).children(|ui| {
                if self.0.is_empty() {
                    ui.row().w_fill().h(160).center().children(|ui| {
                        ui.text(tr("暂无历史")).muted();
                    });
                }
                for (idx, row) in self.0.iter().enumerate() {
                    ui.key(("capture", idx), |ui| {
                        let (_, card) = ui
                            .row()
                            .w_fill()
                            .items_center()
                            .h(82)
                            .px(10)
                            .gap(8)
                            .bg_muted()
                            .rounded_md()
                            .children_with_response(|ui| {
                                let (w, h) = row.image.size();
                                let (pw, ph) = row.preview.size();
                                let scale = (84. / pw as f32).min(62. / ph as f32);
                                ui.image(&row.preview)
                                    .size(pw as f32 * scale, ph as f32 * scale);
                                ui.text(format!("{w} × {h}")).muted().text_sm();
                                ui.spacer();
                                if ui.button(tr("图片编辑")).small().clicked() {
                                    result = Some(Request::Edit(pixels(&row.image)));
                                    ui.close_window();
                                }
                                if ui.button(tr("复制")).small().outline().clicked() {
                                    if history::copy_image(ui, w, h, row.image.rgba()).is_ok() {
                                        ui.close_window();
                                    } else {
                                        result = Some(copy_failed());
                                    }
                                }
                                if ui.button(tr("移除")).small().ghost().clicked() {
                                    remove = Some(idx);
                                }
                            });
                        if hover && card.hovered() {
                            hovered = Some((idx, card.rect().y + card.rect().h / 2.));
                        }
                    });
                }
            });
        });
        let preview = hovered
            .filter(|_| remove.is_none() && result.is_none() && ui.window_focused())
            .and_then(|(i, anchor)| self.0.get(i).map(|row| (&row.image, anchor)));
        history.capture_preview(ui, preview);
        if let Some(idx) = remove {
            self.0.remove(idx);
            ui.request_repaint();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basket_uses_the_same_rows_as_the_history_window_and_recall() {
        let mut recent = Recent::default();
        for value in [11, 22] {
            recent.push(Bitmap::from_rgba(2, 1, vec![value; 8]).unwrap());
        }
        assert!(
            matches!(recent.apply(BasketAction::Edit(1)), Some(Request::Edit(image)) if image.as_raw()[0] == 11)
        );
        assert!(
            matches!(recent.apply(BasketAction::Pin(0)), Some(Request::Pin(history::Content::Image(image))) if image.as_raw()[0] == 22)
        );
        assert!(recent.apply(BasketAction::Remove(0)).is_none());
        assert_eq!(recent.latest().unwrap().as_raw()[0], 11);
        assert!(recent.apply(BasketAction::Clear).is_none());
        assert!(recent.latest().is_none());
    }

    #[test]
    fn traversing_history_preserves_each_selection_and_recovers_the_live_editor() {
        let mut history = Recent::default();
        for n in [1, 2] {
            history.push(Bitmap::from_rgba(80, 60, vec![n; 80 * 60 * 4]).unwrap());
        }
        let mut current = Board::new(
            crate::desktop::capture::Shot {
                x: -100,
                y: 10,
                rgba: RgbaImage::new(200, 150),
            },
            crate::desktop::Action::Capture,
            false,
        )
        .unwrap();
        let mut trail = Trail::default();
        let mut cfg = crate::desktop::ToolsConfig::default();
        let mut input = cpui::Input::default();
        input.text = ",".into();
        assert_eq!(current.recall_direction(&input), Some(true));
        assert!(trail.navigate(&mut current, true, &history, &cfg));
        assert!(trail.navigate(&mut current, false, &history, &cfg));
        assert!(current.pin_selection().is_none());
        current.preselect([-80, 30, 50, 45]);
        assert!(trail.navigate(&mut current, true, &history, &cfg));
        current.preselect([10, 10, 20, 20]);
        assert!(trail.navigate(&mut current, true, &history, &cfg));
        assert!(!trail.navigate(&mut current, true, &history, &cfg));
        assert_eq!(current.pin_selection().unwrap().dimensions(), (80, 60));
        cfg.auto_qr = !cfg.auto_qr;
        assert!(trail.navigate(&mut current, false, &history, &cfg));
        assert_eq!(current.auto_qr, cfg.auto_qr);
        assert_eq!(current.pin_selection().unwrap().dimensions(), (20, 20));
        assert!(trail.navigate(&mut current, true, &history, &cfg));
        assert_eq!(current.auto_qr, cfg.auto_qr);
        assert_eq!(current.pin_selection().unwrap().dimensions(), (80, 60));
        trail.reset(Some(&mut current));
        assert_eq!(current.screen_rect(), Some([-80, 30, 50, 45]));
        assert!(!trail.browsing());
        assert_eq!(history.0.len(), 2);
    }

    #[test]
    fn bounded_memory_history_is_newest_first_and_deduplicates_retries() {
        let mut list = Recent::default();
        for n in 0..30 {
            let b = Bitmap::from_rgba(2, 1, vec![n; 8]).unwrap();
            list.push(b.clone());
            list.push(b);
        }
        assert_eq!(list.0.len(), 20);
        assert_eq!(list.latest().unwrap().as_raw(), &vec![29; 8]);
        list.clear();
        assert!(list.latest().is_none());
    }
}
