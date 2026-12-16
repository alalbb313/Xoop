use crate::{
    config::Config,
    engine::{Engine, Visual},
    gesture::Choice,
    i18n::tr,
    layout::{Action, Rect},
    overlay::{self, Overlay},
    platform,
};
use gpui::{prelude::*, *};
use std::{sync::Arc, time::Duration};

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

actions!(xoop_app, [Quit, Minimize, CheckForUpdates]);
#[cfg(target_os = "macos")]
actions!(xoop_app, [CloseSettings]);

// Keep the signed macOS application identity used by previous installations.
#[cfg(target_os = "macos")]
const APP_ID: &str = "app.loop.gpui";
#[cfg(not(target_os = "macos"))]
const APP_ID: &str = "app.xoop.gpui";

// The About page and the macOS status menu both use the repository for donations.
const REPOSITORY_URL: &str = "https://github.com/alalbb313/Xoop";
const FEEDBACK_URL: &str = "https://github.com/alalbb313/Xoop/issues/new";

const CHECK_FOR_UPDATES: &str = "检查更新…";
#[cfg(target_os = "windows")]
const SHOW_SETTINGS: &str = "show-settings";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    Normal,
    Demo,
    Login,
}

fn app_menu_labels() -> [&'static str; 3] {
    [tr(CHECK_FOR_UPDATES), tr("最小化"), tr("退出 Xoop")]
}

fn update_app_menu(cx: &App) {
    let [check, minimize, quit] = app_menu_labels();
    cx.set_menus([Menu::new("Xoop").items([
        MenuItem::action(check, CheckForUpdates),
        MenuItem::separator(),
        MenuItem::action(minimize, Minimize),
        MenuItem::separator(),
        MenuItem::action(quit, Quit),
    ])]);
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
        match crate::ipc::request(&[SHOW_SETTINGS]) {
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
    let app = gpui_platform::application();
    if !demo {
        #[cfg(target_os = "macos")]
        app.on_reopen(|_| status::show_settings());
        app.on_open_urls(move |urls| {
            for url in urls {
                let _ = tx.send(crate::ipc::Job::url(url));
            }
        });
    }
    app.with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            cx.set_app_identity(APP_ID, "Xoop");
            cx.on_action(|_: &Quit, cx| cx.quit());
            #[cfg(target_os = "macos")]
            if !demo {
                cx.bind_keys([KeyBinding::new("cmd-w", CloseSettings, None)]);
                cx.on_action(|_: &CloseSettings, cx| status::close_settings(cx));
            }
            cx.bind_keys([
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "cmd-q"
                    } else {
                        "ctrl-q"
                    },
                    Quit,
                    None,
                ),
                KeyBinding::new(
                    if cfg!(target_os = "macos") {
                        "cmd-m"
                    } else {
                        "ctrl-m"
                    },
                    Minimize,
                    None,
                ),
            ]);
            update_app_menu(cx);
            let bounds = Bounds::centered(
                None,
                size(
                    px(if cfg.inspector {
                        settings::WIDTH
                    } else {
                        settings::RAIL
                    }),
                    px(652.),
                ),
                cx,
            );
            let options = WindowOptions {
                focus: !login,
                show: !(login && cfg!(target_os = "windows")),
                titlebar: Some(TitlebarOptions {
                    title: Some("Xoop".into()),
                    appears_transparent: cfg!(target_os = "macos"),
                    traffic_light_position: Some(point(px(19.), px(18.))),
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(settings::RAIL), px(546.))),
                // X11 supports transparency but GPUI cannot request a compositor blur there.
                window_background: if cfg!(target_os = "linux") {
                    WindowBackgroundAppearance::Opaque
                } else {
                    WindowBackgroundAppearance::Blurred
                },
                app_id: Some(APP_ID.into()),
                ..Default::default()
            };
            let open = cx.open_window(options, move |w, cx| {
                if !login {
                    cx.activate(true);
                }
                let settings = cx.new(|cx| Settings::new(cfg, demo, jobs, w, cx));
                #[cfg(target_os = "windows")]
                if login
                    && settings
                        .read(cx)
                        .tray
                        .as_ref()
                        .is_none_or(|t| !t.is_available())
                {
                    // Keep the settings window accessible when Explorer isn't ready.
                    w.activate_window();
                }
                #[cfg(target_os = "linux")]
                if login {
                    w.minimize_window();
                }
                let view = settings.downgrade();
                cx.on_action(move |_: &CheckForUpdates, cx| {
                    let _ = view.update(cx, |s, cx| s.check_updates(cx));
                });
                settings
            });
            cx.spawn(async move |cx| {
                if let Err(e) = open.await {
                    eprintln!("Xoop 启动失败 • {e:#}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
}

struct Settings {
    cfg: Config,
    focus: FocusHandle,
    active: bool,
    demo: bool,
    engine: Engine,
    monitor: Option<platform::Monitor>,
    #[cfg(target_os = "windows")]
    tray: Option<platform::Tray>,
    #[cfg(target_os = "linux")]
    tray_events: Option<async_channel::Sender<platform::TrayEvent>>,
    login_enabled: bool,
    #[cfg(target_os = "macos")]
    appearance: (bool, usize, bool),
    error: Option<String>,
    monitor_error: Option<String>,
    ready: bool,
    page: Page,
    choice: Choice,
    ui: settings::Ui,
    recording: Option<usize>,
    held: Vec<String>,
    drag: Option<Slider>,
}

impl Settings {
    fn sync_language(&self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        let previous = app_menu_labels();
        if !crate::i18n::apply(self.cfg.language) {
            return;
        }
        #[cfg(not(target_os = "macos"))]
        update_app_menu(cx);
        #[cfg(target_os = "macos")]
        {
            if status::relabel_app_menu(previous).is_none() {
                update_app_menu(cx);
            }
            status::update_menu();
        }
        #[cfg(target_os = "linux")]
        if let Some(tx) = &self.tray_events {
            let _ = tx.try_send(platform::TrayEvent::Language);
        }
        // Windows builds its tray menu on demand, using the current language.
        cx.notify();
    }

    fn refresh_permission(&mut self, cx: &mut Context<Self>) {
        let ready = self.demo || platform::status().is_ok();
        if self.ready != ready {
            self.ready = ready;
            self.monitor = None;
            self.monitor_error = None;
            self.engine.suspend();
            cx.notify();
        }
    }

    fn new(
        cfg: Config,
        demo: bool,
        jobs: std::sync::mpsc::Receiver<crate::ipc::Job>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let cfg = {
            let mut cfg = cfg;
            if !demo {
                cfg.launch_at_login = login_item(None).unwrap_or(false);
            }
            cfg
        };
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        cx.observe_window_activation(w, |s, w, cx| {
            s.active = w.is_window_active();
            s.held.clear();
            s.cancel_recording();
            if s.active {
                s.refresh_permission(cx);
                if s.cfg.language.is_system() {
                    s.sync_language(cx);
                }
                #[cfg(not(target_os = "windows"))]
                {
                    s.monitor = None;
                }
                // Windows decides whether to preview at key-down. Keep both
                // hooks installed across focus changes so the first press lands.
                #[cfg(target_os = "windows")]
                if let Some(m) = s.monitor.as_mut() {
                    m.cancel();
                }
                s.engine.suspend();
            }
            cx.notify();
        })
        .detach();
        cx.on_app_quit(|s, _| {
            s.monitor = None;
            s.engine.restore_all();
            #[cfg(target_os = "windows")]
            {
                s.tray = None;
                platform::restore_fullscreen();
            }
            async {}
        })
        .detach();
        #[cfg(target_os = "linux")]
        let tray_events = (!demo).then(|| Self::install_tray(w, cx));
        if !demo {
            #[cfg(target_os = "macos")]
            if let Err(e) = status::install(w, cx) {
                eprintln!("菜单栏不可用 • {e}");
            }
            #[cfg(target_os = "macos")]
            status::appearance(&cfg, cx);
            Self::listen(jobs, cx);
        }
        let mut choice = Choice::default();
        Self::preview_clock(cx);
        choice.pointer(Some(0), false, false, &cfg);
        let ready = demo || platform::status().is_ok();
        #[cfg(target_os = "windows")]
        if let Err(e) = platform::set_app_icon(w, cfg.icon) {
            eprintln!("无法设置窗口图标 • {e:#}");
        }
        Self {
            focus,
            active: w.is_window_active(),
            engine: Engine::default(),
            monitor: None,
            #[cfg(target_os = "linux")]
            tray_events,
            #[cfg(target_os = "windows")]
            tray: if demo {
                None
            } else {
                platform::Tray::install(w)
                    .inspect_err(|e| eprintln!("系统托盘不可用 • {e:#}"))
                    .ok()
            },
            login_enabled: cfg.launch_at_login,
            #[cfg(target_os = "macos")]
            appearance: (cfg.show_dock, cfg.icon, cfg.hide_menu_bar_icon),
            cfg,
            error: None,
            monitor_error: None,
            ready,
            demo,
            page: Page::Icon,
            choice,
            ui: settings::Ui::default(),
            recording: None,
            held: vec![],
            drag: None,
        }
    }

    #[cfg(target_os = "linux")]
    fn install_tray(
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> async_channel::Sender<platform::TrayEvent> {
        use platform::TrayEvent;
        let dark = |w: &Window| {
            matches!(
                w.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            )
        };
        let initial = dark(w);
        let (events, rx) = async_channel::unbounded();
        let tx = events.clone();
        let theme = events.clone();
        cx.observe_window_appearance(w, move |_, w, _| {
            let _ = theme.try_send(TrayEvent::Appearance(dark(w)));
        })
        .detach();
        let app_events = events.clone();
        cx.on_release(move |_, _| {
            app_events.close();
        })
        .detach();
        cx.spawn_in(w, async move |this, cx| {
            let tray = match platform::Tray::install(events, initial).await {
                Ok(tray) => tray,
                Err(e) => {
                    eprintln!("系统托盘不可用 • {e:#}");
                    return;
                }
            };
            while let Ok(event) = rx.recv().await {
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
                    .update_in(cx, |s, w, cx| {
                        if event == TrayEvent::Quit {
                            cx.quit();
                        } else {
                            w.activate_window();
                            if event == TrayEvent::CheckUpdates {
                                s.check_updates(cx);
                            }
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
            Some(m) if m.settings_active() && !self.cfg.under_pointer => "设置窗口内，仅预览",
            Some(_) => "运行中",
            None if self.active => "设置窗口内，暂停监听",
            None => "尚未建立",
        };
        let window = if self.active && !self.cfg.under_pointer {
            "请切换到目标窗口".into()
        } else {
            match platform::capture(self.cfg.under_pointer) {
                Ok(t) if self.cfg.excluded(&t.app) => "已排除".into(),
                Ok(t) if self.cfg.ignore_fullscreen && platform::is_fullscreen(&t) => {
                    "已忽略全屏窗口".into()
                }
                Ok(_) => "可操作".into(),
                Err(e) => e.to_string(),
            }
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

    fn save_completions(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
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

    fn listen(jobs: std::sync::mpsc::Receiver<crate::ipc::Job>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut overlay: Option<WindowHandle<Overlay>> = None;
            let mut last: Option<Visual> = None;
            let mut delay = 30;
            let mut cadence: Option<overlay::Cadence> = None;
            // Only wakeups coalesce. The native queues retain every input edge.
            let (wake, events) = async_channel::bounded(1);
            #[cfg(target_os = "macos")]
            let mut checked_permission = std::time::Instant::now();
            #[cfg(target_os = "macos")]
            let mut pending: Option<(
                crate::ipc::Job,
                std::time::Instant,
                std::time::Instant,
            )> = None;
            loop {
                let timeout = cadence.as_ref().map_or_else(
                    || Duration::from_millis(delay),
                    overlay::Cadence::pointer_interval,
                );
                let timer = cx.background_executor().timer(timeout);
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
                        if status::take_update_request() {
                            s.check_updates(cx);
                        }
                        let now = std::time::Instant::now();
                        if status::permission_check_due(checked_permission, now) {
                            checked_permission = now;
                            s.refresh_permission(cx);
                        }
                        let active = status::settings_active();
                        if s.active != active {
                            s.active = active;
                            if active {
                                s.engine.suspend();
                            }
                            cx.notify();
                        }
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
                            #[cfg(target_os = "windows")]
                            [SHOW_SETTINGS] => s
                                .tray
                                .as_ref()
                                .ok_or_else(|| anyhow::anyhow!("系统托盘不可用"))
                                .and_then(|tray| tray.show())
                                .map(|()| String::new()),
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
                    let paused = s.active
                        && ((!s.cfg.radial && !s.cfg.under_pointer)
                            || s.recording.is_some()
                            || s.ui.editing()
                            || s.drag.is_some());
                    if !s.cfg.enabled || paused || !s.ready {
                        if s.monitor.take().is_some() {
                            s.engine.suspend();
                        }
                        if s.active
                            && let Some(v) = s.custom_preview()
                        {
                            return (Some(v), 16);
                        }
                        return (None, 50);
                    }
                    let result = (|| -> anyhow::Result<Option<Visual>> {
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
                        for mut input in monitor.samples(&s.cfg)? {
                            // Keep idle mouse and touch samples in settings
                            // out of the global drag and gesture handlers.
                            if s.active && !input.trigger {
                                input.preview_only = true;
                            }
                            visual = s.engine.tick(&s.cfg, input)?;
                            if s.engine.blocked() {
                                monitor.cancel();
                            }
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
                if last.map(|v| v.screen) != visual.map(|v| v.screen)
                    && let Some(h) = overlay.take()
                {
                    cadence = None;
                    let _ = h.update(cx, |_, w, _| w.remove_window());
                }
                last = visual;
                let Some(v) = visual else { continue };
                if let Some(h) = overlay {
                    if h.update(cx, |o, _, cx| o.set_visual(v, cx)).is_ok() {
                        continue;
                    }
                    overlay = None;
                    cadence = None;
                }
                let Ok(cfg) = this.update(cx, |s, _| s.cfg.clone()) else {
                    break;
                };
                match overlay::show(v, cfg, cx).await {
                    Ok(h) => {
                        cadence = h.read_with(cx, |view, _| view.cadence()).ok();
                        overlay = Some(h);
                    }
                    Err(e) => {
                        let _ = this.update(cx, |s, cx| {
                            s.engine.cancel();
                            if let Some(m) = s.monitor.as_mut() {
                                m.cancel();
                            }
                            s.error = Some(e.to_string());
                            cx.notify();
                        });
                    }
                }
            }
            if let Some(h) = overlay {
                let _ = h.update(cx, |_, w, _| w.remove_window());
            }
        })
        .detach();
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn pick_apps(&mut self, cx: &mut Context<Self>) {
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("添加").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = response.await else {
                return;
            };
            let _ = this.update(cx, |s, cx| {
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
                        s.add_exclusion(id, cx);
                    } else {
                        s.error = Some(tr("所选文件不是可识别的应用").into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    #[cfg(target_os = "macos")]
    fn sync_appearance(&mut self, cx: &mut App) {
        let appearance = (
            self.cfg.show_dock,
            self.cfg.icon,
            self.cfg.hide_menu_bar_icon,
        );
        if self.appearance != appearance {
            status::appearance(&self.cfg, cx);
            self.appearance = appearance;
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.sync_language(cx);
        self.monitor = None;
        if !self.cfg.enabled {
            self.engine.cancel();
            self.engine.restore_all();
        }
        if !self.demo {
            #[cfg(target_os = "macos")]
            self.sync_appearance(cx);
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
    gpui_platform::application().run(move |cx| {
        cx.spawn(async move |cx| {
            match overlay::show(visual, cfg, cx).await {
                Err(e) => eprintln!("无法打开预览 • {e:#}"),
                Ok(h) => {
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                    let _ = h.update(cx, |_, w, _| w.remove_window());
                }
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    Ok(())
}

struct Unlock(usize);
impl Render for Unlock {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .p(px(12.))
            .gap(px(14.))
            .rounded(px(18.))
            .bg(rgba(0x171820ed))
            .child(settings::badge(self.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_color(white())
                    .text_size(px(15.))
                    .child(tr("已解锁新图标"))
                    .child(
                        div().text_size(px(12.)).text_color(rgba(0xffffffbd)).child(
                            tr("已使用 Xoop {} 次")
                                .replace("{}", &settings::UNLOCKS[self.0].to_string()),
                        ),
                    ),
            )
    }
}
fn announce(index: usize, cx: &mut Context<Settings>) {
    let Some(display) = cx.primary_display() else {
        return;
    };
    let frame = display.bounds();
    let bounds = Bounds::new(
        point(frame.right() - px(302.), frame.top() + px(52.)),
        size(px(280.), px(86.)),
    );
    cx.spawn(async move |_, cx| {
        let opened = cx
            .update(|cx| {
                cx.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        titlebar: None,
                        focus: false,
                        kind: WindowKind::PopUp,
                        is_resizable: false,
                        is_minimizable: false,
                        window_background: WindowBackgroundAppearance::Transparent,
                        ..Default::default()
                    },
                    move |_, cx| cx.new(|_| Unlock(index)),
                )
            })
            .await;
        if let Ok(handle) = opened {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = handle.update(cx, |_, w, _| w.remove_window());
        }
    })
    .detach();
}
