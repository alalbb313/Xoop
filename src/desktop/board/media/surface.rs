//! A recording crop has two independent surfaces on Windows. The board keeps
//! the toolbar's hit rectangles. This owned window only displays the artwork.
use super::*;
use crate::desktop::studio::win;
use cpui::Options;

#[derive(Clone, Copy, PartialEq)]
struct Placement {
    bounds: [i32; 4],
    dpi: f32,
}

impl Placement {
    fn options(self) -> Options {
        let [x, y, w, h] = self.bounds;
        Options::new("Xoop")
            .parent(win("board"))
            .min_size(1., 1.)
            .size(w as f32 / self.dpi, h as f32 / self.dpi)
            .position(x as f32 / self.dpi, y as f32 / self.dpi)
            .focused(false)
            .decorations(false)
            .resizable(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .transparent(true)
            .click_through(true)
    }
}

fn crop_view(full: Region, crop: Region, (w, h): Point) -> View {
    // Marks are in desktop bitmap pixels. The child can have a different
    // monitor DPI from the board, including across a negative screen origin.
    let scale = (w / crop.w as f32, h / crop.h as f32);
    View {
        bounds: Rect::new(
            -(crop.x as f32) * scale.0,
            -(crop.y as f32) * scale.1,
            full.w as f32 * scale.0,
            full.h as f32 * scale.1,
        ),
        scale,
    }
}

impl Board {
    fn paint_video_surface(&mut self, ui: &mut Ui<'_>, crop: Region, dpi: f32) {
        let (w, h) = ui.window_size();
        if w <= 0. || h <= 0. {
            return;
        }
        let view = crop_view(self.full(), crop, (w, h));
        ui.container(Style::stack().fill()).children(|ui| {
            self.paint_annotations(ui, view, false);
            // The effects sampler and encoder share desktop-relative points.
            // Translate their paint origin, never the recorded pointer path.
            let r = view.bounds;
            let desktop = View {
                bounds: Rect::new(0., 0., r.w, r.h),
                ..view
            };
            ui.container(Style::stack().absolute().left(r.x).top(r.y).size(r.w, r.h))
                .children(|ui| self.demo_fx(ui, desktop, None));
            selection::border(
                ui,
                Rect::new(0., 0., w, h),
                false,
                0.,
                false,
                dpi * view.scale.0,
                self.capture_border,
            );
        });
    }
}

#[cfg(windows)]
pub(super) use native::Surface;

#[cfg(windows)]
mod native {
    use super::*;
    use crate::desktop::window_hwnd;
    use cpui::AppControl;
    use windows_sys::Win32::{
        Foundation::{HWND, RECT},
        Graphics::{
            Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute},
            Gdi::InvalidateRect,
        },
        UI::WindowsAndMessaging::*,
    };

    #[derive(Default)]
    pub(in crate::desktop::board::media) struct Surface {
        target: Option<Placement>,
        opening: bool,
        mounted: Option<(usize, usize)>,
        failed: bool,
    }

    fn passive_style(style: u32) -> u32 {
        (style | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW)
            & !WS_EX_APPWINDOW
    }

    fn prepare(hwnd: HWND, owner: HWND, first: bool) -> bool {
        // HTTRANSPARENT alone would only pass hits within our own GUI
        // thread. Set both layered styles before presenting any visible ink.
        unsafe {
            if GetWindow(hwnd, GW_OWNER) != owner {
                return false;
            }
            let current = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let wanted = passive_style(current);
            if current != wanted {
                SetWindowLongW(hwnd, GWL_EXSTYLE, wanted as i32);
                if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 != wanted {
                    return false;
                }
            }
            if first {
                let off = 1i32;
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_TRANSITIONS_FORCEDISABLED as _,
                    (&raw const off).cast(),
                    size_of::<i32>() as u32,
                );
            }
            // The encoder composites the marks once. Never show an unprotected
            // surface that would burn in the green frame or duplicate the ink.
            if first || current != wanted {
                let mut affinity = WDA_NONE;
                if !capture::exclude_overlay(hwnd)
                    || (GetWindowDisplayAffinity(hwnd, &mut affinity) != 0
                        && affinity != WDA_EXCLUDEFROMCAPTURE)
                {
                    return false;
                }
            }
        }
        true
    }

    fn place(hwnd: HWND, strip: Option<HWND>, changed: bool, [x, y, w, h]: [i32; 4]) -> bool {
        let mut r = RECT::default();
        unsafe {
            if !changed
                && GetWindowRect(hwnd, &mut r) != 0
                && [r.left, r.top, r.right - r.left, r.bottom - r.top] == [x, y, w, h]
            {
                return true;
            }
            SetWindowPos(
                hwnd,
                strip.unwrap_or(HWND_TOPMOST),
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            ) != 0
        }
    }

    impl Board {
        pub(in crate::desktop::board) fn video_surface_active(&self) -> bool {
            self.media.surface.target.is_some() && !self.media.surface.failed
        }

        pub(in crate::desktop::board::media) fn update_video_surface(
            &mut self,
            ui: &Ui<'_>,
            view: View,
            live: bool,
        ) {
            let target = if live && self.dock.through {
                self.selected.zip(self.screen_rect()).map(|(crop, bounds)| {
                    let monitor = self.dock.screen(ui.window_size(), false, view.rect(crop));
                    Placement {
                        bounds,
                        dpi: monitor.scale / view.scale.0,
                    }
                })
            } else {
                None
            };
            let state = &mut self.media.surface;
            if state.target != target {
                state.target = target;
                state.failed = false;
                ui.waker().wake();
            }
            if let Some((id, _)) = state.mounted {
                let hwnd = id as HWND;
                let owned = unsafe { GetWindow(hwnd, GW_OWNER) } == self.mounted as HWND;
                // The board owns edits, recording samples and shortcuts.
                // Never send updates to a destroyed or recycled handle.
                if target.is_some()
                    && owned
                    && unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) } != 0
                {
                    return;
                }
                if owned {
                    unsafe { ShowWindow(hwnd, SW_HIDE) };
                }
                state.mounted = None;
                if target.is_some() {
                    state.failed = true;
                    ui.waker().wake();
                }
            }
        }

        pub(in crate::desktop) fn sync_video_surface(&mut self, app: &mut AppControl<'_>) {
            let id = win("video-surface");
            let open = app.windows().contains(&id);
            let state = &mut self.media.surface;
            if let Some(target) = state.target.filter(|_| !state.failed) {
                if open {
                    state.opening = false;
                } else if state.opening || state.mounted.is_some() {
                    state.failed = true;
                    app.waker().wake();
                } else {
                    state.opening = true;
                    app.open_window(id, target.options());
                }
            } else {
                if open {
                    app.close_window(id);
                }
                state.opening = false;
                state.mounted = None;
            }
        }

        pub(in crate::desktop) fn video_surface_ui(&mut self, ui: &mut Ui<'_>) {
            let Some(target) = self
                .media
                .surface
                .target
                .filter(|_| !self.media.surface.failed)
            else {
                ui.close_window();
                return;
            };
            let Some(crop) = self
                .selected
                .filter(|_| self.dock.through && self.video_desktop_open())
            else {
                ui.close_window();
                return;
            };
            let owner = self.mounted as HWND;
            let strip = self.bar_host.strip_window(owner);
            let state = &mut self.media.surface;
            let Some(hwnd) = window_hwnd(ui) else {
                state.failed = true;
                ui.close_window();
                ui.waker().wake();
                return;
            };
            let mount = (hwnd as usize, strip.map_or(0, |h| h as usize));
            let first = state.mounted.is_none_or(|(id, _)| id != mount.0);
            if !prepare(hwnd, owner, first)
                || !place(hwnd, strip, state.mounted != Some(mount), target.bounds)
            {
                unsafe { ShowWindow(hwnd, SW_HIDE) };
                state.failed = true;
                state.mounted = None;
                ui.close_window();
                ui.waker().wake();
                return;
            }
            state.mounted = Some(mount);
            self.paint_video_surface(ui, crop, target.dpi);
        }
    }

    #[test]
    fn paint_window_never_takes_pointer_focus_or_a_taskbar_slot() {
        let input = WS_EX_APPWINDOW | WS_EX_TOPMOST;
        let style = passive_style(input);
        assert_eq!(style & WS_EX_APPWINDOW, 0);
        for flag in [
            WS_EX_LAYERED,
            WS_EX_TRANSPARENT,
            WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST,
        ] {
            assert_ne!(style & flag, 0);
        }
        assert_eq!(passive_style(style), style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Preview(Board);
    impl cpui::App for Preview {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let crop = self.0.selected.unwrap();
            let dpi = ui.scale_factor();
            self.0.paint_video_surface(ui, crop, dpi);
        }
    }

    #[test]
    fn crop_is_passive_at_negative_origins_and_mixed_dpi() {
        let full = Region {
            x: 0,
            y: 0,
            w: 4480,
            h: 1440,
        };
        let crop = Region {
            x: 2000,
            y: 110,
            w: 1185,
            h: 870,
        };
        for dpi in [1., 1.25, 1.5, 1.75, 2.] {
            let opt = Placement {
                bounds: [-560, -130, 1185, 870],
                dpi,
            }
            .options();
            assert!(opt.transparent && opt.click_through && !opt.focused && opt.always_on_top);
            let view = crop_view(full, crop, (1185. / dpi, 870. / dpi));
            let r = view.rect(crop);
            assert_eq!((r.x, r.y), (0., 0.));
            let (x, y) = view.screen((2560., 240.));
            assert!((x * dpi - 560.).abs() < 0.001 && (y * dpi - 130.).abs() < 0.001);
        }
    }

    #[test]
    fn passive_surface_shows_ink_and_border_without_replaying_desktop_or_recording_border() {
        let base = Rgba([40, 90, 150, 255]);
        let mut b = Board::new(
            Shot {
                x: -800,
                y: -120,
                rgba: RgbaImage::from_pixel(800, 600, base),
            },
            Action::Video,
            false,
        )
        .unwrap();
        let area = Region {
            x: 100,
            y: 120,
            w: 400,
            h: 240,
        };
        b.select(area);
        b.configure_toolbar(&crate::desktop::ToolsConfig {
            capture_border_color: 0xe73566,
            ..Default::default()
        });
        let size = (800., 600.);
        let view = View::new(size, b.full(), false, 0.);
        b.command(Tool::Pen);
        b.begin(view, &Toolbar::new(&b, size), (160., 200.));
        b.motion(view, (360., 200.));
        b.finish(None);
        b.video_command(Tool::Through);
        assert!(b.dock.through);
        let mut app = Preview(b);
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut target = cpui::Offscreen::new_transparent(320., 192., 1.25).unwrap();
        ctx.frame(&mut target, &mut app);
        let screen = target.snapshot();
        assert_eq!(screen.pixels[120 * 400] & 0xFFFFFF, 0xe73566);
        let alpha = |x: usize, y: usize| screen.pixels[y * 400 + x] >> 24;
        for (x, y) in [(0, 120), (399, 120), (200, 0), (200, 239), (150, 80)] {
            assert!(alpha(x, y) > 0);
        }
        assert_eq!(alpha(200, 150), 0);
        let pixels = app
            .0
            .recording_frame(Some(RgbaImage::from_pixel(400, 240, base)))
            .unwrap();
        assert_eq!(pixels[(0, 120)], base);
        assert_ne!(pixels[(150, 80)], base);
        assert_eq!(pixels[(200, 150)], base);
    }
}
