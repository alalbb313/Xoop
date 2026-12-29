//! Opt-in presentation hints. Only named controls and editing shortcuts can
//! become captions. Never translate text input or inspect another app's text.
use super::Binding;
use crate::i18n::tr;
use cpui::{Bitmap, Color, Font, Rect, Ui};
use image::RgbaImage;
use std::{
    sync::atomic::{AtomicI8, Ordering},
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

const EXPIRE: Duration = Duration::from_millis(1500);
const BURST: Duration = Duration::from_millis(700);
const OFF: i8 = 2;
// Wheel messages pass through the aperture, never reaching CPUI. Keep only
// the most recent direction until the next frame.
static WHEEL: AtomicI8 = AtomicI8::new(OFF);
const LENS_OFF: i8 = i8::MIN;
static LENS_STEPS: AtomicI8 = AtomicI8::new(LENS_OFF);

pub(crate) fn wheel(delta: i16) {
    overlay_wheel(delta);
    // Count native notches once, whether the board owns the pointer or
    // passes it through. CPUI also reports these events while focused.
    if delta != 0 {
        let step = delta.signum() as i8;
        let _ = LENS_STEPS.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            (n != LENS_OFF).then(|| (n + step).clamp(-16, 16))
        });
    }
}

pub(super) fn overlay_wheel(delta: i16) {
    if delta != 0 {
        super::mouse_badge::wheel(delta);
        let _ = WHEEL.try_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
            (v != OFF).then_some(delta.signum() as i8)
        });
    }
}

fn lens_modifier(chord: Option<Binding>) -> u16 {
    let mods = chord.map_or(0, |c| c.mods);
    if mods & MOD_CONTROL != 0 {
        VK_CONTROL
    } else if mods & MOD_ALT != 0 {
        VK_MENU
    } else if mods & MOD_SHIFT != 0 {
        VK_SHIFT
    } else {
        VK_CONTROL
    }
}

pub(super) fn lens_modifier_down(chord: Option<Binding>) -> bool {
    let vk = lens_modifier(chord);
    #[cfg(windows)]
    let down = unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
    #[cfg(unix)]
    let down = super::key_down(vk);
    down
}

#[derive(Default)]
pub(super) struct LensWheel(bool);

impl LensWheel {
    pub(super) fn sample(&mut self, visible: bool, chord: Option<Binding>) -> i8 {
        if !visible {
            self.stop();
            return 0;
        }
        self.0 = true;
        let steps = LENS_STEPS.swap(0, Ordering::Relaxed);
        if matches!(steps, LENS_OFF | 0) {
            return 0;
        }
        // Query only the configured modifier and only on a wheel event.
        // The native callbacks must not block on an X11 round trip.
        if lens_modifier_down(chord) { steps } else { 0 }
    }

    fn stop(&mut self) {
        if self.0 {
            LENS_STEPS.store(LENS_OFF, Ordering::Relaxed);
            self.0 = false;
        }
    }
}

impl Drop for LensWheel {
    fn drop(&mut self) {
        self.stop();
    }
}

#[test]
fn magnifier_wheel_uses_the_bound_modifier_and_defaults_to_control() {
    for (binding, vk) in [
        (None, VK_CONTROL),
        (Binding::session(MOD_CONTROL, 0), VK_CONTROL),
        (Binding::session(MOD_ALT, 0), VK_MENU),
        (Binding::session(MOD_SHIFT, 0), VK_SHIFT),
        (Binding::session(MOD_SHIFT, VK_F4), VK_SHIFT),
        (Binding::session(0, VK_F7), VK_CONTROL),
    ] {
        assert_eq!(lens_modifier(binding), vk);
    }
}

#[derive(Default)]
struct Lines {
    rows: Vec<(String, u32)>,
    last: Option<Instant>,
    restart: Option<String>,
}
impl Lines {
    fn push(&mut self, label: String, now: Instant, wheel: bool) {
        let rapid = self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) <= BURST);
        let prefix = label.ends_with(" + ");
        self.last = Some(now);
        if let Some((prev, count)) = self.rows.last_mut() {
            if *prev == label {
                *count = if rapid && !wheel && !prefix {
                    count.saturating_add(1)
                } else {
                    1
                };
                self.restart = None;
                return;
            }
            if prefix && prev.starts_with(label.as_str()) {
                self.restart = Some(std::mem::replace(prev, label));
                return;
            }
            if prev.ends_with(" + ") && label.starts_with(prev.as_str()) {
                if !prefix {
                    *count = if rapid && self.restart.take().as_ref() == Some(&label) {
                        count.saturating_add(1)
                    } else {
                        1
                    };
                }
                *prev = label;
                return;
            }
        }
        self.restart = None;
        if self.rows.len() == 3 {
            self.rows.remove(0);
        }
        self.rows.push((label, 1));
    }
    fn text(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|(s, n)| {
                if *n == 1 {
                    s.clone()
                } else {
                    format!("{s} ×{n}")
                }
            })
            .collect()
    }
}

// Exclude ordinary typing and AltGr. Only named controls are sampled.
const ACTIONS: &[(u16, &str)] = &[
    (VK_LEFT, "←"),
    (VK_RIGHT, "→"),
    (VK_UP, "↑"),
    (VK_DOWN, "↓"),
    (VK_PRIOR, "Page Up"),
    (VK_NEXT, "Page Down"),
    (VK_HOME, "Home"),
    (VK_END, "End"),
    (VK_ESCAPE, "Esc"),
    (VK_TAB, "Tab"),
    (VK_RETURN, "Enter"),
    (VK_INSERT, "Insert"),
    (VK_DELETE, "Delete"),
    (VK_BACK, "Backspace"),
    (VK_SPACE, "Space"),
    (VK_F1, "F1"),
    (VK_F2, "F2"),
    (VK_F3, "F3"),
    (VK_F4, "F4"),
    (VK_F5, "F5"),
    (VK_F6, "F6"),
    (VK_F7, "F7"),
    (VK_F8, "F8"),
    (VK_F9, "F9"),
    (VK_F10, "F10"),
    (VK_F11, "F11"),
    (VK_F12, "F12"),
];
const EDIT: &[(u16, &str)] = &[
    (VK_A, "A"),
    (VK_C, "C"),
    (VK_X, "X"),
    (VK_V, "V"),
    (VK_Z, "Z"),
    (VK_Y, "Y"),
    (VK_S, "S"),
    (VK_F, "F"),
    (VK_P, "P"),
    (VK_O, "O"),
    (VK_N, "N"),
    (VK_T, "T"),
    (VK_W, "W"),
    (VK_R, "R"),
    (VK_L, "L"),
];
const MOUSE: &[(u16, &str)] = &[
    (VK_LBUTTON, "鼠标左键"),
    (VK_RBUTTON, "鼠标右键"),
    (VK_MBUTTON, "鼠标中键"),
];

fn prefix(mods: u32) -> String {
    [
        (MOD_CONTROL, "Ctrl + "),
        (MOD_SHIFT, "Shift + "),
        (
            MOD_ALT,
            if cfg!(target_os = "macos") {
                "Option + "
            } else {
                "Alt + "
            },
        ),
        (
            MOD_WIN,
            if cfg!(target_os = "macos") {
                "Command + "
            } else {
                "Win + "
            },
        ),
    ]
    .into_iter()
    .filter_map(|(flag, s)| (mods & flag != 0).then_some(s))
    .collect()
}

#[derive(Default)]
struct Keys {
    held: u64,
    mods: u32,
    lines: Lines,
}
impl Keys {
    fn sample(
        &mut self,
        now: Instant,
        bindings: &[Option<Binding>],
        wheel: i8,
        down: impl Fn(u16) -> bool,
    ) -> bool {
        let mut changed = false;
        if self
            .lines
            .last
            .is_some_and(|t| now.saturating_duration_since(t) >= EXPIRE)
        {
            self.lines = Lines::default();
            changed = true;
        }
        let mut mods = 0;
        for (flag, vk) in [
            (MOD_CONTROL, VK_CONTROL),
            (MOD_SHIFT, VK_SHIFT),
            (MOD_ALT, VK_MENU),
            (MOD_WIN, VK_LWIN),
            (MOD_WIN, VK_RWIN),
        ] {
            if down(vk) {
                mods |= flag;
            }
        }
        if mods & !self.mods != 0 {
            self.lines.push(prefix(mods), now, false);
            changed = true;
        }
        self.mods = mods;
        let mut held = 0;
        let shortcut = mods & (MOD_CONTROL | MOD_WIN | MOD_ALT) != 0
            && (mods & (MOD_CONTROL | MOD_ALT)) != (MOD_CONTROL | MOD_ALT)
            && !down(VK_RMENU);
        for (i, &(vk, name)) in MOUSE.iter().chain(ACTIONS).chain(EDIT).enumerate() {
            let pointer = i < MOUSE.len();
            if i >= MOUSE.len() + ACTIONS.len() && !shortcut {
                continue;
            }
            if !down(vk) {
                continue;
            }
            let bit = 1u64 << i;
            held |= bit;
            if self.held & bit != 0
                || bindings
                    .iter()
                    .flatten()
                    .any(|key| key.vk == vk && key.mods == mods)
            {
                continue;
            }
            let label = if pointer {
                tr(name).to_owned()
            } else {
                prefix(mods) + name
            };
            self.lines.push(label, now, false);
            changed = true;
        }
        self.held = held;
        if matches!(wheel, -1 | 1) {
            self.lines.push(
                tr(if wheel > 0 {
                    "滚轮 ↑"
                } else {
                    "滚轮 ↓"
                })
                .to_owned(),
                now,
                true,
            );
            changed = true;
        }
        changed
    }
}

struct Cards {
    rows: Vec<String>,
    right: bool,
    size: (f32, f32),
}
impl cpui::App for Cards {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let (w, h) = self.size;
        ui.canvas(w, h).paint(|p| {
            for (i, s) in self.rows.iter().rev().enumerate() {
                let y = h - 41. - i as f32 * 47.;
                if y < 0. {
                    break;
                }
                let mut font = Font::ui(18.);
                let len = p.measure(font, s);
                if len > w - 28. {
                    font.size *= ((w - 28.) / len.max(1.)).clamp(0.55, 1.);
                }
                let width = (p.measure(font, s).ceil() + 28.).min(w);
                let x = if self.right { w - width } else { 0. };
                p.rounded(Rect::new(x, y, width, 41.), 8., Color::hex(0x1e1e1f));
                p.text(
                    font,
                    (x + 14., y + (41. - font.size * 1.25) * 0.5),
                    s,
                    Color::hex(0xffffff),
                );
            }
        });
    }
}
struct Tile {
    frame: Bitmap,
    offset: (u32, u32),
    native: (i32, i32),
    scale: f32,
    right: bool,
}
impl Cards {
    fn render(&mut self, scale: f32) -> Option<Bitmap> {
        let mut frame = cpui::Offscreen::new_transparent(self.size.0, self.size.1, scale).ok()?;
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        ctx.frame(&mut frame, self);
        let shot = frame.snapshot();
        let mut bytes = Vec::with_capacity(shot.pixels.len() * 4);
        for sample in &shot.pixels {
            let [a, r, g, b] = sample.to_be_bytes();
            let straight =
                |v: u8| ((v as u32 * 255 + a as u32 / 2) / (a.max(1) as u32)).min(255) as u8;
            bytes.extend_from_slice(&[straight(r), straight(g), straight(b), a]);
        }
        Bitmap::from_rgba(shot.width as u32, shot.height as u32, bytes)
    }
}

#[derive(Default)]
pub(super) struct Hud {
    pub side: Option<bool>,
    active: bool,
    keys: Keys,
    tile: Option<Tile>,
    mounted: Option<(usize, i32, i32, u32, u32)>,
}
impl Hud {
    pub fn dismiss(&mut self, ui: &Ui<'_>) {
        let visible = self.tile.is_some();
        self.reset();
        if visible {
            ui.waker().wake();
        }
    }
    fn reset(&mut self) {
        if self.active {
            WHEEL.store(OFF, Ordering::Relaxed);
            self.active = false;
            self.keys = Keys::default();
            self.tile = None;
        }
    }
    pub fn update(
        &mut self,
        ui: &mut Ui<'_>,
        bindings: &[Option<Binding>],
        origin: (i32, i32),
        extent: (u32, u32),
        dpi: f32,
        demo: bool,
    ) {
        let Some(right) = self.side else {
            self.dismiss(ui);
            return;
        };
        if !self.active {
            WHEEL.store(0, Ordering::Relaxed);
            self.active = true;
        }
        let wheel = WHEEL.swap(0, Ordering::Relaxed);
        #[cfg(windows)]
        let changed = self
            .keys
            .sample(Instant::now(), bindings, wheel, |key| unsafe {
                GetAsyncKeyState(i32::from(key)) < 0
            });
        #[cfg(unix)]
        let changed = {
            let keyboard = crate::platform::recording_keys();
            let buttons = crate::platform::desktop_pointer();
            self.keys
                .sample(Instant::now(), bindings, wheel, |key| match key {
                    VK_LBUTTON => buttons.is_some_and(|p| p.2),
                    VK_RBUTTON => buttons.is_some_and(|p| p.3),
                    VK_MBUTTON => buttons.is_some_and(|p| p.4),
                    _ => super::unix::pressed(key, &keyboard),
                })
        };
        ui.request_repaint_after(Duration::from_millis(12));
        if !changed
            && self
                .tile
                .as_ref()
                .is_none_or(|t| t.scale == dpi && t.right == right)
        {
            return;
        }
        self.tile = None;
        ui.waker().wake();
        let margin = ((if demo { 20. } else { 14. }) * dpi).round() as u32;
        let width = (extent.0.saturating_sub(2 * margin) as f32 / dpi).min(420.);
        let count = self.keys.lines.rows.len();
        let height =
            (extent.1.saturating_sub(2 * margin) as f32 / dpi).min(47. * count as f32 - 6.);
        if count == 0 || width < 48. || height < 41. {
            return;
        }
        let mut cards = Cards {
            rows: self.keys.lines.text(),
            right,
            size: (width, height),
        };
        if let Some(frame) = cards.render(dpi) {
            let (w, h) = frame.size();
            let x = if right {
                extent.0.saturating_sub(w + margin)
            } else {
                margin
            };
            let y = extent.1.saturating_sub(h + margin);
            self.tile = Some(Tile {
                frame,
                scale: dpi,
                right,
                offset: (x, y),
                native: (origin.0 + x as i32, origin.1 + y as i32),
            });
        }
    }

    pub fn composite(&self, dst: &mut RgbaImage) {
        let Some(t) = &self.tile else { return };
        let (w, _) = t.frame.size();
        for (i, src) in t.frame.rgba().chunks_exact(4).enumerate() {
            let a = src[3] as u32;
            if a == 0 {
                continue;
            }
            if let Some(pixel) =
                dst.get_pixel_mut_checked(t.offset.0 + i as u32 % w, t.offset.1 + i as u32 / w)
            {
                for (d, s) in pixel.0[..3].iter_mut().zip(src) {
                    *d = ((u32::from(*s) * a + u32::from(*d) * (255 - a) + 127) / 255) as u8;
                }
            }
        }
    }

    // X11 has no per-window capture exclusion. Render into the existing
    // input-transparent board instead of opening an invisible child window.
    #[cfg(target_os = "linux")]
    pub fn canvas_tile(&self) -> Option<(&Bitmap, (i32, i32))> {
        self.tile.as_ref().map(|t| (&t.frame, t.native))
    }

    pub fn sync(&mut self, app: &mut cpui::AppControl<'_>) {
        if cfg!(target_os = "linux") {
            return;
        }
        use super::studio::win;
        let id = win("key-overlay");
        let open = app.windows().contains(&id);
        if let Some(t) = &self.tile {
            if !open {
                let (w, h) = t.frame.size();
                self.mounted = None;
                app.open_window(
                    id,
                    cpui::Options::new("Xoop")
                        .parent(win("board"))
                        .min_size(1., 1.)
                        .size(w as f32 / t.scale, h as f32 / t.scale)
                        .position(t.native.0 as f32 / t.scale, t.native.1 as f32 / t.scale)
                        .focused(false)
                        .click_through(true)
                        .transparent(true)
                        .decorations(false)
                        .always_on_top(true)
                        .skip_taskbar(true)
                        .resizable(false),
                );
            }
        } else if open {
            app.close_window(id);
            self.mounted = None;
        }
    }

    pub fn ui(&mut self, ui: &mut Ui<'_>) {
        #[cfg(windows)]
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let Some(t) = &self.tile else {
            ui.close_window();
            return;
        };
        let (w, h) = t.frame.size();
        if let Some(hwnd) = super::window_hwnd(ui) {
            let mount = (hwnd as usize, t.native.0, t.native.1, w, h);
            if self.mounted != Some(mount) {
                #[cfg(unix)]
                {
                    use raw_window_handle::HasWindowHandle;
                    if let Ok(handle) = ui.window_handle() {
                        let bounds = crate::layout::Rect::new(
                            t.native.0 as f32,
                            t.native.1 as f32,
                            w as f32,
                            h as f32,
                        );
                        let _ = crate::platform::overlay(handle.as_raw(), bounds);
                    }
                }
                #[cfg(windows)]
                unsafe {
                    let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                    SetWindowLongW(
                        hwnd,
                        GWL_EXSTYLE,
                        ((style | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW)
                            & !WS_EX_APPWINDOW) as i32,
                    );
                    if SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        t.native.0,
                        t.native.1,
                        w as i32,
                        h as i32,
                        SWP_NOACTIVATE,
                    ) == 0
                    {
                        return;
                    }
                }
                if !super::capture::exclude_overlay(hwnd) {
                    return;
                }
                self.mounted = Some(mount);
                ui.request_repaint();
            }
            let (width, height) = ui.window_size();
            ui.image(&t.frame).size(width, height);
        }
    }
}
impl Drop for Hud {
    fn drop(&mut self) {
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn held_controls_and_repeated_combinations_are_distinct() {
        let mut keys = Keys::default();
        let now = Instant::now();
        for (i, pressed) in [
            &[VK_CONTROL][..],
            &[VK_CONTROL, VK_C],
            &[VK_CONTROL, VK_C],
            &[],
            &[VK_CONTROL],
            &[VK_CONTROL, VK_C],
        ]
        .into_iter()
        .enumerate()
        {
            keys.sample(now + Duration::from_millis(i as u64 * 40), &[], 0, |key| {
                pressed.contains(&key)
            });
        }
        assert_eq!(keys.lines.text(), vec!["Ctrl + C ×2"]);
        keys.sample(now + Duration::from_secs(2), &[], 0, |_| false);
        assert!(keys.lines.rows.is_empty());
    }
    #[test]
    fn no_printable_text_or_recorder_shortcuts_are_displayed() {
        let mut keys = Keys::default();
        let blocked = Binding { vk: VK_F2, mods: 0 };
        keys.sample(Instant::now(), &[Some(blocked)], 0, |key| {
            matches!(key, VK_F2 | VK_C | VK_A)
        });
        assert!(keys.lines.rows.is_empty());
    }
    #[test]
    fn limit_three_and_never_count_wheel_bursts() {
        let mut lines = Lines::default();
        let now = Instant::now();
        for s in ["a", "b", "c", "wheel", "wheel"] {
            lines.push(s.into(), now, s == "wheel");
        }
        assert_eq!(lines.text(), vec!["b", "c", "wheel"]);
    }
}
