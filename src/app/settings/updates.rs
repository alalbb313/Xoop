use super::*;
use crate::i18n::tr;
use crate::update::{self, Check};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub(super) struct Updater {
    state: State,
    pub(super) waiting_for_editor: bool,
    // Dropping the sheet cancels its pending result. Download workers only
    // have a weak progress handle and cannot initiate an install by themselves.
    task: Option<Task<()>>,
}

#[derive(Default)]
enum State {
    #[default]
    Checking,
    Result(Check),
    Failed(String),
    Downloading {
        bytes: Arc<AtomicU64>,
        size: u64,
    },
    Installing {
        system: bool,
    },
}

impl Updater {
    pub(super) fn installing(&self) -> bool {
        matches!(self.state, State::Installing { .. })
    }
}

#[test]
fn menu_checks_wait_for_capture_and_preserve_unfinished_edits() {
    use std::rc::Rc;

    let owner = Settings::test_window(Config::default());
    // Leave the executor unpolled so this test never contacts GitHub.
    let executor = Rc::new(async_executor::LocalExecutor::new());
    let mut cx = App::new(&owner, &executor);
    cx.request_update_check();
    cx.request_update_check();
    assert!(!cx.take_update_check(true));
    assert!(cx.take_update_check(false));
    assert!(!cx.take_update_check(false));

    let mut settings = owner.borrow_mut();
    settings.open(Sheet::Custom);
    settings.check_updates(&mut cx);
    assert!(settings.ui.sheet == Some(Sheet::Custom));
    assert!(settings.ui.updater.task.is_none());
    assert!(settings.ui.updater.waiting_for_editor);
    settings.close();
    settings.resume_update_check(&mut cx);
    assert!(!settings.ui.updater.waiting_for_editor);
    assert!(settings.ui.sheet == Some(Sheet::Update));
    assert!(settings.ui.updater.task.is_some());
    settings.close();
    assert!(settings.ui.updater.task.is_none());
}

impl Settings {
    pub(super) fn resume_update_check(&mut self, cx: &mut Cx) {
        if self.ui.updater.waiting_for_editor && self.ui.sheet.is_none() {
            self.check_updates(cx);
        }
    }

    pub(in crate::app) fn check_updates(&mut self, cx: &mut Cx) {
        if self.ui.sheet.is_some_and(|s| s != Sheet::Update) {
            // Return to the unfinished editor first. Check once it closes.
            self.ui.updater.waiting_for_editor = true;
            return;
        }
        self.ui.updater.waiting_for_editor = false;
        if self.ui.sheet == Some(Sheet::Update)
            && matches!(
                self.ui.updater.state,
                State::Checking | State::Downloading { .. } | State::Installing { .. }
            )
        {
            return;
        }
        self.cancel_recording();
        self.open(Sheet::Update);
        self.ui.updater.state = State::Checking;
        self.ui.updater.task = Some(cx.spawn(async |view, cx| {
            let result = blocking::unblock(update::check).await;
            let _ = view.update(cx, |s, cx| {
                s.ui.updater.state = match result {
                    Ok(check) => State::Result(check),
                    Err(e) => State::Failed(e.to_string()),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn install_update(&mut self, cx: &mut Cx) {
        let State::Result(Check::Available(release)) = &self.ui.updater.state else {
            return;
        };
        if self.demo {
            return;
        }
        let release = release.clone();
        let system = release.system_package();
        let bytes = Arc::new(AtomicU64::new(0));
        let progress = Arc::downgrade(&bytes);
        self.ui.updater.state = State::Downloading {
            bytes,
            size: release.size,
        };
        self.ui.updater.task = Some(cx.spawn(async move |view, cx| {
            let result = blocking::unblock(move || release.download(progress)).await;
            let result = match result {
                Ok(package) => {
                    if view
                        .update(cx, |s, cx| {
                            s.ui.updater.state = State::Installing { system };
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                    blocking::unblock(move || package.install()).await
                }
                Err(e) => Err(e),
            };
            let _ = view.update(cx, |s, cx| match result {
                Ok(()) => cx.quit(),
                Err(e) => {
                    s.ui.updater.state = State::Failed(e.to_string());
                    cx.notify();
                }
            });
        }));
        cx.spawn(async |view, cx| {
            loop {
                async_io::Timer::after(Duration::from_millis(120)).await;
                if !view
                    .update(cx, |s, cx| {
                        let busy = matches!(s.ui.updater.state, State::Downloading { .. });
                        if busy {
                            cx.notify();
                        }
                        busy
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn update_sheet(&self, cx: &mut Cx) -> Div {
        use State::*;
        let current = env!("CARGO_PKG_VERSION");
        let state = &self.ui.updater.state;
        let (title, text) = match state {
            Checking => (
                tr("正在检查更新…").into(),
                tr("正在从 GitHub 获取 Xoop 最新正式版。").into(),
            ),
            Result(Check::NoRelease) => (
                tr("暂无正式版").into(),
                tr("GitHub 上还没有可用的 Xoop 正式版。").into(),
            ),
            Result(Check::Current) => (
                tr("Xoop 已是最新版本").into(),
                tr("当前没有更新的正式版。").into(),
            ),
            Result(Check::Available(r)) => (
                tr("发现新版本 {}").replace("{}", &r.version.to_string()),
                if self.demo {
                    tr("请正常启动 Xoop 后安装更新。").into()
                } else if r.system_package() && !cfg!(target_os = "macos") {
                    format!(
                        "{:.1} MB · {}",
                        r.size as f64 / 1048576.,
                        tr("请在系统安装器中完成更新，然后重新打开 Xoop。")
                    )
                } else {
                    tr("下载 {} MB，安装后将自动重启 Xoop。你的设置会保留。")
                        .replace("{}", &format!("{:.1}", r.size as f64 / 1048576.))
                },
            ),
            Failed(e) => (tr("更新失败").into(), tr(e).to_owned()),
            Downloading { bytes, size } => {
                let n = bytes.load(Ordering::Relaxed);
                (
                    tr("正在下载更新… {}%").replace("{}", &(n * 100 / size).to_string()),
                    format!(
                        "{:.1} MB / {:.1} MB",
                        n as f64 / 1048576.,
                        *size as f64 / 1048576.
                    ),
                )
            }
            Installing { system } => (
                tr("正在验证并安装…").into(),
                if *system && !cfg!(target_os = "macos") {
                    tr("请在系统安装器中完成更新，然后重新打开 Xoop。")
                } else {
                    tr("完成后 Xoop 将自动重新启动。")
                }
                .into(),
            ),
        };
        let mut content = column()
            .px(px(4.))
            .pb(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(theming::app_image(self.cfg.icon, 56.))
                    .child(
                        stack()
                            .flex_1()
                            .gap(px(5.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                self.caption(format!("Xoop {current}  ·  {}", tr("GitHub 正式版"))),
                            ),
                    ),
            )
            .child(div().px(px(5.)).line_height(px(19.)).child(text));
        if let Downloading { bytes, size } = state {
            let fraction = bytes.load(Ordering::Relaxed) as f32 / *size as f32;
            content = content.child(
                div().h(px(5.)).rounded_full().bg(self.fill()).child(
                    div()
                        .h_full()
                        .rounded_full()
                        .bg(self.accent())
                        .w(relative(fraction)),
                ),
            );
        }
        let primary = |cx: &mut Cx, label, action: fn(&mut Self, &mut Cx)| {
            self.primary_button("update-primary", label, cx, action)
        };
        let mut buttons = div().flex().gap(px(8.));
        let cancel = |cx: &mut Cx, text: &'static str| {
            self.button("update-dismiss", text, cx, |s, _| s.close())
                .bg(self.fill())
        };
        buttons = match state {
            Installing { .. } => return content,
            Checking | Downloading { .. } => buttons.child(cancel(cx, tr("取消"))),
            Result(Check::Available(release)) if !self.demo => {
                buttons.child(cancel(cx, tr("稍后"))).child(primary(
                    cx,
                    if release.system_package() {
                        tr("打开安装包")
                    } else {
                        tr("更新并重新启动")
                    },
                    Self::install_update,
                ))
            }
            Failed(_) => buttons.child(cancel(cx, tr("关闭"))).child(primary(
                cx,
                tr("重试"),
                Self::check_updates,
            )),
            _ => buttons.child(primary(cx, tr("好"), |s, _| s.close())),
        };
        content.child(buttons)
    }
}
