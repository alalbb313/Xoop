//! A separate CPUI panel lets a keybind picker extend beyond the settings
//! window. Both presentations share the same editor, search and selection.
use super::*;
fn popup_bounds(
    anchor: Point<Pixels>,
    parent: Bounds<Pixels>,
    work: Bounds<Pixels>,
) -> Bounds<Pixels> {
    // Translate the local anchor into the monitor work area before flipping.
    let relative = point(
        parent.origin.x + anchor.x - work.origin.x,
        parent.origin.y + anchor.y - work.origin.y,
    );
    let offset = sheets::panel_origin(Some(relative), work.size);
    // A row's center can land between points. AppKit expands a fractional
    // frame outwards on a 1x display, adding a pixel to the 300 pt picker.
    let origin = point(
        (work.origin.x + offset.x).floor(),
        (work.origin.y + offset.y).floor(),
    );
    Bounds::new(
        origin,
        size(px(sheets::PICKER_SIDE), px(sheets::PICKER_SIDE)),
    )
}

impl Settings {
    pub(super) fn detach_picker(&mut self, anchor: Point<Pixels>, parent: &Window, cx: &mut App) {
        let Some(display) = parent.display(cx) else {
            return;
        };
        let Some(picker) = self.ui.picker.as_mut() else {
            return;
        };
        let bounds = popup_bounds(anchor, parent.bounds(), display.visible_bounds());
        picker.window_token = Some(std::rc::Rc::new(()));
        cx.commands.popup.set(Some(bounds));
        cx.notify();
    }
    pub(in crate::app) fn detached(&self) -> bool {
        self.ui
            .picker
            .as_ref()
            .is_some_and(|p| p.window_token.is_some())
    }
    pub(in crate::app) fn dismiss_popup(&mut self) {
        if self.detached() {
            self.close_picker();
        }
    }
    pub(in crate::app) fn popup_view(&mut self, w: &Window, cx: &mut App) -> Div {
        let root = div()
            .relative()
            .size_full()
            .font_weight(FontWeight::MEDIUM)
            .text_size(px(13.))
            .line_height(px(16.))
            .text_color(self.tone(0x202026, 0xe7e7e8))
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up));
        if let Some(picker) = &self.ui.picker {
            root.child(self.picker_panel(picker, w.viewport_size(), cx))
        } else {
            root
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, point, popup_bounds, px, size};
    #[test]
    fn fractional_row_center_keeps_picker_on_whole_points() {
        let parent = Bounds::new(point(1144., 382.), size(1152., 652.));
        let work = Bounds::new(point(0., 25.), size(3440., 1415.));
        let p = popup_bounds(point(264., 529.5), parent, work);
        assert_eq!(p.origin, point(1392., 927.));
        assert_eq!(p.size, size(300., 300.));
    }

    #[test]
    fn native_panel_uses_screen_work_area_and_can_cross_parent_edges() {
        let parent = Bounds::new(point(px(554.), px(212.)), size(px(1152.), px(652.)));
        let work = Bounds::new(point(px(0.), px(25.)), size(px(1920.), px(1155.)));
        for row in [164., 364., 614.] {
            let p = popup_bounds(point(px(264.), px(row)), parent, work);
            assert_eq!(p.origin, point(px(802.), px(212. + row + 16.)));
            assert!(p.bottom() <= work.bottom());
        }
        let work = Bounds::new(point(px(0.), px(25.)), size(px(1920.), px(980.)));
        let p = popup_bounds(point(px(264.), px(614.)), parent, work);
        assert_eq!(p.origin, point(px(802.), px(510.)));
    }
}
