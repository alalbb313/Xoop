use super::*;
use crate::i18n::tr;

fn default_cycle(i: usize, slot_count: usize) -> Option<&'static [Action]> {
    let outer = slot_count - 1;
    let original = CYCLES.len() - 1;
    // A direction only has a built-in default if it coincides with one of
    // the original eight compass points. Both menus end with their center.
    (i <= outer && (i * original).is_multiple_of(outer)).then(|| CYCLES[i * original / outer])
}

fn padding_mode(c: &mut Config, custom: bool) {
    if custom {
        c.outer_padding.get_or_insert([c.gap; 4]);
    } else if let Some(edges) = c.outer_padding.take()
        && edges != [c.gap; 4]
    {
        // Loop resets mixed values when returning to the simple mode.
        c.gap = 0;
    }
}

fn gesture_category(draft: &mut GestureBinding, category: usize) {
    use GestureKind::*;
    let previous = draft.kind;
    draft.kind = match category {
        0 => Radial,
        1 if matches!(previous, Up | Down | Left | Right) => previous,
        1 => Right,
        _ if matches!(previous, Pinch | Spread) => previous,
        _ => Pinch,
    };
    if previous == Radial || draft.kind == Radial {
        draft.action = Action::NoAction;
    }
}

pub(super) const PICKER_SIDE: f32 = 300.;

pub(super) struct Picker {
    target: Target,
    anchor: Option<Point<Pixels>>,
    pub(super) window_token: Option<std::rc::Rc<()>>,
    pub(super) cursor: Option<usize>,
    pub(super) scroll: ScrollHandle,
}

pub(super) fn panel_origin(anchor: Option<Point<Pixels>>, viewport: Size<Pixels>) -> Point<Pixels> {
    let side = px(PICKER_SIDE);
    let extent = point(
        (viewport.width - side).max(px(0.)),
        (viewport.height - side).max(px(0.)),
    );
    let Some(anchor) = anchor else {
        return point(extent.x / 2., extent.y / 2.);
    };
    // Match the native panel's leadingLastTextBaseline anchor. The first
    // action glyph has a 16pt inset on the left and above the panel.
    let below = anchor.y + px(16.);
    let above = anchor.y - px(16.) - side;
    let y = if below > extent.y && above >= px(0.) {
        above
    } else {
        below
    };
    point(
        (anchor.x - px(16.)).clamp(px(0.), extent.x),
        y.clamp(px(0.), extent.y),
    )
}

impl Settings {
    pub(super) fn sheet(&self, sheet: Sheet, cx: &mut Cx) -> Div {
        let (title, body) = match sheet {
            Sheet::Trigger => {
                // Capture modifiers inline in the trigger button. Clicking
                // elsewhere cancels recording without changing the shortcut.
                let capture =
                    div()
                        .id("cancel-trigger")
                        .size_full()
                        .occlude()
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.close();
                            cx.notify();
                        }));
                #[cfg(target_os = "windows")]
                let capture = capture.on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(|s, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        if e.modifiers.modified() {
                            s.reject_trigger();
                            cx.notify();
                            return;
                        }
                        s.ui.query = "middle-mouse".into();
                        s.commit_trigger(cx);
                    }),
                );
                return div().absolute().inset_0().child(capture);
            }
            Sheet::Apps => (tr("排除的应用"), self.app_picker(cx)),
            Sheet::Action(_) => unreachable!("the action picker has its own anchored panel"),
            Sheet::Custom => ("", self.custom_editor(cx)),
            Sheet::Gesture(i) => (tr("手势"), self.gesture_editor(i, cx)),
            Sheet::Locked(i) => (
                tr("图标未解锁"),
                column()
                    .child(
                        center()
                            .text_center()
                            .child(tr(theming::LOCKED_MESSAGES[i])),
                    )
                    .child(self.done(tr("好"), cx)),
            ),
            Sheet::Update => (tr("软件更新"), self.update_sheet(cx)),
            #[cfg(target_os = "macos")]
            Sheet::Uninstall => (tr("卸载 Xoop"), self.uninstall_sheet(cx)),
            Sheet::Message(msg) => (
                "Xoop",
                column().child(tr(msg)).child(self.done(tr("好"), cx)),
            ),
            Sheet::Restore(scope) => {
                let (title, message, confirm) = match scope {
                    RestoreScope::Keys => (
                        tr("要重置所有快捷键吗？"),
                        tr("这将重置所有快捷键为默认值。"),
                        tr("重置"),
                    ),
                    RestoreScope::Radial => (
                        tr("要重置所有环形菜单操作吗？"),
                        tr("这将重置所有环形菜单操作为默认配置。"),
                        tr("重置"),
                    ),
                    RestoreScope::Capture => (
                        tr("重置所有截图设置？"),
                        tr("截图的通用设置、快捷键、工具栏、剪切板和晾衣架将恢复默认值。"),
                        tr("重置"),
                    ),
                    RestoreScope::All => (
                        tr("恢复默认设置？"),
                        tr(
                            "所有偏好设置将恢复为默认值，包括外观、窗口行为、触发键、快捷键和手势。自定义布局和应用排除列表将被清空。",
                        ),
                        tr("恢复默认设置"),
                    ),
                };
                let body = column()
                    .child(div().px(px(12.)).line_height(px(20.)).child(message))
                    .when(scope == RestoreScope::All, |d| {
                        d.child(
                            self.caption(if cfg!(target_os = "macos") {
                                tr("保留使用次数、已解锁的图标和登录启动设置。")
                            } else {
                                tr("保留使用次数和已解锁的图标。")
                            })
                            .px(px(12.)),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                self.button("cancel", tr("取消"), cx, |s, _| s.close())
                                    .bg(self.fill()),
                            )
                            .child(
                                self.window_button("confirm", confirm, cx, move |s, w, cx| {
                                    s.confirm_restore(scope, w, cx);
                                })
                                .bg(self.tone(0xff3b30, 0xff514b).alpha(0.16))
                                .text_color(self.tone(0xb41f1a, 0xff827c)),
                            ),
                    );
                (title, body)
            }
            Sheet::Padding => ("", self.padding_sheet(cx)),
            Sheet::Frame => {
                let height = self.sheet_preview_height(124.);
                let r = self.custom_rect(Rect::new(0., 0., 364., height));
                let preview = div()
                    .relative()
                    .h(px(height))
                    .overflow_hidden()
                    .bg(self.fill())
                    .rounded(px(9.))
                    .child(
                        div()
                            .absolute()
                            .left(px(r.x))
                            .top(px(r.y))
                            .w(px(r.w))
                            .h(px(r.h))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(self.accent())
                            .bg(self.accent().alpha(0.18)),
                    );
                (
                    tr("自定义窗口"),
                    column()
                        .child(preview)
                        .child(
                            self.rows(
                                [Slider::X, Slider::Y, Slider::Width, Slider::Height]
                                    .map(|v| self.slider(v, cx)),
                            ),
                        )
                        .child(self.done(tr("完成"), cx)),
                )
            }
            Sheet::Cycle => (tr("循环"), self.cycle_editor(cx)),
        };
        let header = self
            .row()
            .h(px(34.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(!self.ui.updater.installing(), |row| {
                row.child(
                    self.button("close", "×", cx, |s, _| s.close())
                        .flex_none()
                        .size(px(26.))
                        .rounded_full()
                        .bg(self.fill())
                        .text_size(px(18.)),
                )
            });
        let modal = matches!(sheet, Sheet::Cycle | Sheet::Custom);
        let card = column()
            .id("sheet-card")
            .max_h(px(self.ui.view_height))
            .overflow_y_scroll()
            .w(px(match sheet {
                Sheet::Cycle | Sheet::Custom => 432.,
                Sheet::Padding => 424.,
                _ => PANE,
            }))
            .p(px(if modal { 16. } else { 12. }))
            .rounded(px(23.))
            .bg(if modal {
                self.tone(0xebe9e6, 0x797570)
            } else {
                self.tone(0xf6f6f7, 0x353538)
            })
            .shadow_xl()
            .when(!modal && sheet != Sheet::Padding, |card| card.child(header))
            .child(body)
            .on_click(|_, _, cx| cx.stop_propagation());
        div().absolute().inset_0().child(
            center()
                .id("backdrop")
                .size_full()
                // AppKit rounds the centered cycle sheet's half point down
                // in bottom-left coordinates, toward the bottom on screen.
                .when(sheet == Sheet::Cycle, |d| d.pt(px(1.)))
                .when(!modal, |d| d.bg(rgba(0x00000045)))
                .occlude()
                .on_click(cx.listener(move |s, _, _, cx| {
                    if sheet == Sheet::Custom {
                        s.cancel_custom(cx);
                    } else {
                        s.finish_cycle_name(cx);
                        s.close();
                    }
                    cx.notify()
                }))
                .child(card),
        )
    }

    #[cfg(target_os = "macos")]
    fn uninstall_sheet(&self, cx: &mut Cx) -> Div {
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::NSString;

        let app = self
            .row()
            .h(px(72.))
            .rounded(px(12.))
            .justify_start()
            .gap(px(10.))
            .bg(linear_gradient(
                110.,
                linear_color_stop(rgb(0x439fff).alpha(0.16), 0.),
                linear_color_stop(rgb(0x9670f0).alpha(0.12), 1.),
            ))
            .child(theming::app_image(self.cfg.icon, 48.))
            .child(
                stack()
                    .flex_1()
                    .gap(px(2.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Xoop.app"))
                    .child(self.caption(INSTALLED_APP)),
            );
        column()
            .child(app)
            .child(div().px(px(10.)).line_height(px(20.)).child(tr(
                "Xoop 将退出并在访达中选中应用。按 ⌘ Delete 移入废纸篓。设置和个人文件会保留。",
            )))
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        self.button("cancel", tr("取消"), cx, |s, _| s.close())
                            .bg(self.fill()),
                    )
                    .child(self.primary_button(
                        "reveal-installed",
                        tr("退出并在访达中显示"),
                        cx,
                        |s, cx| {
                            // Finder owns the move to Trash and any authentication.
                            // Quit only once Finder has accepted the selection.
                            if !s.demo
                                && running_installed_app()
                                && NSWorkspace::sharedWorkspace()
                                    .selectFile_inFileViewerRootedAtPath(
                                        Some(&NSString::from_str(INSTALLED_APP)),
                                        &NSString::from_str(""),
                                    )
                            {
                                cx.quit();
                            } else {
                                s.open(Sheet::Message("无法定位 Xoop 目录。"));
                            }
                        },
                    )),
            )
    }

    fn confirm_restore(&mut self, scope: RestoreScope, w: &mut Window, cx: &mut Cx) {
        self.close();
        match scope {
            RestoreScope::Keys => {
                self.ui.key_selection.clear();
                self.cfg.bindings = Config::default().bindings;
            }
            RestoreScope::Radial => {
                self.cfg.cycles = Config::default().cycles;
                self.choice = Choice::default();
                self.choice.pointer(Some(0), false, false, &self.cfg);
                self.ui.cycle_step = 0;
            }
            RestoreScope::Capture | RestoreScope::All => {
                let defaults = if scope == RestoreScope::Capture {
                    self.cfg.restored_capture_defaults()
                } else {
                    self.cfg.restored_defaults()
                };
                // Commit first so a read-only settings directory cannot leave
                // the live shortcuts or appearance out of sync with the file.
                if !self.demo
                    && let Err(e) = defaults.save()
                {
                    self.error = Some(format!("{} • {e}", tr("无法恢复默认设置")));
                    return;
                }
                let resize = !self.cfg.inspector && defaults.inspector;
                self.cfg = defaults;
                self.error = None;
                #[cfg(unix)]
                if !self.demo {
                    self.sync_tray_tools();
                }
                if scope == RestoreScope::Capture {
                    self.ui.tools = Default::default();
                    return;
                }
                self.monitor = None;
                self.engine.suspend();
                self.held.clear();
                self.sync_language(cx);
                self.ui = Ui {
                    expanded: self.ui.expanded,
                    ..Ui::default()
                };
                self.choice = Choice::default();
                self.choice.pointer(Some(0), false, false, &self.cfg);
                #[cfg(target_os = "macos")]
                if !self.demo {
                    self.sync_appearance();
                }
                if resize {
                    w.resize(size(px(WIDTH), w.viewport_size().height));
                }
                return;
            }
        }
        self.ui.selected = None;
        self.save(cx);
    }

    fn padding_sheet(&self, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let custom = c.outer_padding.is_some();
        let [top, right, bottom, left] = c.outer_padding.unwrap_or([c.gap; 4]);
        let top = top + c.external_bar;
        // The source preview draws the configured insets and gap at half size.
        // Leave both windows visible even for typed values past the slider.
        let height = self.sheet_preview_height(if custom { 210. } else { 250. });
        let scale = 0.5_f32
            .min((height - 28.) / (top + bottom + c.gap).max(1) as f32)
            .min(372. / (left + right + c.gap).max(1) as f32);
        let gap = px(c.gap as f32 * scale);
        let pane = || {
            div()
                .flex_1()
                .rounded(px(5.))
                .bg(self.tone(0xc9c9cc, 0x38383c).alpha(0.82))
                .border_2()
                .border_color(white().alpha(0.1))
        };
        let screen = div()
            .h(px(height))
            .flex_none()
            .rounded_t(px(12.))
            .border_1()
            .border_color(rgb(0x858585))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .size_full()
                    .border(px(5.))
                    .border_color(black())
                    .rounded_t(px(11.))
                    .bg(self
                        .accent()
                        .alpha(if c.enable_padding { 0.1 } else { 0.05 }))
                    .pt(px(top as f32 * scale))
                    .pr(px(right as f32 * scale))
                    .pb(px(bottom as f32 * scale))
                    .pl(px(left as f32 * scale))
                    .gap(gap)
                    .child(pane())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap(gap)
                            .child(pane())
                            .child(pane()),
                    ),
            );
        let mut mode = div().flex().gap(px(4.)).p(px(4.));
        for (i, (name, image, fallback)) in [
            (tr("简单"), "square", "M4 4H20V20H4Z"),
            (
                tr("自定义"),
                "slider.horizontal.3",
                "M3 5H21M3 12H21M3 19H21M8 3V7M15 10V14M10 17V21",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let active = i == usize::from(custom);
            mode = mode.child(
                self.button(("padding-mode", i), "", cx, move |s, cx| {
                    if s.cfg.enable_padding {
                        s.ui.typing = None;
                        s.ui.query.clear();
                        padding_mode(&mut s.cfg, i == 1);
                        s.save(cx)
                    }
                })
                .h(px(30.))
                .gap(px(6.))
                .rounded(px(2.))
                .when(i == 0, |v| v.rounded_tl(px(8.)))
                .when(i == 1, |v| v.rounded_tr(px(8.)))
                .border_1()
                .border_color(if active { self.accent() } else { self.line() })
                .bg(if active {
                    self.accent().alpha(0.16)
                } else {
                    self.fill()
                })
                .child(symbol(
                    image,
                    fallback,
                    if c.dark { 0xe7e7e8 } else { 0x28282a },
                    14.,
                ))
                .child(name),
            );
        }
        let mut options = vec![mode];
        if custom {
            options.extend([0, 2, 1, 3].map(|i| self.slider(Slider::Side(i), cx)));
        } else {
            options.push(self.slider(Slider::Gap, cx));
        }
        let configuration = stack()
            .relative()
            .gap(px(12.))
            .child(self.rows(options))
            .when(custom, |view| {
                view.child(self.rows([
                    self.slider(Slider::Gap, cx),
                    self.slider(Slider::ExternalBar, cx),
                ]))
            })
            .when(!c.enable_padding, |view| {
                view.opacity(0.5)
                    .child(div().absolute().inset_0().id("padding-disabled").occlude())
            });
        column()
            .gap(px(12.))
            .child(screen)
            .child(self.rows([self.toggle(
                tr("包含边距"),
                c.enable_padding,
                |c| c.enable_padding = !c.enable_padding,
                cx,
            )]))
            .child(configuration)
            .child(
                div().flex().child(
                    self.button("done", tr("关闭"), cx, |s, _| s.close())
                        .border_1()
                        .border_color(self.line())
                        .bg(self.fill())
                        .h(px(33.))
                        .rounded(px(10.)),
                ),
            )
    }

    fn done(&self, label: &'static str, cx: &mut Cx) -> Div {
        div()
            .flex()
            .child(self.primary_button("done", label, cx, |s, _| s.close()))
    }
    fn search(&self, hint: &'static str) -> Div {
        self.row()
            .h(px(34.))
            .rounded(px(10.))
            .border_1()
            .border_color(self.accent())
            .child(if self.ui.query.is_empty() {
                self.caption(hint)
            } else {
                div().truncate().child(format!("{}│", self.ui.query))
            })
    }
    fn app_picker(&self, cx: &mut Cx) -> Div {
        let mut list = div().id("app-list").max_h(px(300.)).overflow_y_scroll();
        let q = self.ui.query.to_lowercase();
        let mut count = 0;
        for (i, id) in self.ui.apps.iter().enumerate() {
            if self.cfg.excluded(id) || !id.to_lowercase().contains(&q) {
                continue;
            }
            count += 1;
            let bundle = id.clone();
            list = list.child(
                div().flex().child(
                    self.button(("app", i), id.clone(), cx, move |s, cx| {
                        s.exclude_app(bundle.clone(), cx)
                    })
                    .justify_start()
                    .pl(px(12.))
                    .truncate(),
                ),
            )
        }
        if count == 0 {
            list = list.child(self.empty(tr("没有匹配的应用"), tr("也可输入应用标识后点按“添加”")))
        }
        let mut body = column()
            .child(self.search(tr("搜索应用或输入应用标识…")))
            .child(self.group().child(list));
        let add = !q.trim().is_empty() && !self.cfg.excluded(&q);
        if add || cfg!(any(target_os = "macos", target_os = "windows")) {
            let mut buttons = div().flex().gap(px(8.));
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                buttons = buttons.child(self.button(
                    "browse-apps",
                    tr("浏览应用…"),
                    cx,
                    |s, cx| s.pick_apps(cx),
                ));
            }
            if add {
                buttons = buttons.child(self.primary_button(
                    "add-identifier",
                    tr("添加"),
                    cx,
                    |s, cx| s.exclude_app(s.ui.query.clone(), cx),
                ))
            }
            body = body.child(buttons)
        }
        body
    }

    pub(super) fn action_icon(&self, a: Action, guide: bool) -> Div {
        let line = if guide { rgb(0xffffff) } else { self.muted() };
        if let Some(r) = a.fraction() {
            let fill = if guide { line } else { self.accent() };
            div()
                .relative()
                .w(px(23.))
                .h(px(16.))
                .rounded(px(3.))
                .border_1()
                .border_color(line)
                .child(
                    div()
                        .absolute()
                        .left(px(21. * r.x))
                        .top(px(14. * r.y))
                        .w(px(21. * r.w))
                        .h(px(14. * r.h))
                        .bg(fill.alpha(0.65))
                        .rounded(px(2.)),
                )
        } else {
            use Action::*;
            let symbol = match a {
                Cycle => "↻",
                Center | MacCenter => "◎",
                Larger | ScaleUp => "＋",
                Smaller | ScaleDown | Minimize => "−",
                NoAction => "∅",
                Custom => "▦",
                Hide => "◌",
                Undo | Initial => "↶",
                Stash => "⇥",
                Unstash => "⇤",
                MoveLeft | FocusLeft | LeftScreen | Prev | PreviousSpace => "←",
                MoveRight | FocusRight | RightScreen | Next | NextSpace => "→",
                MoveUp | FocusUp | TopScreen => "↑",
                MoveDown | FocusDown | BottomScreen => "↓",
                Tall | GrowVertical | ShrinkVertical => "↕",
                Wide | GrowHorizontal | ShrinkHorizontal => "↔",
                _ => "▣",
            };
            center().w(px(23.)).child(symbol).text_color(line)
        }
    }

    pub(super) fn picker_rows(target: Target, query: &str) -> Vec<(&'static str, Action)> {
        use Action::*;
        const GROUPS: &[(&str, &[Action])] = &[
            (
                "通用",
                &[
                    Fullscreen,
                    Maximize,
                    Almost,
                    Tall,
                    Wide,
                    FillAvailableSpace,
                    Center,
                    MacCenter,
                    Minimize,
                    MinimizeOthers,
                    Hide,
                ],
            ),
            ("二等分", &[Top, MiddleY, Bottom, Left, MiddleX, Right]),
            ("角落", &[NW, NE, SW, SE]),
            (
                "水平三等分",
                &[RightThird, RightTwo, CenterThirdX, LeftTwo, LeftThird],
            ),
            (
                "垂直三等分",
                &[TopThird, TopTwo, CenterThirdY, BottomTwo, BottomThird],
            ),
            (
                "水平四等分",
                &[First, Second, Third, Fourth, LeftThree, RightThree],
            ),
            (
                "屏幕切换",
                &[Next, Prev, LeftScreen, RightScreen, TopScreen, BottomScreen],
            ),
            ("调整大小", &[Larger, Smaller, ScaleUp, ScaleDown]),
            (
                "缩小",
                &[
                    ShrinkTop,
                    ShrinkBottom,
                    ShrinkRight,
                    ShrinkLeft,
                    ShrinkHorizontal,
                    ShrinkVertical,
                ],
            ),
            (
                "扩大",
                &[
                    GrowTop,
                    GrowBottom,
                    GrowRight,
                    GrowLeft,
                    GrowHorizontal,
                    GrowVertical,
                ],
            ),
            ("移动", &[MoveUp, MoveDown, MoveRight, MoveLeft]),
            (
                "聚焦",
                &[FocusUp, FocusDown, FocusRight, FocusLeft, FocusNextInStack],
            ),
            ("收纳", &[Stash, Unstash]),
            ("返回", &[Initial, Undo]),
        ];
        let query = query.to_lowercase();
        let mut rows = Vec::new();
        if query.is_empty() {
            for &(heading, items) in GROUPS {
                for (i, &item) in items.iter().enumerate() {
                    rows.push((if i == 0 { tr(heading) } else { "" }, item));
                }
            }
        } else {
            let mut matches = Vec::new();
            for action in GROUPS.iter().flat_map(|(_, items)| items.iter().copied()) {
                let name = Self::key_action_label(action).to_lowercase();
                let mut letters = name.chars();
                let rank = if name.starts_with(&query) {
                    0
                } else if name.contains(&query) {
                    1
                } else if query.chars().all(|c| letters.any(|ch| ch == c)) {
                    2
                } else {
                    continue;
                };
                matches.push((rank, action));
            }
            matches.sort_by_key(|(rank, _)| *rank);
            rows.extend(matches.into_iter().map(|(_, action)| ("", action)));
        }
        rows.push((if query.is_empty() { tr("更多") } else { "" }, Custom));
        if !matches!(target, Target::Cycle(_)) {
            rows.push(("", Cycle));
        }
        rows
    }

    pub(super) fn action_title(
        &self,
        target: Target,
        action: Action,
        label: String,
        cycle: bool,
        cx: &mut Cx,
    ) -> Div {
        use std::{cell::Cell, rc::Rc};
        let (id, index) = match target {
            Target::Cycle(i) => ("cycle-action", i),
            Target::Binding(i) => ("choose-action", i),
            _ => unreachable!(),
        };
        // A tooltip belonging to a covered row must not appear above its sheet.
        let interactive = self.ui.picker.is_none()
            && matches!(
                (target, self.ui.sheet),
                (Target::Binding(_), None) | (Target::Cycle(_), Some(Sheet::Cycle))
            );
        let hover = self.selection();
        let border = self.line();
        let help = match action {
            Action::MacCenter if !cycle => tr("macOS 屏幕中心会将窗口放在略高于屏幕中心的位置。"),
            Action::Stash if !cycle => {
                tr("每个收纳操作只能跟踪一个窗口。\n如需收纳多个窗口，请添加更多收纳操作。")
            }
            _ => tr("自定义此快捷键触发的操作。"),
        };
        let origin = Rc::new(Cell::new(None));
        let capture = origin.clone();
        let centers = self.ui.key_centers.clone();
        let scroll = self.ui.key_scroll.clone();
        let button = center()
            .on_children_prepainted(move |children, _, _| {
                capture.set(children.first().map(|b| b.left_center()));
                if let Target::Binding(i) = target
                    && let Some(anchor) = capture.get()
                {
                    let mut centers = centers.borrow_mut();
                    if centers.len() <= i {
                        centers.resize(i + 1, px(0.));
                    }
                    centers[i] = anchor.y - scroll.offset().y;
                }
            })
            .id((id, index))
            .h(px(26.))
            .gap(px(8.))
            .px(px(3.))
            .ml(px(-4.))
            .rounded(px(7.))
            .border_1()
            .border_color(transparent_black())
            .when(interactive, |d| {
                d.hover(move |d| d.bg(hover).border_color(border))
                    .tooltip(help)
            })
            .child(self.target_icon(target, action))
            .child(div().truncate().child(label))
            .on_click(cx.listener(move |s, _, _window, cx| {
                cx.stop_propagation();
                if s.ui.picker.as_ref().is_some_and(|p| p.target == target) {
                    s.close_picker();
                    cx.notify();
                    return;
                }
                s.finish_cycle_name(cx);
                s.open_picker(target, origin.get());
                #[cfg(target_os = "macos")]
                if let Some(anchor) = origin.get() {
                    s.detach_picker(anchor, _window, cx);
                }
                cx.notify();
            }));
        let mut title = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(2.))
            .child(button);
        let editable = matches!(target, Target::Binding(_)) || self.page == Keys;
        if cycle || (editable && matches!(action, Action::Custom | Action::Stash)) {
            let ink = if self.cfg.dark { 0xb9babc } else { 0x6e6e72 };
            let help = if cycle {
                tr("自定义此循环中的操作。")
            } else {
                tr("自定义此操作的窗口大小和位置。")
            };
            let (icon, path) = if cycle {
                (
                    "repeat",
                    "M3 11Q3 6 8 6H19L15 2M19 6L15 10M21 13Q21 18 16 18H5L9 22M5 18L9 14",
                )
            } else {
                (
                    "slider.horizontal.3",
                    "M3 5H21M3 12H21M3 19H21M8 3V7M15 10V14M10 17V21",
                )
            };
            title = title.child(
                center()
                    .id((
                        if cycle {
                            "key-cycle"
                        } else if matches!(target, Target::Cycle(_)) {
                            "step-edit"
                        } else {
                            "key-edit"
                        },
                        index,
                    ))
                    .size(px(22.))
                    .rounded(px(6.))
                    .when(interactive, |d| d.hover(move |d| d.bg(hover)).tooltip(help))
                    .child(symbol(icon, path, ink, 17.))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        cx.stop_propagation();
                        s.finish_cycle_name(cx);
                        if matches!(target, Target::Binding(_)) {
                            s.ui.selected = Some(index);
                        }
                        if cycle {
                            s.open(Sheet::Cycle);
                        } else {
                            s.open_custom(target, action, cx);
                        }
                        cx.notify();
                    })),
            )
        }
        title
    }

    pub(super) fn open_picker(&mut self, target: Target, anchor: Option<Point<Pixels>>) {
        self.recording = None;
        self.held.clear();
        self.ui.typing = None;
        self.ui.editing_cycle_name = false;
        self.begin_field(String::new());
        self.ui.picker = Some(Picker {
            target,
            anchor,
            window_token: None,
            cursor: None,
            scroll: ScrollHandle::new(),
        });
    }

    pub(super) fn close_picker(&mut self) {
        self.ui.picker = None;
        self.begin_field(String::new());
    }

    pub(super) fn picked_action(&self, target: Target) -> Option<Action> {
        match target {
            Target::Binding(i) => self.cfg.bindings.get(i).map(|b| {
                if b.cycle.is_some() {
                    Action::Cycle
                } else {
                    b.action
                }
            }),
            Target::Cycle(i) => self.editing_cycle().get(i).copied(),
            Target::Gesture(_) => Some(self.ui.draft.action),
            Target::Ring(i) => self
                .cfg
                .cycles
                .get(i)
                .and_then(|actions| actions.first().copied()),
        }
    }

    pub(super) fn picker_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Cx) -> bool {
        if self.ui.picker.is_none() {
            return false;
        }
        if self.field_key(event, w, cx) {
            return true;
        }
        let picker = self.ui.picker.as_mut().unwrap();
        let target = picker.target;
        let key = event.keystroke.key.as_str();
        let rows = Self::picker_rows(target, &self.ui.field.text);
        match key {
            "escape" => self.close_picker(),
            "up" | "down" => {
                let idx = match (key == "down", picker.cursor) {
                    (true, Some(i)) => (i + 1).min(rows.len() - 1),
                    (false, Some(i)) => i.saturating_sub(1),
                    (true, None) => 0,
                    (false, None) => rows.len() - 1,
                };
                picker.cursor = Some(idx);
                let offset = usize::from(
                    matches!(target, Target::Ring(i) if default_cycle(i, self.cfg.slot_count()).is_some())
                        && self.ui.field.text.is_empty(),
                );
                if let Some(bounds) = picker.scroll.bounds_for_item(idx + offset) {
                    let center = picker.scroll.bounds().center().y;
                    let delta = center - (bounds.bottom() - px(17.));
                    let y = delta.clamp(-picker.scroll.max_offset().y, px(0.));
                    picker.scroll.set_offset(point(px(0.), y));
                } else {
                    picker.scroll.scroll_to_item(idx + offset);
                }
            }
            "enter" => {
                if let Some(i) = picker.cursor
                    && let Some(&(_, action)) = rows.get(i)
                {
                    self.assign(target, action, cx);
                }
            }
            _ => {}
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    pub(super) fn picker_panel(&self, picker: &Picker, viewport: Size<Pixels>, cx: &mut Cx) -> Div {
        let q = &self.ui.field.text;
        let target = picker.target;
        let location = panel_origin(picker.anchor, viewport);
        let current = self.picked_action(target);
        let mut list = div()
            .id("action-list")
            .h(px(259.))
            .overflow_y_scroll()
            .track_scroll(&picker.scroll)
            .p(px(6.));
        if let Target::Ring(i) = target
            && let Some(default) = default_cycle(i, self.cfg.slot_count())
            && q.is_empty()
        {
            list = list.child(
                div().flex().child(
                    self.button("default", tr("恢复默认循环"), cx, move |s, cx| {
                        s.cfg.cycles[i] = default.to_vec();
                        s.focus_sector(i);
                        s.close();
                        s.save(cx)
                    })
                    .text_color(self.accent()),
                ),
            );
        }
        for (i, (heading, action)) in Self::picker_rows(target, q).into_iter().enumerate() {
            let hover = self.tone(0x111111, 0xffffff).alpha(0.10);
            let edge = self.line();
            let title = stack().when(!heading.is_empty(), |d| {
                d.child(
                    div()
                        .pl(px(6.))
                        .pt(px(6.))
                        .h(px(26.))
                        .text_color(self.muted())
                        .child(heading),
                )
            });
            let row = self
                .row()
                .id(("picker-row", i))
                .cursor_pointer()
                .h(px(30.))
                .mb(px(4.))
                .px(px(5.))
                .justify_start()
                .gap(px(8.))
                .rounded(px(12.))
                .border_1()
                .border_color(transparent_black())
                .hover(move |d| d.bg(hover).border_color(edge))
                .when(picker.cursor == Some(i) || current == Some(action), |d| {
                    d.bg(hover).border_color(edge)
                })
                .child(self.binding_icon(action))
                .child(Self::key_action_label(action))
                .on_click(cx.listener(move |s, _, _, cx| s.assign(target, action, cx)));
            list = list.child(title.child(row));
        }
        let panel = stack()
            .id("action-popover")
            .absolute()
            .left(location.x)
            .top(location.y)
            .w(px(PICKER_SIDE))
            .h(px(PICKER_SIDE))
            .rounded(px(16.))
            .bg(self.tone(0xece9e4, 0x6d6861))
            .shadow_lg()
            .overflow_hidden()
            .occlude()
            .child(
                self.row()
                    .h(px(40.))
                    .child(self.field_view(tr("搜索…"), cx)),
            )
            .child(self.separator())
            .child(list)
            .on_click(|_, _, cx| cx.stop_propagation());
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("close-picker")
                    .size_full()
                    .occlude()
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.close_picker();
                        cx.notify();
                    })),
            )
            .child(panel)
    }

    fn gesture_editor(&self, index: Option<usize>, cx: &mut Cx) -> Div {
        use GestureKind::*;
        let g = self.ui.draft;
        let picked = self.ui.gesture_picked;
        let category = match g.kind {
            _ if !picked => usize::MAX,
            Radial => 0,
            Pinch | Spread => 2,
            _ => 1,
        };
        let mut picker = self.group().child(self.segments(
            "kind",
            &[tr("滑动或缩放"), tr("滑动"), tr("缩放")],
            category,
            cx,
            |s, i| {
                s.ui.gesture_picked = true;
                gesture_category(&mut s.ui.draft, i);
            },
        ));
        if category == 1 {
            let at = [Up, Down, Left, Right]
                .iter()
                .position(|k| *k == g.kind)
                .unwrap_or(0);
            picker = picker.child(self.separator()).child(self.segments(
                "direction",
                &[tr("↑ 向上"), tr("↓ 向下"), tr("← 向左"), tr("→ 向右")],
                at,
                cx,
                |s, i| s.ui.draft.kind = GestureKind::ALL[i + 1],
            ));
        } else if category == 2 {
            picker = picker.child(self.separator()).child(self.segments(
                "magnify",
                &[tr("捏合"), tr("张开")],
                usize::from(g.kind == Spread),
                cx,
                |s, i| s.ui.draft.kind = GestureKind::ALL[i + 5],
            ));
        }
        let mut fingers = self
            .group()
            .child(self.segments(
                "fingers",
                &[tr("2 指"), tr("3 指"), tr("4 指"), tr("5 指")],
                (g.fingers - 2) as usize,
                cx,
                |s, i| {
                    s.ui.draft.fingers = i as u8 + 2;
                    if i == 0 {
                        s.ui.draft.anywhere = false
                    }
                },
            ))
            .child(self.separator());
        fingers = if g.fingers == 2 {
            fingers.child(self.unavailable(tr("触发区域"), tr("仅标题栏")))
        } else {
            fingers.child(self.segments(
                "zone",
                &[tr("标题栏"), tr("任意位置")],
                usize::from(g.anywhere),
                cx,
                |s, i| s.ui.draft.anywhere = i == 1,
            ))
        };
        let mut view = column()
            .child(picker)
            .child(self.section(tr("手指数"), fingers));
        let conflict = picked && self.cfg.gesture_conflict(index, g);
        let disabled = !picked || conflict;
        let choose_action =
            picked && g.kind != Radial && (index.is_none() || g.action == Action::NoAction);
        if conflict {
            view = view.child(
                self.caption(tr("此手势与其他手势冲突，请更改手指数或方向。"))
                    .text_color(rgb(0xcf4a38)),
            )
        }
        view.child(
            div().flex().child(
                self.primary_button(
                    "commit-gesture",
                    if choose_action {
                        tr("选择操作…")
                    } else {
                        tr("完成")
                    },
                    cx,
                    move |s, cx| {
                        if !disabled && s.commit_gesture(index, None) {
                            s.save(cx)
                        }
                    },
                )
                .opacity(if disabled { 0.35 } else { 1. }),
            ),
        )
    }
    pub(super) fn custom_rect(&self, a: Rect) -> Rect {
        let [x, y, w, h] = self.cfg.custom_frame.map(|n| n as f32 / 100.);
        Rect::new(a.x + x * a.w, a.y + y * a.h, w * a.w, h * a.h).bounded(a)
    }
    fn cycle_editor(&self, cx: &mut Cx) -> Div {
        let actions = self.editing_cycle();
        let selected = &self.ui.cycle_selection;
        let removable =
            !selected.is_empty() && (self.page == Keys || selected.len() < actions.len());
        let add = self
            .button("add-cycle", tr("添加"), cx, |s, cx| {
                s.finish_cycle_name(cx);
                s.update_cycle(|rows, settings| {
                    rows.insert(0, Action::NoAction);
                    settings.insert(0, None);
                });
                s.ui.cycle_selection = s.ui.cycle_selection.iter().map(|i| i + 1).collect();
                s.ui.cycle_anchor = s.ui.cycle_anchor.map(|i| i + 1);
                s.ui.cycle_scroll.set_offset(Point::default());
                s.save(cx)
            })
            .rounded(px(2.))
            .rounded_tl(px(8.))
            .border_1()
            .border_color(self.line())
            .bg(self.fill());
        let remove = self
            .button("remove-cycle", tr("移除"), cx, |s, cx| {
                s.remove_cycle_steps(cx)
            })
            .rounded(px(2.))
            .rounded_tr(px(8.))
            .border_1()
            .border_color(self.line())
            .bg(rgb(0xff453a).alpha(0.16))
            .opacity(if removable { 1. } else { 0.5 });
        let mut list = div()
            .id("custom-cycle")
            .track_scroll(&self.ui.cycle_scroll)
            .max_h(px((self.ui.view_height - 190.).max(100.)))
            .overflow_y_scroll();
        if actions.is_empty() {
            list = list.child(self.empty(tr("没有内容可供循环"), tr("点按“添加”以添加循环内容")));
        }
        let parent = self
            .ui
            .selected
            .filter(|_| self.page == Keys)
            .and_then(|i| self.cfg.bindings.get(i));
        for (i, &action) in actions.iter().enumerate() {
            let hover = self.selection();
            let name = parent
                .and_then(|b| b.settings_at(i))
                .and_then(|s| s.name.as_deref())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| Self::key_action_label(action));
            let title = self.action_title(Target::Cycle(i), action, name.to_owned(), false, cx);
            let row = self
                .row()
                .id(("cycle-row", i))
                .h(px(50.))
                .border_t_1()
                .border_color(self.line())
                .pl(px(10.))
                .pr(px(11.))
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .when(selected.contains(&i), |d| d.bg(self.accent().alpha(0.15)))
                .child(title)
                .child(
                    center()
                        .size(px(27.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(self.line())
                        .bg(self.fill())
                        .child(i.to_string()),
                )
                .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                    s.finish_cycle_name(cx);
                    s.ui.cycle_anchor = pages::select_rows(
                        &mut s.ui.cycle_selection,
                        s.ui.cycle_anchor,
                        i,
                        e.modifiers(),
                    );
                    cx.notify();
                }));
            list = list.child(self.sortable_binding(row, i, true, cx));
        }
        let mut body = column().gap(px(12.));
        if let Some(binding) = parent {
            let name = if binding.action == Action::Cycle {
                binding.name.clone().unwrap_or_default()
            } else {
                Self::binding_label(binding).to_owned()
            };
            let field = self
                .row()
                .id("cycle-name")
                .cursor_text()
                .when(self.ui.editing_cycle_name, |d| {
                    d.child(self.field_view(tr("循环快捷键"), cx))
                })
                .when(!self.ui.editing_cycle_name, |d| {
                    if name.is_empty() {
                        d.child(div().text_color(self.muted()).child(tr("循环快捷键")))
                    } else {
                        d.child(div().truncate().child(name.clone()))
                    }
                })
                .on_click(cx.listener(move |s, _, _, cx| {
                    if !s.ui.editing_cycle_name {
                        s.ui.editing_cycle_name = true;
                        s.begin_field(name.clone());
                        cx.notify();
                    }
                }));
            body = body.child(self.group().child(field));
        }
        body.child(
            self.group()
                .child(
                    div()
                        .flex()
                        .gap(px(2.))
                        .p(px(4.))
                        .h(px(39.))
                        .child(add)
                        .child(remove),
                )
                .child(list),
        )
        .child(
            div().flex().child(
                self.button("done", tr("关闭"), cx, |s, cx| {
                    s.finish_cycle_name(cx);
                    s.close();
                })
                .border_1()
                .border_color(self.line())
                .bg(self.fill())
                .h(px(30.))
                .rounded(px(8.)),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Action, CYCLES, Config, GestureBinding, GestureKind, Slider, default_cycle,
        gesture_category, padding_mode,
    };

    #[test]
    fn compact_window_keeps_modal_buttons_and_color_controls_usable() {
        use super::{App, HEADER_HEIGHT, Page, RAIL, Settings, Sheet, Surface};
        use crate::app::visual_tests::{TestView, click};
        use async_executor::LocalExecutor;
        use cpui::{Context, Offscreen, Theme};
        use std::rc::Rc;

        let config = Config {
            inspector: false,
            system_accent: false,
            wallpaper_accent: false,
            custom_colors: [Some(0xffffff), Some(0x0000ff)],
            gradient: true,
            outer_padding: Some([16; 4]),
            enable_padding: true,
            ..Config::default()
        };
        let owner = Settings::test_window(config);
        let executor = Rc::new(LocalExecutor::new());
        let mut client = TestView {
            owner: owner.clone(),
            cx: App::new(&owner, &executor),
            view: Surface::default(),
        };
        let mut ctx = Context::new(Theme::dark());
        let mut output = Offscreen::new(RAIL, 546., 1.).unwrap();
        owner.borrow_mut().page = Page::Extra;
        owner.borrow_mut().open(Sheet::Frame);
        ctx.frame(&mut output, &mut client);
        let image = output.snapshot();
        let row = |y: usize| y * image.width as usize;
        // The white accent button needs both a fill and a visible caption.
        assert_eq!(image.pixels[row(501) + 171] & 0xffffff, 0xffffff);
        assert!((492..510).any(|y| {
            image.pixels[row(y) + 286..row(y) + 346]
                .iter()
                .any(|c| c & 255 < 128)
        }));
        click(&mut ctx, &mut output, &mut client, 316., 501.);
        assert!(owner.borrow().ui.sheet.is_none());
        owner.borrow_mut().open(Sheet::Padding);
        ctx.frame(&mut output, &mut client);
        click(&mut ctx, &mut output, &mut client, 316., 507.);
        assert!(owner.borrow().ui.sheet.is_none());

        owner.borrow_mut().page = Page::Accent;
        ctx.frame(&mut output, &mut client);
        click(
            &mut ctx,
            &mut output,
            &mut client,
            599.,
            HEADER_HEIGHT + 247.,
        );
        assert!(owner.borrow().ui.color.is_some());
        // The second well opens above its anchor when there is space.
        // Locate the hue strip by its colors, independent of titlebar height.
        let image = output.snapshot();
        let pixel = |x: usize, y: usize| image.pixels[y * image.width as usize + x];
        let hue = (0..546)
            .find(|&y| {
                pixel(360, y) >> 16 & 255 > 230
                    && pixel(360, y) & 255 < 25
                    && pixel(495, y) & 255 > 230
                    && pixel(495, y) >> 16 & 255 < 25
            })
            .expect("visible hue strip") as f32;
        assert!(hue + 104. < 546.);
        let swatch = pixel(375, hue as usize + 8) & 0x00ffffff;
        click(&mut ctx, &mut output, &mut client, 375.5, hue + 8.);
        assert_eq!(owner.borrow().cfg.custom_colors[1], Some(swatch));
        let image = output.snapshot();
        let swatch = image.pixels[((hue as usize) - 65) * image.width as usize + 475] & 0x00ffffff;
        click(&mut ctx, &mut output, &mut client, 475.5, hue - 64.5);
        assert_eq!(owner.borrow().cfg.custom_colors[1], Some(swatch));
        click(&mut ctx, &mut output, &mut client, 407., hue + 104.);
        assert!(owner.borrow().ui.color.is_none());
        assert_eq!(owner.borrow().cfg.custom_colors[1], Some(0x0000ff));
    }

    #[test]
    fn picker_tracks_the_row_and_flips_above_the_bottom_edge() {
        use super::{panel_origin, point, px, size};
        let viewport = size(px(1152.), px(652.));
        assert_eq!(
            panel_origin(Some(point(px(264.), px(164.))), viewport),
            point(px(248.), px(180.))
        );
        assert_eq!(
            panel_origin(Some(point(px(264.), px(614.))), viewport),
            point(px(248.), px(298.))
        );
        assert_eq!(
            panel_origin(Some(point(px(1100.), px(290.))), viewport),
            point(px(852.), px(306.))
        );
    }

    #[test]
    fn native_picker_order_search_and_cycle_choices() {
        use super::{Settings, Target};
        let binding = Target::Binding(0);
        let rows = Settings::picker_rows(binding, "");
        assert_eq!(rows.first(), Some(&("通用", Action::Fullscreen)));
        assert_eq!(rows.iter().filter(|(h, _)| !h.is_empty()).count(), 15);
        assert_eq!(rows.last(), Some(&("", Action::Cycle)));
        let matched = Settings::picker_rows(binding, "左上");
        assert_eq!(matched.first(), Some(&("", Action::NW)));
        let fuzzy = Settings::picker_rows(binding, "顶三二");
        assert_eq!(fuzzy.first(), Some(&("", Action::TopTwo)));
        assert!(
            !Settings::picker_rows(Target::Cycle(0), "")
                .iter()
                .any(|(_, a)| *a == Action::Cycle)
        );
    }

    #[test]
    fn gesture_defaults_and_switching_out_of_radial_clear_stale_actions() {
        let mut draft = GestureBinding {
            action: Action::Maximize,
            ..Default::default()
        };
        gesture_category(&mut draft, 2);
        assert_eq!(draft.kind, GestureKind::Pinch);
        assert_eq!(draft.action, Action::NoAction);
        draft.action = Action::Smaller;
        gesture_category(&mut draft, 1);
        assert_eq!(draft.kind, GestureKind::Right);
        assert_eq!(draft.action, Action::Smaller);
        draft.kind = GestureKind::Up;
        gesture_category(&mut draft, 1);
        assert_eq!(draft.kind, GestureKind::Up);
        gesture_category(&mut draft, 0);
        assert_eq!(draft.kind, GestureKind::Radial);
        assert_eq!(draft.action, Action::NoAction);
    }

    #[test]
    fn restore_only_for_corresponding_default_directions() {
        for n in 1..=32 {
            assert_eq!(default_cycle(n, n + 1), Some(CYCLES[8]));
            for i in 0..n {
                let expected = (0..8).find(|j| i * 8 == j * n).map(|j| CYCLES[j]);
                assert_eq!(default_cycle(i, n + 1), expected);
            }
        }
    }

    #[test]
    fn padding_modes_and_manual_entry_match_the_preview() {
        let mut cfg = Config {
            gap: 12,
            enable_padding: true,
            ..Config::default()
        };
        padding_mode(&mut cfg, true);
        assert_eq!(cfg.outer_padding, Some([12; 4]));
        padding_mode(&mut cfg, false);
        assert_eq!(cfg.gap, 12);
        assert!(cfg.outer_padding.is_none());
        padding_mode(&mut cfg, true);
        for (i, n) in [5, 15, 25, 35].into_iter().enumerate() {
            Slider::Side(i).set(&mut cfg, n);
        }
        Slider::Gap.set(&mut cfg, 50);
        assert_eq!(cfg.outer_padding, Some([5, 15, 25, 35]));
        assert_eq!(cfg.gap, 50);
        Slider::Side(3).set(&mut cfg, 512);
        Slider::Gap.set(&mut cfg, 150);
        assert_eq!(cfg.outer_padding, Some([5, 15, 25, 256]));
        assert_eq!(cfg.gap, 150);
        cfg.validate().unwrap();
        padding_mode(&mut cfg, false);
        assert_eq!(cfg.gap, 0);
        assert!(cfg.outer_padding.is_none());
    }
}
