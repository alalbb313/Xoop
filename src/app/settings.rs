use super::*;
use crate::{
    config::{Binding, COLORS, GestureBinding, GestureKind, TRIGGERS, key_label},
    layout::CYCLES,
};

mod actions;
mod controls;
mod custom;
mod desktop;
mod field;
mod language;
#[cfg(target_os = "macos")]
mod popup;
mod recorder;
mod symbols;
pub(crate) use symbols::{Symbol, symbol};
mod pages;
mod sheets;
mod theming;
mod updates;
use crate::overlay::motion;
pub(super) use controls::Slider;
pub(super) use theming::UNLOCKS;

// Luminare places a one-point separator after each of the first two columns.
const NAV: f32 = 240. + 1.;
const PANE: f32 = 390. + 1.;
pub(super) const RAIL: f32 = NAV + PANE;
pub(super) const WIDTH: f32 = RAIL + 520.;
#[cfg(target_os = "macos")]
pub(super) fn inspector_toggle_x() -> f32 {
    if crate::i18n::is_rtl() {
        NAV + 12.
    } else {
        RAIL - 1. - 12. - 26.
    }
}
// Windows draws its caption outside the client area. Align the first
// sidebar heading with the pane title instead of reserving traffic lights.
const NAV_TOP: f32 = if cfg!(target_os = "windows") {
    12.
} else {
    49.
};
pub(super) const HEADER_HEIGHT: f32 = if cfg!(target_os = "windows") {
    42.
} else {
    51.
};
type Cx = App;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Icon,
    Accent,
    Radial,
    Preview,
    Behavior,
    Keys,
    Gestures,
    Advanced,
    Exclusions,
    About,
    Extra,
    DesktopTools,
}
use Page::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Ring(usize),
    Binding(usize),
    Gesture(Option<usize>),
    Cycle(usize),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum RestoreScope {
    Keys,
    Radial,
    Capture,
    All,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sheet {
    Action(Target),
    Gesture(Option<usize>),
    Apps,
    Trigger,
    Locked(usize),
    Padding,
    Frame,
    Custom,
    Cycle,
    Restore(RestoreScope),
    #[cfg(target_os = "macos")]
    Uninstall,
    Update,
    Message(&'static str),
}

// Only offer the Finder handoff for the installed copy. In particular a
// developer build or a second copy must never select another installation.
#[cfg(target_os = "macos")]
const INSTALLED_APP: &str = "/Applications/Xoop.app";

#[cfg(target_os = "macos")]
fn running_installed_app() -> bool {
    std::env::current_exe().is_ok_and(|exe| crate::config::system_location(&exe))
}

#[derive(Default)]
pub(super) struct Ui {
    recorder: recorder::Recorder,
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    pub(super) window_icon: Option<usize>,
    tools: desktop::ToolUi,
    key_screen: Rect,
    selected: Option<usize>,
    sheet: Option<Sheet>,
    language_menu: Option<usize>,
    language_scroll: ScrollHandle,
    updater: updates::Updater,
    draft: GestureBinding,
    gesture_picked: bool,
    query: String,
    apps: Vec<String>,
    hovering: bool,
    typing: Option<Slider>,
    motion: Option<motion::Motion>,
    ring_motion: Option<motion::RingMotion>,
    cycle_step: usize,
    view_height: f32,
    picker: Option<sheets::Picker>,
    field: field::TextField,
    action_editor: Option<custom::Editor>,
    cycle_selection: std::collections::BTreeSet<usize>,
    cycle_anchor: Option<usize>,
    cycle_scroll: ScrollHandle,
    key_selection: std::collections::BTreeSet<usize>,
    key_scroll: ScrollHandle,
    key_centers: std::rc::Rc<std::cell::RefCell<Vec<Pixels>>>,
    editing_cycle_name: bool,
    radial_scroll: ScrollHandle,
    #[cfg(target_os = "macos")]
    excluded_info: std::cell::RefCell<std::collections::HashMap<String, pages::AppInfo>>,
    excluded_selection: std::collections::BTreeSet<usize>,
    color: Option<theming::ColorEdit>,
    wallpaper_synced: bool,
    expanded: bool,
}

impl Ui {
    pub(super) fn editing(&self) -> bool {
        if self.tools.recording() || self.tools.menu_open() || self.tools.editing_ping() {
            return true;
        }
        self.typing.is_some()
            || self.language_menu.is_some()
            || self.picker.is_some()
            || self.sheet.is_some()
            || self.color.is_some()
    }
}

impl Page {
    fn details(self) -> (&'static str, u32, &'static str) {
        let (label, color, path) = match self {
            Icon => (
                "图标",
                0x456da0,
                "M11 5q0 8-8 9 8 1 8 9 1-8 8-9-7-1-8-9ZM19 1v7m-3.5-3.5h7M4 3v5M1.5 5.5h5",
            ),
            Accent => (
                "强调色",
                0xc1625d,
                "M7 14 17 3Q19 1 21 3T20 7L10 17ZM7 14Q4 14 4 18L2 21Q10 22 10 17M13 8l3 3",
            ),
            Radial => (
                "环形菜单",
                0xc39652,
                "M12 2.5a9.5 9.5 0 1 0 .1 0M12 7a5 5 0 1 0 .1 0 M12 2.5V7 M15.5 8.5l3-3",
            ),
            Preview => (
                "预览",
                0x5196c8,
                "M4 4h16q2 0 2 2v12q0 2-2 2H4q-2 0-2-2V6q0-2 2-2Z M6 8h12v8H6z M8 10h8v4H8z",
            ),
            Behavior => (
                "行为",
                0x73a449,
                "M8 5L10 2h4l2 3 4 1 2 4-2 2 2 3-2 4-4 0-2 3h-4l-2-3-4-1-2-4 2-2-2-3 2-4Z M12 8a4 4 0 1 0 .1 0",
            ),
            Keys => (
                "快捷键",
                0x735641,
                "M4 5h16q2 0 2 2v10q0 2-2 2H4q-2 0-2-2V7q0-2 2-2ZM6 9h.1m3.9 0h.1m3.9 0h.1m3.9 0h.1M6 12h.1m3.9 0h.1m3.9 0h.1m3.9 0h.1M8 15h8",
            ),
            Gestures => (
                "手势",
                0x6f75e8,
                "M5 10V6q1-3 3 0v5-8q1-3 3 0v7-6q1-3 3 0v7-5q1-3 3 0v9l2-3q3-2 3 1l-5 8H8L2 11Q2 8 5 10Z",
            ),
            Advanced => (
                "高级",
                0x8582a7,
                "M21 5a6 6 0 0 1-7.5 7.5L6 20a2 2 0 0 1-3-3l7.5-7.5A6 6 0 0 1 18 2l-4 4 3 3Z",
            ),
            Exclusions => (
                "排除的应用",
                0x91504d,
                "M8 2h8l6 6v8l-6 6H8l-6-6V8ZM8 8l8 8m0-8-8 8",
            ),
            DesktopTools => (
                "桌面工具",
                0x228781,
                "M4 3h16q2 0 2 2v10q0 2-2 2H4q-2 0-2-2V5q0-2 2-2ZM2 13h20M12 17v4M7 21h10",
            ),
            Extra => (
                "移植版设置",
                0x527da7,
                "M2 5h20M2 12h20M2 19h20M8 3v4m9 3v4M7 17v4",
            ),
            About => (
                "关于",
                0x818181,
                "M12 2.5a9.5 9.5 0 1 0 .1 0M10 11h2v6m-2 0h4m-2-10v.5",
            ),
        };
        (crate::i18n::tr(label), color, path)
    }
    fn icon(self) -> Div {
        let (_, color, path) = self.details();
        let name = match self {
            Icon => "sparkles",
            Accent => "paintbrush.pointed.fill",
            Radial => "",
            Preview => "inset.filled.center.rectangle",
            Behavior => "gearshape.fill",
            Keys => "keyboard.fill",
            Gestures => "hand.raised.fill",
            Advanced => "wrench.adjustable.fill",
            Exclusions => "xmark.octagon.fill",
            DesktopTools => "",
            About => "info.circle.fill",
            Extra => "slider.horizontal.3",
        };
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(22.))
            .rounded(px(6.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgb(color).blend(rgb(0xffffff).alpha(0.3)), 0.),
                linear_color_stop(rgb(color), 0.75),
            ))
            // CPUI insets a gradient by its border width. The translucent
            // stroke here must instead blend over the whole colored tile.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(white().alpha(0.17)),
            )
            .child(symbol(
                name,
                path,
                0xffffff,
                if matches!(self, Keys | Preview) {
                    15.
                } else {
                    13.
                },
            ))
    }
}

fn column() -> Div {
    div().flex().flex_col().gap(px(15.)).w_full().flex_none()
}
fn stack() -> Div {
    div().flex().flex_col().flex_none().w_full()
}
fn center() -> Div {
    div().flex().items_center().justify_center()
}

impl Settings {
    pub(super) fn select_page(&mut self, page: Page, cx: &mut Cx) {
        self.page = page;
        if page == Advanced {
            self.refresh_permission(cx);
        }
        #[cfg(target_os = "macos")]
        if page == DesktopTools {
            self.refresh_capture_permission(cx);
        }
        self.cancel_recording();
        self.drag = None;
        self.ui = Ui {
            expanded: self.ui.expanded,
            ..Ui::default()
        };
        cx.notify();
    }

    pub(in crate::app) fn show_desktop_tools(&mut self, cx: &mut App) {
        self.select_page(DesktopTools, cx);
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(super) fn add_exclusion(&mut self, id: String, cx: &mut Cx) {
        self.exclude_app(id, cx);
    }
    fn nav(&self, cx: &mut Cx) -> Stateful<Div> {
        let mut nav = stack()
            .w(px(NAV))
            .h_full()
            .bg(self.material())
            .border_r_1()
            .border_color(self.line())
            .px(px(12.))
            .pt(px(NAV_TOP));
        let sections = [
            (
                crate::i18n::tr("主题"),
                &[Icon, Accent, Radial, Preview][..],
            ),
            (crate::i18n::tr("设置"), &[Behavior, Keys][..]),
            ("Xoop", &[Advanced, Exclusions, DesktopTools, About][..]),
        ];
        for (index, (group, items)) in sections.into_iter().enumerate() {
            let title = self.title(group).ml(px(6.)).mb(px(4.));
            if index == 2 {
                // Keep the release sidebar unchanged until the user expands
                // the Xoop heading to reach port-specific settings.
                let extra = self.ui.expanded;
                nav = nav.child(
                    div()
                        .id("extras")
                        .mt(px(23.))
                        .cursor_pointer()
                        .group("extras")
                        .child(
                            title
                                .flex()
                                .justify_between()
                                .when(crate::i18n::is_rtl(), |row| row.flex_row_reverse())
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .when(!extra, |d| {
                                            d.invisible().group_hover("extras", |d| d.visible())
                                        })
                                        .child(if extra {
                                            crate::i18n::tr("收起  ⌃")
                                        } else {
                                            crate::i18n::tr("更多设置  ⌄")
                                        }),
                                ),
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.ui.expanded = !s.ui.expanded;
                            cx.notify();
                        })),
                );
            } else {
                nav = nav.child(title.mt(px(if index == 0 { 0. } else { 23. })));
            }
            let extras = (index == 2 && self.ui.expanded).then_some([Gestures, Extra]);
            for (i, page) in items
                .iter()
                .copied()
                .chain(extras.into_iter().flatten())
                .enumerate()
            {
                let active = self.page == page;
                let hover = self.fill();
                nav = nav.child(
                    div()
                        .id(page as usize)
                        .flex()
                        .when(crate::i18n::is_rtl(), |row| row.flex_row_reverse())
                        .flex_none()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(11.))
                        .px(px(8.))
                        .mt(px(if i == 0 { 0. } else { 4. }))
                        .h(px(38.))
                        .cursor_pointer()
                        .child(page.icon())
                        .child(page.details().0)
                        .when(page == Advanced && !self.ready, |d| {
                            d.child(div().rounded_full().size(px(6.)).bg(rgb(0xff9f0a)))
                        })
                        .when(active, |v| v.bg(self.selection()))
                        .when(!active, |v| v.hover(move |v| v.bg(hover)))
                        .on_click(cx.listener(move |s, _, _, cx| s.select_page(page, cx))),
                );
            }
        }
        div()
            .id("navigation")
            .flex_none()
            .w(px(NAV))
            .h_full()
            .bg(self.material())
            .overflow_y_scroll()
            .child(nav.h_auto().min_h_full().when(
                (!self.active && !self.demo)
                    || self.ui.picker.is_some()
                    || matches!(self.ui.sheet, Some(Sheet::Cycle | Sheet::Custom)),
                |d| d.opacity(0.5),
            ))
    }

    fn header(&self, cx: &mut Cx) -> Div {
        let hover = self.selection();
        let sidebar_path = "M4 4h16q2 0 2 2v12q0 2-2 2H4q-2 0-2-2V6q0-2 2-2Z M15 4v16";
        div()
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .px(px(12.))
            .flex()
            .when(crate::i18n::is_rtl(), |row| row.flex_row_reverse())
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(self.line())
            .child(self.page.icon())
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.page.details().0),
            )
            .child(div().flex_1())
            .child(
                center()
                    .id("sidebar")
                    .size(px(26.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(self.line())
                    .bg(self.fill())
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .child(symbol(
                        "sidebar.right",
                        sidebar_path,
                        if self.cfg.dark { 0xffffff } else { 0x272728 },
                        15.,
                    ))
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.cfg.inspector = !s.cfg.inspector;
                        w.resize(size(
                            px(if s.cfg.inspector { WIDTH } else { RAIL }),
                            w.viewport_size().height,
                        ));
                        s.save(cx)
                    })),
            )
    }

    pub(super) fn preview_clock(cx: &mut Cx) {
        cx.spawn(async move |this, cx| {
            loop {
                async_io::Timer::after(Duration::from_secs(1)).await;
                if this
                    .update(cx, |s, cx| {
                        if !s.active
                            || !s.cfg.inspector
                            || s.ui.hovering
                            || s.ui.sheet.is_some()
                            || s.ui.picker.is_some()
                            || s.recording.is_some()
                            || s.drag.is_some()
                            || !s.held.is_empty()
                        {
                            return;
                        }
                        if s.choice.action == Some(Action::Cycle) && s.ui.selected.is_some() {
                            s.ui.cycle_step = (s.ui.cycle_step + 1) % s.cfg.custom_cycle.len();
                        } else {
                            s.ui.cycle_step = 0;
                        }
                        if let Some(selected) = s.ui.selected {
                            match s.page {
                                Radial => s.choice.pointer(Some(selected), true, false, &s.cfg),
                                Keys => {
                                    if let Some(b) = s.cfg.bindings.get(selected) {
                                        s.choice.binding(b, &s.cfg, false)
                                    }
                                }
                                Gestures => {
                                    if let Some(g) = s.cfg.gestures.get(selected) {
                                        if g.kind == GestureKind::Radial {
                                            let slot = s
                                                .choice
                                                .slot
                                                .map_or(0, |i| (i + 1) % s.cfg.slot_count());
                                            s.choice.pointer(Some(slot), false, false, &s.cfg);
                                        } else {
                                            s.choice.keyboard(g.action, false)
                                        }
                                    }
                                }
                                _ => return,
                            }
                        } else {
                            let i = s.choice.slot.map_or(0, |i| (i + 1) % s.cfg.slot_count());
                            s.choice.pointer(Some(i), false, false, &s.cfg);
                        }
                        cx.notify()
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach()
    }

    fn inspector(
        &mut self,
        w: f32,
        h: f32,
        window: &Window,
        cx: &mut Cx,
    ) -> impl IntoElement + use<> {
        let c = &self.cfg;
        let guide = c.custom_radial && self.page == Radial;
        let now = std::time::Instant::now();
        let mut moving = false;
        let mut choice = self.choice;
        if choice.action == Some(Action::Cycle) {
            choice.action = Some(c.custom_cycle[self.ui.cycle_step % c.custom_cycle.len()]);
        }
        let mut stage = div()
            .relative()
            .flex_1()
            .h_full()
            .overflow_hidden()
            // The Windows composition target blends this tint over Acrylic.
            // The regular opaque presenter still supplies a legible base if
            // composition is unavailable. AppKit supplies its own material.
            .when(cfg!(target_os = "windows"), |stage| {
                stage.bg(self.material().alpha(0.7))
            })
            .when(cfg!(target_os = "linux"), |stage| stage.bg(self.material()));
        if ((self.page != Radial && (c.preview || c.window_snapping)) || guide)
            && let Some(a) = choice.action
            && a.space().is_none()
            && !a.focuses()
            && !matches!(
                a,
                Action::Minimize
                    | Action::Undo
                    | Action::Unstash
                    | Action::Initial
                    | Action::NoAction
                    | Action::Hide
                    | Action::MinimizeOthers
            )
        {
            let area = c.padded_work(Rect::new(12., 12., (w - 24.).max(1.), (h - 24.).max(1.)));
            let frame = if a == Action::Fullscreen {
                Rect::new(0., 0., w, h)
            } else if self.page == Keys
                && matches!(a, Action::Custom | Action::Stash)
                && let Some(binding) = self.ui.selected.and_then(|i| c.bindings.get(i))
                && let Some(options) = binding.settings_at(choice.index)
            {
                let display = window
                    .display(cx)
                    .map(|d| d.bounds().size)
                    .unwrap_or_else(|| size(px(w), px(h)));
                let screen = Rect::new(0., 0., display.width, display.height);
                options.preview_frame(area.inset(c.padding()), screen)
            } else if a == Action::Custom {
                self.custom_rect(area.inset(c.padding()))
            } else {
                a.frame(
                    area,
                    Rect::new(w * 0.2, h * 0.25, w * 0.6, h * 0.5),
                    c.padding(),
                    c.step as f32,
                )
            };
            let motion = self
                .ui
                .motion
                .get_or_insert_with(|| motion::Motion::new(frame));
            let (display, animate) = motion.frame(frame, c.animation, now, now);
            moving |= animate;
            let cfg = c.clone();
            stage = stage.child(
                paint(move |p, _| overlay::preview(p, &cfg, display))
                    .absolute()
                    .inset_0(),
            );
        } else {
            self.ui.motion = None;
        }
        let center = (w / 2., h / 2.);
        if c.radial && self.page != Preview {
            let (ring, turning) = overlay::ring(c, choice, &mut self.ui.ring_motion, now);
            moving |= turning;
            stage = stage.child(
                widget(move |ui, _| ring.show(ui, center))
                    .absolute()
                    .inset_0(),
            );
        } else {
            self.ui.ring_motion = None;
        }
        if moving {
            window.request_animation_frame();
        }
        if guide {
            let outer = c.slot_count() - 1;
            let step = std::f32::consts::TAU / outer as f32;
            // Preserve the original 200 pt guide at eight sectors, giving denser
            // layouts extra space so each button stays clickable.
            let radius = (43. / step).max(85.).min((w.min(h) / 2. - 17.).max(0.));
            for i in 0..=outer {
                let angle = i as f32 * step;
                let dist = if i == outer { 0. } else { radius };
                let active = self.choice.slot == Some(i);
                let action = if active {
                    choice.action.unwrap_or(c.cycle(i)[0])
                } else {
                    c.cycle(i)[0]
                };
                stage = stage.child(
                    div()
                        .id(("guide", i))
                        .absolute()
                        .left(px(center.0 + dist * angle.sin() - 15.))
                        .top(px(center.1 - dist * angle.cos() - 15.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(30.))
                        .rounded(px(11.))
                        .shadow_md()
                        .text_color(white())
                        .bg(if active {
                            self.accent()
                        } else {
                            rgba(0x151724ac)
                        })
                        .child(self.action_icon(action, true))
                        .cursor_pointer()
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.select(i);
                            cx.notify();
                        })),
                );
            }
        }
        let locate =
            move |p: Point<Pixels>, c: &Config| c.hit(p.x - RAIL - center.0, p.y - center.1);
        stage
            .id("desktop")
            .on_hover(cx.listener(|s, hover, _, _| s.ui.hovering = *hover))
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                if s.drag.is_some()
                    || !s.cfg.pointer_control
                    || guide
                    || s.ui.sheet.is_some()
                    || s.ui.picker.is_some()
                {
                    return;
                }
                let slot = locate(e.position, &s.cfg);
                if s.choice.slot != slot {
                    if s.page != Exclusions {
                        s.ui.selected = None;
                    }
                    s.choice.pointer(slot, false, false, &s.cfg);
                    cx.notify()
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    if !s.cfg.pointer_control
                        || guide
                        || s.ui.sheet.is_some()
                        || s.ui.picker.is_some()
                    {
                        return;
                    }
                    s.choice.pointer(
                        locate(e.position, &s.cfg),
                        true,
                        s.cfg.reverse && e.modifiers.shift,
                        &s.cfg,
                    );
                    cx.notify();
                }),
            )
    }

    fn controls(&self, cx: &mut Cx) -> Div {
        match self.page {
            Icon => self.icon_page(cx),
            Accent => self.accent_page(cx),
            Radial => self.radial_page(cx),
            Preview => self.preview_page(cx),
            Behavior => self.behavior_page(cx),
            Keys => self.key_page(cx),
            Gestures => self.gesture_page(cx),
            Advanced => self.advanced_page(cx),
            Exclusions => self.excluded_page(cx),
            DesktopTools => self.desktop_tools_page(cx),
            About => self.about_page(cx),
            Extra => self.extra_page(cx),
        }
    }
    fn finish_drag(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Cx) {
        if self.drag.take().is_some() {
            self.save(cx)
        }
    }

    pub(super) fn finish_window_input(&mut self, cx: &mut Cx) {
        self.ui.hovering = false;
        self.ui.updater.waiting_for_editor = false;
        self.ui.language_menu = None;
        self.finish_ping_edit(cx);
        self.ui.tools.close_menu();
        // The tray owns native icons independently of these UI bitmaps.
        desktop::release_previews();
        theming::release_icons();
        view::release_image_cache();
        if self.ui.picker.is_some() {
            self.close_picker();
        }
        self.cancel_recording();
        self.held.clear();
        if self.drag.take().is_some() {
            self.save(cx);
        }
    }
}

impl Settings {
    pub(super) fn render(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        if w.is_window_active() {
            self.resume_update_check(cx);
        }
        // A registered capture hotkey would otherwise consume F1, Alt+C, etc.
        // before the trigger or window-shortcut recorder receives the key.
        if !self.demo {
            let listening = self.capture_recording()
                || self.recording.is_some()
                || self.ui.sheet == Some(Sheet::Trigger);
            self.desktop.recording(listening);
        }
        if !w.is_window_active() && !self.demo {
            self.ui.language_menu = None;
            {
                // A scrolled-out address input no longer draws a blur frame.
                self.finish_ping_edit(cx);
                self.ui.tools.close_menu();
            }
        }
        if self.page == Keys
            && let Some(display) = w.display(cx)
        {
            let size = display.bounds().size;
            self.ui.key_screen = Rect::new(0., 0., size.width, size.height);
        }
        self.cfg.dark = matches!(w.appearance(), WindowAppearance::Dark);
        if self
            .ui
            .picker
            .as_ref()
            .is_some_and(|p| p.window_token.is_none())
            && !w.is_window_active()
            && !self.demo
        {
            self.close_picker();
        }
        let size = w.viewport_size();
        let width = size.width - RAIL;
        let height = size.height;
        self.ui.view_height = height;
        let mut pane = stack()
            .w(px(PANE))
            .border_r_1()
            .border_color(self.line())
            .h_full()
            .bg(self.material())
            .child(self.header(cx));
        let notice = self.error.as_ref().or(self.monitor_error.as_ref());
        if notice.is_some() || (!self.ready && self.page == Advanced && !cfg!(target_os = "macos"))
        {
            pane = pane.child(
                div()
                    .id("notice")
                    .mx(px(12.))
                    .mt(px(12.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(9.))
                    .bg(rgba(0xfaad342b))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .child(
                        notice
                            .map(|e| crate::i18n::tr(e).to_owned())
                            .unwrap_or_else(|| self.help().into()),
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        if s.error.take().is_none() {
                            s.monitor_error = None;
                        }
                        s.refresh_permission(cx);
                        cx.notify()
                    })),
            );
        }
        let scroll_page = self.page as usize;
        let scroll_page = if self.page == DesktopTools {
            pane = pane.child(self.desktop_navigation(cx));
            100 + self.ui.tools.scroll_page()
        } else {
            scroll_page
        };
        pane = pane.child(
            div()
                .id(("scroll", scroll_page))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .when(self.page == Keys, |d| d.track_scroll(&self.ui.key_scroll))
                .when(self.page == Radial, |d| {
                    d.track_scroll(&self.ui.radial_scroll)
                })
                .child(div().p(px(12.)).child(self.controls(cx))),
        );
        let mut root = div()
            .relative()
            .size_full()
            .flex()
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .line_height(px(16.))
            .text_color(self.tone(0x202026, 0xe7e7e8))
            .on_key_down(cx.listener(|s, e, w, cx| {
                if s.ui.tools.editing_ping() || s.desktop_menu_key(e, cx) {
                    return;
                }
                if !s.language_key(e, cx) {
                    s.key_down(e, w, cx);
                }
            }))
            .on_key_up(cx.listener(Self::key_up))
            .when(self.ui.sheet == Some(Sheet::Trigger), |d| {
                d.on_modifiers_changed(cx.listener(Self::modifiers_changed))
            })
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, w, cx| {
                if let Some(t) = s.drag {
                    t.change(&mut s.cfg, e.position.x, w);
                    cx.notify()
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_drag))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_drag))
            .child(self.nav(cx))
            .child(pane);
        if self.capture_recording() {
            root = root.on_modifiers_changed(cx.listener(|s, e: &ModifiersChangedEvent, _, cx| {
                s.capture_modifiers(e.modifiers, cx);
            }));
        }
        if self.cfg.inspector && width > 0. {
            root = root.child(self.inspector(width, height, w, cx));
        } else if width > 0. {
            root = root.child(div().flex_1().bg(self.material()));
        }
        if let Some(sheet) = self.ui.sheet {
            root = root.child(self.sheet(sheet, cx));
        }
        #[cfg(target_os = "linux")]
        if let Some(dialog) = self.tool_color_dialog(cx) {
            root = root.child(dialog);
        }
        if let Some(panel) = self.recorder_panel(size, w, cx) {
            root = root.child(panel);
        }
        if let Some(picker) = &self.ui.picker
            && picker.window_token.is_none()
        {
            root = root.child(self.picker_panel(picker, size, cx));
        }
        root
    }
}

pub(super) fn badge(index: usize) -> Img {
    theming::app_image(index, 60.)
}

#[cfg(test)]
mod reference {
    use super::{HEADER_HEIGHT, NAV, NAV_TOP, PANE, RAIL, UNLOCKS, WIDTH};
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn hiding_settings_without_a_final_frame_cancels_pending_input() {
        use super::{App, Config, Settings, Sheet, Target};
        use async_executor::LocalExecutor;
        use std::rc::Rc;

        let owner = Settings::test_window(Config::default());
        let executor = Rc::new(LocalExecutor::new());
        let mut cx = App::new(&owner, &executor);
        let mut s = owner.borrow_mut();
        let initial = serde_json::to_value(&s.cfg).unwrap();
        s.recording = Some(0);
        s.held.push("a".into());
        s.finish_window_input(&mut cx);
        assert!(s.recording.is_none() && s.held.is_empty());

        s.open(Sheet::Trigger);
        s.ui.query.push_str("left-alt");
        s.finish_window_input(&mut cx);
        assert!(s.ui.sheet.is_none() && s.ui.query.is_empty());

        s.ui.hovering = true;
        s.ui.language_menu = Some(0);
        s.finish_window_input(&mut cx);
        assert!(!s.ui.hovering && s.ui.language_menu.is_none());

        s.open_picker(Target::Binding(0), None);
        s.ui.field.text.push_str("left");
        s.finish_window_input(&mut cx);
        assert!(s.ui.picker.is_none() && s.ui.field.text.is_empty());
        assert_eq!(serde_json::to_value(&s.cfg).unwrap(), initial);
    }

    #[test]
    fn sidebar_and_title_respect_the_platform_caption() {
        if cfg!(target_os = "windows") {
            // The sidebar label is 17px high. The pane has a 1px bottom rule.
            assert_eq!(NAV_TOP, 12.);
            assert_eq!(NAV_TOP + 17. / 2., (HEADER_HEIGHT - 1.) / 2.);
        } else {
            assert_eq!((NAV_TOP, HEADER_HEIGHT), (49., 51.));
        }
    }

    #[test]
    fn inspector_and_unlocks_match_loop() {
        let source: serde_json::Value =
            serde_json::from_str(include_str!("../../docs/craft/loop-reference.json")).unwrap();
        let release: serde_json::Value =
            serde_json::from_str(include_str!("../../docs/craft/loop-1.4.2.json")).unwrap();
        let widths: Vec<f32> = serde_json::from_value(release["settings_widths"].clone()).unwrap();
        assert_eq!(widths, [NAV - 1., PANE - 1., WIDTH - RAIL]);
        assert_eq!(WIDTH, 1152.);
        let thresholds: Vec<u32> =
            serde_json::from_value(source["icon_thresholds"].clone()).unwrap();
        assert_eq!(thresholds, UNLOCKS);
    }
}
