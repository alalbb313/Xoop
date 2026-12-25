use super::*;
use crate::i18n::tr;

fn pc_modifier_label(name: &str) -> Option<&'static str> {
    match crate::config::trigger_modifier(name).unwrap_or(name) {
        "ctrl" => Some("Ctrl"),
        "alt" => Some("Alt"),
        "shift" => Some("Shift"),
        "cmd" => Some(if cfg!(target_os = "linux") {
            "Super"
        } else {
            "Win"
        }),
        _ => None,
    }
}

fn action_row() -> Div {
    div().flex().gap(px(4.)).p(px(4.)).h(px(38.)).flex_none()
}

#[cfg(target_os = "macos")]
pub(super) struct AppInfo {
    name: String,
    path: Option<std::path::PathBuf>,
    icon: Option<Arc<Image>>,
}

#[cfg(target_os = "macos")]
impl AppInfo {
    fn lookup(id: &str) -> Self {
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::{NSBundle, NSString};
        let workspace = NSWorkspace::sharedWorkspace();
        let url = workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(id));
        let path = url.as_deref().and_then(|url| url.to_file_path());
        let name = url
            .as_deref()
            .and_then(NSBundle::bundleWithURL)
            .and_then(|bundle| {
                ["CFBundleDisplayName", "CFBundleName"]
                    .into_iter()
                    .find_map(|key| {
                        let name = bundle.objectForInfoDictionaryKey(&NSString::from_str(key))?;
                        let name = name.downcast::<NSString>().ok()?.to_string();
                        (!name.is_empty()).then_some(name)
                    })
            })
            .unwrap_or_else(|| {
                path.as_deref()
                    .and_then(|path| path.file_stem())
                    .and_then(|stem| stem.to_str())
                    .unwrap_or(id)
                    .to_owned()
            });
        let icon = path.as_deref().and_then(|path| {
            let path = NSString::from_str(path.to_str()?);
            let image = workspace.iconForFile(&path);
            let data = image.TIFFRepresentation()?;
            Some(Arc::new(Image::from_bytes(
                ImageFormat::Tiff,
                data.to_vec(),
            )))
        });
        Self { name, path, icon }
    }
}

pub(super) fn select_rows(
    selected: &mut std::collections::BTreeSet<usize>,
    anchor: Option<usize>,
    index: usize,
    modifiers: Modifiers,
) -> Option<usize> {
    let additive = modifiers.platform || modifiers.control;
    if !additive {
        selected.clear();
    }
    if modifiers.shift
        && let Some(start) = anchor
    {
        selected.extend(start.min(index)..=start.max(index));
        return Some(start);
    }
    if !selected.insert(index) {
        selected.remove(&index);
        return selected.last().copied();
    }
    Some(index)
}

impl Settings {
    // Match the narrow automatic CJK/Latin spacing in the macOS labels.
    pub(super) fn behavior_page(&self, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let general = self.rows([
            self.toggle(
                #[cfg(target_os = "macos")]
                tr("随\u{2009}macOS\u{2009}启动"),
                #[cfg(not(target_os = "macos"))]
                tr("随系统启动"),
                c.launch_at_login,
                |c| c.launch_at_login = !c.launch_at_login,
                cx,
            ),
            #[cfg(target_os = "macos")]
            self.toggle(
                tr("隐藏菜单栏图标"),
                c.hide_menu_bar_icon,
                |c| c.hide_menu_bar_icon = !c.hide_menu_bar_icon,
                cx,
            ),
            self.language_row(cx),
            self.slider(Slider::Animation, cx),
        ]);
        let system_wm = c.native_layout();
        let mut window = vec![self.toggle(
            tr("使用光标所在的屏幕"),
            c.pointer_screen,
            |c| c.pointer_screen = !c.pointer_screen,
            cx,
        )];
        if !system_wm {
            window.extend([
                self.toggle(
                    tr("拖拽时恢复窗口大小"),
                    c.restore_on_drag,
                    |c| c.restore_on_drag = !c.restore_on_drag,
                    cx,
                ),
                self.open_row(tr("边距"), tr("配置…"), Sheet::Padding, cx),
            ]);
        }
        let mut cursor = Vec::new();
        if c.preview {
            cursor.push(self.toggle(
                tr("随窗口移动光标"),
                c.move_cursor,
                |c| c.move_cursor = !c.move_cursor,
                cx,
            ));
        }
        cursor.push(self.toggle(
            tr("调整光标下的窗口大小"),
            c.under_pointer,
            |c| c.under_pointer = !c.under_pointer,
            cx,
        ));
        if c.under_pointer && !system_wm {
            cursor.push(self.toggle(
                tr("在更改窗口大小时给予焦点"),
                c.focus_on_resize,
                |c| c.focus_on_resize = !c.focus_on_resize,
                cx,
            ));
        }
        let mut snap = vec![self.toggle(
            tr("开启窗口吸附"),
            c.window_snapping,
            |c| c.window_snapping = !c.window_snapping,
            cx,
        )];
        if c.window_snapping && cfg!(target_os = "macos") {
            snap.push(self.toggle(
                tr("禁用调度中心手势"),
                c.suppress_mission_control,
                |c| c.suppress_mission_control = !c.suppress_mission_control,
                cx,
            ));
        }
        let mut view = column()
            .child(self.section(tr("通用"), general))
            .child(self.section(tr("窗口"), self.rows(window)))
            .child(self.section(tr("光标"), self.rows(cursor)))
            .child(self.section(tr("窗口贴靠"), self.rows(snap)));
        if cfg!(target_os = "macos") {
            let mut rows = vec![self.toggle(
                tr("避开台前调度区域"),
                c.respect_stage_manager,
                |c| c.respect_stage_manager = !c.respect_stage_manager,
                cx,
            )];
            if c.respect_stage_manager {
                rows.push(self.slider(Slider::Stage, cx));
            }
            view = view.child(self.section(tr("台前调度"), self.rows(rows)));
        }
        view.child(self.section(
            tr("收纳"),
            self.rows([
                self.toggle(
                    tr("展示动画"),
                    c.animate_stash,
                    |c| c.animate_stash = !c.animate_stash,
                    cx,
                ),
                self.slider(Slider::Peek, cx),
                self.toggle(
                    tr("收纳时移动焦点"),
                    c.shift_focus_stashed,
                    |c| c.shift_focus_stashed = !c.shift_focus_stashed,
                    cx,
                ),
            ]),
        ))
    }

    pub(super) fn trigger_icon(&self, name: &str, size: f32) -> AnyElement {
        if !cfg!(target_os = "macos")
            && let Some(label) = pc_modifier_label(name)
        {
            let font_size = if size < 13. { 9.5 } else { size };
            return center()
                .text_size(px(font_size))
                .child(label)
                .into_any_element();
        }
        let (icon, path) = match name {
            "fn" => (
                "globe",
                "M2 12H22M12 2A10 10 0 1 1 12 22A10 10 0 1 1 12 2M12 2Q3 12 12 22Q21 12 12 2",
            ),
            "middle-mouse" => (
                "computermouse",
                "M6 9Q6 2 12 2Q18 2 18 9V15Q18 22 12 22Q6 22 6 15ZM12 5V10",
            ),
            k if k.ends_with("alt") => ("option", "M2 5H8L15 19H22M15 5H22"),
            k if k.ends_with("shift") => ("shift", "M12 2L22 13H17V21H7V13H2Z"),
            k if k == "cmd" || k.ends_with("command") => (
                "command",
                "M8 16V5A3 3 0 1 0 5 8H19A3 3 0 1 0 16 5V19A3 3 0 1 0 19 16H5A3 3 0 1 0 8 19Z",
            ),
            _ => ("control", "M3 15L12 6L21 15"),
        };
        symbol(
            icon,
            path,
            if self.cfg.dark { 0xf2f2f4 } else { 0x202026 },
            size,
        )
        .into_any_element()
    }

    pub(super) fn shortcut_list_row(&self, id: (&'static str, usize), selected: bool) -> Div {
        let hover = self.selection();
        self.row()
            .id(id)
            .h(px(49.))
            .pl(px(10.))
            .pr(px(11.))
            .gap(px(5.))
            .cursor_pointer()
            .when(self.ui.picker.is_none(), |d| d.hover(move |d| d.bg(hover)))
            .when(selected, |d| d.bg(self.accent().alpha(0.15)))
    }

    pub(super) fn keycap(&self, name: &str, recording: bool, left_command: bool, cx: &Cx) -> Div {
        let plate = self
            .key_plate()
            .w(px(27.))
            .when(recording, |d| d.border_color(self.accent()))
            .when(!recording && name.is_empty(), |d| d.opacity(0.5));
        if name == "cmd" && left_command && !recording {
            let plate = plate.w(px(36.)).text_size(px(11.));
            if cfg!(target_os = "windows") {
                plate.child("LWin")
            } else {
                plate
                    .gap(px(3.))
                    .child(tr("左"))
                    .child(self.trigger_icon(name, 12.))
            }
        } else if crate::config::MODIFIERS.contains(&name) {
            plate.child(self.trigger_icon(name, 12.))
        } else if !name.is_empty() {
            // Loop uses the keyboard's display character for normal keys.
            // SF Symbols' "space" and "return" have different shapes and baselines.
            let caption = recorder::key_caption(name, cx);
            #[cfg(target_os = "windows")]
            let plate = if matches!(name, "printscreen" | "scrolllock" | "pause") {
                plate.w(px(44.)).text_size(px(11.))
            } else {
                plate
            };
            plate.child(caption)
        } else {
            let ink = if self.cfg.dark { 0xf2f2f4 } else { 0x202026 };
            let (icon, path) = if recording {
                ("ellipsis", "M4 12H5M12 12H13M19 12H20")
            } else {
                (
                    "exclamationmark.triangle",
                    "M12 2L23 21H1ZM12 9V14M12 17V18",
                )
            };
            plate.child(symbol(icon, path, ink, 13.))
        }
    }

    pub(super) fn key_action_label(action: Action) -> &'static str {
        match action {
            Action::Center => tr("屏幕中心"),
            Action::MacCenter => tr("macOS屏幕中心"),
            Action::Almost => tr("几乎最大化"),
            Action::Tall => tr("最大化高度"),
            Action::Wide => tr("最大化宽度"),
            Action::Left => tr("左侧二分之一"),
            Action::Right => tr("右侧二分之一"),
            Action::Top => tr("顶部二分之一"),
            Action::Bottom => tr("底部二分之一"),
            Action::MiddleX => tr("水平居中二分之一"),
            Action::MiddleY => tr("垂直居中二分之一"),
            Action::NW => tr("左上角四分之一"),
            Action::NE => tr("右上角四分之一"),
            Action::SW => tr("左下角四分之一"),
            Action::SE => tr("右下角四分之一"),
            Action::LeftThird => tr("左侧三分之一"),
            Action::LeftTwo => tr("左侧三分之二"),
            Action::CenterThirdX => tr("水平居中三分之一"),
            Action::RightThird => tr("右侧三分之一"),
            Action::RightTwo => tr("右侧三分之二"),
            Action::TopThird => tr("顶部三分之一"),
            Action::TopTwo => tr("顶部三分之二"),
            Action::CenterThirdY => tr("垂直居中三分之一"),
            Action::BottomThird => tr("底部三分之一"),
            Action::BottomTwo => tr("底部三分之二"),
            Action::First => tr("四分之一"),
            Action::Second => tr("四分之二"),
            Action::Third => tr("四分之三"),
            Action::Fourth => tr("四分之四"),
            Action::LeftThree => tr("左侧四分之三"),
            Action::RightThree => tr("右侧四分之三"),
            Action::Larger => tr("扩大一点"),
            Action::Smaller => tr("缩小一点"),
            Action::MoveUp => tr("向上移动"),
            Action::MoveDown => tr("向下移动"),
            Action::MoveLeft => tr("向左移动"),
            Action::MoveRight => tr("向右移动"),
            Action::Next => tr("下一个屏幕"),
            Action::Prev => tr("上一个屏幕"),
            Action::Initial => tr("初始大小"),
            Action::Stash => tr("收纳"),
            Action::Hide => tr("隐藏"),
            Action::MinimizeOthers => tr("最小化其它"),
            Action::GrowLeft => tr("扩张左侧"),
            Action::ShrinkLeft => tr("压缩左侧"),
            Action::LeftScreen => tr("左侧屏幕"),
            Action::FocusLeft => tr("聚焦左侧"),
            Action::GrowRight => tr("扩张右侧"),
            Action::ShrinkRight => tr("压缩右侧"),
            Action::RightScreen => tr("右侧屏幕"),
            Action::FocusRight => tr("聚焦右侧"),
            Action::GrowTop => tr("扩张顶部"),
            Action::ShrinkTop => tr("压缩顶部"),
            Action::TopScreen => tr("顶部屏幕"),
            Action::FocusUp => tr("聚焦上方"),
            Action::GrowBottom => tr("扩张底部"),
            Action::ShrinkBottom => tr("压缩底部"),
            Action::BottomScreen => tr("底部屏幕"),
            Action::FocusDown => tr("聚焦下方"),
            Action::GrowHorizontal => tr("水平扩张"),
            Action::ShrinkHorizontal => tr("水平收缩"),
            Action::GrowVertical => tr("垂直扩张"),
            Action::ShrinkVertical => tr("垂直收缩"),
            Action::Unstash => tr("取消收纳"),
            other => other.label(),
        }
    }

    pub(super) fn binding_label(binding: &Binding) -> &str {
        if let Some(name) = binding.name.as_deref().filter(|n| !n.is_empty()) {
            return name;
        }
        match binding.action {
            Action::Top if binding.cycle.is_some() => tr("顶部循环"),
            Action::Bottom if binding.cycle.is_some() => tr("底部循环"),
            Action::Right if binding.cycle.is_some() => tr("右侧循环"),
            Action::Left if binding.cycle.is_some() => tr("左侧循环"),
            action => Self::key_action_label(action),
        }
    }

    pub(super) fn target_icon(&self, target: Target, action: Action) -> Div {
        let (action, settings) = match target {
            Target::Binding(i) => {
                let b = &self.cfg.bindings[i];
                let first = b
                    .cycle
                    .as_ref()
                    .map(|steps| steps.first().copied().unwrap_or(Action::Cycle));
                (first.unwrap_or(action), b.settings_at(0))
            }
            Target::Cycle(i) if self.page == Keys => (
                action,
                self.ui
                    .selected
                    .and_then(|n| self.cfg.bindings.get(n))
                    .and_then(|b| b.settings_at(i)),
            ),
            _ => (action, None),
        };
        let fraction = settings
            .filter(|_| matches!(action, Action::Custom | Action::Stash))
            .map(|params| {
                let area = Rect::new(0., 0., 1000., 1000.);
                let source = self.ui.key_screen;
                let r = params.preview_frame(area, source);
                Rect::new(r.x / area.w, r.y / area.h, r.w / area.w, r.h / area.h)
            });
        self.binding_frame_icon(action, fraction)
    }

    pub(super) fn binding_icon(&self, action: Action) -> Div {
        self.binding_frame_icon(action, None)
    }

    fn binding_frame_icon(&self, action: Action, custom: Option<Rect>) -> Div {
        use Action::*;
        let color = if self.cfg.dark { 0xf6f6f7 } else { 0x202026 };
        let ink = rgb(color);
        // IconRenderView uses an 18 x 14 stroke, a 1.5 pt pen, and 2 pt of
        // spacing between the stroke centre and the miniature window.
        let frame = center()
            .relative()
            .flex_none()
            .w(px(18.))
            .h(px(14.))
            .rounded(px(3.75))
            .border(px(1.5))
            .border_color(ink);
        if let Some((name, path)) = crate::overlay::action_symbol(action) {
            return frame.child(symbol(name, path, color, 8.8));
        }
        let fraction = custom
            .or_else(|| action.fraction())
            .or_else(|| match action {
                Center => Some(Rect::new(0.25, 0.25, 0.5, 0.5)),
                MacCenter => Some(Rect::new(0.25, 0.125, 0.5, 0.5)),
                _ => None,
            });
        if let Some(r) = fraction {
            frame.child(
                div()
                    .absolute()
                    .left(px(1.25 + 12.5 * r.x))
                    .top(px(1.25 + 8.5 * r.y))
                    .w(px((12.5 * r.w).max(1.)))
                    .h(px((8.5 * r.h).max(1.)))
                    .rounded(px(1.))
                    .bg(ink),
            )
        } else {
            match action {
                Custom => frame.child(symbol(
                    "slider.horizontal.3",
                    "M3 5H21M3 12H21M3 19H21M8 3V7M15 10V14M10 17V21",
                    color,
                    8.8,
                )),
                Cycle => frame.child(symbol(
                    "repeat",
                    "M3 11Q3 6 8 6H19L15 2M19 6L15 10M21 13Q21 18 16 18H5L9 22M5 18L9 14",
                    color,
                    8.8,
                )),
                _ => frame,
            }
        }
    }

    fn trigger_keys(value: &str) -> Vec<&str> {
        let mut keys: Vec<_> = value.split('+').filter(|key| !key.is_empty()).collect();
        // Native Loop displays modifier glyphs in virtual-key order.
        keys.sort_by_key(|key| match *key {
            "right-command" => 54,
            "left-command" => 55,
            "left-shift" => 56,
            "left-alt" => 58,
            "left-control" => 59,
            "right-shift" => 60,
            "right-alt" => 61,
            "right-control" => 62,
            "fn" => 63,
            _ => 64,
        });
        keys
    }

    pub(super) fn key_page(&self, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let editing = self.ui.sheet == Some(Sheet::Trigger);
        let current = if editing { &self.ui.query } else { &c.trigger };
        let trigger_keys = Self::trigger_keys(current);
        let bound_keys = Self::trigger_keys(&c.trigger);
        // Text labels are wider than the single modifier glyphs on macOS.
        let compact = trigger_keys.len() >= 3;
        let capture = Settings::begin_trigger_recording;
        let hover = self.selection();
        let mut indicator = center()
            .id("trigger")
            .h(px(32.))
            .px(px(if compact { 8. } else { 11. }))
            .rounded(px(12.))
            .bg(self.fill())
            .border_1()
            .border_color(self.line())
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .on_click(cx.listener(move |s, _, _, cx| {
                capture(s, cx);
                cx.notify()
            }));
        if trigger_keys.is_empty() {
            indicator = indicator.child(match (editing, cfg!(target_os = "windows")) {
                (true, true) => tr("按下修饰键组合，或单击鼠标中键"),
                (true, false) => tr("设置触发键…"),
                _ => tr("无"),
            });
        }
        for (i, &key) in trigger_keys.iter().enumerate() {
            if i > 0 {
                indicator = indicator.child(
                    div()
                        .mx(px(if compact { 5. } else { 12. }))
                        .w(px(1.))
                        .h(px(28.))
                        .bg(self.line()),
                );
            }
            let side = match (key.starts_with("right-"), compact) {
                (true, true) => tr("右"),
                (false, true) => tr("左"),
                (true, false) => tr("右侧"),
                (false, false) => tr("左侧"),
            };
            indicator = indicator.child(
                center()
                    .gap(px(if compact { 2. } else { 4. }))
                    .when(compact, |d| d.text_size(px(12.)))
                    .when(
                        !matches!(key, "fn" | "middle-mouse")
                            && crate::config::trigger_side_matters(current, key, c.side_dependent),
                        |d| d.child(side),
                    )
                    .child(self.trigger_icon(key, 13.))
                    .when(key == "fn" && trigger_keys.len() == 1, |d| d.child("Fn")),
            );
        }
        let trigger = div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .justify_between()
            .when(crate::i18n::is_rtl(), |d| d.flex_row_reverse())
            .child(indicator)
            .when(
                !cfg!(target_os = "macos") || !c.side_dependent || trigger_keys.len() < 5,
                |d| {
                    d.child(
                        self.button("change-trigger", tr("更改"), cx, capture)
                            .flex_none()
                            .min_w(px(50.))
                            .px(px(10.))
                            .h(px(32.))
                            .rounded(px(12.))
                            .bg(self.fill())
                            .border_1()
                            .border_color(self.line()),
                    )
                },
            );
        let mut general = vec![
            self.toggle(
                tr("分开对待键盘两侧的修饰键"),
                c.side_dependent,
                |c| c.side_dependent = !c.side_dependent,
                cx,
            ),
            self.slider(Slider::Delay, cx),
            self.toggle(
                tr("双击以触发"),
                c.double_click,
                |c| c.double_click = !c.double_click,
                cx,
            ),
            self.toggle(
                tr("中键单击以触发"),
                c.middle_click,
                |c| c.middle_click = !c.middle_click,
                cx,
            ),
        ];
        if c.middle_click && c.delay > 0 {
            general.push(self.toggle(
                tr("在中键单击时延迟触发"),
                c.middle_delay,
                |c| c.middle_delay = !c.middle_delay,
                cx,
            ))
        }
        let mut cycles = vec![
            self.toggle_with_accessory(
                tr("总是重新开始循环"),
                c.cycle_restart,
                |c| c.cycle_restart = !c.cycle_restart,
                Some(
                    div()
                        .flex_none()
                        .self_start()
                        .size(px(4.))
                        .rounded_full()
                        .bg(self.accent())
                        .into_any_element(),
                ),
                cx,
            ),
        ];
        if !c.trigger.contains("shift") {
            cycles.push(self.toggle(
                tr("按住 Shift 时反向循环"),
                c.reverse,
                |c| c.reverse = !c.reverse,
                cx,
            ))
        }
        let mut list = self.group().child(self.toolbar(cx));
        if c.bindings.is_empty() {
            list = list.child(self.empty(tr("无快捷键"), tr("点按“添加”以添加快捷键")))
        }
        let mut has_cycle = false;
        for (i, b) in c.bindings.iter().enumerate() {
            use Action::*;
            let cycle = b.cycle.is_some() || b.action == Cycle;
            let name = Self::binding_label(b).to_owned();
            has_cycle |= cycle;
            let action = self.action_title(Target::Binding(i), b.action, name, cycle, cx);
            let combination = self.combination(i, &bound_keys, cx);
            let item = self
                .shortcut_list_row(("item", i), self.ui.key_selection.contains(&i))
                .child(action)
                .child(combination)
                .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                    s.close();
                    s.held.clear();
                    s.ui.selected =
                        select_rows(&mut s.ui.key_selection, s.ui.selected, i, e.modifiers());
                    s.choice = Choice::default();
                    if s.ui.key_selection.len() == 1
                        && let Some(n) = s.ui.selected
                    {
                        s.choice.binding(&s.cfg.bindings[n], &s.cfg, false);
                    }
                    cx.notify()
                }));
            let item = self.sortable_binding(item, i, false, cx);
            list = list.child(self.separator()).child(item);
        }
        column()
            .child(self.section(tr("触发键"), trigger))
            .child(self.section(tr("设置"), self.rows(general)))
            .when(has_cycle, |d| {
                d.child(self.section(tr("循环"), self.rows(cycles)))
            })
            .child(self.section(tr("快捷键"), list))
    }

    pub(super) fn gesture_page(&self, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let view = column().child(self.group().child(self.toggle(
            tr("触控板手势"),
            c.enable_gestures,
            |c| c.enable_gestures = !c.enable_gestures,
            cx,
        )));
        if !c.enable_gestures {
            return view;
        }
        let mut list = self.group().child(self.toolbar(cx));
        if c.gestures.is_empty() {
            list = list.child(self.empty(tr("无手势"), tr("点按“添加”以添加手势")))
        }
        for (i, g) in c.gestures.iter().copied().enumerate() {
            let conflict = c.conflict(i);
            let overrides = !conflict
                && g.kind != GestureKind::Radial
                && c.active_gestures(g.fingers, true)
                    .any(|o| o.kind == GestureKind::Radial);
            let mut item = self.list_item(i, cx).h(px(56.));
            item = if g.kind == GestureKind::Radial {
                item.child(div().flex_1().pl(px(4.)).child(tr("环形菜单")))
            } else {
                item.child(self.action_button(g.action, Target::Gesture(Some(i)), i, cx))
            };
            let trigger = div()
                .id(("edit-gesture", i))
                .flex()
                .items_end()
                .flex_col()
                .gap(px(2.))
                .px(px(6.))
                .py(px(3.))
                .rounded(px(9.))
                .cursor_pointer()
                .hover(|d| d.bg(rgba(0x80808028)))
                .child(
                    tr("{n} 指{gesture}")
                        .replace("{n}", &g.fingers.to_string())
                        .replace("{gesture}", g.kind.label()),
                )
                .child(self.caption(if g.anywhere && g.fingers > 2 {
                    tr("任意位置")
                } else {
                    tr("标题栏")
                }))
                .on_click(cx.listener(move |s, _, _, cx| {
                    cx.stop_propagation();
                    s.open(Sheet::Gesture(Some(i)));
                    cx.notify()
                }));
            list = list.child(self.separator()).child(item.child(trigger));
            if conflict || overrides {
                let (label, color) = if conflict {
                    (tr("此手势与其他手势冲突，请更改手指数或方向。"), 0xd14f42)
                } else {
                    (tr("该方向优先于同指数量的环形菜单。"), 0xb1761f)
                };
                list = list.child(
                    self.caption(label)
                        .ml(px(14.))
                        .mb(px(8.))
                        .text_color(rgb(color)),
                );
            }
        }
        view.child(self.section(tr("手势"), list))
            .child(self.caption(tr(
                "继续滑动或缩放即可遍历循环操作。双指手势只能在窗口标题栏触发。",
            )))
            .child(self.group().child(self.slider(Slider::Titlebar, cx)))
    }
    #[cfg(target_os = "macos")]
    pub(super) fn choose_applications(&self, cx: &mut Cx) -> bool {
        use block2::RcBlock;
        use objc2::{MainThreadMarker, class, msg_send, rc::Retained};
        use objc2_app_kit::{NSApplication, NSModalResponse, NSModalResponseOK, NSOpenPanel};
        use objc2_foundation::{NSArray, NSBundle, NSString, NSURL};

        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let Some(window) = NSApplication::sharedApplication(mtm).keyWindow() else {
            return false;
        };
        // AppKit sometimes returns nil, although the generated binding is nonnull.
        let panel: Option<Retained<NSOpenPanel>> =
            unsafe { msg_send![class!(NSOpenPanel), openPanel] };
        let Some(panel) = panel else {
            return false;
        };
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath_isDirectory(
            &NSString::from_str("/Applications"),
            true,
        )));
        panel.setAllowsMultipleSelection(true);
        panel.setCanChooseDirectories(false);
        panel.setCanChooseFiles(true);
        panel.setAllowsOtherFileTypes(false);
        panel.setResolvesAliases(true);
        #[allow(deprecated)]
        panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[NSString::from_str(
            "app",
        )])));
        let app = cx.clone();
        let this = cx.weak_entity();
        let handler = RcBlock::new({
            let panel = panel.clone();
            move |response: NSModalResponse| {
                if response != NSModalResponseOK {
                    return;
                }
                let applications = panel.URLs().to_vec();
                let _ = this.update(&mut app.clone(), |s, cx| {
                    let before = s.cfg.excluded_apps.len();
                    for url in applications {
                        if let Some(bundle) = NSBundle::bundleWithURL(&url)
                            && let Some(id) = bundle.bundleIdentifier()
                        {
                            let id = id.to_string();
                            if !id.is_empty() && !s.cfg.excluded(&id) {
                                s.cfg.excluded_apps.push(id);
                            }
                        }
                    }
                    if s.cfg.excluded_apps.len() != before {
                        s.save(cx)
                    }
                });
            }
        });
        panel.beginSheetModalForWindow_completionHandler(&window, &handler);
        true
    }

    pub(super) fn excluded_page(&self, cx: &mut Cx) -> Div {
        let mut list = self.group().child(self.toolbar(cx));
        if self.cfg.excluded_apps.is_empty() {
            list = list.child(self.separator()).child(
                center()
                    .flex_col()
                    .h(px(58.))
                    .gap(px(3.))
                    .text_color(self.muted())
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .line_height(px(19.))
                            .child(tr("无排除的应用")),
                    )
                    .child(
                        self.caption(tr("点按\u{200a}“添加”\u{200a}以添加应用"))
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(px(13.)),
                    ),
            );
        }
        let hover = self.fill();
        #[cfg(target_os = "macos")]
        let mut cache = self.ui.excluded_info.borrow_mut();
        for (i, id) in self.cfg.excluded_apps.iter().enumerate() {
            #[cfg(target_os = "macos")]
            let reveal = if objc2::available!(macos = 26.0) {
                "finder"
            } else {
                "arrow.up.forward"
            };
            #[cfg(not(target_os = "macos"))]
            let reveal = "arrow.up.forward";
            #[cfg(target_os = "macos")]
            let (name, path, icon) = {
                let info = cache
                    .entry(id.clone())
                    .or_insert_with(|| AppInfo::lookup(id));
                (info.name.clone(), info.path.clone(), info.icon.clone())
            };
            #[cfg(not(target_os = "macos"))]
            let (name, path, icon) = (id.clone(), None::<std::path::PathBuf>, None::<Arc<Image>>);
            let subtitle = path
                .as_deref()
                .map_or_else(|| id.clone(), |path| path.display().to_string());
            let item = self
                .row()
                .id(("excluded", i))
                .h(px(44.))
                .px(px(16.))
                .justify_start()
                .gap(px(8.))
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .when(self.ui.excluded_selection.contains(&i), |d| {
                    d.bg(self.accent().alpha(0.15))
                })
                .child(center().flex_none().size(px(36.)).child(match icon {
                    Some(icon) => img(icon).size(px(36.)),
                    None => symbol(
                        "exclamationmark.triangle",
                        "M12 2L2 21H22ZM12 9v5m0 3v.2",
                        0x929298,
                        24.,
                    ),
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(name))
                        .child(self.caption(subtitle).text_size(px(10.)).truncate()),
                )
                .when_some(path, |item, path| {
                    item.child(
                        self.small_action(("reveal", i), reveal, "M4 20L20 4M6 4H20V18")
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cx.reveal_path(&path);
                            }),
                    )
                })
                .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
                    s.ui.selected = select_rows(
                        &mut s.ui.excluded_selection,
                        s.ui.selected,
                        i,
                        event.modifiers(),
                    );
                    cx.notify()
                }));
            list = list.child(self.separator()).child(item);
        }
        column().child(list)
    }

    fn panel_button(
        &self,
        id: &'static str,
        label: &'static str,
        cx: &mut Cx,
        action: impl Fn(&mut Settings, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        self.button(id, label, cx, action)
            .border_1()
            .border_color(self.line())
            .bg(self.fill())
            .min_w_0()
            .font_weight(FontWeight::SEMIBOLD)
    }

    pub(super) fn advanced_page(&self, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let mut general = Vec::new();
        #[cfg(target_os = "macos")]
        if platform::system_window_manager_available() {
            general.push(self.toggle(
                tr("尽量使用\u{2009}macOS\u{2009}原生窗口管理系统"),
                c.use_system_window_manager,
                |c| c.use_system_window_manager = !c.use_system_window_manager,
                cx,
            ));
        }
        general.extend([
            self.toggle(
                tr("窗口大小调整动画"),
                c.animate_resizes,
                |c| c.animate_resizes = !c.animate_resizes,
                cx,
            ),
            self.toggle(
                tr("禁用光标交互"),
                !c.pointer_control,
                |c| c.pointer_control = !c.pointer_control,
                cx,
            ),
            self.toggle(
                tr("忽略全屏窗口"),
                c.ignore_fullscreen,
                |c| c.ignore_fullscreen = !c.ignore_fullscreen,
                cx,
            ),
            #[cfg(target_os = "macos")]
            self.toggle(
                tr("震感反馈"),
                c.haptic_feedback,
                |c| c.haptic_feedback = !c.haptic_feedback,
                cx,
            ),
            self.slider(Slider::Step, cx),
        ]);
        let mut radial = vec![
            self.toggle(
                tr("仅在选择方向后显示"),
                c.hide_no_selection,
                |c| c.hide_no_selection = !c.hide_no_selection,
                cx,
            ),
            self.toggle_with_accessory(
                tr("允许自定义环形菜单"),
                c.custom_radial,
                |c| c.custom_radial = !c.custom_radial,
                c.custom_radial.then(|| {
                    center()
                        .flex_none()
                        .size(px(22.))
                        .id("go-to-radial")
                        .cursor_pointer()
                        .child(symbol(
                            "arrow.up.right.square.fill",
                            "M3 3H21V21H3ZM7 17L17 7M9 7H17V15",
                            if self.cfg.dark { 0xb9bac1 } else { 0x68686b },
                            13.,
                        ))
                        .on_click(cx.listener(|s, _, _, cx| {
                            cx.stop_propagation();
                            s.page = Radial;
                            s.ui = Ui {
                                expanded: s.ui.expanded,
                                ..Ui::default()
                            };
                            s.focus_sector(0);
                            cx.notify();
                        }))
                        .into_any_element()
                }),
                cx,
            ),
        ];
        let danger = self.tone(0xff3b30, 0xff514b).alpha(0.16);
        if c.custom_radial {
            radial.push(
                action_row().child(
                    self.panel_button(
                        "restore-slots",
                        tr("重置环形菜单操作"),
                        cx,
                        |s, _| s.open(Sheet::Restore(RestoreScope::Radial)),
                    )
                    .bg(danger)
                    .rounded_t(px(2.)),
                ),
            );
        }
        let keys = action_row()
            .child(
                self.panel_button("import", tr("导入"), cx, |s, cx| {
                    s.transfer_keys(false, cx)
                })
                .rounded_r(px(2.)),
            )
            .child(
                self.panel_button("export", tr("导出"), cx, |s, cx| {
                    s.transfer_keys(true, cx)
                })
                .rounded(px(2.)),
            )
            .child(
                self.panel_button("reset", tr("重置"), cx, |s, _| {
                    s.open(Sheet::Restore(RestoreScope::Keys))
                })
                .bg(danger)
                .rounded_l(px(2.)),
            );
        let permission = self
            .row()
            .id("status")
            .pr(px(4.))
            .justify_start()
            .gap(px(7.))
            .when(self.ready, |row| {
                row.child(symbol(
                    "checkmark.seal.fill",
                    "M12 2l3 2 4 .5.6 4L22 12l-2.4 3.5-.6 4-4 .5-3 2-3-2-4-.5-.6-4L2 12l2.4-3.5.6-4L9 4z M8 12l3 3 5-6",
                    0x31d158,
                    14.,
                ))
            })
            .child(tr("辅助功能"))
            .child(div().flex_1())
            .child(if cfg!(target_os = "macos") && self.ready {
                self.pill(tr("已授权"))
            } else {
                self.pill(tr("请求…")).opacity(if self.ready { 0.5 } else { 1. })
            })
            .when(!self.ready, |row| {
                row.cursor_pointer().on_click(cx.listener(|s, _, _, cx| {
                    s.refresh_permission(cx);
                    #[cfg(target_os = "macos")]
                    if !s.ready {
                        platform::request_accessibility();
                        cx.open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility");
                    }
                    cx.notify()
                }))
            });
        column()
            .child(self.rows(general))
            .child(self.section(tr("环形菜单"), self.rows(radial)))
            .child(self.section(tr("快捷键"), self.group().child(keys)))
            .child(self.section(tr("权限"), self.group().child(permission)))
    }

    pub(super) fn restore_defaults_row(
        &self,
        id: &'static str,
        label: &'static str,
        scope: RestoreScope,
        cx: &mut Cx,
    ) -> Div {
        self.group().child(
            action_row().child(
                self.panel_button(id, label, cx, move |s, _| s.open(Sheet::Restore(scope)))
                    .bg(self.tone(0xff3b30, 0xff514b).alpha(0.16)),
            ),
        )
    }

    pub(super) fn extra_page(&self, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let cli = Sheet::Message(
            "使用项目中的 xoop 可执行文件。运行 xoop list actions 列出操作，运行 xoop run right-half 将活动窗口移动到右半屏。",
        );
        column()
            .child(self.rows([
                self.toggle(tr("启用 Xoop"), c.enabled, |c| c.enabled = !c.enabled, cx),
                self.binary(
                    tr("显示器切换顺序"),
                    c.screen_order == 1,
                    [tr("Z 字形"), tr("顺时针")],
                    |c| c.screen_order = 1 - c.screen_order,
                    cx,
                ),
                self.toggle(
                    tr("环形菜单固定在屏幕中心"),
                    c.lock_center,
                    |c| c.lock_center = !c.lock_center,
                    cx,
                ),
                self.slider(Slider::Threshold, cx),
                self.slider(Slider::Timeout, cx),
                self.open_row(tr("自定义窗口"), tr("配置…"), Sheet::Frame, cx),
                self.open_row(tr("自定义循环"), tr("配置…"), Sheet::Cycle, cx),
            ]))
            .child(
                self.section(
                    tr("命令行工具"),
                    self.group()
                        .child(self.open_row(tr("xoop 命令"), tr("查看…"), cli, cx)),
                ),
            )
            .child(self.restore_defaults_row(
                "restore-defaults",
                tr("恢复默认设置…"),
                RestoreScope::All,
                cx,
            ))
    }

    pub(super) fn about_page(&self, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let version = format!(
            "{} {}  ·  Rust + CPUI",
            tr("版本"),
            env!("CARGO_PKG_VERSION")
        );
        let count = if c.times_looped >= 1_000_000 {
            tr("你已经环绕了……呃…我数不过来了…").to_string()
        } else {
            tr("你已经环绕了\u{200a}{}\u{200a}次！").replace("{}", &c.times_looped.to_string())
        };
        let header = self
            .row()
            .group("about")
            .h(px(76.))
            .pl(px(8.))
            .pr(px(16.))
            .justify_start()
            .gap(px(8.))
            .child(theming::app_image(c.icon, 60.))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .pt(px(2.))
                    .gap(px(2.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Xoop"))
                    .child(
                        div()
                            .relative()
                            .child(
                                self.caption(count)
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .line_height(px(13.))
                                    .group_hover("about", |v| v.opacity(0.)),
                            )
                            .child(
                                self.caption(version.clone())
                                    .absolute()
                                    .inset_0()
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .line_height(px(13.))
                                    .opacity(0.)
                                    .group_hover("about", |v| v.opacity(1.)),
                            ),
                    ),
            )
            .child(
                self.small_action(
                    "copy-version",
                    "document.on.clipboard",
                    "M9 5H5v15h12v-2m-5-14h7v11h-7zM8 3h7v4H8z",
                )
                .opacity(0.)
                .group_hover("about", |v| v.opacity(1.))
                .on_click(cx.listener(move |s, _, _, cx| {
                    cx.copy = Some(version.clone());
                    s.open(Sheet::Message("已复制！"));
                    cx.notify()
                })),
            );
        let updates = self.rows([
            action_row().child(
                self.panel_button("updates", tr(CHECK_FOR_UPDATES), cx, Self::check_updates)
                    .rounded_b(px(2.)),
            ),
            self.row()
                .child(tr("当前版本"))
                .child(self.caption(env!("CARGO_PKG_VERSION"))),
            self.row()
                .child(tr("更新渠道"))
                .child(self.caption(tr("GitHub 最新正式版"))),
        ]);
        let community = self.rows([
            div()
                .pl(px(17.))
                .pr(px(10.))
                .py(px(12.))
                .line_height(px(16.))
                .child(tr(
                    "欢迎在 Xoop 的 GitHub 仓库报告问题或提出建议。点击「捐赠」可前往项目主页。",
                )),
            action_row()
                .child(
                    self.panel_button("feedback", tr("发送反馈"), cx, |_, cx| {
                        cx.open_url(FEEDBACK_URL)
                    })
                    .rounded(px(2.))
                    .rounded_bl(px(8.)),
                )
                .child(
                    self.panel_button("sponsor", tr("捐赠"), cx, |_, cx| {
                        cx.open_url(REPOSITORY_URL)
                    })
                    .rounded(px(2.))
                    .rounded_br(px(8.)),
                ),
        ]);
        let credits = self.group().child(
            self.row()
                .h(px(72.))
                .px(px(16.))
                .justify_start()
                .gap(px(12.))
                .child(theming::app_image(0, 40.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .pt(px(2.))
                        .gap(px(2.))
                        .child("Loop")
                        .child(self.caption(tr("原版项目")).text_size(px(10.)).font_weight(FontWeight::SEMIBOLD).line_height(px(13.))),
                )
                .child(div().flex_1())
                .child(
                    self.small_action(
                        "loop-project",
                        "link",
                        "M10 13.5a4.5 4.5 0 0 0 6.7.5l4-4a4.5 4.5 0 0 0-6.4-6.4L12 6m2 4.5a4.5 4.5 0 0 0-6.7-.5l-4 4a4.5 4.5 0 0 0 6.4 6.4L12 18",
                    )
                    .on_click(|_, _, cx| cx.open_url("https://github.com/mrkai77/Loop")),
                ),
        );
        column()
            .child(self.group().child(header))
            .child(updates)
            .child(community)
            .child(self.section(tr("致谢"), credits))
    }

    fn small_action(
        &self,
        id: impl Into<ElementId>,
        name: &'static str,
        path: &str,
    ) -> Stateful<Div> {
        let hover = self.selection();
        center()
            .id(id)
            .flex_none()
            .size(px(30.))
            .rounded(px(8.))
            .border_1()
            .border_color(self.line())
            .bg(self.fill())
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .child(symbol(
                name,
                path,
                if self.cfg.dark { 0xe7e7e7 } else { 0x272728 },
                15.,
            ))
    }

    pub(super) fn help(&self) -> &'static str {
        if cfg!(target_os = "macos") {
            tr("请在「系统设置 → 隐私与安全性 → 辅助功能」中允许 Xoop，授权后会自动复查。")
        } else if cfg!(target_os = "linux") {
            tr("需要 X11 与支持 EWMH 的窗口管理器。")
        } else {
            tr("请在目标应用相同的权限级别运行。")
        }
    }
}

#[cfg(test)]
mod exclusion_tests {
    use super::{Modifiers, Settings, pc_modifier_label, select_rows};
    use std::collections::BTreeSet;

    #[test]
    fn pc_trigger_labels_match_linked_shortcut_modifiers() {
        for (physical, linked, label) in [
            ("right-control", "ctrl", "Ctrl"),
            ("left-alt", "alt", "Alt"),
            ("right-shift", "shift", "Shift"),
            (
                "left-command",
                "cmd",
                if cfg!(target_os = "linux") {
                    "Super"
                } else {
                    "Win"
                },
            ),
        ] {
            assert_eq!(pc_modifier_label(physical), Some(label));
            assert_eq!(pc_modifier_label(linked), Some(label));
        }
        assert_eq!(pc_modifier_label("middle-mouse"), None);
        assert_eq!(Settings::trigger_keys("right-control"), ["right-control"]);
        assert_eq!(
            Settings::trigger_keys("left-alt+left-command+right-control"),
            ["left-command", "left-alt", "right-control"]
        );
        assert_eq!(
            Settings::trigger_keys("right-shift+left-shift"),
            ["left-shift", "right-shift"]
        );
        assert!(Settings::trigger_keys("").is_empty());
    }

    #[test]
    fn shift_range_preserves_anchor_and_command_toggles_rows() {
        let mut selected = BTreeSet::new();
        let single = Modifiers::default();
        let shift = Modifiers {
            shift: true,
            ..single
        };
        let command = Modifiers {
            platform: true,
            ..single
        };
        let mut anchor = select_rows(&mut selected, None, 4, single);
        anchor = select_rows(&mut selected, anchor, 1, shift);
        assert_eq!(selected, BTreeSet::from([1, 2, 3, 4]));
        anchor = select_rows(&mut selected, anchor, 3, shift);
        assert_eq!(selected, BTreeSet::from([3, 4]));
        anchor = select_rows(&mut selected, anchor, 3, command);
        assert_eq!(selected, BTreeSet::from([4]));
        anchor = select_rows(&mut selected, anchor, 8, command);
        assert_eq!(selected, BTreeSet::from([4, 8]));
        anchor = select_rows(&mut selected, anchor, 2, single);
        assert_eq!(selected, BTreeSet::from([2]));
        assert_eq!(select_rows(&mut selected, anchor, 2, command), None);
        assert!(selected.is_empty());
    }
}
