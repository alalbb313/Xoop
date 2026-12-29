//! The CPUI event loop owns every window. Native input, timers and update
//! jobs wake the same loop, including while the settings window is hidden.
use super::*;
use async_executor::LocalExecutor;
use cpui::{AppControl, Options, Window as Id};
use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::Pin,
    rc::{Rc, Weak},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender},
    },
    task::{Context, Wake, Waker},
    time::Instant,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WindowAppearance {
    Light,
    Dark,
}

#[derive(Clone, Copy)]
pub(super) struct Display {
    bounds: Bounds<Pixels>,
    #[cfg(target_os = "macos")]
    work: Bounds<Pixels>,
}
impl Display {
    pub(super) fn bounds(self) -> Bounds<Pixels> {
        self.bounds
    }
    #[cfg(target_os = "macos")]
    pub(super) fn visible_bounds(self) -> Bounds<Pixels> {
        self.work
    }
}

// A snapshot of this CPUI frame. Commands are applied after dispatch so no
// native handles or UI borrows can outlive the frame that supplied them.
pub(crate) struct Window {
    active: bool,
    appearance: WindowAppearance,
    bounds: Bounds<Pixels>,
    monitor: Option<Display>,
    pointer: Point<Pixels>,
    resize: Option<Size<Pixels>>,
    minimize: bool,
    animate: Cell<bool>,
}
impl Window {
    pub(super) fn new(ui: &cpui::Ui<'_>) -> Self {
        let (width, height) = ui.window_size();
        // Only the detached AppKit picker uses a global window origin.
        // On Windows CPUI's window_position enumerates every monitor and
        // queries its DPI synchronously, even on a simple focus repaint.
        #[cfg(not(target_os = "windows"))]
        let (x, y) = ui.window_position().unwrap_or_default();
        #[cfg(target_os = "windows")]
        let (x, y) = (0., 0.);
        let (mx, my) = ui.pointer().unwrap_or_default();
        #[cfg(not(target_os = "windows"))]
        let rect = |r: cpui::Rect| Bounds::new(point(r.x, r.y), size(r.w, r.h));
        Self {
            active: ui.window_focused(),
            appearance: if ui.theme().is_dark() {
                WindowAppearance::Dark
            } else {
                WindowAppearance::Light
            },
            #[cfg(not(target_os = "windows"))]
            monitor: ui.window_monitor().map(|m| Display {
                bounds: rect(m.bounds),
                #[cfg(target_os = "macos")]
                work: rect(m.work_area),
            }),
            #[cfg(target_os = "windows")]
            monitor: None,
            bounds: Bounds::new(point(x, y), size(width, height)),
            pointer: point(mx, my),
            resize: None,
            minimize: false,
            animate: Cell::new(false),
        }
    }
    pub(super) fn appearance(&self) -> WindowAppearance {
        self.appearance
    }
    pub(super) fn is_window_active(&self) -> bool {
        self.active
    }
    pub(super) fn viewport_size(&self) -> Size<Pixels> {
        self.bounds.size
    }
    #[cfg(target_os = "macos")]
    pub(super) fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }
    pub(super) fn display(&self, _: &App) -> Option<Display> {
        self.monitor
    }
    pub(super) fn mouse_position(&self) -> Point<Pixels> {
        self.pointer
    }
    pub(super) fn request_animation_frame(&self) {
        self.animate.set(true)
    }
    pub(super) fn resize(&mut self, size: Size<Pixels>) {
        self.resize = Some(size)
    }
    pub(super) fn minimize_window(&mut self) {
        self.minimize = true
    }
    fn finish(self, ui: &mut cpui::Ui<'_>, cx: &mut App) {
        if let Some(size) = self.resize {
            ui.set_window_size(size.width, size.height);
        }
        if self.minimize {
            ui.minimize_window();
        }
        if self.animate.get() {
            ui.request_repaint();
        }
        if let Some(text) = cx.copy.take() {
            ui.copy_text(text);
        }
        cx.paste = None;
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        if cx.commands.pick_files.take() {
            ui.show_file_dialog("apps", cpui::FileDialog::open_files());
        }
    }
}

#[derive(Default)]
pub(super) struct Commands {
    wake: RefCell<Option<Arc<Proxy>>>,
    quit: Cell<bool>,
    show: Cell<bool>,
    check_updates: Cell<bool>,
    pub visual: Cell<Option<Option<Visual>>>,
    pub interval: Cell<Option<Duration>>,
    pub unlock: Cell<Option<usize>>,
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub pick_files: Cell<bool>,
    #[cfg(target_os = "macos")]
    pub popup: Cell<Option<Bounds<Pixels>>>,
}

#[derive(Clone)]
pub(super) struct Owner(Weak<RefCell<Settings>>);
impl Owner {
    pub(super) fn update<R>(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut Settings, &mut App) -> R,
    ) -> Result<R, ()> {
        let owner = self.0.upgrade().ok_or(())?;
        let mut settings = owner.try_borrow_mut().map_err(|_| ())?;
        Ok(f(&mut settings, cx))
    }
}

#[derive(Clone)]
pub(crate) struct App {
    owner: Owner,
    executor: Weak<LocalExecutor<'static>>,
    pub(super) commands: Rc<Commands>,
    pub stopped: bool,
    pub paste: Option<String>,
    pub copy: Option<String>,
}
impl App {
    pub(super) fn new(
        owner: &Rc<RefCell<Settings>>,
        executor: &Rc<LocalExecutor<'static>>,
    ) -> Self {
        Self {
            owner: Owner(Rc::downgrade(owner)),
            executor: Rc::downgrade(executor),
            commands: Rc::default(),
            stopped: false,
            paste: None,
            copy: None,
        }
    }

    pub(super) fn listener<
        E: 'static,
        F: Fn(&mut Settings, &E, &mut Window, &mut App) + 'static,
    >(
        &self,
        f: F,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static + use<E, F> {
        let owner = self.owner.clone();
        move |e, w, cx| {
            let _ = owner.update(cx, |s, cx| f(s, e, w, cx));
        }
    }
    pub(super) fn weak_entity(&self) -> Owner {
        self.owner.clone()
    }
    pub(super) fn spawn(&self, task: impl AsyncFnOnce(Owner, &mut App) + 'static) -> Task<()> {
        let mut cx = self.clone();
        let owner = cx.owner.clone();
        self.executor
            .upgrade()
            .expect("CPUI main loop")
            .spawn(async move { task(owner, &mut cx).await })
    }
    pub(super) fn notify(&self) {
        if let Some(waker) = self.commands.wake.borrow().as_ref() {
            waker.wake_by_ref();
        }
    }
    pub(super) fn quit(&self) {
        self.commands.quit.set(true);
        self.notify();
    }
    #[cfg(target_os = "linux")]
    pub(super) fn show_settings(&self) {
        self.commands.show.set(true);
        self.notify();
    }
    pub(super) fn request_update_check(&self) {
        self.commands.check_updates.set(true);
        self.notify();
    }
    pub(super) fn take_update_check(&self, held: bool) -> bool {
        // A screenshot can temporarily require the settings window to stay hidden.
        !held && self.commands.check_updates.take()
    }
    pub(super) fn stop_propagation(&mut self) {
        self.stopped = true;
    }
    pub(super) fn open_url(&self, url: &str) {
        #[cfg(target_os = "macos")]
        let mut open = std::process::Command::new("open");
        #[cfg(target_os = "linux")]
        let mut open = std::process::Command::new("xdg-open");
        #[cfg(target_os = "windows")]
        let mut open = std::process::Command::new("explorer.exe");
        self.launch(open.arg(url));
    }
    pub(super) fn reveal_path(&self, path: &std::path::Path) {
        #[cfg(target_os = "linux")]
        if let Some(dir) = path.parent() {
            self.launch(std::process::Command::new("xdg-open").arg(dir));
        }
        #[cfg(target_os = "windows")]
        self.launch(
            std::process::Command::new("explorer.exe")
                .arg("/select,")
                .arg(path),
        );
        #[cfg(target_os = "macos")]
        self.launch(std::process::Command::new("open").arg("-R").arg(path));
    }
    fn launch(&self, command: &mut std::process::Command) {
        match command.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => eprintln!("打开失败 • {e}"),
        }
    }
}

// A single CPUI wake repaints every visible window. Coalesce queued
// timer and input notifications, never the events in the native queues.
struct Proxy {
    wake: cpui::Waker,
    queued: AtomicBool,
}
impl Wake for Proxy {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref()
    }
    fn wake_by_ref(self: &Arc<Self>) {
        if !self.queued.swap(true, Ordering::AcqRel) {
            self.wake.wake();
        }
    }
}

struct Client {
    owner: Rc<RefCell<Settings>>,
    cx: App,
    work: Pin<Box<dyn Future<Output = ()>>>,
    input: Surface,
    unlock_input: Surface,
    #[cfg(target_os = "macos")]
    popup_input: Surface,
    #[cfg(target_os = "macos")]
    popup_active: bool,
    #[cfg(target_os = "macos")]
    material: Option<crate::material::Material>,
    #[cfg(target_os = "macos")]
    title_drag: Option<status::TitleDrag>,
    launch: Launch,
    started: bool,
    attached: bool,
    overlay: Option<(Id, Rect, Overlay)>,
    #[cfg(target_os = "windows")]
    hidden_overlay: Option<(Id, Rect, Instant)>,
    generation: u64,
    unlock: Option<(usize, Instant)>,
}

pub(super) fn run(
    cfg: Config,
    launch: Launch,
    jobs: Receiver<crate::ipc::Job>,
    _tx: Sender<crate::ipc::Job>,
) {
    let width = if cfg.inspector {
        settings::WIDTH
    } else {
        settings::RAIL
    };
    #[cfg(windows)]
    let start_hidden = launch.starts_in_tray();
    #[cfg(unix)]
    let start_hidden = false;
    let options = Options::new("Xoop")
        .app_id(APP_ID)
        .size(width, 652)
        .min_size(settings::RAIL, 546)
        .centered()
        .integrated_title_bar(cfg!(target_os = "macos"))
        .transparent(cfg!(target_os = "macos"))
        // Hiding in ui() is too late. CPUI presents the first frame before
        // it applies that frame's hide request.
        .visible(!start_hidden)
        .focused(!start_hidden && launch != Launch::Login);
    let options = options.fonts(crate::desktop::ocr_fonts());
    let owner = Rc::new(RefCell::new(Settings::new(cfg, launch == Launch::Demo)));
    let executor = Rc::new(LocalExecutor::new());
    let mut cx = App::new(&owner, &executor);
    if launch != Launch::Demo {
        // Windows draws the first frame before the first App::update. Get the
        // hook ready now. The executor still runs only on the CPUI thread.
        owner.borrow_mut().listen(jobs, &mut cx);
        #[cfg(windows)]
        match launch {
            Launch::About => owner.borrow_mut().select_page(Page::About, &mut cx),
            Launch::CheckUpdates => cx.request_update_check(),
            _ => {}
        }
    }
    let client = Client {
        owner,
        cx,
        work: Box::pin(async move { executor.run(std::future::pending::<()>()).await }),
        launch,
        started: false,
        attached: false,
        overlay: None,
        #[cfg(target_os = "windows")]
        hidden_overlay: None,
        generation: 0,
        unlock: None,
        input: Surface::default(),
        unlock_input: Surface::default(),
        #[cfg(target_os = "macos")]
        popup_input: Surface::default(),
        #[cfg(target_os = "macos")]
        popup_active: false,
        #[cfg(target_os = "macos")]
        material: None,
        #[cfg(target_os = "macos")]
        title_drag: None,
    };
    #[cfg(target_os = "macos")]
    let _urls = (launch != Launch::Demo).then(|| status::UrlHandler::new(_tx));
    if let Err(e) = cpui::run(options, client) {
        eprintln!("Xoop 启动失败 • {e}");
    }
}

impl Client {
    fn apply_visual(&mut self, app: &mut AppControl<'_>, visual: Option<Visual>) {
        if let Some(v) = visual
            && let Some((_, screen, overlay)) = &mut self.overlay
            && *screen == v.screen
        {
            overlay.set_visual(v);
            return;
        }
        if let Some((id, _screen, _overlay)) = self.overlay.take() {
            #[cfg(target_os = "windows")]
            if visual.is_none() && app.windows().contains(&id) {
                // Keep one native surface for quick repeats. Dropping Overlay
                // releases its fast timer, visual, configuration and animation.
                app.hide_window(id);
                self.hidden_overlay = Some((id, _screen, Instant::now()));
                self.cx.commands.interval.set(None);
                return;
            }
            app.close_window(id);
        }
        self.cx.commands.interval.set(None);
        if let Some(v) = visual {
            let overlay = Overlay::new(v, self.owner.borrow().cfg.clone());
            self.cx
                .commands
                .interval
                .set(Some(overlay.pointer_interval()));
            #[cfg(target_os = "windows")]
            if let Some((id, screen, _)) = self.hidden_overlay.take()
                && app.windows().contains(&id)
            {
                if screen == v.screen {
                    self.overlay = Some((id, screen, overlay));
                    app.show_window(id);
                    return;
                }
                app.close_window(id);
            }
            self.generation = self.generation.wrapping_add(1);
            let id = Id::named(("overlay", self.generation));
            app.open_window(id, overlay.options());
            self.overlay = Some((id, v.screen, overlay));
        }
    }

    fn attach(&mut self, ui: &mut cpui::Ui<'_>) {
        self.attached = true;
        #[cfg(target_os = "macos")]
        let s = self.owner.borrow();
        #[cfg(not(target_os = "macos"))]
        let mut s = self.owner.borrow_mut();
        #[cfg(target_os = "macos")]
        {
            use raw_window_handle::HasWindowHandle;
            self.title_drag = status::TitleDrag::install(ui, &self.owner);
            self.material = ui
                .window_handle()
                .ok()
                .and_then(|h| crate::material::Material::settings(h.as_raw()));
            if !s.demo {
                if let Err(e) = status::install(ui) {
                    eprintln!("菜单栏不可用 • {e}");
                }
                status::appearance(&s.cfg);
                s.sync_tray_tools();
            }
        }
        #[cfg(target_os = "linux")]
        {
            if !s.demo {
                s.tray_events = Some(Settings::install_tray(ui.theme().is_dark(), &mut self.cx));
                s.sync_tray_tools();
            }
            if self.launch == Launch::Login {
                ui.minimize_window();
            }
        }
        #[cfg(target_os = "windows")]
        if !s.demo {
            // A login launch owns a temporary tray until CPUI supplies the
            // real settings HWND. Release it before installing its successor.
            drop(s.tray.take());
            s.tray = platform::Tray::install(ui)
                .inspect_err(|e| eprintln!("系统托盘不可用 • {e:#}"))
                .ok();
        }
    }
}

impl cpui::App for Client {
    fn update(&mut self, app: &mut AppControl<'_>) {
        let wake = self
            .cx
            .commands
            .wake
            .borrow_mut()
            .get_or_insert_with(|| {
                Arc::new(Proxy {
                    wake: app.waker(),
                    queued: AtomicBool::new(false),
                })
            })
            .clone();
        wake.queued.store(false, Ordering::Release);
        if !self.started {
            self.started = true;
            #[cfg(windows)]
            if self.launch != Launch::Demo {
                platform::Tray::refresh_tasks(APP_ID);
            }
            #[cfg(target_os = "windows")]
            if self.launch.starts_in_tray() {
                match platform::Tray::login(app.waker()) {
                    Ok(tray) => {
                        if self.launch == Launch::DesktopTools
                            && let Err(error) = tray.show_tools()
                        {
                            eprintln!("无法打开桌面工具 • {error:#}");
                            app.show_window(Id::MAIN);
                        }
                        self.owner.borrow_mut().tray = Some(tray);
                    }
                    Err(error) => {
                        // Explorer may not be ready. Keep a way back into settings.
                        eprintln!("系统托盘不可用 • {error:#}");
                        app.show_window(Id::MAIN);
                    }
                }
            }
            Settings::preview_clock(&mut self.cx);
        }
        let waker = Waker::from(wake);
        let _ = self.work.as_mut().poll(&mut Context::from_waker(&waker));
        let commands = self.cx.commands.clone();
        if commands.quit.take() || !app.windows().contains(&Id::MAIN) {
            app.quit();
            return;
        }
        // CPUI processes focus after visibility commands. Wait until the
        // capture queue has settled before requesting focus for MAIN.
        let mut focus_settings = commands.show.take() || app.reopened();
        #[cfg(target_os = "windows")]
        let visibility = {
            use platform::TrayEvent;
            let mut visibility = None;
            for event in platform::Tray::take_events() {
                match event {
                    TrayEvent::Quit => {
                        app.quit();
                        return;
                    }
                    TrayEvent::CheckUpdates => self.cx.request_update_check(),
                    TrayEvent::Clipboard(target) => {
                        let mut s = self.owner.borrow_mut();
                        if !s.demo {
                            s.desktop.queue_clipboard(target);
                            self.cx.notify();
                        }
                    }
                    TrayEvent::Tool(tool) => {
                        self.owner.borrow_mut().tray_tool(tool, &mut self.cx);
                    }
                    TrayEvent::Shortcut(action) => {
                        let mut s = self.owner.borrow_mut();
                        if !s.demo {
                            s.desktop.queue_shortcut(action);
                            self.cx.notify();
                        }
                    }
                    TrayEvent::Hide => visibility = Some(false),
                    TrayEvent::Show => visibility = Some(true),
                }
            }
            visibility
        };
        #[cfg(target_os = "macos")]
        let visibility = {
            if status::take_update_request() {
                self.cx.request_update_check();
            }
            status::take_visibility()
        };
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let Some(visible) = visibility {
            focus_settings = visible;
            if !visible && app.is_window_visible(Id::MAIN) {
                // There may be no final frame to observe focus loss once
                // the native close button has hidden the settings window.
                let mut s = self.owner.borrow_mut();
                s.activation(false, &mut self.cx);
                s.finish_window_input(&mut self.cx);
                self.input = Surface::default();
                app.hide_window(Id::MAIN);
            }
        }
        if self.launch != Launch::Demo {
            let mut s = self.owner.borrow_mut();
            #[cfg(target_os = "macos")]
            if let Some(tool) = status::take_tool() {
                s.tray_tool(tool, &mut self.cx);
            }
            // Read a committed change before update can close the capture board.
            let tool_style = s.desktop.take_tool_style().filter(|&(demo, style)| {
                s.cfg.tools.remember_tool_style && s.cfg.tools.remembered_style(demo) != style
            });
            if let Some((demo, style)) = tool_style {
                *s.cfg.tools.remembered_style_mut(demo) = style;
            }
            // Color following works independently of remembering shapes and sizes.
            let tool_color = s.desktop.take_tool_color().filter(|&(kind, rgb)| {
                let initial = s.cfg.tools.bar_style(kind).initial;
                initial.color_link && initial.color != rgb
            });
            if let Some((kind, rgb)) = tool_color {
                s.cfg.tools.bar_style_mut(kind).initial.color = rgb;
            }
            let config = s.cfg.tools;
            #[cfg(unix)]
            let hwnd = 1;
            #[cfg(windows)]
            let hwnd = s.tray.as_ref().map_or(0, platform::Tray::owner);
            #[cfg(windows)]
            platform::Tray::tools(config);
            let rack_preview = app.is_window_visible(Id::MAIN) && s.rack_page_visible();
            s.desktop.preview_rack(rack_preview);
            s.desktop.update(config, hwnd, app);
            let provider = s.desktop.take_translation_provider();
            if let Some(value) = provider {
                s.cfg.tools.translation_provider = value;
            }
            let layout = s.desktop.take_clipboard_layout();
            let pair = s.desktop.take_translation_pair();
            if let Some(layout) = layout {
                s.cfg.tools.clipboard = layout;
            }
            if let Some(pair) = pair {
                s.cfg.tools.translation = Some(pair);
            }
            if provider.is_some()
                || layout.is_some()
                || pair.is_some()
                || tool_style.is_some()
                || tool_color.is_some()
            {
                s.save(&mut self.cx);
            }
            if let Some(open) = s.desktop.settings_request() {
                if open || !app.is_window_visible(Id::MAIN) {
                    if open {
                        s.open_capture_settings(true, &mut self.cx);
                    } else {
                        s.show_desktop_tools(&mut self.cx);
                    }
                    focus_settings = true;
                } else {
                    focus_settings = false;
                    s.activation(false, &mut self.cx);
                    s.finish_window_input(&mut self.cx);
                    self.input = Surface::default();
                    app.hide_window(Id::MAIN);
                }
            }
        }
        #[cfg(target_os = "windows")]
        let held = platform::Tray::capture_active();
        #[cfg(unix)]
        let held = self.owner.borrow().desktop.holds_settings();
        if self.cx.take_update_check(held) {
            self.owner.borrow_mut().check_updates(&mut self.cx);
            focus_settings = true;
        }
        if focus_settings && !held {
            app.focus_window(Id::MAIN);
            #[cfg(target_os = "macos")]
            status::show_settings();
        }
        if let Some(visual) = commands.visual.take() {
            self.apply_visual(app, visual);
        }
        #[cfg(target_os = "windows")]
        if let Some((id, _, hidden)) = self.hidden_overlay
            && hidden.elapsed() >= Duration::from_secs(5)
        {
            self.hidden_overlay = None;
            app.close_window(id);
        }
        if let Some(index) = commands.unlock.take() {
            let id = Id::named("unlocked");
            let mut opt = Options::new("Xoop")
                .size(280, 86)
                .decorations(false)
                .always_on_top(true)
                .click_through(true)
                .focused(false)
                .transparent(true)
                .skip_taskbar(true);
            if let Ok(screens) = platform::screens()
                && let Some(s) = screens.first()
            {
                opt = opt.position(s.bounds.x + s.bounds.w - 302., s.bounds.y + 52.);
            }
            if self.unlock.is_none() {
                app.open_window(id, opt);
            }
            self.unlock = Some((index, Instant::now()));
            self.cx
                .spawn(async |_, _| {
                    async_io::Timer::after(Duration::from_secs(3)).await;
                })
                .detach();
        }
        if self
            .unlock
            .is_some_and(|(_, time)| time.elapsed() >= Duration::from_secs(3))
        {
            self.unlock = None;
            app.close_window(Id::named("unlocked"));
        }
        #[cfg(target_os = "macos")]
        {
            let id = Id::named("picker");
            if let Some(bounds) = commands.popup.take()
                && self.owner.borrow().detached()
            {
                self.popup_input = Surface::default();
                self.popup_active = false;
                app.open_window(
                    id,
                    Options::new("")
                        .size(bounds.size.width, bounds.size.height)
                        .position(bounds.origin.x, bounds.origin.y)
                        .decorations(false)
                        .resizable(false)
                        .transparent(true)
                        .parent(Id::MAIN)
                        .skip_taskbar(true),
                );
            } else if app.windows().contains(&id) && !self.owner.borrow().detached() {
                app.close_window(id);
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn close_requested(&mut self, id: Id) -> bool {
        if id == Id::named("picker") {
            self.owner.borrow_mut().dismiss_popup();
            return true;
        }
        true
    }

    fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
        #[cfg(target_os = "linux")]
        crate::platform::refresh::sync_monitors(ui);
        let id = ui.window();
        if let Some((key, _, overlay)) = &mut self.overlay
            && id == *key
        {
            overlay.ui(ui);
            self.cx
                .commands
                .interval
                .set(Some(overlay.pointer_interval()));
            if let Some(error) = overlay.error.take() {
                let mut s = self.owner.borrow_mut();
                s.engine.cancel();
                if let Some(m) = s.monitor.as_mut() {
                    m.cancel();
                }
                s.error = Some(error);
                self.cx.commands.visual.set(Some(None));
                self.cx.notify();
            }
            return;
        }
        if id != Id::MAIN {
            let mut s = self.owner.borrow_mut();
            #[cfg(not(target_os = "macos"))]
            let index = s.cfg.icon;
            // Each CPUI window has its own local storage, including a new
            // instance of a previously closed capture or editing window.
            #[cfg(not(target_os = "macos"))]
            if ui.local("xoop-window-icon", || None::<usize>) != Some(index) {
                match platform::set_app_icon(ui, index) {
                    Ok(()) => ui.local_mut("xoop-window-icon", || None, |old| *old = Some(index)),
                    Err(e) => eprintln!("无法设置窗口图标 • {e:#}"),
                }
            }
            let s = &mut *s;
            if s.desktop.ui(ui, &s.cfg.ping_host) {
                return;
            }
        }
        let mut w = Window::new(ui);
        if id == Id::named("unlocked") {
            if let Some((index, _)) = self.unlock {
                view::surface(
                    unlock_view(index),
                    ui,
                    &mut self.unlock_input,
                    &mut w,
                    &mut self.cx,
                );
            }
            return;
        }
        #[cfg(target_os = "macos")]
        if id == Id::named("picker") {
            let mut s = self.owner.borrow_mut();
            if self.popup_active && !w.active {
                s.dismiss_popup();
                self.cx.notify();
                return;
            }
            self.popup_active |= w.active;
            let root = s.popup_view(&w, &mut self.cx);
            drop(s);
            view::surface(root, ui, &mut self.popup_input, &mut w, &mut self.cx);
            w.finish(ui, &mut self.cx);
            return;
        }
        if id != Id::MAIN {
            return;
        }
        // A hidden/recreated Win32 surface can acquire its HWND after the
        // monitor has started. Only the main view may refresh this identity.
        if (!self.attached || cfg!(target_os = "windows"))
            && self.launch != Launch::Demo
            && let Err(e) = platform::register_settings_window(ui)
        {
            eprintln!("无法登记设置窗口 • {e}");
        }
        if !self.attached {
            self.attach(ui);
        }
        #[cfg(target_os = "windows")]
        if platform::Tray::capture_active() {
            ui.hide_window();
            return;
        }
        #[cfg(target_os = "macos")]
        status::layout_title_bar(ui);
        #[cfg(target_os = "macos")]
        if let Some(material) = &mut self.material {
            let size = w.viewport_size();
            material.update(
                Some(Rect::new(0., 0., size.width, size.height)),
                0.,
                size.height,
            );
        }
        let mut s = self.owner.borrow_mut();
        // On Windows only the custom shortcut preview uses the display.
        // The CPUI screen cache is cleared on every focus change.
        #[cfg(target_os = "windows")]
        if s.page == Page::Keys {
            w.monitor = ui.window_monitor().map(|m| Display {
                bounds: Bounds::new(point(m.bounds.x, m.bounds.y), size(m.bounds.w, m.bounds.h)),
            });
        }
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        if s.ui.window_icon != Some(s.cfg.icon) {
            match platform::set_app_icon(ui, s.cfg.icon) {
                Ok(()) => s.ui.window_icon = Some(s.cfg.icon),
                Err(e) => eprintln!("无法设置窗口图标 • {e:#}"),
            }
        }
        #[cfg(target_os = "linux")]
        if s.cfg.dark != ui.theme().is_dark()
            && let Some(tx) = &s.tray_events
        {
            let _ = tx.try_send(platform::TrayEvent::Appearance(ui.theme().is_dark()));
        }
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        if let Some(paths) = ui.file_dialog_result("apps") {
            s.selected_apps(paths, &mut self.cx);
        }
        // The detached picker and its parent share one listener. A key
        // change between these two windows is not an app deactivation.
        #[cfg(target_os = "macos")]
        let active = if s.demo {
            w.active
        } else {
            status::settings_active()
        };
        #[cfg(not(target_os = "macos"))]
        let active = w.active;
        s.activation(active, &mut self.cx);
        #[cfg(target_os = "macos")]
        let drag_title = !s.ui.editing() && s.recording.is_none();
        let root = s.render(&mut w, &mut self.cx);
        drop(s);
        view::surface(root, ui, &mut self.input, &mut w, &mut self.cx);
        // Fall back to CPUI only if AppKit couldn't install its handler.
        #[cfg(target_os = "macos")]
        if self.title_drag.is_none() && drag_title {
            let toggle = settings::inspector_toggle_x();
            let width = w.viewport_size().width;
            let height = settings::HEADER_HEIGHT - 1.;
            for (start, end) in [(0., toggle), (toggle + 26., width)] {
                ui.row()
                    .absolute()
                    .left(start)
                    .top(0.)
                    .size(end - start, height)
                    .drag_window()
                    .children(|_| {});
            }
        }
        w.finish(ui, &mut self.cx);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let mut s = self.owner.borrow_mut();
        s.monitor = None;
        s.engine.restore_all();
        #[cfg(target_os = "macos")]
        if !s.demo {
            status::uninstall();
        }
        s.desktop.shutdown();
        #[cfg(target_os = "windows")]
        {
            s.tray = None;
            platform::restore_fullscreen();
        }
        if !s.demo {
            platform::unregister_settings_window();
        }
        #[cfg(target_os = "linux")]
        if let Some(tx) = s.tray_events.take() {
            tx.close();
        }
    }
}

pub(super) fn preview(overlay: Overlay) -> anyhow::Result<()> {
    struct Preview(Overlay, Instant);
    impl cpui::App for Preview {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            self.0.ui(ui);
            if let Some(error) = self.0.error.take() {
                eprintln!("无法打开预览 • {error}");
                ui.close_window();
            }
            let remaining = Duration::from_secs(3).saturating_sub(self.1.elapsed());
            if remaining.is_zero() {
                ui.close_window();
            } else {
                ui.request_repaint_after(remaining);
            }
        }
    }
    cpui::run(overlay.options(), Preview(overlay, Instant::now()))?;
    Ok(())
}
