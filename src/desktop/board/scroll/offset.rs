//! Move the capture rectangle in physical pixels while the page stays put.
//! Page scrolling is fully suspended, including input forwarded to the target.
use super::*;

pub(super) struct Offset {
    original: u32,
    resume: bool,
    pub(super) auto: bool,
    at_end: bool,
    last: Instant,
    remainder: f64,
}

impl Offset {
    fn new(original: u32, resume: bool, auto: bool) -> Self {
        Self {
            original,
            resume,
            auto,
            at_end: false,
            last: Instant::now(),
            remainder: 0.,
        }
    }

    pub(super) fn status(&self) -> &'static str {
        if self.at_end {
            "已滚动到底部"
        } else if self.auto {
            "运行中"
        } else {
            "滚动鼠标滚轮或点击开始滚动以偏移选区"
        }
    }

    pub(super) fn toggle(&mut self) {
        self.auto = !self.auto;
        self.at_end = false;
        self.remainder = 0.;
        self.last = Instant::now();
    }

    fn pixels(&mut self, distance: f64) -> i32 {
        let n = distance + self.remainder;
        self.remainder = n.fract();
        n as i32
    }

    fn wheel(&mut self, delta: i16) -> i32 {
        if self.auto {
            self.toggle();
        }
        self.at_end = false;
        self.pixels(f64::from(Wheel::pan_steps(delta)) * 96.)
    }

    fn advance(&mut self, now: Instant, height: u32, held: bool) -> i32 {
        let dt = now.saturating_duration_since(self.last);
        self.last = now;
        if held || !self.auto {
            return 0;
        }
        // One viewport per second. A slow capture or a suspended session
        // must not cause a large jump on the first frame back.
        self.pixels(dt.as_secs_f64().min(0.12) * f64::from(height.max(60)))
    }
}

impl Session {
    fn move_offset(&mut self, origin: (i32, i32), top: u32) -> Result<()> {
        let area = self.area;
        let column = &self.frozen_column;
        self.live.offset(area.y, top, |y, height| {
            if let Some(column) = column {
                Ok(image::imageops::crop_imm(column, 0, y, area.w, height).to_image())
            } else {
                capture::region([
                    origin.0 + area.x as i32,
                    origin.1 + y as i32,
                    area.w as i32,
                    height as i32,
                ])
            }
        })?;
        self.area.y = top;
        self.inspect.top = self.live.page().viewport() as f32;
        Ok(())
    }
}

impl Board {
    pub(in crate::desktop::board) fn offsetting(&self) -> bool {
        self.scroll.as_ref().is_some_and(|s| s.offset.is_some())
    }

    pub(in crate::desktop::board) fn toggle_scroll_offset(&mut self) {
        if self.primary != Tool::Long || self.scroll_editing() || self.selected.is_none() {
            return;
        }
        if self.offsetting() {
            self.finish_offset(true);
            self.adopt_page(None);
            return;
        }
        if self.scroll.is_none() {
            // Build a paused session without dispatching the first wheel.
            self.begin_scroll(true, None);
        }
        let Some(s) = self.scroll.as_mut() else {
            return;
        };
        let offset = Offset::new(s.area.y, s.live.active(), s.live.auto());
        s.live.pause();
        s.offset = Some(offset);
        s.editing = false;
        s.held = false;
        s.inspect.drag = None;
        s.inspect.locked_pan = None;
        s.inspect.top = s.live.page().viewport() as f32;
        self.copy_error = None;
    }

    pub(super) fn finish_offset(&mut self, resume: bool) {
        let Some(s) = self.scroll.as_mut() else {
            return;
        };
        let Some(offset) = s.offset.take() else {
            return;
        };
        // Returning across existing rows never captures fresh pixels. The
        // resulting viewport includes any rows prepended above the old top.
        if let Err(e) = s.move_offset(self.origin, offset.original) {
            self.copy_error = Some(tr(&e.to_string()).into());
            return;
        }
        if resume && offset.resume && !offset.at_end {
            s.live.resume(offset.auto);
        }
    }

    fn offset_by(&mut self, pixels: i32) {
        if pixels == 0 {
            return;
        }
        let Some(s) = self.scroll.as_mut() else {
            return;
        };
        let limit = s.desktop.h.saturating_sub(s.area.h);
        let top = s.area.y.saturating_add_signed(pixels).min(limit);
        let result = s.move_offset(self.origin, top);
        let Some(offset) = s.offset.as_mut() else {
            return;
        };
        if let Err(e) = result {
            offset.auto = false;
            self.copy_error = Some(tr(&e.to_string()).into());
        } else {
            self.copy_error = None;
            offset.at_end = top == limit && pixels > 0;
            if offset.at_end {
                offset.auto = false;
                offset.remainder = 0.;
            }
        }
    }

    pub(super) fn scroll_offset_wheel(&mut self, delta: i16) {
        if let Some(s) = self.scroll.as_mut()
            && let Some(offset) = s.offset.as_mut()
        {
            let pixels = offset.wheel(delta);
            s.previewed = None;
            self.offset_by(pixels);
        }
    }

    pub(super) fn tick_scroll_offset(&mut self, ui: &mut Ui<'_>, held: bool) {
        let Some(s) = self.scroll.as_mut() else {
            return;
        };
        if let Some(offset) = &mut s.offset
            && offset.auto
        {
            let held = held || s.inspect.drag.is_some();
            let pixels = offset.advance(Instant::now(), s.area.h, held || s.held);
            if !held {
                ui.request_repaint_after(Duration::from_millis(16));
            }
            self.offset_by(pixels);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_offset_uses_elapsed_time_and_preview_holds_do_not_catch_up() {
        let mut state = Offset::new(180, true, true);
        let start = state.last;
        assert_eq!(
            state.advance(start + Duration::from_millis(50), 800, false),
            40
        );
        assert_eq!(state.advance(start + Duration::from_secs(4), 800, true), 0);
        assert_eq!(
            state.advance(start + Duration::from_millis(4050), 800, false),
            40
        );
        let notch = if cfg!(target_os = "macos") { 60 } else { 120 };
        assert_eq!(state.wheel(notch), -96);
        assert!(!state.auto);
        assert_eq!(
            state.advance(start + Duration::from_millis(4100), 800, false),
            0
        );
    }
}
