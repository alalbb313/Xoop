//! Use the same main and property rows as the capture editor. Keep the
//! image and its tool window independent so a small pin remains drawable.
use super::{AppControl, Command, Pin, PinAction, Pins, Point, Ui, Window, panel};
use cpui::Rect;

pub(super) fn window(owner: Window) -> Window {
    Window::named(("xoop-pin-tools", owner))
}

fn anchor(
    (x, y): Point,
    (w, h): Point,
    (width, height): Point,
    align: u8,
    screen: Option<Rect>,
) -> Point {
    // WinPin::layoutTools puts the stack below, then above, then inside.
    let mut left = x + match align {
        0 => 0.,
        2 => (w - width) * 0.5,
        _ => w - width,
    };
    let mut top = y + h + 5.;
    if let Some(area) = screen {
        left = left.clamp(area.x, area.x + (area.w - width).max(0.));
        if top + height > area.y + area.h {
            top = if y - 5. - height >= area.y {
                y - 5. - height
            } else {
                y + h - height - 5.
            };
        }
        top = top.clamp(area.y, area.y + (area.h - height).max(0.));
    }
    (left, top)
}

#[derive(Default)]
pub(super) struct Palette {
    pub mounted: bool,
    position: Option<Point>,
    user_placed: bool,
    screen: Option<Rect>,
}
impl Palette {
    fn available(&self) -> Point {
        self.screen.map_or((1000., 540.), |r| (r.w, r.h))
    }
}

impl Pin {
    pub(super) fn position_tools(&mut self, ui: &Ui<'_>) {
        if !self.ink.editing() || self.palette.user_placed {
            return;
        }
        let Some(origin) = self.position else {
            return;
        };
        self.palette.screen = ui.window_monitor().map(|m| m.work_area);
        let (panel, _) = self.ink.measures(self.palette.available());
        let target = anchor(
            origin,
            self.size,
            panel,
            self.ink.style().align,
            self.palette.screen,
        );
        if self.palette.position != Some(target) {
            self.palette.position = Some(target);
            ui.waker().wake();
        }
    }

    pub(super) fn palette_ui(&mut self, ui: &mut Ui<'_>) -> Option<Command> {
        if !self.ink.editing() {
            return None;
        }
        if self.palette.user_placed {
            self.palette.screen = ui.window_monitor().map(|m| m.work_area);
        }
        let available = self.palette.available();
        let event = self
            .ink
            .controls(ui, available, &mut self.view.border, &mut self.view.opacity);
        if self.ink.editing() {
            let (panel, (w, h)) = self.ink.measures(available);
            let current = ui.window_size();
            if (current.0 - w).abs() > 0.75 || (current.1 - h).abs() > 0.75 {
                ui.set_window_size(w, h);
                ui.request_repaint();
            }
            if !self.palette.user_placed
                && let Some(origin) = self.position
            {
                let (x, y) = anchor(
                    origin,
                    self.size,
                    panel,
                    self.ink.style().align,
                    self.palette.screen,
                );
                self.palette.position = Some((x, y));
                if ui
                    .window_position()
                    .is_none_or(|(a, b)| (a - x).abs() >= 1. || (b - y).abs() >= 1.)
                {
                    ui.set_window_position(x, y);
                }
            }
        }
        match event {
            Some(PinAction::Drag) => {
                self.palette.user_placed = true;
                self.palette.position = None;
                ui.drag_window();
                None
            }
            Some(PinAction::Copy) => Some(Command::Copy),
            Some(PinAction::Save) => Some(Command::Save),
            None => None,
        }
    }
}

impl Pins {
    pub(super) fn sync_palettes(&mut self, app: &mut AppControl<'_>) {
        for (id, pin) in &mut self.open {
            let tools = window(*id);
            let alive = app.windows().contains(id);
            let visible = !self.hidden && self.focus.is_none_or(|focused| focused == *id);
            if !alive || !pin.ink.editing() {
                if pin.palette.mounted {
                    app.close_window(tools);
                    if alive && visible {
                        app.focus_window(*id);
                    }
                    pin.palette = Palette::default();
                }
            } else if pin.palette.mounted {
                // Alt+F4 on the palette behaves like Escape on the pin.
                if !app.windows().contains(&tools) {
                    pin.ink.finish(false);
                    pin.palette = Palette::default();
                }
            } else if visible {
                let (_, (w, h)) = pin.ink.measures(pin.palette.available());
                let mut options = panel("编辑贴图", w, h)
                    .parent(*id)
                    .decorations(false)
                    .transparent(true)
                    .resizable(false)
                    .skip_taskbar(true)
                    .focused(false)
                    .min_size(1., 1.);
                if let Some((x, y)) = pin.palette.position {
                    options = options.position(x, y);
                }
                app.open_window(tools, options);
                pin.palette.mounted = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn palette_tracks_tiny_pins_and_avoids_the_taskbar() {
        let screen = Some(Rect::new(-900., -10., 900., 640.));
        let panel = (648., 92.);
        assert_eq!(
            anchor((-890., 12.), (20., 40.), panel, 1, screen),
            (-900., 57.)
        );
        assert_eq!(
            anchor((-40., 550.), (30., 65.), panel, 1, screen),
            (-658., 453.)
        );
        assert_eq!(
            anchor((-900., -10.), (900., 640.), panel, 1, screen),
            (-648., 533.)
        );
        assert_eq!(
            anchor((31., 50.), (700., 300.), panel, 1, None),
            (83., 355.)
        );
        assert_eq!(
            anchor((31., 50.), (700., 300.), panel, 0, None),
            (31., 355.)
        );
        assert_eq!(
            anchor((31., 50.), (700., 300.), panel, 2, None),
            (57., 355.)
        );
    }
}
