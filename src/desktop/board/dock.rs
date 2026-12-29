//! Placement is relative to the monitor's work area, never the bounding
//! box of the virtual desktop. Store native geometry once per frozen canvas.
use super::*;
use crate::desktop::{Binding, DemoKey, hotkeys::SessionBindings};

#[derive(Clone, Copy, Debug)]
pub(super) struct Screen {
    pub bounds: Rect,
    pub work: Rect,
    pub scale: f32,
}

impl Screen {
    pub fn fit(self, p: Point, w: f32, h: f32) -> Rect {
        let work = self.work;
        Rect::new(
            p.0.clamp(work.x, (work.right() - w).max(work.x)),
            p.1.clamp(work.y, (work.bottom() - h).max(work.y)),
            w,
            h,
        )
    }

    pub fn placement(self, sel: Rect, w: f32, h: f32, left: f32, demo: bool) -> Rect {
        let a = self.work;
        let s = self.scale;
        let bottom = sel.bottom();
        let pos = if demo {
            (a.x + (a.w - w) * 0.5, a.y + 12. * s)
        } else if bottom + 4. * s + h <= a.bottom() {
            (left, bottom + 4. * s)
        } else if sel.y - 4. * s - h >= a.y {
            (left, sel.y - 4. * s - h)
        } else {
            (left, bottom.min(a.bottom()) - h - 15. * s)
        };
        self.fit(pos, w, h)
    }
}

// ToolbarChrome::preferTipDown. Use a single rule for annotation,
// whiteboard, album and recording panels, including offset work areas.
pub(super) fn below(work: Rect, bar: Rect, need: f32, prefer_below: bool) -> bool {
    let above = bar.y - work.y;
    let below = work.bottom() - bar.bottom();
    if prefer_below {
        below >= need || (above < need && below >= above)
    } else {
        above < need && (below >= need || below > above)
    }
}

#[derive(Default)]
pub(super) struct Dock {
    pub screens: Vec<Screen>,
    pub hidden: bool,
    pub through: bool,
    pub collapsed: bool,
    pub fold_after: Option<Instant>,
    pub edge: u8,
    pub(super) pending_edge: bool,
    pub initial_tool: bool,
    pub attached: bool,
    pub last_size: Option<Point>,
    #[cfg(windows)]
    pub keys: native::Session,
    pub shortcuts: SessionBindings,
    pub queued: u16,
}

impl Dock {
    pub fn screen(&self, size: Point, primary: bool, region: Rect) -> Screen {
        let all = Rect::new(0., 0., size.0, size.1);
        let fallback = Screen {
            bounds: all,
            work: all,
            scale: 1.,
        };
        if primary {
            return self.screens.first().copied().unwrap_or(fallback);
        }
        let score = |s: &Screen| {
            let r = s.bounds.intersect(region);
            if r.w > 0. && r.h > 0. {
                return r.w * r.h;
            }
            let dx = (s.bounds.x - region.right())
                .max(region.x - s.bounds.right())
                .max(0.);
            let dy = (s.bounds.y - region.bottom())
                .max(region.y - s.bounds.bottom())
                .max(0.);
            -(1. + dx * dx + dy * dy)
        };
        self.screens
            .iter()
            .max_by(|a, b| score(a).total_cmp(&score(b)))
            .copied()
            .unwrap_or(fallback)
    }
    pub fn detach(&mut self) {
        self.attached = false;
        self.collapsed = false;
        self.fold_after = None;
    }
    fn snap(&mut self, size: Point, r: Rect) -> Point {
        self.detach();
        if self.edge == 2 {
            return (r.x, r.y);
        }
        let screen = self.screen(size, false, r);
        let hide = self.edge == 1;
        let a = if hide { screen.bounds } else { screen.work };
        let gap = if hide { 0. } else { 12. * screen.scale };
        let top = r.y - a.y <= a.bottom() - r.bottom();
        self.attached = hide;
        self.collapsed = hide;
        let y = if top {
            a.y + gap
        } else {
            a.bottom() - gap - r.h
        };
        (
            r.x.clamp(a.x, (a.right() - r.w).max(a.x)),
            y.clamp(a.y, (a.bottom() - r.h).max(a.y)),
        )
    }
    pub fn strip(&self, size: Point, pos: Point, w: f32, h: f32) -> Rect {
        let r = Rect::new(pos.0, pos.1, w, h);
        let s = self.screen(size, false, r);
        let inset = 4. * s.scale;
        let y = if (pos.1 - s.bounds.y).abs() < 1. {
            pos.1
        } else {
            r.bottom() - inset
        };
        Rect::new(pos.0, y, w, inset)
    }
    fn watch(&mut self, now: Instant, over: bool) -> bool {
        if over {
            self.fold_after = None;
            return std::mem::take(&mut self.collapsed);
        }
        if !self.collapsed
            && now
                >= *self
                    .fold_after
                    .get_or_insert(now + Duration::from_millis(150))
        {
            self.collapsed = true;
            self.fold_after = None;
            return true;
        }
        false
    }
}

impl Board {
    pub(in crate::desktop) fn configure_demo(&mut self, cfg: &super::super::ToolsConfig) {
        // A recording started inside an ordinary capture uses the same effects
        // and temporary bindings as a recording on the presentation canvas.
        self.configure_capture(cfg);
        if !self.demo {
            self.media.system = true;
            return;
        }
        if cfg.demo_magnifier {
            self.laser.toggle_magnifier();
        }
        self.tool = match cfg.demo_tool {
            1 => Tool::Pen,
            2 => Tool::Move,
            _ => Tool::Laser,
        };
        self.dock.initial_tool = true;
        match cfg.demo_background {
            super::super::CanvasBackground::Desktop => {}
            super::super::CanvasBackground::White => self.initial_whiteboard(true),
            super::super::CanvasBackground::Black => self.initial_whiteboard(false),
        }
    }

    pub(super) fn configure_recording(&mut self, cfg: &super::super::ToolsConfig) {
        self.configure_shortcuts(cfg.demo_hotkeys);
        let edge = cfg.demo_edge.min(2);
        if self.dock.edge != edge {
            self.dock.detach();
            self.dock.edge = edge;
            // Only the demo canvas docks at launch. The recorder follows
            // the selection until the user actually drags its grip.
            self.dock.pending_edge = self.demo && edge != 2;
        }
        self.media.configure(cfg);
    }

    fn configure_shortcuts(&mut self, bindings: SessionBindings) {
        let shortcuts = if self.media.modal() || self.file {
            SessionBindings::default()
        } else if self.demo {
            let mut demo = bindings;
            demo[DemoKey::ScrollOffset as usize] = None;
            demo
        } else if self.primary == Tool::Long {
            let mut capture = SessionBindings::default();
            capture[DemoKey::ScrollOffset as usize] = bindings[DemoKey::ScrollOffset as usize];
            capture
        } else {
            let mut video = SessionBindings::default();
            for key in [DemoKey::Through, DemoKey::Record, DemoKey::Magnifier] {
                video[key as usize] = bindings[key as usize];
            }
            video
        };
        if self.dock.shortcuts != shortcuts {
            self.release_session_hotkeys();
            self.dock.shortcuts = shortcuts;
        }
    }

    pub(in crate::desktop) fn release_session_hotkeys(&mut self) {
        self.dock.queued = 0;
        #[cfg(windows)]
        self.dock.keys.release_shortcuts();
    }

    pub(in crate::desktop) fn tap_binding(&self) -> Option<Binding> {
        self.dock.shortcuts[DemoKey::Magnifier as usize]
            .filter(|b| b.vk == 0 && self.has_session() && !self.file && !self.media.modal())
    }

    pub(super) fn has_session(&self) -> bool {
        self.demo
            || self.selected.is_some()
                && (self.primary == Tool::Record
                    || self.primary == Tool::Long && !self.scroll_editing())
    }

    #[cfg(unix)]
    pub(in crate::desktop) fn session_bindings(
        &mut self,
        bindings: SessionBindings,
    ) -> Option<SessionBindings> {
        // The F2 shortcut opens the non-modal recorder strip. Keep the
        // session bindings active so the same key can pause and resume.
        if !self.has_session() || self.file || self.media.modal() {
            return None;
        }
        self.configure_shortcuts(bindings);
        Some(self.dock.shortcuts)
    }

    pub(in crate::desktop) fn demo_shortcut(&mut self, chord: Binding) -> bool {
        if self.has_session()
            && !self.file
            && !self.media.modal()
            && let Some(i) = self.dock.shortcuts.iter().position(|k| *k == Some(chord))
        {
            self.dock.queued |= 1 << i;
            return true;
        }
        false
    }

    pub(in crate::desktop) fn toggle_demo_bar(&mut self) -> bool {
        if !self.demo {
            return false;
        }
        self.dock.hidden = !self.dock.hidden;
        self.dock.collapsed = false;
        self.dock.fold_after = None;
        self.cancel_drag();
        true
    }

    pub(super) fn demo_through(&mut self) {
        if self.dock.through {
            self.stop_through();
            return;
        }
        if self.media.blocks_through() {
            return;
        }
        self.dock.through = true;
        self.cancel_drag();
        self.commit_text();
        self.focused.clear();
    }

    pub(super) fn stop_through(&mut self) {
        if self.dock.through {
            self.dock.through = false;
            #[cfg(windows)]
            self.dock.keys.return_input();
        }
    }

    pub(super) fn apply_demo_edge(&mut self, size: Point) {
        if self.demo
            && self.dock.pending_edge
            && !self.dock.hidden
            && self.drag.is_none()
            && size.0 > 1.
            && size.1 > 1.
        {
            self.dock.pending_edge = false;
            self.settle_toolbar(size);
            // Start expanded. The normal hover timer folds the bar after the
            // pointer leaves, just as it does after a manual reveal.
            self.dock.collapsed = false;
        }
    }

    pub(super) fn settle_toolbar(&mut self, size: Point) {
        let bar = Toolbar::new(self, size);
        if self.demo && bar.panel.w > 0. {
            self.toolbar = Some(self.dock.snap(size, bar.panel));
        } else if self.primary == Tool::Record
            && std::mem::take(&mut self.media.grip_moved)
            && bar.panel.w > 0.
        {
            // Re-evaluate the anchor at the selection's DPI. Returning here
            // leaves the bar unpinned, so it follows subsequent crop changes.
            self.dock.detach();
            let screen = self.dock.screen(size, false, bar.panel);
            let position = self.toolbar.take();
            let anchor = Toolbar::new(self, size).panel;
            let radius = 24. * screen.scale;
            if (bar.panel.x - anchor.x).abs() <= radius && (bar.panel.y - anchor.y).abs() <= radius
            {
                return;
            }
            self.toolbar = position;
            let edge = 8. * screen.scale;
            if self.dock.edge != 2
                && (bar.panel.y <= screen.bounds.y + edge
                    || bar.panel.bottom() >= screen.bounds.bottom() - edge)
            {
                self.toolbar = Some(self.dock.snap(size, bar.panel));
            }
        }
    }

    pub(super) fn on_panel(&self, p: Point, size: Point, bar: &Toolbar) -> bool {
        if self.dock.hidden {
            return false;
        }
        bar.contains(p)
            || (!self.dock.collapsed
                && (self.whiteboard_panel_contains(p, size) || self.media.contains(p, size)))
    }

    pub(super) fn watch_dock(&mut self, ui: &mut Ui<'_>, bar: &Toolbar, p: Option<Point>) -> bool {
        let size = ui.window_size();
        let over = p.is_some_and(|p| self.on_panel(p, size, bar));
        if self.dock.attached && !self.dock.hidden && self.drag.is_none() {
            let now = Instant::now();
            if self.dock.watch(now, over) {
                ui.request_repaint();
            }
            if let Some(at) = self.dock.fold_after {
                ui.request_repaint_after(at.saturating_duration_since(now));
            }
        }
        over
    }

    pub(super) fn update_dock(&mut self, ui: &mut Ui<'_>, bar: &Toolbar, p: Option<Point>) -> bool {
        let over = self.watch_dock(ui, bar, p);
        let pass = self.dock.through
            && self.drag.is_none()
            && !over
            && !p.is_some_and(|pos| self.background_contains(pos));
        #[cfg(windows)]
        self.dock.keys.pass(pass);
        #[cfg(unix)]
        ui.set_click_through(pass);
        if self.dock.through {
            ui.request_repaint_after(Duration::from_millis(8));
        }
        pass
    }
}

#[cfg(unix)]
pub(super) mod native {
    use super::*;
    pub fn screens(origin: (i32, i32), scale: Point) -> Vec<Screen> {
        let local = |r: crate::layout::Rect| {
            Rect::new(
                (r.x - origin.0 as f32) * scale.0,
                (r.y - origin.1 as f32) * scale.1,
                r.w * scale.0,
                r.h * scale.1,
            )
        };
        crate::platform::screens()
            .unwrap_or_default()
            .into_iter()
            .map(|s| Screen {
                bounds: local(s.bounds),
                work: local(s.work),
                scale: (crate::platform::refresh::scale(s.bounds) * scale.0).clamp(0.5, 3.),
            })
            .collect()
    }
}

#[cfg(windows)]
pub(super) mod native {
    use super::*;
    use std::{cell::Cell, rc::Rc};
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO},
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    };
    pub fn screens(origin: (i32, i32), scale: Point) -> Vec<Screen> {
        unsafe extern "system" fn collect(
            mon: HMONITOR,
            _: HDC,
            _: *mut RECT,
            data: LPARAM,
        ) -> i32 {
            unsafe {
                let monitors = &mut *(data as *mut Vec<(MONITORINFO, u32)>);
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as _,
                    ..Default::default()
                };
                if GetMonitorInfoW(mon, &mut info) != 0 {
                    let (mut dx, mut dy) = (96, 96);
                    if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) < 0 {
                        dx = 96;
                    }
                    monitors.push((info, dx));
                }
            }
            1
        }
        let mut monitors: Vec<(MONITORINFO, u32)> = vec![];
        unsafe {
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(collect),
                (&raw mut monitors) as LPARAM,
            )
        };
        monitors.sort_by_key(|(i, _)| i.dwFlags & 1 == 0);
        let frame = |a: RECT| {
            Rect::new(
                (a.left - origin.0) as f32 * scale.0,
                (a.top - origin.1) as f32 * scale.1,
                (a.right - a.left) as f32 * scale.0,
                (a.bottom - a.top) as f32 * scale.1,
            )
        };
        monitors
            .into_iter()
            .map(|(i, dpi)| Screen {
                bounds: frame(i.rcMonitor),
                work: frame(i.rcWork),
                scale: (dpi as f32 / 96. * scale.0).clamp(0.5, 3.),
            })
            .collect()
    }
    const BASE: i32 = 0x5C50;
    struct Events {
        flags: Cell<u16>,
        wake: cpui::Waker,
    }
    #[derive(Default)]
    pub(crate) struct Session {
        hwnd: usize,
        events: Option<Rc<Events>>,
        mask: u16,
        registered: bool,
        passing: bool,
    }
    unsafe extern "system" fn event(
        hwnd: HWND,
        msg: u32,
        w: WPARAM,
        l: LPARAM,
        id: usize,
        data: usize,
    ) -> LRESULT {
        unsafe {
            if msg == WM_NCDESTROY {
                RemoveWindowSubclass(hwnd, Some(event), id);
                drop(Rc::from_raw(data as *const Events));
            } else if msg == WM_HOTKEY
                && (BASE..BASE + DemoKey::ALL.len() as i32).contains(&(w as i32))
            {
                let e = &*(data as *const Events);
                e.flags.set(e.flags.get() | (1 << (w as i32 - BASE)));
                e.wake.wake();
                return 0;
            }
            DefSubclassProc(hwnd, msg, w, l)
        }
    }
    impl Session {
        pub fn attach(
            &mut self,
            handle: usize,
            wake: cpui::Waker,
            shortcuts: &[Option<Binding>; DemoKey::ALL.len()],
        ) {
            if handle == 0 {
                return;
            }
            if self.hwnd == handle {
                if !self.registered {
                    self.register(shortcuts);
                }
                return;
            }
            self.detach();
            let events = Rc::new(Events {
                flags: Cell::new(0),
                wake,
            });
            let ptr = Rc::into_raw(events.clone());
            let hwnd = handle as HWND;
            unsafe {
                if SetWindowSubclass(hwnd, Some(event), BASE as usize, ptr as usize) == 0 {
                    drop(Rc::from_raw(ptr));
                    return;
                }
                self.hwnd = handle;
                self.events = Some(events);
            }
            self.register(shortcuts);
        }
        fn register(&mut self, shortcuts: &SessionBindings) {
            self.registered = true;
            let hwnd = self.hwnd as HWND;
            unsafe {
                // The normal Capture / Video registrations usually own F1 and F2.
                // Fill in only unclaimed bindings for the lifetime of this canvas.
                for (i, key) in shortcuts.iter().enumerate() {
                    if let Some(key) = key
                        && key.vk != 0
                        && RegisterHotKey(
                            hwnd,
                            BASE + i as i32,
                            MOD_NOREPEAT | key.mods,
                            u32::from(key.vk),
                        ) != 0
                    {
                        self.mask |= 1 << i;
                    }
                }
            }
        }
        // Rebinding must not drop the window subclass or turn off click-through.
        pub fn release_shortcuts(&mut self) {
            if let Some(events) = self.events.as_ref()
                && Rc::strong_count(events) > 1
            {
                events.flags.set(0);
                for i in 0..DemoKey::ALL.len() as i32 {
                    if self.mask & (1 << i) != 0 {
                        unsafe {
                            UnregisterHotKey(self.hwnd as HWND, BASE + i);
                        }
                    }
                }
            }
            self.mask = 0;
            self.registered = false;
        }
        pub fn detach(&mut self) {
            if self.hwnd != 0 {
                *self = Self::default();
            }
        }
        pub fn take(&self) -> u16 {
            self.events.as_ref().map_or(0, |e| e.flags.replace(0))
        }
        pub fn return_input(&mut self) {
            self.pass(false);
            if self.hwnd != 0 {
                // A user returning from the underlying app needs keyboard input
                // for text, Escape and shortcuts before the next canvas click.
                unsafe {
                    SetForegroundWindow(self.hwnd as HWND);
                }
            }
        }
        pub fn pass(&mut self, enabled: bool) -> bool {
            if self.hwnd == 0 {
                return false;
            }
            if !enabled && !self.passing {
                return true;
            }
            let hwnd = self.hwnd as HWND;
            unsafe {
                let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                let next = if enabled {
                    style | WS_EX_LAYERED | WS_EX_TRANSPARENT
                } else {
                    style & !WS_EX_TRANSPARENT
                };
                let actual = if next != style {
                    SetWindowLongW(hwnd, GWL_EXSTYLE, next as i32);
                    GetWindowLongW(hwnd, GWL_EXSTYLE) as u32
                } else {
                    style
                };
                self.passing = actual & WS_EX_TRANSPARENT != 0;
                self.passing == enabled && (!enabled || actual & WS_EX_LAYERED != 0)
            }
        }
    }
    impl Drop for Session {
        fn drop(&mut self) {
            // A previously destroyed window may have had its handle recycled.
            if self
                .events
                .as_ref()
                .is_some_and(|e| Rc::strong_count(e) > 1)
            {
                self.pass(false);
                self.release_shortcuts();
                // A video selection may be cancelled and reselected on the
                // same HWND. Release the subclass reference before reattaching.
                if let Some(events) = self.events.as_ref() {
                    unsafe {
                        if RemoveWindowSubclass(self.hwnd as HWND, Some(event), BASE as usize) != 0
                        {
                            drop(Rc::from_raw(Rc::as_ptr(events)));
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn screen(x: f32, w: f32, top: f32, scale: f32) -> Screen {
        Screen {
            bounds: Rect::new(x, 0., w, 1080.),
            work: Rect::new(x, top, w, 1040. - top),
            scale,
        }
    }
    #[test]
    fn property_panels_do_not_flip_when_dragged_through_the_middle() {
        let work = Rect::new(-900., -250., 900., 640.);
        for top in [-250., -125., 0., 240.] {
            assert!(below(work, Rect::new(-860., top, 750., 42.), 100., true));
        }
        assert!(!below(work, Rect::new(-860., 290., 750., 42.), 100., true));
        assert!(!below(work, Rect::new(-860., 0., 750., 42.), 100., false));
    }
    #[test]
    fn primary_work_area_anchors_demo_but_capture_belongs_to_selection() {
        let size = (4480., 1080.);
        let first = screen(2560., 1920., 32., 1.5);
        let mut dock = Dock::default();
        dock.screens = vec![first, screen(0., 2560., 0., 1.)];
        let all = Rect::new(0., 0., size.0, size.1);
        let primary = dock.screen(size, true, all);
        let demo = primary.placement(all, 1100., 63., 0., true);
        assert_eq!(demo, Rect::new(2970., 50., 1100., 63.));
        let crop = Rect::new(20., 50., 980., 500.);
        let target = dock.screen(size, false, crop);
        assert_eq!(
            target.placement(crop, 760., 42., 20., false),
            Rect::new(20., 554., 760., 42.)
        );
        let whole = Rect::new(0., 0., 2560., 1080.);
        for left in [0., 900., 1800.] {
            assert_eq!(
                target.placement(whole, 760., 42., left, false),
                Rect::new(left, 983., 760., 42.)
            );
        }
    }
    #[test]
    fn drop_modes_follow_target_monitor_and_only_hide_after_leaving() {
        let mut dock = Dock::default();
        dock.screens = vec![screen(0., 1920., 0., 1.), screen(1920., 1920., 32., 1.25)];
        let size = (3840., 1080.);
        let r = Rect::new(2344., 871., 850., 50.);
        assert_eq!(dock.snap(size, r), (2344., 975.));
        assert_eq!(
            dock.snap(size, Rect::new(2100., 300., 850., 50.)),
            (2100., 47.)
        );
        dock.edge = 2;
        assert_eq!(dock.snap(size, r), (2344., 871.));
        dock.edge = 1;
        let parked = dock.snap(size, r);
        assert_eq!(parked, (2344., 1030.));
        assert_eq!(
            dock.strip(size, parked, r.w, r.h),
            Rect::new(2344., 1075., 850., 5.)
        );
        let now = Instant::now();
        assert!(dock.watch(now, true) && !dock.collapsed);
        assert!(!dock.watch(now, false));
        assert!(!dock.watch(now + Duration::from_millis(149), false));
        assert!(!dock.watch(now + Duration::from_millis(150), true));
        assert!(!dock.watch(now + Duration::from_millis(180), false));
        assert!(dock.watch(now + Duration::from_millis(330), false));
        dock.detach();
        assert!(!dock.attached && !dock.collapsed);
    }
    #[cfg(unix)]
    #[test]
    fn session_shortcuts_are_scoped_to_the_active_canvas_and_capture_mode() {
        let make = |action| {
            Board::new(
                Shot {
                    x: 0,
                    y: 0,
                    rgba: RgbaImage::new(480, 320),
                },
                action,
                false,
            )
            .unwrap()
        };
        let mut bindings = DemoKey::ALL.map(DemoKey::default_binding);
        bindings[DemoKey::Magnifier as usize] = Binding::from_key("f7", 0);
        let mut capture = make(Action::Capture);
        capture.select(capture.full());
        assert!(capture.session_bindings(bindings).is_none());
        let mut demo = make(Action::Demo);
        assert_eq!(demo.session_bindings(bindings), Some(bindings));
        assert!(demo.media_command(Tool::Record));
        assert_eq!(demo.session_bindings(bindings), Some(bindings));
        assert!(demo.media_command(Tool::Snapshot));
        assert_eq!(demo.session_bindings(bindings), Some(bindings));
        let mut video = make(Action::Video);
        assert!(video.session_bindings(bindings).is_none());
        video.select(video.full());
        let active = video.session_bindings(bindings).unwrap();
        assert!(active[DemoKey::Toolbar as usize].is_none());
        for key in [DemoKey::Through, DemoKey::Record, DemoKey::Magnifier] {
            let chord = bindings[key as usize].unwrap();
            assert_eq!(active[key as usize], Some(chord));
            assert!(video.demo_shortcut(chord));
        }
        video.media.confirm = true;
        assert!(video.session_bindings(bindings).is_none());

        let offset = DemoKey::ScrollOffset as usize;
        let chord = Binding::from_key("f8", 0).unwrap();
        assert!(bindings[offset].is_none());
        bindings[offset] = Some(chord);
        assert!(demo.session_bindings(bindings).unwrap()[offset].is_none());
        capture.command(Tool::Long);
        let keys = capture.session_bindings(bindings).unwrap();
        assert_eq!(keys[offset], Some(chord));
        assert_eq!(keys.iter().flatten().count(), 1);
        assert!(capture.demo_shortcut(chord));
        assert_eq!(capture.dock.queued, 1 << offset);
        capture.command(Tool::ScrollEdit);
        assert!(capture.session_bindings(bindings).is_none());
    }
    #[test]
    fn demo_auto_hide_attaches_before_drag_and_rebinding_clears_queued_actions() {
        let mut b = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: RgbaImage::new(1152, 720),
            },
            Action::Demo,
            false,
        )
        .unwrap();
        let mut cfg = crate::desktop::ToolsConfig {
            demo_edge: 1,
            ..Default::default()
        };
        cfg.demo_toolbar.initial.set(Prop::Laser.key(), 16);
        cfg.demo_toolbar.initial.set(Prop::Pen.key(), 3);
        b.configure_demo(&cfg);
        b.configure_initial();
        assert_eq!(b.width, 16.);
        assert_eq!(b.widths[Tool::Pen.width_index()], 3.);
        b.apply_demo_edge((1152., 720.));
        assert!(b.dock.attached && !b.dock.collapsed);
        let original = cfg.demo_hotkeys[DemoKey::Record as usize].unwrap();
        assert!(b.demo_shortcut(original));
        cfg.demo_hotkeys[DemoKey::Record as usize] = None;
        cfg.demo_edge = 2;
        b.configure_capture(&cfg);
        assert!(!b.dock.attached);
        assert_eq!(b.dock.queued, 0);
        assert!(!b.demo_shortcut(original));
        let mut video = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: RgbaImage::new(480, 320),
            },
            Action::Video,
            false,
        )
        .unwrap();
        video.select(video.full());
        video.configure_capture(&cfg);
        assert!(!video.demo_shortcut(original));
        assert!(!video.session_key(Action::Video));
    }

    #[test]
    fn demo_slots_and_initial_tool_are_distinct_from_capture() {
        let size = (1152., 720.);
        let mut b = Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: RgbaImage::new(1152, 720),
            },
            Action::Demo,
            false,
        )
        .unwrap();
        b.configure_demo(&Default::default());
        let bar = Toolbar::new(&b, size);
        assert_eq!(b.tool, Tool::Laser);
        assert_eq!(bar.bounds(), bar.panel);
        assert_eq!(bar.panel.y, 12.);
        assert_eq!(bar.panel.x + bar.panel.w * 0.5, 576.);
        for (i, t) in DEMO_TOOLS.iter().copied().enumerate() {
            let (action, r) = bar.buttons[1 + i];
            assert_eq!(action, t);
            assert_eq!(bar.hit((r.x + r.w / 2., r.y + r.h / 2.)), Some(t));
        }
        let laser = bar.rect(Tool::Laser).unwrap();
        let loc = (laser.x + 12., laser.y + 12.);
        let view = View::new(size, b.full(), false, 0.);
        b.begin(view, &bar, loc);
        b.finish(bar.hit(loc));
        assert_eq!(b.tool, Tool::Laser);
        assert!(Toolbar::new(&b, size).bounds().h > bar.panel.h);
        b.begin(view, &bar, loc);
        assert_eq!(b.tool, Tool::Move);
        assert!(b.edge(view, (0., 0.)).is_none());
        assert!(b.toggle_demo_bar());
        let hidden = Toolbar::new(&b, size);
        assert!(hidden.buttons.is_empty());
        assert!(hidden.available(Tool::Pen));
        assert_eq!(hidden.cycle(Tool::Box), bar.cycle(Tool::Box));
        b.toggle_demo_bar();
        assert_eq!(Toolbar::new(&b, size).panel, bar.panel);
    }
}
