//! Keep the input overlay excluded from the desktop capture even when the
//! user wants to record the toolbar. Replay just its main row into the crop.
use super::*;

struct Strip {
    board: Board,
    bar: Toolbar,
}

impl cpui::App for Strip {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let r = self.bar.panel;
        ui.canvas(r.w, r.h).paint(|p| {
            if self.bar.buttons.is_empty() {
                p.rect(
                    r,
                    Palette::new(self.board.appearance.dark(p.theme().is_dark())).bg,
                );
            } else {
                self.bar.draw(p, &self.board, None, false);
            }
        });
    }
}

impl Board {
    pub(in crate::desktop::board) fn overlay_video_toolbar(
        &mut self,
        size: Point,
        dark: bool,
        image: &mut RgbaImage,
    ) {
        let area = if self.demo {
            self.full()
        } else if let Some(area) = self.selected {
            area
        } else {
            return;
        };
        let mut bar = Toolbar::new(self, size);
        let view = View::new(size, self.full(), false, 0.);
        let crop = view.rect(area);
        let panel = bar.panel;
        let visible = panel.intersect(crop);
        if visible.w <= 0. || visible.h <= 0. {
            return;
        }
        let Ok(mut frame) = cpui::Offscreen::new_transparent(panel.w, panel.h, 1. / view.scale.0)
        else {
            return;
        };
        let theme = if dark {
            cpui::Theme::dark()
        } else {
            cpui::Theme::light()
        };
        let mut ctx = cpui::Context::new(theme);
        // Keep submenus, tooltips and drag handles outside the recorded layer.
        bar.buttons.truncate(bar.main_count);
        bar.bubbles.clear();
        for r in bar
            .buttons
            .iter_mut()
            .map(|(_, r)| r)
            .chain(&mut bar.separators)
        {
            r.x -= panel.x;
            r.y -= panel.y;
        }
        bar.panel.x = 0.;
        bar.panel.y = 0.;
        // CPUI requires an owned App. Swap the live board into the synchronous
        // render instead of cloning marks, fonts or the full desktop bitmap.
        let empty = Board::from_source(self.source.clone(), self.origin, Action::Video, false);
        let mut strip = Strip {
            board: std::mem::replace(self, empty),
            bar,
        };
        ctx.frame(&mut frame, &mut strip);
        *self = strip.board;

        let frame = frame.snapshot();
        let x0 = ((panel.x - crop.x) / view.scale.0).round() as i32;
        let y0 = ((panel.y - crop.y) / view.scale.1).round() as i32;
        // CPUI's transparent target is premultiplied ARGB. Crop independently
        // at all four edges, preserving the desktop under rounded corners.
        for (i, &sample) in frame.pixels.iter().enumerate() {
            let x = x0 + (i % frame.width as usize) as i32;
            let y = y0 + (i / frame.width as usize) as i32;
            let Some(dest) = image.get_pixel_mut_checked(x as u32, y as u32) else {
                continue;
            };
            let [a, r, g, b] = sample.to_be_bytes();
            for (slot, src) in dest.0[..3].iter_mut().zip([r, g, b]) {
                *slot = src.saturating_add((u16::from(*slot) * (255 - u16::from(a)) / 255) as u8);
            }
        }
    }
}
