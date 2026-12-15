//! A separate GPUI panel lets a keybind picker extend beyond the settings
//! window. Both presentations share the same editor, search and selection.
use super::*;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSView, NSWindow, NSWindowAnimationBehavior, NSWindowOrderingMode, NSWindowStyleMask,
};
use std::rc::Rc;

struct ActionPanel {
    owner: WeakEntity<Settings>,
    token: Rc<()>,
}

fn current(owner: &Settings, token: &Rc<()>) -> bool {
    owner
        .ui
        .picker
        .as_ref()
        .and_then(|p| p.window_token.as_ref())
        .is_some_and(|id| Rc::ptr_eq(id, token))
}

fn popup_bounds(
    anchor: Point<Pixels>,
    parent: Bounds<Pixels>,
    work: Bounds<Pixels>,
) -> Bounds<Pixels> {
    // All three GPUI coordinate spaces here are local to the same display.
    let relative = parent.origin + anchor - work.origin;
    let origin = work.origin + sheets::panel_origin(Some(relative), work.size);
    Bounds::new(
        origin,
        size(px(sheets::PICKER_SIDE), px(sheets::PICKER_SIDE)),
    )
}

fn appkit_window(window: &Window) -> Option<Retained<NSWindow>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
        return None;
    };
    // SAFETY: GPUI passes a live AppKit view on the main thread. The borrow
    // ends before returning to the window event loop.
    let view = unsafe { raw.ns_view.cast::<NSView>().as_ref() };
    view.window()
}

fn prepare_panel(window: &Window, host: Option<Retained<NSWindow>>) {
    if let Some(panel) = appkit_window(window) {
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        panel.setStyleMask(NSWindowStyleMask::NonactivatingPanel);
        panel.setOpaque(false);
        panel.setHasShadow(true);
        panel.setHidesOnDeactivate(true);
        panel.setExcludedFromWindowsMenu(true);
        if let Some(host) = host
            && host.isVisible()
            && panel.parentWindow().is_none()
        {
            // SAFETY: Both windows are retained on the main thread. The fresh
            // panel is distinct from the host and has no existing parent.
            unsafe { host.addChildWindow_ordered(&panel, NSWindowOrderingMode::Above) };
        }
    }
}

fn dismiss_panel(window: &mut Window) {
    if let Some(panel) = appkit_window(window)
        && let Some(host) = panel.parentWindow()
    {
        host.removeChildWindow(&panel);
    }
    window.remove_window();
}

impl Settings {
    pub(super) fn detach_picker(&mut self, anchor: Point<Pixels>, parent: &Window, cx: &mut Cx) {
        let Some(display) = parent.display(cx) else {
            return;
        };
        let Some(picker) = self.ui.picker.as_mut() else {
            return;
        };
        let token = Rc::new(());
        picker.window_token = Some(token.clone());
        let bounds = popup_bounds(anchor, parent.bounds(), display.visible_bounds());
        let host = appkit_window(parent);
        let owner = cx.entity();
        let panel_id = token.clone();
        let task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                display_id: Some(display.id()),
                titlebar: None,
                focus: true,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            },
            move |w, cx| {
                prepare_panel(w, host);
                owner.read(cx).focus.clone().focus(w, cx);
                cx.new(|cx: &mut Context<ActionPanel>| {
                    cx.observe_in(&owner, w, |panel, owner, w, cx| {
                        if current(owner.read(cx), &panel.token) {
                            cx.notify();
                        } else {
                            dismiss_panel(w);
                        }
                    })
                    .detach();
                    cx.observe_window_activation(w, |panel, w, cx| {
                        if !w.is_window_active() {
                            let _ = panel.owner.update(cx, |s, cx| {
                                if current(s, &panel.token) {
                                    s.close_picker();
                                    cx.notify();
                                }
                            });
                            dismiss_panel(w);
                        }
                    })
                    .detach();
                    ActionPanel {
                        owner: owner.downgrade(),
                        token: panel_id,
                    }
                })
            },
        );
        cx.spawn(async move |owner, cx| {
            if task.await.is_err() {
                // A failed native panel must leave the in-window fallback usable.
                let _ = owner.update(cx, |s, cx| {
                    if current(s, &token) {
                        if let Some(picker) = &mut s.ui.picker {
                            picker.window_token = None;
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
}

impl Render for ActionPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div()
            .relative()
            .size_full()
            .font_weight(FontWeight::MEDIUM)
            .text_size(px(13.))
            .line_height(px(16.));
        let Some(owner) = self
            .owner
            .upgrade()
            .filter(|s| current(s.read(cx), &self.token))
        else {
            dismiss_panel(w);
            return root;
        };
        root = owner.update(cx, |s, cx| {
            let picker = s.ui.picker.as_ref().unwrap();
            root.track_focus(&s.focus)
                .text_color(s.tone(0x202026, 0xe7e7e8))
                .on_key_down(cx.listener(Settings::key_down))
                .on_key_up(cx.listener(Settings::key_up))
                .child(s.picker_panel(picker, w.viewport_size(), cx))
        });
        root
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, point, popup_bounds, px, size};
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
