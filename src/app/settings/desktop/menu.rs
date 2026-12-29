//! Compact, transient menus share Xoop's language selector and the normal
//! settings row. Opening a menu never changes a setting or the scroll height.
use super::*;

static HEVC_WARNING: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
const VIDEO_THREADS: [u8; 4] = [0, 2, 4, 6];

fn worker_count(n: u8) -> String {
    tr("{n} 线程").replace("{n}", &n.to_string())
}

const MODES: [Option<Effect>; 6] = [
    Some(Effect::Normal),
    Some(Effect::Clear),
    Some(Effect::Opaque),
    Some(Effect::Blur),
    Some(Effect::Acrylic),
    None,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OptionRow {
    Finish,
    OcrEngine,
    OcrLayout,
    TranslateProvider,
    Still,
    PinWheel,
    PinDoubleClick,
    Canvas,
    DemoEdge,
    DemoTool,
    DemoTrail,
    DemoClick,
    MouseState,
    Format,
    VideoQuality,
    VideoFps,
    VideoMic,
    VideoEncoder,
    VideoThreads,
    VideoBitrate,
    VideoKeyOverlay,
    GifQuality,
    GifFps,
    ToolSize,
    ToolAlign,
    ToolTheme,
    RackTheme,
    RackMode,
    RackSize,
    RackPosition,
    RackLimit,
    Retention,
    PageSize,
    Output,
    Position,
    Bar(Condition),
}

impl OptionRow {
    fn id(self) -> ElementId {
        use OptionRow::*;
        match self {
            Retention => "clipboard-retention",
            PageSize => "clipboard-page-size",
            Output => "clipboard-output",
            Position => "clipboard-position",
            Bar(c) => return ("taskbar-condition", c as usize).into(),
            Finish => "capture-finish-action",
            OcrLayout => "capture-ocr-layout",
            OcrEngine => "capture-ocr-engine",
            TranslateProvider => "translation-provider",
            Still => "capture-still",
            PinWheel => "pin-wheel",
            PinDoubleClick => "pin-double-click",
            Canvas => "capture-canvas",
            DemoEdge => "demo-edge",
            DemoTool => "demo-tool",
            DemoTrail => "demo-trail",
            DemoClick => "demo-click",
            MouseState => "mouse-state",
            Format => "capture-format",
            VideoQuality => "video-quality",
            VideoFps => "video-fps",
            VideoMic => "video-mic",
            VideoEncoder => "video-encoder",
            VideoThreads => "video-threads",
            VideoBitrate => "video-bitrate",
            VideoKeyOverlay => "video-key-overlay",
            GifQuality => "gif-quality",
            GifFps => "gif-fps",
            ToolSize => "capture-tool-size",
            ToolAlign => "capture-tool-align",
            ToolTheme => "capture-tool-theme",
            RackTheme => "rack-theme",
            RackMode => "rack-mode",
            RackSize => "rack-size",
            RackPosition => "rack-position",
            RackLimit => "rack-limit",
        }
        .into()
    }
    fn title(self) -> &'static str {
        use OptionRow::*;
        tr(match self {
            Finish => "截图完成后",
            OcrLayout => "识别排版",
            OcrEngine => "文字识别引擎",
            TranslateProvider => "翻译服务",
            Still => "保存格式",
            PinWheel => "滚动后执行",
            PinDoubleClick => "双击后执行",
            Canvas => "演示背景",
            DemoEdge => "工具栏贴边",
            DemoTool => "默认工具",
            DemoTrail => "鼠标轨迹效果",
            DemoClick => "鼠标单击效果",
            MouseState => "鼠标状态模拟",
            Format => "录制格式",
            VideoQuality | GifQuality => "质量",
            VideoMic => "麦克风",
            VideoEncoder => "编码模式",
            VideoThreads => "编码线程",
            VideoBitrate => "编码质量",
            VideoKeyOverlay => "记录操作按键",
            VideoFps | GifFps => return "FPS",
            ToolSize => "工具栏尺寸",
            ToolAlign => "工具栏对齐",
            ToolTheme => "工具栏主题",
            RackTheme => "主题",
            RackMode => "显示方式",
            RackSize => "衣架尺寸",
            RackPosition => "显示位置",
            RackLimit => "卡片数量",
            Retention => "保留时长",
            PageSize => "每页加载条数",
            Output => "输出模式",
            Position => "呼出位置",
            Bar(c) => return c.label(),
        })
    }
    fn values(self, s: &Settings) -> (usize, Vec<String>) {
        use OptionRow::*;
        let cfg = &s.cfg.tools;
        let r = &cfg.rack;
        let names = |items: &[&str]| items.iter().map(|name| tr(name).to_owned()).collect();
        match self {
            Finish => (
                super::Finish::ALL
                    .iter()
                    .position(|&v| v == cfg.on_finish.supported())
                    .unwrap(),
                super::Finish::ALL
                    .iter()
                    .map(|v| v.label().to_owned())
                    .collect(),
            ),
            OcrLayout => (
                usize::from(cfg.ocr_reflow),
                names(&["原位覆盖", "文本重排"]),
            ),
            OcrEngine => (
                crate::desktop::ocr_engine_index(cfg.ocr_preference),
                crate::desktop::OCR_ENGINES
                    .iter()
                    .map(|&(_, label)| tr(label).to_owned())
                    .collect(),
            ),
            TranslateProvider => (
                crate::desktop::provider_index(cfg.translation_provider),
                names(&crate::desktop::TRANSLATORS),
            ),
            Still => (
                cfg.still as usize,
                StillFormat::ALL.map(|v| v.label().to_owned()).to_vec(),
            ),
            PinWheel => (
                cfg.pin_wheel_action.min(2) as usize,
                names(&["光标中心缩放", "对向边缘缩放", "调整透明度"]),
            ),
            PinDoubleClick => (
                cfg.pin_double_click.min(2) as usize,
                names(&["切换缩略图模式", "关闭贴图", "销毁贴图"]),
            ),
            DemoEdge => (
                cfg.demo_edge.min(2) as usize,
                names(&["吸附边缘", "自动隐藏", "无"]),
            ),
            DemoTool => (
                cfg.demo_tool.min(2) as usize,
                names(&["渐隐画笔", "画笔", "无"]),
            ),
            DemoTrail => (
                cfg.demo_trail.min(3) as usize,
                names(&["高亮提醒", "线条跟随", "无", "局部放大"]),
            ),
            MouseState => (
                cfg.mouse_state.min(2) as usize,
                names(&["全局开启", "场景开启", "关闭"]),
            ),
            DemoClick => (
                cfg.demo_click.min(3) as usize,
                names(&["单色波纹", "光标缩放", "无", "光标波纹组合"]),
            ),
            Canvas => (
                cfg.demo_background as usize,
                CanvasBackground::ALL.map(|v| v.label().to_owned()).to_vec(),
            ),
            VideoMic => (
                usize::from(cfg.video_mic_disabled),
                names(&["系统默认", "关闭"]),
            ),
            VideoEncoder => {
                let hevc = match HEVC_WARNING.get().copied().flatten() {
                    Some(warning) => format!("H.265 ({})", tr(warning)),
                    None => "H.265".into(),
                };
                (
                    cfg.video_encoder.min(2) as usize,
                    vec![tr("自动").into(), "H.264".into(), hevc],
                )
            }
            VideoThreads => {
                let count = cfg.encoder_threads();
                let index = VIDEO_THREADS
                    .iter()
                    .position(|&v| v == count)
                    .unwrap_or(VIDEO_THREADS.len());
                let mut values = vec![tr("不限制").to_owned()];
                values.extend(VIDEO_THREADS[1..].iter().copied().map(worker_count));
                values.push(tr("自定义").to_owned());
                (index, values)
            }
            VideoKeyOverlay => (
                cfg.video_key_overlay.min(2) as usize,
                names(&["视窗左侧", "视窗右侧", "无"]),
            ),
            VideoBitrate => (
                cfg.video_bitrate.min(2) as usize,
                names(&["低", "中", "高"]),
            ),
            VideoQuality => (
                cfg.video_quality.min(4) as usize,
                ["480P", "720P", "1080P", "2K", "4K"]
                    .map(str::to_owned)
                    .to_vec(),
            ),
            VideoFps => (
                cfg.video_fps.min(5) as usize,
                ["24", "30", "60", "15", "10", "5"]
                    .map(str::to_owned)
                    .to_vec(),
            ),
            GifQuality => (
                cfg.gif_quality.min(2) as usize,
                ["480P", "720P", "1080P"].map(str::to_owned).to_vec(),
            ),
            GifFps => (
                cfg.gif_fps.min(2) as usize,
                ["10", "15", "24"].map(str::to_owned).to_vec(),
            ),
            Format => (
                cfg.recording_index(),
                ["GIF", "WebP", "APNG", "MP4"].map(str::to_owned).to_vec(),
            ),
            ToolSize => (
                cfg.bar_style(s.ui.tools.toolbar_kind).size as usize,
                names(&["大", "中", "小"]),
            ),
            ToolAlign => (
                cfg.bar_style(s.ui.tools.toolbar_kind).align as usize,
                names(&["左对齐", "右对齐", "居中"]),
            ),
            ToolTheme => (
                cfg.bar_style(s.ui.tools.toolbar_kind).theme as usize,
                names(&["跟随系统", "深色", "亮色"]),
            ),
            RackTheme => (r.theme as usize, names(&rack::THEMES.map(|v| v.0))),
            RackMode => (
                r.display_mode as usize,
                names(&["悬停展开", "快捷键切换", "常驻显示"]),
            ),
            RackSize => (r.size as usize, names(&["小", "中", "大"])),
            RackPosition => {
                let mut screens = vec![tr("跟随鼠标").to_owned()];
                screens
                    .extend((1..=s.ui.tools.screens.max(1)).map(|n| format!("{} {n}", tr("屏幕"))));
                (r.display_screen.saturating_add(1) as usize, screens)
            }
            RackLimit => (r.max_mode as usize, names(&["跟随屏幕", "不限制"])),
            PageSize => {
                let n = cfg.clipboard.normalized().page_size;
                let selected = clipboard::PAGE_SIZES
                    .iter()
                    .position(|v| *v == n)
                    .unwrap_or(4);
                let mut values = [10, 50, 100].map(clipboard::count).to_vec();
                values.extend([tr("不限制").to_string(), tr("自定义").to_string()]);
                (selected, values)
            }
            Retention => {
                let days = cfg.clipboard.normalized().days;
                let selected = clipboard::DAYS.iter().position(|v| *v == days).unwrap_or(3);
                let mut values = [7, 30, 60].map(clipboard::duration).to_vec();
                values.extend([tr("自定义").to_string(), tr("永久保留").to_string()]);
                (selected, values)
            }
            Output => (
                cfg.clipboard.merged as usize,
                names(&["连续输出", "合并输出"]),
            ),
            Position => (
                clipboard::POSITIONS
                    .iter()
                    .position(|v| *v == cfg.clipboard.position)
                    .unwrap_or(0),
                vec![
                    tr("默认").to_string(),
                    format!("{} ↑", tr("中上")),
                    format!("{} ↓", tr("中下")),
                    format!("{} ↗", tr("右上")),
                    format!("{} ↘", tr("右下")),
                ],
            ),
            Bar(c) => {
                let modes = &MODES[..MODES.len() - usize::from(c == Condition::Desktop)];
                (
                    modes
                        .iter()
                        .position(|v| *v == c.effect(&cfg.bar))
                        .unwrap_or(0),
                    modes.iter().map(|e| appearance(*e).to_owned()).collect(),
                )
            }
        }
    }

    fn set(self, settings: &mut Settings, i: usize, cx: &mut Cx) {
        use OptionRow::*;
        settings.ui.tools.menu = None;
        let cfg = &mut settings.cfg.tools;
        match self {
            Finish => cfg.on_finish = super::Finish::ALL[i],
            OcrLayout => cfg.ocr_reflow = i == 1,
            OcrEngine => cfg.ocr_preference = crate::desktop::OCR_ENGINES[i].0,
            TranslateProvider => cfg.translation_provider = i as u8,
            Still => cfg.still = StillFormat::ALL[i],
            PinWheel => cfg.pin_wheel_action = i as u8,
            PinDoubleClick => cfg.pin_double_click = i as u8,
            DemoEdge => cfg.demo_edge = i as u8,
            DemoTool => cfg.demo_tool = i as u8,
            DemoTrail => cfg.demo_trail = i as u8,
            DemoClick => cfg.demo_click = i as u8,
            MouseState => cfg.mouse_state = i as u8,
            Canvas => cfg.demo_background = CanvasBackground::ALL[i],
            Format => cfg.select_recording(i),
            VideoQuality => cfg.video_quality = i as u8,
            VideoFps => cfg.video_fps = i as u8,
            VideoMic => cfg.video_mic_disabled = i == 1,
            VideoEncoder => cfg.video_encoder = i as u8,
            VideoThreads if i == VIDEO_THREADS.len() => {
                let count = cfg.encoder_threads();
                settings.ui.tools.clip_prompt = Some(clipboard::Prompt::Threads(
                    if count > 0 {
                        count.to_string()
                    } else {
                        String::new()
                    },
                    true,
                ));
                cx.notify();
                return;
            }
            VideoThreads => cfg.video_threads = VIDEO_THREADS[i],
            VideoBitrate => cfg.video_bitrate = i as u8,
            VideoKeyOverlay => cfg.video_key_overlay = i.min(2) as u8,
            GifQuality => cfg.gif_quality = i as u8,
            GifFps => cfg.gif_fps = i as u8,
            ToolSize => cfg.bar_style_mut(settings.ui.tools.toolbar_kind).size = i as u8,
            ToolAlign => cfg.bar_style_mut(settings.ui.tools.toolbar_kind).align = i as u8,
            ToolTheme => cfg.bar_style_mut(settings.ui.tools.toolbar_kind).theme = i as u8,
            RackTheme => cfg.rack.theme = i as i32,
            RackMode => cfg.rack.display_mode = i as i32,
            RackSize => cfg.rack.size = i as i32,
            RackPosition => cfg.rack.display_screen = i as i32 - 1,
            RackLimit => cfg.rack.max_mode = i as i32,
            PageSize if i == 4 => {
                let n = cfg.clipboard.normalized().page_size;
                settings.ui.tools.clip_prompt = Some(clipboard::Prompt::PageSize(
                    if n > 0 { n.to_string() } else { String::new() },
                    true,
                ));
                cx.notify();
                return;
            }
            PageSize => cfg.clipboard.page_size = clipboard::PAGE_SIZES[i],
            Retention if i == 3 => {
                let days = cfg.clipboard.normalized().days;
                settings.ui.tools.clip_prompt = Some(clipboard::Prompt::Days(
                    if days > 0 {
                        days.to_string()
                    } else {
                        String::new()
                    },
                    true,
                ));
                cx.notify();
                return;
            }
            Retention => cfg.clipboard.days = clipboard::DAYS[i],
            Output => cfg.clipboard.merged = i == 1,
            Position => cfg.clipboard.position = clipboard::POSITIONS[i],
            Bar(c) => c.set(&mut cfg.bar, MODES[i]),
        }
        settings.save(cx)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Menu {
    pub row: OptionRow,
    index: usize,
    count: usize,
}

impl ToolUi {
    pub(in crate::app::settings) fn menu_open(&self) -> bool {
        self.menu.is_some() || self.clip_prompt.is_some()
    }
    pub(in crate::app::settings) fn close_menu(&mut self) {
        self.menu = None;
        self.clip_prompt = None;
    }
}

fn swatch(i: usize, line: Rgba) -> Div {
    div()
        .flex_none()
        .size(px(13.))
        .rounded_full()
        .border_1()
        .border_color(line)
        .bg(rgb(rack::THEMES[i].1))
}

impl Settings {
    pub(in crate::app::settings) fn desktop_menu_key(
        &mut self,
        e: &KeyDownEvent,
        cx: &mut Cx,
    ) -> bool {
        if self.ui.tools.clip_prompt.is_some() {
            let stroke = &e.keystroke;
            let key = if stroke.key == "v" && stroke.modifiers.control {
                cx.paste
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()))
                    .unwrap_or_default()
            } else if stroke.key == "a" && stroke.modifiers.control {
                "select-all"
            } else {
                stroke
                    .key_char
                    .as_deref()
                    .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                    .unwrap_or(&stroke.key)
            };
            let key = key.to_owned();
            self.clipboard_prompt_key(&key, cx);
            cx.stop_propagation();
            cx.notify();
            return true;
        }
        let Some(mut menu) = self.ui.tools.menu else {
            return false;
        };
        let count = menu.count;
        match e.keystroke.key.as_str() {
            "escape" | "tab" => self.ui.tools.close_menu(),
            "enter" | "space" => menu.row.set(self, menu.index, cx),
            key => {
                menu.index = match key {
                    "up" => (menu.index + count - 1) % count,
                    "down" => (menu.index + 1) % count,
                    "home" => 0,
                    "end" => count - 1,
                    "pageup" => menu.index.saturating_sub(8),
                    "pagedown" => (menu.index + 8).min(count - 1),
                    _ => menu.index,
                };
                self.ui.tools.menu_scroll.scroll_to_item(menu.index);
                self.ui.tools.menu = Some(menu);
            }
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    pub(super) fn tool_choice(&self, field: OptionRow, cx: &mut Cx) -> Div {
        if field == OptionRow::VideoEncoder && !self.demo {
            static CHECK: std::sync::Once = std::sync::Once::new();
            CHECK.call_once(|| {
                cx.spawn(async |_, cx| {
                    let warning = blocking::unblock(crate::desktop::hevc_warning).await;
                    let _ = HEVC_WARNING.set(warning);
                    cx.notify();
                })
                .detach();
            });
        }
        let (index, values) = field.values(self);
        let count = values.len();
        let index = if index < count { index } else { 0 };
        let rtl = crate::i18n::is_rtl();
        let hover = self.fill();
        let display = if field == OptionRow::Retention && index == 3 {
            clipboard::duration(self.cfg.tools.clipboard.days)
        } else if field == OptionRow::VideoThreads && index == VIDEO_THREADS.len() {
            worker_count(self.cfg.tools.encoder_threads())
        } else if field == OptionRow::PageSize && index == 4 {
            clipboard::count(self.cfg.tools.clipboard.page_size)
        } else {
            values[index].clone()
        };
        let mut pill = self.selector_pill(display);
        if field == OptionRow::RackTheme {
            pill = pill.child(swatch(index, self.line()));
        }
        let title = match field {
            OptionRow::VideoQuality | OptionRow::VideoFps => format!("MP4 · {}", field.title()),
            OptionRow::GifQuality | OptionRow::GifFps => {
                format!("GIF / WebP / APNG · {}", field.title())
            }
            _ => field.title().to_string(),
        };
        let row = self
            .row()
            .id(field.id())
            .h_auto()
            .min_h(px(38.))
            .py(px(5.))
            .when(rtl, |d| d.pl(px(4.)))
            .when(!rtl, |d| d.pr(px(4.)))
            .cursor_pointer()
            .gap(px(6.))
            .hover(move |d| d.bg(hover))
            .when(
                matches!(
                    field,
                    OptionRow::Retention
                        | OptionRow::Position
                        | OptionRow::Output
                        | OptionRow::PageSize
                ),
                |row| row.px(px(7.)).gap(px(2.)).text_size(px(12.)),
            )
            .child(div().min_w_0().flex_1().child(title))
            .child(pill.child(self.language_chevron(true)))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.ui.typing = None;
                s.ui.query.clear();
                s.ui.tools.menu = Some(Menu {
                    row: field,
                    index,
                    count,
                });
                s.ui.tools.menu_scroll.scroll_to_item(index);
                cx.notify()
            }));
        let mut host = div().relative().child(row);
        if let Some(menu) = self.ui.tools.menu.filter(|m| m.row == field) {
            let scroll = &self.ui.tools.menu_scroll;
            let list = div()
                .id("desktop-options")
                .flex()
                .flex_col()
                .when(count > 9, |list| {
                    list.h(px(9. * 24.))
                        .overflow_y_scroll()
                        .track_scroll(scroll)
                })
                .children(values.into_iter().enumerate().map(|(i, value)| {
                    let highlight = self.selection();
                    div()
                        .id(("desktop-option", i))
                        .cursor_pointer()
                        .flex()
                        .flex_none()
                        .when(rtl, |d| d.flex_row_reverse())
                        .items_center()
                        .h(px(24.))
                        .rounded(px(5.))
                        .px(px(6.))
                        .gap(px(4.))
                        .text_size(px(12.))
                        .when(i == menu.index, |d| d.bg(self.control_accent().alpha(0.18)))
                        .hover(move |d| d.bg(highlight))
                        .child(div().w(px(13.)).child(if index == i { "✓" } else { "" }))
                        .when(field == OptionRow::RackTheme, |d| {
                            d.child(swatch(i, self.line()))
                        })
                        .child(value)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            cx.stop_propagation();
                            field.set(s, i, cx);
                            cx.notify();
                        }))
                }));
            let popup = self
                .selector_popup()
                .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                    s.ui.tools.close_menu();
                    cx.notify();
                }))
                .child(list);
            host = host.child(deferred(popup).with_priority(2));
        }
        host
    }
}
