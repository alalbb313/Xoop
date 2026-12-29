use crate::{
    config::Config,
    engine::{Engine, Visual},
    gesture::Choice,
    i18n::tr,
    layout::{Action, Rect},
    overlay::{self, Overlay},
    platform,
    update::CHECK_FOR_UPDATES,
};
#[cfg(target_os = "macos")]
pub(crate) mod dmg;
mod runtime;
mod view;
#[cfg(test)]
mod visual_tests;
use async_executor::Task;
use runtime::*;
use std::{sync::Arc, time::Duration};
use view::*;

#[cfg(not(target_os = "macos"))]
mod login;
pub(crate) mod settings;
#[cfg(not(target_os = "macos"))]
use login::login_item;
#[cfg(target_os = "macos")]
mod status;
use settings::{Page, Slider};
#[cfg(target_os = "macos")]
use status::login_item;

// Keep the signed macOS application identity used by previous installations.
#[cfg(target_os = "macos")]
pub(crate) const APP_ID: &str = "app.loop.gpui";
#[cfg(not(target_os = "macos"))]
const APP_ID: &str = "app.xoop.gpui";

const REPOSITORY_URL: &str = "https://github.com/alalbb313/Xoop";
const FEEDBACK_URL: &str = "https://github.com/alalbb313/Xoop/issues/new";

#[cfg(target_os = "windows")]
const SHOW_SETTINGS: &str = "show-settings";
#[cfg(windows)]
pub(crate) const SETTINGS_ARG: &str = "--open-settings";
#[cfg(windows)]
pub(crate) const ABOUT_ARG: &str = "--about";
#[cfg(windows)]
pub(crate) const TOOLS_ARG: &str = "--desktop-tools";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    Normal,
    Demo,
    Login,
    #[cfg(windows)]
    About,
    #[cfg(windows)]
    DesktopTools,
    #[cfg(windows)]
    CheckUpdates,
}

#[cfg(windows)]
impl Launch {
    fn starts_in_tray(self) -> bool {
        matches!(self, Self::Login | Self::DesktopTools)
    }
}

pub fn launch(cfg: Config, launch: Launch) {
    crate::i18n::apply(cfg.language);
    let demo = launch == Launch::Demo;
    let login = launch == Launch::Login;
    let (tx, jobs) = std::sync::mpsc::channel();
    if !demo && let Err(e) = crate::ipc::listen(tx.clone()) {
        // A second login request must leave an existing session alone.
        if login {
            eprintln!("登录启动未能取得常驻命令接口 • {e:#}");
            return;
        }
        // The first instance owns the profile's named pipe, even in the tray.
        #[cfg(target_os = "windows")]
        let command = match launch {
            Launch::About => ABOUT_ARG,
            Launch::DesktopTools => TOOLS_ARG,
            Launch::CheckUpdates => crate::update::CHECK_UPDATES_ARG,
            _ => SHOW_SETTINGS,
        };
        #[cfg(target_os = "windows")]
        match crate::ipc::request(&[command]) {
            Ok(Some(_)) => return,
            // No pipe exists. Leave the app usable without the IPC service.
            Ok(None) => {}
            Err(error) => {
                // A slow resident must not leave two active input monitors.
                eprintln!("已有的 Xoop 未能打开设置 • {error:#}");
                platform::Tray::report_reopen_failure();
                return;
            }
        }
        eprintln!("常驻命令接口启动失败 • {e:#}");
    }
    runtime::run(cfg, launch, jobs, tx);
}

struct Settings {
    cfg: Config,
    active: bool,
    demo: bool,
    engine: Engine,
    monitor: Option<platform::Monitor>,
    #[cfg(target_os = "windows")]
    tray: Option<platform::Tray>,
    desktop: crate::desktop::Desktop,
    #[cfg(target_os = "linux")]
    tray_events: Option<async_channel::Sender<platform::TrayEvent>>,
    login_enabled: bool,
    #[cfg(target_os = "macos")]
    appearance: (bool, usize, bool),
    error: Option<String>,
    monitor_error: Option<String>,
    ready: bool,
    #[cfg(target_os = "macos")]
    capture_granted: bool,
    page: Page,
    choice: Choice,
    ui: settings::Ui,
    recording: Option<usize>,
    held: Vec<String>,
    drag: Option<Slider>,
}

impl Settings {
    fn retry_tool(&mut self, capture: bool, cx: &mut App) {
        if !self.demo {
            self.desktop.retry(capture);
            cx.notify();
        }
    }
    fn tool_action(&mut self, action: crate::desktop::Action, cx: &mut App) {
        if !self.demo {
            self.desktop.queue(action);
            cx.notify();
        }
    }
    fn tray_tool(&mut self, tool: platform::status::TrayTool, cx: &mut App) {
        use platform::status::TrayTool;
        match tool {
            TrayTool::Action(action) => self.tool_action(action, cx),
            TrayTool::ToggleNetwork => {
                self.cfg.tools.show_speed ^= true;
                // Desktop::update reads this flag directly. Leave input hooks alone.
                self.persist(cx);
            }
        }
    }
    fn sync_language(&self, cx: &mut App) {
        if !crate::i18n::apply(self.cfg.language) {
            return;
        }
        #[cfg(target_os = "macos")]
        status::update_menu();
        #[cfg(target_os = "linux")]
        if let Some(tx) = &self.tray_events {
            let _ = tx.try_send(platform::TrayEvent::Language);
        }
        // The Windows tray is rebuilt on demand, but Explorer caches task titles.
        #[cfg(windows)]
        if !self.demo {
            platform::Tray::refresh_tasks(APP_ID);
        }
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    fn refresh_capture_permission(&mut self, cx: &App) {
        let granted = self.demo || platform::screen_capture_allowed();
        if self.capture_granted != granted {
            self.capture_granted = granted;
            cx.notify();
        }
    }

    fn refresh_permission(&mut self, cx: &mut App) {
        #[cfg(target_os = "macos")]
        if self.active && self.page == Page::DesktopTools {
            self.refresh_capture_permission(cx);
        }
        let ready = self.demo || platform::status().is_ok();
        if self.ready != ready {
            self.ready = ready;
            self.monitor = None;
            self.monitor_error = None;
            self.engine.suspend();
            cx.notify();
        }
    }

    fn new(mut cfg: Config, demo: bool) -> Self {
        if !demo {
            cfg.launch_at_login = login_item(None).unwrap_or(false);
        }
        let mut choice = Choice::default();
        choice.pointer(Some(0), false, false, &cfg);
        let ready = demo || platform::status().is_ok();
        Self {
            active: false,
            engine: Engine::default(),
            monitor: None,
            #[cfg(target_os = "linux")]
            tray_events: None,
            #[cfg(target_os = "windows")]
            tray: None,
            desktop: Default::default(),
            login_enabled: cfg.launch_at_login,
            #[cfg(target_os = "macos")]
            appearance: (cfg.show_dock, cfg.icon, cfg.hide_menu_bar_icon),
            cfg,
            error: None,
            monitor_error: None,
            ready,
            #[cfg(target_os = "macos")]
            capture_granted: demo,
            demo,
            page: Page::Icon,
            choice,
            ui: settings::Ui::default(),
            recording: None,
            held: vec![],
            drag: None,
        }
    }

    fn activation(&mut self, active: bool, cx: &mut App) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.held.clear();
        self.cancel_recording();
        if active {
            self.refresh_permission(cx);
            if self.cfg.language.is_system() {
                self.sync_language(cx);
            }
            #[cfg(not(target_os = "windows"))]
            {
                self.monitor = None;
                self.engine.suspend();
            }
            // CPUI can deliver focus after the Windows hook has already
            // started a gesture in the newly focused settings window.
            #[cfg(target_os = "windows")]
            if self
                .monitor
                .as_mut()
                .is_none_or(|m| m.cancel_on_settings_focus())
            {
                self.engine.suspend();
            }
        }
        cx.notify();
    }

    #[cfg(target_os = "linux")]
    fn install_tray(initial: bool, cx: &mut App) -> async_channel::Sender<platform::TrayEvent> {
        use platform::TrayEvent;
        let (events, rx) = async_channel::unbounded();
        let tx = events.clone();
        cx.spawn(async move |this, cx| {
            let tray = match platform::Tray::install(events, initial).await {
                Ok(tray) => tray,
                Err(e) => {
                    eprintln!("系统托盘不可用 • {e:#}");
                    return;
                }
            };
            while let Ok(event) = rx.recv().await {
                if let TrayEvent::Tools(mask) = event {
                    tray.set_tools(mask).await;
                    continue;
                }
                if event == TrayEvent::Language {
                    tray.refresh_menu().await;
                    continue;
                }
                if let TrayEvent::Appearance(dark) = event {
                    if let Err(e) = tray.set_dark(dark).await {
                        eprintln!("无法更新托盘图标 • {e:#}");
                    }
                    continue;
                }
                if this
                    .update(cx, |s, cx| {
                        if let TrayEvent::Tool(tool) = event {
                            s.tray_tool(tool, cx);
                        } else if event == TrayEvent::Quit {
                            cx.quit();
                        } else if event == TrayEvent::CheckUpdates {
                            cx.request_update_check();
                        } else {
                            cx.show_settings();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        tx
    }

    #[cfg(target_os = "macos")]
    fn diagnostics(&self) -> anyhow::Result<String> {
        anyhow::ensure!(
            platform::status().is_ok(),
            "常驻 Xoop 的辅助功能权限尚未生效，请在系统设置中核对正在运行的 Xoop.app"
        );
        let monitor = self.monitor.as_ref();
        let listener = match monitor {
            _ if !self.cfg.enabled => "已停用",
            Some(m) if !m.is_listening() => "连接失效，正在重连",
            Some(_) => "运行中",
            None if self.active => "设置窗口内，暂停监听",
            None => "尚未建立",
        };
        let window = match platform::capture(self.cfg.under_pointer) {
            Ok(t) if self.cfg.excluded(&t.app) => "已排除".into(),
            Ok(t) if self.cfg.ignore_fullscreen && platform::is_fullscreen(&t) => {
                "已忽略全屏窗口".into()
            }
            Ok(_) => "可操作".into(),
            Err(e) => e.to_string(),
        };
        Ok(format!(
            "常驻 Xoop • 辅助功能已授权 • {}\n触发键 {} • 本次监听已触发 {} 次\n{} • {}\n",
            listener,
            self.cfg.trigger_name(),
            monitor.map_or(0, platform::Monitor::trigger_count),
            if self.cfg.under_pointer {
                "光标下的窗口"
            } else {
                "前台窗口"
            },
            window
        ))
    }

    fn save_completions(&mut self, cx: &mut App) -> anyhow::Result<()> {
        if self.engine.completed > 0 {
            let old = self.cfg.times_looped;
            self.cfg.times_looped = old.saturating_add(std::mem::take(&mut self.engine.completed));
            if self.cfg.notify_unlock
                && let Some(index) = settings::UNLOCKS
                    .iter()
                    .rposition(|&n| n > old && n <= self.cfg.times_looped)
            {
                announce(index, cx);
            }
            self.cfg.save()?;
            cx.notify();
        }
        Ok(())
    }

    fn listen(&mut self, jobs: std::sync::mpsc::Receiver<crate::ipc::Job>, cx: &mut App) {
        // Only wakeups coalesce. The native queues retain every input edge.
        let (wake, events) = async_channel::bounded(1);
        #[cfg(target_os = "windows")]
        if self.cfg.enabled && self.ready {
            match platform::Monitor::new(&self.cfg, wake.clone()) {
                Ok(monitor) => self.monitor = Some(monitor),
                Err(e) => self.monitor_error = Some(e.to_string()),
            }
            // Drain the first press on the first update, without a timer.
            let _ = wake.try_send(());
        }
        cx.spawn(async move |this, cx| {
            let mut last: Option<Visual> = None;
            let mut delay = 30;
            // When window management is suspended a canvas may still need
            // modifier taps and wheel events from a pass-through window.
            let mut observer: Option<platform::Monitor> = None;
            let mut retry_observer = std::time::Instant::now();
            #[cfg(target_os = "macos")]
            let mut checked_permission = std::time::Instant::now();
            #[cfg(target_os = "macos")]
            let mut pending: Option<(
                crate::ipc::Job,
                std::time::Instant,
                std::time::Instant,
            )> = None;
            loop {
                let timeout = cx
                    .commands
                    .interval
                    .get()
                    .unwrap_or_else(|| Duration::from_millis(delay));
                let timer = async {
                    async_io::Timer::after(timeout).await;
                };
                futures_lite::future::or(
                    async {
                        let _ = events.recv().await;
                    },
                    timer,
                )
                .await;
                let Ok((visual, next_delay)) = this.update(cx, |s, cx| {
                    #[cfg(target_os = "macos")]
                    {
                        let now = std::time::Instant::now();
                        if status::permission_check_due(checked_permission, now) {
                            checked_permission = now;
                            s.refresh_permission(cx);
                        }
                        s.activation(status::settings_active(), cx);
                    }
                    #[cfg(target_os = "macos")]
                    let next_job = match pending.take() {
                        Some((job, since, next)) if std::time::Instant::now() < next => {
                            pending = Some((job, since, next));
                            None
                        }
                        Some((job, since, _)) => Some((job, Some(since))),
                        None => jobs.try_recv().ok().map(|j| (j, None)),
                    };
                    #[cfg(not(target_os = "macos"))]
                    let next_job = jobs.try_recv().ok().map(|j| (j, ()));
                    if let Some((job, _since)) = next_job
                        && !job.expired()
                    {
                        let args = job.args.iter().map(String::as_str).collect::<Vec<_>>();
                        let result = match args.as_slice() {
                            #[cfg(target_os = "macos")]
                            ["doctor"] => s.diagnostics(),
                            #[cfg(windows)]
                            [crate::update::CHECK_UPDATES_ARG] => {
                                cx.request_update_check();
                                Ok(String::new())
                            }
                            #[cfg(target_os = "windows")]
                            [SHOW_SETTINGS | ABOUT_ARG | TOOLS_ARG] => {
                                if args[0] == ABOUT_ARG {
                                    s.select_page(Page::About, cx);
                                }
                                s.tray
                                    .as_ref()
                                    .ok_or_else(|| anyhow::anyhow!("系统托盘不可用"))
                                    .and_then(|tray| {
                                        if args[0] == TOOLS_ARG {
                                            tray.show_tools()
                                        } else {
                                            tray.show()
                                        }
                                    })
                                    .map(|()| String::new())
                            }
                            _ => crate::automation::execute(&s.cfg, Some(&mut s.engine), &args),
                        };
                        if let Err(e) = s.save_completions(cx) {
                            s.error = Some(e.to_string());
                        }
                        #[cfg(target_os = "macos")]
                        let retry = result
                            .as_ref()
                            .err()
                            .and_then(|e| e.downcast_ref::<crate::automation::MissingAppWindow>())
                            .is_some_and(|e| match _since {
                                Some(start) => start.elapsed() < Duration::from_secs(3),
                                None => status::open_if_stopped(&e.0),
                            });
                        #[cfg(target_os = "macos")]
                        if retry {
                            // Yield to AppKit while the requested app creates its first window.
                            let now = std::time::Instant::now();
                            pending = Some((
                                job,
                                _since.unwrap_or(now),
                                now + Duration::from_millis(100),
                            ));
                        } else if let Some(message) = job.finish(result) {
                            status::present(&message);
                        }
                        #[cfg(not(target_os = "macos"))]
                        if let Some(message) = job.finish(result) {
                            println!("{message}");
                        }
                        cx.notify();
                    }
                    let paused =
                        s.active && (s.recording.is_some() || s.ui.editing() || s.drag.is_some());
                    #[cfg(target_os = "windows")]
                    if s.cfg.enabled && !s.ready {
                        // GetCursorPos may be unavailable briefly at login.
                        s.refresh_permission(cx);
                    }
                    let paused = paused || s.desktop.blocks_window_management();
                    // The settings window can receive its own AppKit events
                    // without permission to control other apps.
                    let can_listen = s.ready || (cfg!(target_os = "macos") && s.active);
                    if !s.cfg.enabled || paused || !can_listen {
                        if s.monitor.take().is_some() {
                            s.engine.suspend();
                        }
                        if !s.ready || !s.desktop.needs_pointer_observer() {
                            observer = None;
                        } else {
                            #[cfg(target_os = "macos")]
                            if observer.as_ref().is_some_and(|m| !m.is_listening()) {
                                observer = None;
                            }
                            let now = std::time::Instant::now();
                            if observer.is_none() && now >= retry_observer {
                                let mut passive = s.cfg.clone();
                                passive.enabled = false;
                                passive.trigger.clear();
                                passive.enable_gestures = false;
                                passive.middle_click = false;
                                #[cfg(target_os = "macos")]
                                let opened = platform::Monitor::new(&passive, false, wake.clone());
                                #[cfg(not(target_os = "macos"))]
                                let opened = platform::Monitor::new(&passive, wake.clone());
                                observer = opened.ok();
                                if observer.is_none() {
                                    retry_observer = now + Duration::from_secs(2);
                                }
                            }
                        }
                        if s.active
                            && let Some(v) = s.custom_preview()
                        {
                            return (Some(v), 16);
                        }
                        // Keep the hidden client responsive to IPC and changes in AX permission
                        // without redrawing the entire settings tree at 20 Hz.
                        return (None, if !s.cfg.enabled || !s.ready { 200 } else { 50 });
                    }
                    observer = None;
                    let result = (|| -> anyhow::Result<Option<Visual>> {
                        #[cfg(target_os = "windows")]
                        if s.monitor.as_ref().is_some_and(|m| m.needs_restart(&s.cfg)) {
                            s.monitor = None;
                        }
                        #[cfg(target_os = "macos")]
                        if s.monitor
                            .as_ref()
                            .is_some_and(|m| !m.is_listening() || m.settings_active() != s.active)
                        {
                            s.monitor = None;
                        }
                        if s.monitor.is_none() {
                            s.engine.suspend();
                            #[cfg(target_os = "macos")]
                            {
                                s.monitor =
                                    Some(platform::Monitor::new(&s.cfg, s.active, wake.clone())?);
                            }
                            #[cfg(not(target_os = "macos"))]
                            {
                                s.monitor = Some(platform::Monitor::new(&s.cfg, wake.clone())?);
                            }
                            // A recovered monitor can stay idle for a long time
                            // before the first overlay. Clear only its own error.
                            if s.monitor_error.take().is_some() {
                                cx.notify();
                            }
                        }
                        let monitor = s.monitor.as_mut().unwrap();
                        let mut visual = None;
                        #[cfg(any(windows, target_os = "linux"))]
                        let samples = monitor.samples(&s.cfg, s.desktop.recording_window())?;
                        #[cfg(target_os = "macos")]
                        let samples = monitor.samples(&s.cfg)?;
                        for mut input in samples {
                            // Keep idle mouse and touch samples in settings
                            // out of the global drag and gesture handlers.
                            if s.active && !input.trigger {
                                input.preview_only = true;
                            }
                            visual = s.engine.tick(&s.cfg, input)?;
                            #[cfg(not(target_os = "windows"))]
                            if s.engine.blocked() {
                                monitor.cancel();
                            }
                        }
                        // The Windows hook can queue a cancel, release and new
                        // press before one frame. Only cancel a still-blocked
                        // gesture after consuming its release and any re-press.
                        #[cfg(target_os = "windows")]
                        if s.engine.blocked() {
                            monitor.cancel();
                        }
                        s.save_completions(cx)?;
                        Ok(visual)
                    })();
                    match result {
                        Ok(visual) => {
                            if visual.is_some() && s.error.is_some() {
                                s.error = None;
                                cx.notify();
                            }
                            (
                                visual.filter(|v| {
                                    (v.frame.is_some() && (s.cfg.preview || !v.ring))
                                        || (v.ring && s.cfg.radial)
                                }),
                                if s.engine.busy() { 12 } else { 18 },
                            )
                        }
                        Err(e) => {
                            s.engine.cancel();
                            if let Some(m) = s.monitor.as_mut() {
                                m.cancel();
                            }
                            let message = e.to_string();
                            let error = if s.monitor.is_none() {
                                &mut s.monitor_error
                            } else {
                                &mut s.error
                            };
                            if error.as_ref() != Some(&message) {
                                *error = Some(message);
                                cx.notify();
                            }
                            (None, if s.monitor.is_none() { 1000 } else { 100 })
                        }
                    }
                }) else {
                    break;
                };
                delay = next_delay;
                if visual == last {
                    continue;
                }
                last = visual;
                cx.commands.visual.set(Some(visual));
            }
        })
        .detach();
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn pick_apps(&mut self, cx: &mut App) {
        cx.commands.pick_files.set(true);
        cx.notify();
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn selected_apps(&mut self, paths: &[std::path::PathBuf], cx: &mut App) {
        for path in paths {
            #[cfg(target_os = "macos")]
            let id = path
                .to_str()
                .filter(|_| path.extension().is_some_and(|ext| ext == "app"))
                .and_then(|p| {
                    use objc2_foundation::{NSBundle, NSString};
                    NSBundle::bundleWithPath(&NSString::from_str(p))?
                        .bundleIdentifier()
                        .map(|id| id.to_string())
                });
            #[cfg(target_os = "windows")]
            let id = path
                .file_name()
                .and_then(|p| p.to_str())
                .filter(|p| p.to_ascii_lowercase().ends_with(".exe"))
                .map(str::to_string);
            if let Some(id) = id {
                self.add_exclusion(id, cx);
            } else {
                self.error = Some(tr("所选文件不是可识别的应用").into());
                cx.notify();
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn sync_appearance(&mut self) {
        let appearance = (
            self.cfg.show_dock,
            self.cfg.icon,
            self.cfg.hide_menu_bar_icon,
        );
        if self.appearance != appearance {
            status::appearance(&self.cfg);
            self.appearance = appearance;
        }
    }

    #[cfg(unix)]
    fn sync_tray_tools(&self) {
        let mask = self.cfg.tools.tray_mask();
        #[cfg(target_os = "macos")]
        status::set_tools(mask);
        #[cfg(target_os = "linux")]
        if let Some(tx) = &self.tray_events {
            let _ = tx.try_send(platform::TrayEvent::Tools(mask));
        }
    }

    fn save(&mut self, cx: &mut App) {
        self.sync_language(cx);
        // Leave the Windows listener running across appearance and language
        // changes, including while a modifier is held.
        #[cfg(not(target_os = "windows"))]
        {
            self.monitor = None;
        }
        #[cfg(target_os = "windows")]
        if self
            .monitor
            .as_ref()
            .is_some_and(|m| m.needs_restart(&self.cfg))
        {
            self.monitor = None;
        }
        if !self.cfg.enabled {
            self.engine.cancel();
            self.engine.restore_all();
        }
        if !self.demo {
            #[cfg(target_os = "macos")]
            self.sync_appearance();
            #[cfg(unix)]
            self.sync_tray_tools();
            if self.login_enabled != self.cfg.launch_at_login {
                match login_item(Some(self.cfg.launch_at_login)) {
                    Ok(value) => {
                        self.login_enabled = value;
                        self.cfg.launch_at_login = value;
                    }
                    Err(error) => {
                        self.cfg.launch_at_login = self.login_enabled;
                        self.error = Some(error.to_string());
                        cx.notify();
                        return;
                    }
                }
            }
        }
        self.persist(cx);
    }

    fn persist(&mut self, cx: &App) {
        if !self.demo {
            self.error = self
                .cfg
                .save()
                .err()
                .map(|e| format!("{} • {e}", tr("无法保存设置")));
        }
        cx.notify();
    }
}

/// A short, noninteractive native overlay check. This path never captures or changes a target window.
pub fn preview_only(cfg: Config) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    platform::prepare_preview()?;
    let screen = platform::screens()?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("找不到显示器"))?;
    let mut choice = Choice::default();
    choice.keyboard(Action::Left, false);
    let visual = Visual {
        screen: screen.bounds,
        ring: true,
        corner: cfg.corner as f32,
        anchor: screen.work.center(),
        choice,
        frame: Some(Action::Left.frame(screen.work, Rect::default(), cfg.padding(), 0.)),
    };
    runtime::preview(Overlay::new(visual, cfg))
}

fn unlock_view(index: usize) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .p(px(12.))
        .gap(px(14.))
        .rounded(px(18.))
        .bg(rgba(0x171820ed))
        .child(settings::badge(index))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .text_color(white())
                .text_size(px(15.))
                .child(tr("已解锁新图标"))
                .child(div().text_size(px(12.)).text_color(rgba(0xffffffbd)).child(
                    tr("已使用 Xoop {} 次").replace("{}", &settings::UNLOCKS[index].to_string()),
                )),
        )
}

fn announce(index: usize, cx: &mut App) {
    cx.commands.unlock.set(Some(index));
    cx.notify();
}
