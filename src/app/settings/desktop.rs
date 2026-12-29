//! Desktop tools share the portable Xoop settings store. Selecting a tab or
//! expanding an appearance row must never start a helper or write a config.
use super::*;
use crate::desktop::{
    Action as ToolAction, BarConfig, CanvasBackground, Effect, Finish, StillFormat,
};

mod clipboard;
mod hotkeys;
mod menu;
use menu::OptionRow;
mod ping;
mod rack;
pub(super) use rack::release_previews;
mod toolbar;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CapturePage {
    General,
    Hotkeys,
    Toolbar,
    Rack,
    Clipboard,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolColor {
    Border,
    Mouse,
    Initial(crate::desktop::ToolbarKind),
}

impl ToolColor {
    pub(super) fn set(self, cfg: &mut Config, value: u32) {
        let value = value & 0xFF_FFFF;
        match self {
            Self::Border => cfg.tools.capture_border_color = value,
            Self::Mouse => cfg.tools.demo_color = value,
            Self::Initial(kind) => cfg.tools.bar_style_mut(kind).initial.color = value,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Capture(CapturePage),
    Taskbar,
}

impl Default for Tab {
    fn default() -> Self {
        Self::Capture(CapturePage::General)
    }
}

impl ToolUi {
    pub(super) fn scroll_page(&self) -> usize {
        match self.tab {
            Tab::Capture(page) => page as usize,
            Tab::Taskbar => 5,
        }
    }
}

#[derive(Default)]
pub(super) struct ToolUi {
    tab: Tab,
    keys: hotkeys::Editor,
    clip_prompt: Option<clipboard::Prompt>,
    ping: ping::Editor,
    screens: usize,
    menu: Option<menu::Menu>,
    menu_scroll: ScrollHandle,
    more_actions: bool,
    toolbar_kind: crate::desktop::ToolbarKind,
    initial_open: bool,
    initial_tool: Option<crate::desktop::Property>,
    initial_color: bool,
    initial_form: Option<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Condition {
    Desktop,
    Visible,
    Maximized,
    Start,
    Search,
    TaskView,
    Battery,
}

impl Condition {
    const ALL: [Self; 7] = [
        Self::Desktop,
        Self::Visible,
        Self::Maximized,
        Self::Start,
        Self::Search,
        Self::TaskView,
        Self::Battery,
    ];

    fn label(self) -> &'static str {
        tr(match self {
            Self::Desktop => "桌面",
            Self::Visible => "窗口可见时",
            Self::Maximized => "窗口最大化时",
            Self::Start => "开始菜单",
            Self::Search => "搜索",
            Self::TaskView => "任务视图",
            Self::Battery => "节电模式",
        })
    }

    fn effect(self, bar: &BarConfig) -> Option<Effect> {
        match self {
            Self::Desktop => Some(bar.desktop),
            Self::Visible => bar.visible,
            Self::Maximized => bar.maximized,
            Self::Start => bar.start,
            Self::Search => bar.search,
            Self::TaskView => bar.task_view,
            Self::Battery => bar.battery,
        }
    }

    fn set(self, bar: &mut BarConfig, effect: Option<Effect>) {
        match self {
            Self::Desktop => {
                if let Some(value) = effect {
                    bar.desktop = value;
                }
            }
            Self::Visible => bar.visible = effect,
            Self::Maximized => bar.maximized = effect,
            Self::Start => bar.start = effect,
            Self::Search => bar.search = effect,
            Self::TaskView => bar.task_view = effect,
            Self::Battery => bar.battery = effect,
        }
    }
}

fn appearance(effect: Option<Effect>) -> &'static str {
    tr(match effect {
        None => "不覆盖",
        Some(Effect::Normal) => "系统",
        Some(Effect::Clear) => "透明",
        Some(Effect::Opaque) => "不透明",
        Some(Effect::Blur) => "模糊",
        Some(Effect::Acrylic) => "亚克力",
    })
}

// The paths use the same 24pt, high-resolution vector renderer as the sidebar.
fn action_path(action: ToolAction) -> &'static str {
    match action {
        ToolAction::Capture => "M3 9V4h5M16 4h5v5M3 15v5h5M16 20h5v-5M9 12h6M12 9v6",
        ToolAction::SilentFullscreen | ToolAction::Fullscreen => {
            "M4 3h16q2 0 2 2v10q0 2-2 2H4q-2 0-2-2V5q0-2 2-2ZM12 17v4M7 21h10M6 7h3M6 7v3M18 10v3h-3"
        }
        ToolAction::Long => "M8 3H4v18h4M16 3h4v18h-4M12 5v14M9 8l3-3 3 3M9 16l3 3 3-3",
        ToolAction::Video => "M4 5h10q2 0 2 2v10q0 2-2 2H4q-2 0-2-2V7q0-2 2-2ZM16 10l6-4v12l-6-4",
        ToolAction::Demo => "M2 4h20M4 4v13h16V4M12 17v4M8 21h8M8 13l3-3 2 1 3-3",
        ToolAction::Pin => "M15 3l6 6M16 4l-7 5-4 1 9 9 1-4 5-7M10 15l-7 7",
        ToolAction::Ocr => "M3 8V3h5M16 3h5v5M3 16v5h5M16 21h5v-5M8 9V8h8v1M12 8v8M10 16h4",
        ToolAction::Translate => {
            "M2 6h12M8 3v3M5 9q2 5 6 6M12 6Q10 14 3 17M12 21l5-12 5 12M14 17h6"
        }
        ToolAction::Clipboard => "M8 5H5v16h14V5h-3M8 3h8v4H8ZM9 12h6M9 16h4",
        ToolAction::Collage | ToolAction::Edit => {
            "M19 11V4H3v16h8M3 16l5-5 4 4M13 21l1-4 6-6 3 3-6 6ZM13 8h.1"
        }
        ToolAction::Repeat => "M3 9V4h5M16 4h5v5M3 15v5h5M16 20h5v-5M8 11a4 4 0 1 1 1 4M8 8v3h3",
        ToolAction::Delay => "M9 2h6M12 2v3M18 7l2-2M12 13V8M20 13a8 8 0 1 1-16 0 8 8 0 0 1 16 0",
        ToolAction::Folder => "M2 7V5q0-1 1-1h6l3 3h9q1 0 1 1v11H2ZM2 9h20",
        ToolAction::CaptureHistory => "M8 3H4v18h16V3h-4M8 7h8V2H8ZM8 12h8M8 16h6",
        ToolAction::Recall => "M3 10a9 9 0 1 1 1 7M3 4v6h6M12 7v5l3 2",
        ToolAction::RackHang => "M3 6q9 5 18 0M6 4v6M18 4v6M7 9v11h10V9M10 15h4M12 13v4",
        ToolAction::RackToggle => "M2 5q10 6 20 0M5 4v5M19 4v5M4 10v8h6v-8M14 10v10h6V10",
        _ => "M4 12h16M12 4v16",
    }
}

impl Settings {
    pub(in crate::app) fn rack_page_visible(&self) -> bool {
        self.page == DesktopTools && self.ui.tools.tab == Tab::Capture(CapturePage::Rack)
    }

    pub(in crate::app) fn open_capture_settings(&mut self, rack: bool, cx: &mut Cx) {
        self.show_desktop_tools(cx);
        self.select_tool_tab(Tab::Capture(if rack {
            CapturePage::Rack
        } else {
            CapturePage::Hotkeys
        }));
    }

    fn select_tool_tab(&mut self, tab: Tab) {
        self.cancel_recording();
        self.ui.tools.tab = tab;
        if tab == Tab::Capture(CapturePage::Rack) && !self.demo {
            self.ui.tools.screens = platform::screens().map_or(1, |screens| screens.len());
        }
        self.ui.tools.close_menu();
        self.ui.typing = None;
        self.ui.query.clear();
    }

    // Keep both levels reachable while the hotkey list or toolbar editor scrolls.
    pub(super) fn desktop_navigation(&self, cx: &mut Cx) -> Div {
        let current = self.ui.tools.tab;
        let capture = matches!(current, Tab::Capture(_));
        let bar = || {
            div()
                .flex()
                .gap(px(4.))
                .when(crate::i18n::is_rtl(), |row| row.flex_row_reverse())
        };
        let mut main = bar();
        let selected_fill = self.tone(0xffffff, 0x797b80);
        for (i, (tab, title, selected)) in [
            (Tab::default(), tr("截图"), capture),
            (
                Tab::Taskbar,
                tr(if cfg!(windows) {
                    "任务栏"
                } else {
                    "显示网速"
                }),
                !capture,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            main = main.child(
                self.button(("tool-tab", i), title, cx, move |s, _| {
                    s.select_tool_tab(tab)
                })
                .text_size(px(13.))
                .min_w_0()
                .h_auto()
                .min_h(px(30.))
                .when(selected, |v| {
                    // A translucent hover fill over an outset shadow exposes
                    // the shadow's dark corners. Keep the active segment solid.
                    v.bg(selected_fill)
                        .hover(move |d| d.bg(selected_fill))
                        .text_color(self.tone(0x222226, 0xffffff))
                }),
            );
        }
        let mut nav = stack()
            .px(px(12.))
            .pt(px(12.))
            .gap(px(5.))
            .child(self.group().p(px(4.)).child(main));
        if capture {
            let mut submenu = bar();
            for (page, key) in [
                (CapturePage::General, "通用"),
                (CapturePage::Hotkeys, "快捷键"),
                (CapturePage::Toolbar, "工具栏"),
                (CapturePage::Clipboard, "剪切板"),
                (CapturePage::Rack, "晾衣架"),
            ] {
                let tab = Tab::Capture(page);
                submenu = submenu.child(
                    self.button(("capture-page", page as usize), tr(key), cx, move |s, _| {
                        s.select_tool_tab(tab)
                    })
                    .min_w_0()
                    .h_auto()
                    .min_h(px(30.))
                    .text_size(px(12.))
                    .text_color(self.muted())
                    .when(page == CapturePage::Hotkeys, |v| v.tooltip(tr("全局热键")))
                    .when(current == tab, |v| {
                        v.bg(self.accent().alpha(0.14))
                            .text_color(self.tone(0x202026, 0xffffff))
                    }),
                );
            }
            nav = nav.child(submenu);
        }
        nav
    }

    fn capture_permission_row(&self, cx: &mut Cx) -> Div {
        #[cfg(target_os = "macos")]
        {
            self.permission_row(
                "capture-permission",
                tr("截图权限"),
                self.capture_granted,
                self.pill(tr("已授权")),
            )
            .when(!self.capture_granted, |row| {
                row.cursor_pointer().on_click(cx.listener(|s, _, _, cx| {
                    if !s.demo && !platform::request_screen_capture() {
                        cx.open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture");
                    }
                    s.refresh_capture_permission(cx);
                }))
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            // GDI and X11 do not have a separate screen recording grant.
            let _ = cx;
            self.permission_row(
                "capture-permission",
                tr("截图权限"),
                true,
                self.pill(tr("无需授权")),
            )
        }
    }

    fn tool_status_row(&self, capture: bool, message: String, cx: &mut Cx) -> Div {
        let row = self
            .row()
            .h_auto()
            .py(px(8.))
            .gap(px(8.))
            .child(self.caption(message).min_w_0().flex_1());
        if capture && self.desktop.muted() {
            row.child(
                self.button("resume-hotkeys", tr("恢复热键"), cx, |s, cx| {
                    s.tool_action(ToolAction::ToggleHotkeys, cx)
                })
                .flex_none()
                .px(px(8.))
                .bg(self.fill()),
            )
        } else if capture || self.desktop.taskbar_failed() {
            row.child(
                self.button("retry-tool", tr("重试"), cx, move |s, cx| {
                    s.retry_tool(capture, cx)
                })
                .flex_none()
                .px(px(10.))
                .bg(self.fill()),
            )
        } else {
            row
        }
    }

    pub(super) fn desktop_tools_page(&self, cx: &mut Cx) -> Div {
        if let Some(prompt @ clipboard::Prompt::Threads(..)) = &self.ui.tools.clip_prompt {
            return self.clipboard_prompt(prompt, cx);
        }
        let capture = match self.ui.tools.tab {
            Tab::Capture(CapturePage::Hotkeys) => return column().child(self.capture_hotkeys(cx)),
            Tab::Capture(CapturePage::Toolbar) => {
                return column().child(self.capture_toolbar_settings(cx));
            }
            Tab::Capture(CapturePage::Rack) => return column().child(self.rack_settings(cx)),
            Tab::Capture(CapturePage::Clipboard) => return self.clipboard_settings(cx),
            Tab::Capture(CapturePage::General) => true,
            Tab::Taskbar => false,
        };
        #[cfg(unix)]
        if !capture {
            return column().child(self.rows([
                self.toggle(
                    tr("显示网速"),
                    self.cfg.tools.show_speed,
                    |c| c.tools.show_speed ^= true,
                    cx,
                ),
                self.ping_address_row(cx),
            ]));
        }
        let toggle = if capture {
            self.toggle(
                tr("启用截图"),
                self.cfg.tools.capture_enabled,
                |c| c.tools.capture_enabled = !c.tools.capture_enabled,
                cx,
            )
        } else {
            self.toggle(
                tr("启用透明任务栏"),
                self.cfg.tools.taskbar,
                |c| c.tools.taskbar = !c.tools.taskbar,
                cx,
            )
        };
        let xaml = !capture && self.desktop.xaml();
        let switches = if capture {
            let mut rows = vec![toggle, self.capture_permission_row(cx)];
            if self.cfg.tools.capture_enabled
                && let Some(message) = self.desktop.capture_notice()
            {
                rows.push(self.tool_status_row(true, message, cx));
            }
            self.rows(rows)
        } else {
            self.rows([
                toggle,
                self.tool_status_row(false, self.desktop.taskbar_status(), cx),
                self.toggle(
                    tr("显示网速"),
                    self.cfg.tools.show_speed,
                    |c| c.tools.show_speed ^= true,
                    cx,
                ),
                self.ping_address_row(cx),
            ])
        };
        let mut body = column().child(switches);
        if capture {
            if self.cfg.tools.capture_enabled {
                let cfg = self.cfg.tools;
                let history = self.rows([self.toggle(
                    tr("截图历史"),
                    cfg.recall,
                    |c| c.tools.recall ^= true,
                    cx,
                )]);
                let capture = self.rows([
                    self.toggle(
                        tr("识别程序窗口"),
                        cfg.find_window,
                        |c| c.tools.toggle_window_lookup(),
                        cx,
                    )
                    .tooltip(tr("自动选中鼠标下的窗口。关闭后也会关闭「识别窗口元素」。")),
                    if cfg.find_window {
                        self.toggle(
                            tr("识别窗口元素"),
                            cfg.find_elements,
                            |c| c.tools.toggle_element_lookup(),
                            cx,
                        )
                        .tooltip(tr("在窗口内识别控件，滚动鼠标滚轮可切换层级。"))
                    } else {
                        self.disabled_toggle(tr("识别窗口元素"))
                    },
                    self.toggle(
                        tr("记住工具样式"),
                        cfg.remember_tool_style,
                        |c| c.tools.remember_tool_style ^= true,
                        cx,
                    ),
                    self.tool_color(ToolColor::Border, cx),
                    self.toggle(
                        tr("截图时隐藏设置窗口"),
                        cfg.hide_settings,
                        |c| c.tools.hide_settings ^= true,
                        cx,
                    ),
                    self.toggle(
                        tr("截图自动保存"),
                        cfg.auto_save_on_close,
                        |c| c.tools.auto_save_on_close ^= true,
                        cx,
                    )
                    .tooltip(tr(
                        "关闭已框选的截图时自动保存。选择「仅复制图片」时不写入文件。",
                    )),
                    self.toggle(
                        tr("「取消」弹窗"),
                        cfg.confirm_cancel,
                        |c| c.tools.confirm_cancel ^= true,
                        cx,
                    )
                    .tooltip(tr("已有标注时，点击「×」需要确认。")),
                    self.toggle(
                        tr("静默截图"),
                        cfg.silent_capture,
                        |c| c.tools.silent_capture ^= true,
                        cx,
                    )
                    .tooltip(tr(
                        "启用后，全屏、重复和焦点窗口截图会直接复制。关闭后先进入标注。",
                    )),
                    self.toggle(
                        tr("自动识别二维码"),
                        cfg.auto_qr,
                        |c| c.tools.auto_qr ^= true,
                        cx,
                    ),
                    self.tool_choice(OptionRow::OcrEngine, cx),
                    self.tool_choice(OptionRow::OcrLayout, cx),
                    self.toggle(
                        tr("自动复制识别结果"),
                        cfg.ocr_auto_copy,
                        |c| c.tools.ocr_auto_copy ^= true,
                        cx,
                    ),
                    self.tool_choice(OptionRow::TranslateProvider, cx)
                        .tooltip(tr(
                            match crate::desktop::provider_index(cfg.translation_provider) {
                                0 => "离线翻译",
                                6 => "自动选择会依次尝试在线服务。",
                                _ => "在线服务会接收待译文字",
                            },
                        )),
                    self.toggle(
                        tr("有道查词"),
                        cfg.translation_dictionary,
                        |c| c.tools.translation_dictionary ^= true,
                        cx,
                    )
                    .tooltip(tr("在线服务会接收待译文字")),
                    self.toggle(
                        tr("以图片复制译文"),
                        cfg.translate_copy_image,
                        |c| c.tools.translate_copy_image ^= true,
                        cx,
                    ),
                    self.toggle(
                        tr("加密保存翻译历史"),
                        cfg.translation_history,
                        |c| c.tools.translation_history ^= true,
                        cx,
                    )
                    .tooltip(tr(if cfg!(windows) {
                        "在本机保存历史记录，并使用当前 Windows 帐户加密。"
                    } else {
                        "仅在本机加密保存。"
                    })),
                    self.tool_choice(OptionRow::Finish, cx),
                    self.tool_choice(OptionRow::Still, cx),
                ]);
                body = body
                    .child(self.capture_actions(cx))
                    .child(
                        stack().gap(px(5.)).child(history).child(
                            self.caption(tr("仅在内存中保留近期确认的截图，关闭后清空。"))
                                .mx(px(10.)),
                        ),
                    )
                    .child(self.section(tr("截图"), capture))
                    .child(self.section(
                        tr("贴图"),
                        self.rows([
                            self.toggle(
                                tr("自动文本识别"),
                                cfg.pin_auto_ocr,
                                |c| c.tools.pin_auto_ocr ^= true,
                                cx,
                            ),
                            self.tool_choice(OptionRow::PinWheel, cx),
                            self.toggle(
                                tr("自动缩放窗口"),
                                cfg.pin_auto_fit,
                                |c| c.tools.pin_auto_fit ^= true,
                                cx,
                            ),
                            self.tool_choice(OptionRow::PinDoubleClick, cx),
                            self.slider(Slider::PinBorderRadius, cx),
                            self.toggle(
                                tr("贴图时复制识别文字"),
                                cfg.pin_copy_ocr,
                                |c| c.tools.pin_copy_ocr ^= true,
                                cx,
                            ),
                        ]),
                    ))
                    .child(self.section(
                        tr("演示画布"),
                        self.rows([
                            self.tool_choice(OptionRow::Canvas, cx),
                            self.tool_choice(OptionRow::DemoTool, cx),
                            self.tool_choice(OptionRow::DemoEdge, cx),
                            self.toggle(
                                tr("启动演示时开启局部放大"),
                                cfg.demo_magnifier,
                                |c| c.tools.demo_magnifier ^= true,
                                cx,
                            ),
                            self.tool_choice(OptionRow::DemoTrail, cx),
                            self.tool_choice(OptionRow::DemoClick, cx),
                            self.tool_choice(OptionRow::MouseState, cx)
                                .tooltip(tr("在光标旁显示按键和滚轮状态。场景开启仅用于演示和录屏。")),
                            self.tool_color(ToolColor::Mouse, cx),
                        ]),
                    ))
                    .child(
                        stack()
                            .gap(px(5.))
                            .child(self.section(
                                tr("屏幕录制"),
                                self.rows([
                                    self.tool_choice(OptionRow::Format, cx),
                                    self.tool_choice(OptionRow::VideoQuality, cx),
                                    self.tool_choice(OptionRow::VideoFps, cx),
                                    self.tool_choice(OptionRow::GifQuality, cx),
                                    self.tool_choice(OptionRow::GifFps, cx),
                                    self.tool_choice(OptionRow::VideoMic, cx),
                                    self.tool_choice(OptionRow::VideoEncoder, cx),
                                    self.tool_choice(OptionRow::VideoThreads, cx)
                                        .tooltip(tr("仅对软件编码生效。线程越少，CPU 占用越低，编码速度越慢。")),
                                    self.tool_choice(OptionRow::VideoBitrate, cx),
                                    self.toggle(
                                        tr("硬件加速"),
                                        cfg.video_hardware,
                                        |c| c.tools.video_hardware ^= true,
                                        cx,
                                    ),
                                    self.tool_choice(OptionRow::VideoKeyOverlay, cx).tooltip(tr("仅在录制中启用鼠标穿透时显示快捷键、控制键和鼠标操作。普通文字不会显示。")),
                                    self.toggle(
                                        tr("鼠标穿透"),
                                        cfg.video_through,
                                        |c| c.tools.video_through ^= true,
                                        cx,
                                    ),
                                    self.toggle(
                                        tr("排除工具栏"),
                                        cfg.video_exclude_toolbar,
                                        |c| c.tools.video_exclude_toolbar ^= true,
                                        cx,
                                    ),
                                ]),
                            ))
                            .child(
                                self.caption(if cfg.mp4 {
                                    format!("MP4 · {}", tr("录制系统声音"))
                                } else {
                                    format!(
                                        "{} · {}",
                                        ["GIF", "WebP", "APNG"][cfg.recording_index()],
                                        tr("仅录制画面，不录制声音。")
                                    )
                                })
                                .mx(px(10.)),
                            ),
                    );
            }
            body.child(self.restore_defaults_row(
                "restore-capture-defaults",
                tr("重置为默认设置"),
                RestoreScope::Capture,
                cx,
            ))
        } else {
            let detail = if xaml {
                self.toggle(
                    tr("显示任务栏边框"),
                    self.cfg.tools.bar.show_line,
                    |c| c.tools.bar.show_line = !c.tools.bar.show_line,
                    cx,
                )
            } else {
                self.toggle(
                    tr("显示桌面按钮"),
                    self.cfg.tools.bar.show_peek,
                    |c| c.tools.bar.show_peek = !c.tools.bar.show_peek,
                    cx,
                )
            };
            body.child(self.taskbar_appearance(cx))
                .child(self.taskbar_color(cx))
                .child(self.group().child(detail))
        }
    }

    fn capture_actions(&self, cx: &mut Cx) -> Div {
        let expanded = self.ui.tools.more_actions;
        let mut rows = Vec::new();
        let hover = self.selection();
        let tint = self.control_accent();
        let primary = [
            (ToolAction::Capture, "区域截图"),
            (ToolAction::Video, "屏幕录制"),
            (ToolAction::Demo, "演示画布"),
        ];
        let available = crate::desktop::ACTIONS
            .iter()
            .copied()
            .filter(|(action, _)| self.cfg.tools.allows(*action));
        for &(action, label) in &primary {
            rows.push(self.capture_action_row(action, label, cx));
        }

        let more = self
            .row()
            .id("capture-more")
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .child(div().text_color(tint).child(tr("更多")))
            .child(self.language_chevron(!expanded))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.ui.tools.more_actions = !expanded;
                cx.notify();
            }));
        rows.push(more);
        if expanded {
            for (action, label) in
                available.filter(|(action, _)| !primary.iter().any(|(a, _)| a == action))
            {
                rows.push(self.capture_action_row(action, label, cx));
            }
        }
        self.rows(rows)
    }

    fn capture_action_row(&self, action: ToolAction, label: &'static str, cx: &mut Cx) -> Div {
        let hover = self.selection();
        let shortcut = crate::desktop::HOTKEYS
            .iter()
            .position(|(a, _)| *a == action)
            .and_then(|i| self.cfg.tools.hotkeys[i]);
        self.row()
            .id(("capture-action", action as usize))
            .gap(px(8.))
            .h_auto()
            .min_h(px(38.))
            .py(px(4.))
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .child(symbol(
                "",
                action_path(action),
                if self.cfg.dark { 0xe0e0e5 } else { 0x515155 },
                16.,
            ))
            .child(div().min_w_0().flex_1().child(tr(label)))
            .when_some(shortcut, |d, key| d.child(self.capture_keycaps(key)))
            .on_click(cx.listener(move |s, _, _, cx| s.tool_action(action, cx)))
    }

    fn taskbar_appearance(&self, cx: &mut Cx) -> Div {
        self.section(
            tr("任务栏"),
            self.rows(Condition::ALL.map(|c| self.tool_choice(OptionRow::Bar(c), cx))),
        )
    }

    fn tool_color(&self, target: ToolColor, cx: &mut Cx) -> Div {
        let (id, label, value) = match target {
            ToolColor::Border => (
                "capture-border-color",
                tr("选区边框颜色"),
                self.cfg.tools.capture_border_color,
            ),
            ToolColor::Mouse => (
                "demo-effect-color",
                tr("鼠标效果颜色"),
                self.cfg.tools.demo_color,
            ),
            ToolColor::Initial(kind) => (
                "initial-color",
                tr("初始颜色"),
                self.cfg.tools.bar_style(kind).initial.color,
            ),
        };
        let color = value & 0xFF_FFFF;
        let hover = self.fill();
        self.row()
            .id(id)
            .h_auto()
            .min_h(px(38.))
            .py(px(6.))
            .gap(px(8.))
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .child(div().min_w_0().flex_1().child(label))
            .child(
                self.selector_pill(format!("#{color:06X}"))
                    .child(div().size(px(14.)).rounded(px(4.)).bg(rgb(color))),
            )
            .on_click(cx.listener(move |s, _, _, cx| s.select_tool_color(target, color, cx)))
    }

    fn select_tool_color(&mut self, target: ToolColor, color: u32, cx: &mut Cx) {
        #[cfg(target_os = "linux")]
        self.open_tool_color(target, color, cx);
        #[cfg(target_os = "macos")]
        let owner = 0usize;
        #[cfg(windows)]
        let owner = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() };
        #[cfg(not(target_os = "linux"))]
        if let Some(value) = crate::desktop::pick_color(owner as usize, color) {
            target.set(&mut self.cfg, value);
            self.save(cx)
        }
        cx.notify()
    }
    fn taskbar_color(&self, cx: &mut Cx) -> Div {
        let color = u32::from_be_bytes(self.cfg.tools.bar.color);
        let sample = center()
            .w(px(100.))
            .h(px(20.))
            .rounded(px(5.))
            .bg(linear_gradient(
                90.,
                linear_color_stop(rgb(0xfafafa), 0.),
                linear_color_stop(rgb(0x131a28), 1.),
            ))
            .child(div().size_full().rounded(px(5.)).bg(rgba(color)));
        let mut endpoints = div().flex().gap(px(4.));
        for value in [0u32, 100] {
            endpoints = endpoints.child(
                self.button(
                    ("bar-opacity", value as usize),
                    format!("{value}%"),
                    cx,
                    move |s, cx| {
                        s.ui.typing = None;
                        Slider::TaskbarBackgroundOpacity.set(&mut s.cfg, value);
                        s.save(cx)
                    },
                )
                .h(px(24.))
                .px(px(6.))
                .text_size(px(12.))
                .bg(self.fill()),
            );
        }
        let head = self
            .row()
            .child(sample)
            .child(self.caption(format!("#{color:08X}")))
            .child(endpoints);
        let opacity = self.slider(Slider::TaskbarBackgroundOpacity, cx);
        let channels = (0..3).map(|i| self.slider(Slider::TaskbarChannel(i), cx));
        let rows = self.rows(std::iter::once(head).chain(channels).chain([opacity]));
        stack()
            .gap(px(5.))
            .child(self.section(tr("颜色"), rows))
            .child(
                self.caption(tr("只调整任务栏背景，图标保持不变。"))
                    .mx(px(8.)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_colors_are_independent_per_canvas_and_keep_their_opacity() {
        use crate::desktop::ToolbarKind::{Capture, Demo};
        let mut cfg = Config::default();
        let legacy: crate::desktop::ToolsConfig =
            serde_json::from_str(r#"{"toolbar":{"initial":{"cursor":true}}}"#).unwrap();
        assert!(legacy.toolbar.initial.cursor);
        assert_eq!(legacy.toolbar.initial.color, 0xff272c);
        assert_eq!(legacy.toolbar.initial.color_opacity, 100);
        assert!(!legacy.toolbar.initial.color_link);
        cfg.tools.toolbar.initial.color_link = true;
        cfg.tools.toolbar.initial.color_opacity = 45;
        ToolColor::Initial(Capture).set(&mut cfg, 0x40123456);
        ToolColor::Initial(Demo).set(&mut cfg, 0x010203);
        let saved: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        let capture = saved.tools.toolbar.initial;
        let demo = saved.tools.demo_toolbar.initial;
        assert_eq!(
            (capture.color, capture.color_opacity, capture.color_link),
            (0x123456, 45, true)
        );
        assert_eq!(
            (demo.color, demo.color_opacity, demo.color_link),
            (0x010203, 100, false)
        );
    }

    #[test]
    fn border_and_mouse_colors_round_trip_independently() {
        let mut config = Config::default();
        let original = config.clone();
        assert_eq!(config.tools.capture_border_color, 0x34c759);
        ToolColor::Border.set(&mut config, 0x0044ff);
        assert_eq!(config.tools.demo_color, original.tools.demo_color);
        ToolColor::Mouse.set(&mut config, 0x3000ca);
        let loaded: Config =
            serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        assert_eq!(loaded.tools.capture_border_color, 0x0044ff);
        assert_eq!(loaded.tools.demo_color, 0x3000ca);
        assert_eq!(loaded.custom_colors, original.custom_colors);
        let legacy: crate::desktop::ToolsConfig =
            serde_json::from_str(r#"{"demo_color":7}"#).unwrap();
        assert_eq!(
            legacy.capture_border_color,
            original.tools.capture_border_color
        );
        assert_eq!(legacy.demo_color, 7);
    }

    #[test]
    fn hovering_the_selected_tools_tab_keeps_its_fill_and_corners() {
        use crate::app::visual_tests::{TestView, click};
        use async_executor::LocalExecutor;
        use cpui::{Context, Offscreen, Theme};
        use std::rc::Rc;

        for theme in [Theme::light(), Theme::dark()] {
            let mut ctx = Context::new(theme);
            let mut frame = Offscreen::new(RAIL, 570., 1.).unwrap();
            let owner = Settings::test_window(Config {
                inspector: false,
                ..Config::default()
            });
            let executor = Rc::new(LocalExecutor::new());
            let mut client = TestView {
                owner: owner.clone(),
                cx: App::new(&owner, &executor),
                view: Surface::default(),
            };
            owner.borrow_mut().show_desktop_tools(&mut client.cx);
            ctx.frame(&mut frame, &mut client);
            let strip = |frame: &Offscreen| {
                frame
                    .snapshot()
                    .pixels
                    .chunks_exact(RAIL as usize)
                    .skip(55)
                    .take(38)
                    .flat_map(|row| row[254..619].iter().copied())
                    .collect::<Vec<_>>()
            };
            for (x, tab) in [(346., Tab::default()), (526., Tab::Taskbar)] {
                click(&mut ctx, &mut frame, &mut client, x, 73.);
                assert_eq!(owner.borrow().ui.tools.tab, tab);
                let resting = strip(&frame);
                ctx.input.pointer = Some((x, 73.));
                ctx.frame(&mut frame, &mut client);
                assert!(strip(&frame) == resting);
                ctx.input.pointer = Some((872. - x, 73.));
                ctx.frame(&mut frame, &mut client);
                assert!(strip(&frame) != resting);
            }
        }
    }

    #[test]
    fn capture_reset_requires_confirmation_even_when_capture_is_disabled() {
        use crate::app::visual_tests::{TestView, click};
        use async_executor::LocalExecutor;
        use cpui::{Context, Offscreen, Theme};
        use std::rc::Rc;

        let mut cfg = Config {
            inspector: false,
            ping_host: "example.com".into(),
            ..Config::default()
        };
        cfg.tools.capture_enabled = false;
        cfg.tools.history = false;
        cfg.tools.show_speed = true;
        let owner = Settings::test_window(cfg);
        let before = owner.borrow().cfg.clone();
        let executor = Rc::new(LocalExecutor::new());
        let mut client = TestView {
            owner: owner.clone(),
            cx: App::new(&owner, &executor),
            view: Surface::default(),
        };
        let mut ctx = Context::new(Theme::dark());
        let mut frame = Offscreen::new(RAIL, 570., 1.).unwrap();
        owner.borrow_mut().show_desktop_tools(&mut client.cx);
        ctx.frame(&mut frame, &mut client);
        for confirm in [false, true] {
            click(
                &mut ctx,
                &mut frame,
                &mut client,
                430.,
                HEADER_HEIGHT + 207.,
            );
            assert!(owner.borrow().ui.sheet == Some(Sheet::Restore(RestoreScope::Capture)));
            assert_eq!(owner.borrow().cfg, before);
            let x = RAIL / 2. + if confirm { 90. } else { -90. };
            click(&mut ctx, &mut frame, &mut client, x, 333.);
            let s = owner.borrow();
            assert!(s.ui.sheet.is_none());
            assert_eq!(s.ui.tools.tab, Tab::Capture(CapturePage::General));
            if confirm {
                assert_eq!(s.cfg, before.restored_capture_defaults());
            } else {
                assert_eq!(s.cfg, before);
            }
        }
    }

    #[test]
    fn compact_tools_page_keeps_capture_history_and_taskbar_independent() {
        use crate::app::visual_tests::{TestView, click as click_at};
        // Coordinates in this scenario are relative to the 42pt Windows header.
        let click =
            |ctx: &mut cpui::Context,
             frame: &mut cpui::Offscreen,
             client: &mut TestView,
             x: f32,
             y: f32| click_at(ctx, frame, client, x, y + (HEADER_HEIGHT - 42.));
        use async_executor::LocalExecutor;
        use cpui::{Context, Offscreen, Theme};
        use std::rc::Rc;

        for theme in [Theme::light(), Theme::dark()] {
            let mut ctx = Context::new(theme);
            let mut frame = Offscreen::new(RAIL, 570., 1.).unwrap();
            let mut cfg = Config {
                inspector: false,
                ..Config::default()
            };
            // Exercise the off-to-on transitions from a saved, disabled profile.
            cfg.tools.capture_enabled = false;
            cfg.tools.history = false;
            cfg.tools.recall = false;
            cfg.tools.rack.enabled = false;
            let owner = Settings::test_window(cfg);
            let executor = Rc::new(LocalExecutor::new());
            let mut client = TestView {
                owner: owner.clone(),
                cx: App::new(&owner, &executor),
                view: Surface::default(),
            };
            owner.borrow_mut().show_desktop_tools(&mut client.cx);
            ctx.frame(&mut frame, &mut client);
            // Demo mode draws the real controls without registering hotkeys or
            // interacting with the desktop, clipboard, or stored preferences.
            click(&mut ctx, &mut frame, &mut client, 580., 161.);
            assert!(owner.borrow().cfg.tools.capture_enabled);
            // The granted / not-required badge is independent of the switch.
            let enabled = owner.borrow().cfg.clone();
            click(&mut ctx, &mut frame, &mut client, 580., 200.);
            assert_eq!(owner.borrow().cfg, enabled);
            assert!(owner.borrow().ui.sheet.is_none());
            assert!(!owner.borrow().cfg.tools.history);
            click(&mut ctx, &mut frame, &mut client, 580., 422.);
            assert!(owner.borrow().cfg.tools.recall);
            assert!(owner.borrow().cfg.tools.find_window && owner.borrow().cfg.tools.find_elements);
            for (x, y, window, elements) in [
                (580., 521., false, false),
                // Neither the disabled switch nor its label can enable lookup.
                (580., 553., false, false),
                (310., 553., false, false),
                (580., 521., true, false),
                (580., 553., true, true),
                (580., 553., true, false),
            ] {
                click(&mut ctx, &mut frame, &mut client, x, y);
                let tools = owner.borrow().cfg.tools;
                assert_eq!((tools.find_window, tools.find_elements), (window, elements));
            }
            assert!(owner.borrow().cfg.tools.capture_enabled && owner.borrow().cfg.tools.recall);
            click(&mut ctx, &mut frame, &mut client, 510., 114.);
            assert_eq!(
                owner.borrow().ui.tools.tab,
                Tab::Capture(CapturePage::Clipboard)
            );
            assert!(!owner.borrow().cfg.tools.history);
            // Quick translation shares placement and sizing even when the
            // clipboard listener has never been enabled.
            click(&mut ctx, &mut frame, &mut client, 529., 238.);
            assert!(owner.borrow().cfg.tools.clipboard.remember_size);
            for (id, row) in [
                ("clipboard-position", OptionRow::Position),
                ("clipboard-page-size", OptionRow::PageSize),
            ] {
                let p = client.view.control_center(id);
                click_at(&mut ctx, &mut frame, &mut client, p.x, p.y);
                assert!(
                    owner.borrow().ui.tools.menu.is_some_and(|m| m.row == row),
                    "{id}"
                );
                owner.borrow_mut().ui.tools.close_menu();
                ctx.frame(&mut frame, &mut client);
            }
            assert!(!owner.borrow().cfg.tools.history);
            assert!(!owner.borrow().cfg.tools.allows(ToolAction::Clipboard));
            assert!(owner.borrow().cfg.tools.allows(ToolAction::Translate));
            click(&mut ctx, &mut frame, &mut client, 580., 161.);
            assert!(owner.borrow().cfg.tools.allows(ToolAction::Clipboard));
            assert!(!owner.borrow().cfg.tools.clipboard.persist);
            let p = client.view.control_center(tr("双击输出"));
            click_at(&mut ctx, &mut frame, &mut client, p.x, p.y);
            assert!(owner.borrow().cfg.tools.clipboard.double_click);
            let p = client.view.control_center(tr("保存到本机"));
            click_at(&mut ctx, &mut frame, &mut client, p.x, p.y);
            assert!(matches!(
                owner.borrow().ui.tools.clip_prompt,
                Some(clipboard::Prompt::Storage(true, _))
            ));
            assert!(!owner.borrow().cfg.tools.clipboard.persist);
            // Navigating away cancels the confirmation without starting storage.
            click(&mut ctx, &mut frame, &mut client, 362., 114.);
            assert!(!owner.borrow().ui.tools.menu_open());
            assert!(!owner.borrow().cfg.tools.clipboard.persist);
            assert!(owner.borrow().ui.tools.tab == Tab::Capture(CapturePage::Hotkeys));
            click(&mut ctx, &mut frame, &mut client, 594., 228.);
            assert!(owner.borrow().capture_recording());
            click(&mut ctx, &mut frame, &mut client, 584., 114.);
            assert!(owner.borrow().ui.tools.tab == Tab::Capture(CapturePage::Rack));
            assert!(!owner.borrow().capture_recording());
            click(&mut ctx, &mut frame, &mut client, 580., 161.);
            assert!(owner.borrow().cfg.tools.rack.enabled);
            click(&mut ctx, &mut frame, &mut client, 436., 114.);
            assert_eq!(
                owner.borrow().ui.tools.tab,
                Tab::Capture(CapturePage::Toolbar)
            );
            assert!(owner.borrow().cfg.tools.rack.enabled);
            let image = frame.snapshot();
            crate::app::visual_tests::capture("desktop-toolbar", image);
            // The four style buttons wrap according to the host font. Find the
            // preview's solid top padding below them in actual frame coordinates.
            let preview_top = image
                .pixels
                .chunks_exact(image.width as usize)
                .enumerate()
                .skip(HEADER_HEIGHT as usize + 135)
                .find(|(_, row)| {
                    row[285..585]
                        .iter()
                        .all(|p| matches!(p & 0xffffff, 0xffffff | 0x1e1e1f))
                })
                .expect("capture toolbar preview")
                .0 as f32;
            // Two rows of 34pt tiles with a 5pt gap, 8pt padding, then
            // the 15pt column gap and the first 38pt selector row.
            let first_x = NAV + (PANE - 1.) / 2. - 4. * (34. + 4.);
            let first_y = preview_top + 8. + 17.;
            let size_y = preview_top + 8. + 34. + 5. + 34. + 8. + 1. + 15. + 1. + 19.;
            let styles_top = HEADER_HEIGHT + 99.;
            let reset_y = (styles_top + preview_top - 1. - 6. - 30. - 6.) / 2.;
            // Hide one tool, select the large size, and reset just the
            // capture toolbar without touching the other capture features.
            click_at(&mut ctx, &mut frame, &mut client, first_x, first_y);
            assert!(!owner.borrow().cfg.tools.toolbar.enabled(0));
            click_at(&mut ctx, &mut frame, &mut client, 580., size_y);
            assert!(
                owner
                    .borrow()
                    .ui
                    .tools
                    .menu
                    .is_some_and(|m| m.row == OptionRow::ToolSize)
            );
            crate::app::visual_tests::capture("desktop-size", frame.snapshot());
            assert_eq!(owner.borrow().cfg.tools.toolbar.size, 1);
            click_at(&mut ctx, &mut frame, &mut client, 589., size_y + 2.);
            assert!(!owner.borrow().ui.tools.menu_open());
            assert_eq!(owner.borrow().cfg.tools.toolbar.size, 0);
            click_at(&mut ctx, &mut frame, &mut client, 585., reset_y);
            assert_eq!(owner.borrow().cfg.tools.toolbar, Default::default());
            assert!(owner.borrow().cfg.tools.rack.enabled);
            click(&mut ctx, &mut frame, &mut client, 570., 73.);
            assert!(owner.borrow().ui.tools.tab == Tab::Taskbar);
            assert!(!owner.borrow().cfg.tools.show_speed);
            #[cfg(unix)]
            {
                // Without the Windows transparency and status rows, speed is first.
                click(&mut ctx, &mut frame, &mut client, 580., 123.);
                assert!(owner.borrow().cfg.tools.show_speed);
                click(&mut ctx, &mut frame, &mut client, 580., 123.);
            }
            #[cfg(windows)]
            {
                click(&mut ctx, &mut frame, &mut client, 580., 199.);
                assert!(owner.borrow().cfg.tools.show_speed);
                assert!(!owner.borrow().cfg.tools.taskbar);
                click(&mut ctx, &mut frame, &mut client, 540., 316.);
                assert!(
                    owner
                        .borrow()
                        .ui
                        .tools
                        .menu
                        .is_some_and(|m| m.row == OptionRow::Bar(Condition::Desktop))
                );
                click(&mut ctx, &mut frame, &mut client, 577., 365.);
                assert!(owner.borrow().cfg.tools.show_speed);
                click(&mut ctx, &mut frame, &mut client, 580., 199.);
                let s = owner.borrow();
                assert!(!s.ui.tools.menu_open());
                assert!(!s.cfg.tools.show_speed);
                assert_eq!(s.cfg.tools.bar.desktop, Effect::Opaque);
            }
            let s = owner.borrow();
            assert!(!s.cfg.tools.show_speed);
            assert!(!s.cfg.tools.taskbar && s.cfg.tools.capture_enabled && s.cfg.tools.history);
        }
    }

    #[test]
    fn rack_switches_follow_the_theme_and_display_options() {
        use crate::app::visual_tests::{TestView, click};
        use async_executor::LocalExecutor;
        use cpui::{Context, Offscreen, Theme};
        use std::rc::Rc;

        let mut cfg = Config {
            inspector: false,
            ..Config::default()
        };
        cfg.tools.capture_enabled = true;
        cfg.tools.rack.enabled = true;
        let mut expected = cfg.tools;
        let owner = Settings::test_window(cfg);
        let executor = Rc::new(LocalExecutor::new());
        let mut client = TestView {
            owner: owner.clone(),
            cx: App::new(&owner, &executor),
            view: Surface::default(),
        };
        owner
            .borrow_mut()
            .open_capture_settings(true, &mut client.cx);
        let mut ctx = Context::new(Theme::dark());
        let mut frame = Offscreen::new(RAIL, 760., 1.).unwrap();
        ctx.frame(&mut frame, &mut client);
        // The first switch below the five selectors controls auto capture.
        // Each subsequent row must change only its own setting.
        for (i, y) in [590., 629., 668., 707.].into_iter().enumerate() {
            match i {
                0 => expected.rack.auto_capture ^= true,
                1 => expected.rack.quick_pin ^= true,
                2 => expected.rack.hide_envelope ^= true,
                _ => expected.rack.hide_basket ^= true,
            }
            click(&mut ctx, &mut frame, &mut client, 580., y);
            assert_eq!(owner.borrow().cfg.tools, expected);
        }
    }

    #[test]
    fn opening_capture_subpages_preserves_the_main_switch_and_window_shortcuts() {
        let owner = Settings::test_window(Config::default());
        let executor = std::rc::Rc::new(async_executor::LocalExecutor::new());
        let mut cx = App::new(&owner, &executor);
        let mut s = owner.borrow_mut();
        let tools = s.cfg.tools;
        let window_bindings = s.cfg.bindings.clone();
        for (rack, page) in [(true, CapturePage::Rack), (false, CapturePage::Hotkeys)] {
            s.open_capture_settings(rack, &mut cx);
            assert_eq!(s.ui.tools.tab, Tab::Capture(page));
            assert_eq!(s.cfg.tools, tools);
            assert_eq!(s.cfg.bindings, window_bindings);
        }
        s.show_desktop_tools(&mut cx);
        assert_eq!(s.ui.tools.tab, Tab::Capture(CapturePage::General));
        assert_eq!(s.cfg.tools, tools);
    }

    #[test]
    fn each_dynamic_condition_can_inherit_or_override_without_changing_the_base() {
        let mut bar = BarConfig::default();
        for rule in Condition::ALL {
            rule.set(&mut bar, Some(Effect::Acrylic));
            assert_eq!(rule.effect(&bar), Some(Effect::Acrylic));
            rule.set(&mut bar, None);
            if rule != Condition::Desktop {
                assert_eq!(rule.effect(&bar), None);
            }
            assert_eq!(bar.desktop, Effect::Acrylic);
        }
    }

    #[test]
    fn taskbar_channels_are_independent_and_clamped_to_a_byte() {
        let mut c = Config::default();
        c.tools.bar.color = [0, 0, 0, 72];
        for (i, value) in [26, 132, 300].into_iter().enumerate() {
            Slider::TaskbarChannel(i).set(&mut c, value);
        }
        assert_eq!(c.tools.bar.color, [26, 132, 255, 72]);
        for (percent, alpha) in [
            (0, 0),
            (1, 3),
            (40, 102),
            (50, 128),
            (80, 204),
            (100, 255),
            (125, 255),
        ] {
            Slider::TaskbarBackgroundOpacity.set(&mut c, percent);
            assert_eq!(c.tools.bar.color, [26, 132, 255, alpha]);
        }
    }
}
