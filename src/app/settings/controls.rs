use super::*;

const TRACK: f32 = 340.;
const COMPACT_TRACK: f32 = 168.;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Slider {
    Radius,
    Animation,
    ExternalBar,
    Thickness,
    Inset,
    Corner,
    Border,
    Opacity,
    Delay,
    Gap,
    Side(usize),
    Step,
    Threshold,
    Peek,
    Stage,
    Titlebar,
    Timeout,
    X,
    Y,
    Width,
    Height,
    TaskbarChannel(usize),
    TaskbarBackgroundOpacity,
    PinBorderRadius,
}
impl Slider {
    fn info(self, c: &Config) -> (&'static str, u32, u32, u32, &'static str) {
        use Slider::*;
        match self {
            Animation => ("动画速度", 4 - c.animation as u32, 0, 4, ""),
            ExternalBar => ("全局菜单栏", c.external_bar, 0, 100, "像素"),
            Radius => ("圆角半径", c.radius, 30, 50, "像素"),
            Thickness => ("厚度", c.thickness, 10, 35, "像素"),
            Inset => ("边距", c.inset, 0, 20, "像素"),
            Corner => (
                if c.match_corner {
                    "默认圆角半径"
                } else {
                    "圆角半径"
                },
                c.corner.round() as u32,
                0,
                25,
                "像素",
            ),
            Border => ("边框宽度", c.border, 0, 10, "像素"),
            PinBorderRadius => (
                "贴图边框圆角",
                c.tools.pin_border_radius.min(24).into(),
                0,
                24,
                "像素",
            ),
            Opacity => ("强调色不透明度", c.opacity, 0, 100, "%"),
            Delay => ("触发延迟", c.delay, 0, 1000, "秒"),
            Gap => (
                if c.outer_padding.is_some() {
                    "窗口间距"
                } else {
                    "边距"
                },
                c.gap,
                0,
                100,
                "像素",
            ),
            Side(i) => (
                ["顶部", "右侧", "底部", "左侧"][i],
                c.outer_padding.unwrap_or([c.gap; 4])[i],
                0,
                100,
                "像素",
            ),
            Step => ("尺寸增量", c.step.round() as u32, 5, 50, "像素"),
            Threshold => ("吸附距离", c.snap_threshold, 1, 32, "像素"),
            Peek => ("窥视区域大小", c.stash_padding, 1, 200, "像素"),
            Stage => ("台前调度区域宽度", c.stage_strip, 50, 250, "像素"),
            Titlebar => ("标题栏高度", c.titlebar_height, 10, 100, "像素"),
            Timeout => ("触发键超时", c.trigger_timeout, 0, 30, "秒"),
            X => ("X", c.custom_frame[0], 0, 99, "%"),
            Y => ("Y", c.custom_frame[1], 0, 99, "%"),
            Width => ("宽度", c.custom_frame[2], 1, 100, "%"),
            Height => ("高度", c.custom_frame[3], 1, 100, "%"),
            TaskbarChannel(i) => (
                ["红色", "绿色", "蓝色"][i],
                c.tools.bar.color[i].into(),
                0,
                255,
                "",
            ),
            TaskbarBackgroundOpacity => (
                "背景不透明度",
                (u32::from(c.tools.bar.color[3]) * 100 + 127) / 255,
                0,
                100,
                "%",
            ),
        }
    }
    fn steps(self) -> Option<f32> {
        match self {
            Self::Animation => Some(4.),
            Self::Step | Self::Delay | Self::Opacity => Some(10.),
            _ => None,
        }
    }
    fn track_width(self, c: &Config) -> f32 {
        if matches!(self, Self::TaskbarChannel(_) | Self::PinBorderRadius) {
            return COMPACT_TRACK;
        }
        if matches!(self, Self::Side(_) | Self::ExternalBar | Self::Gap)
            && c.outer_padding.is_some()
        {
            COMPACT_TRACK
        } else if self == Self::Gap {
            374.
        } else {
            TRACK
        }
    }
    pub(super) fn change(self, c: &mut Config, x: f32, w: &Window) {
        let (_, _, lo, hi, _) = self.info(c);
        let mid = if matches!(
            self,
            Self::Gap
                | Self::Side(_)
                | Self::ExternalBar
                | Self::X
                | Self::Y
                | Self::Width
                | Self::Height
        ) {
            w.viewport_size().width / 2.
        } else {
            NAV + (PANE - 1.) / 2.
        };
        let ratio = ((x - mid) / (self.track_width(c) - 20.) + 0.5).clamp(0., 1.);
        let ratio = self.steps().map_or(ratio, |n| (ratio * n).round() / n);
        let n = lo as f32 + (hi - lo) as f32 * ratio;
        match self {
            Self::Corner => c.corner = f64::from(n),
            Self::Step => c.step = f64::from(n),
            _ => self.set(c, n.round() as u32),
        }
    }
    pub(super) fn set(self, c: &mut Config, value: u32) {
        let (_, _, lo, hi, _) = self.info(c);
        use Slider::*;
        // The original padding tracks end at 100, but their text fields
        // accept a larger inset. Keep that in sync with Config::validate.
        let n = value.clamp(
            lo,
            if matches!(self, Delay) {
                2000
            } else if matches!(self, Gap | Side(_) | ExternalBar) {
                256
            } else {
                hi
            },
        );
        match self {
            Radius => {
                c.radius = n;
                c.thickness = c.thickness.min(n - 1)
            }
            Thickness => {
                c.thickness = n;
                c.radius = c.radius.max(n + 1)
            }
            Inset => c.inset = n,
            Corner => c.corner = n.into(),
            Animation => c.animation = 4 - n as usize,
            ExternalBar => c.external_bar = n,
            Border => c.border = n,
            PinBorderRadius => c.tools.pin_border_radius = n as u8,
            Opacity => c.opacity = n,
            Delay => c.delay = n,
            Gap => c.gap = n,
            Side(i) => c.outer_padding.get_or_insert([c.gap; 4])[i] = n,
            Step => c.step = n.into(),
            Threshold => c.snap_threshold = n,
            Peek => c.stash_padding = n,
            Stage => c.stage_strip = n,
            Titlebar => c.titlebar_height = n,
            Timeout => c.trigger_timeout = n,
            TaskbarChannel(i) => c.tools.bar.color[i] = n as u8,
            TaskbarBackgroundOpacity => c.tools.bar.color[3] = ((n * 255 + 50) / 100) as u8,
            X | Y => {
                let i = usize::from(self == Y);
                c.custom_frame[i] = n;
                c.custom_frame[i + 2] = c.custom_frame[i + 2].min(100 - n)
            }
            Width | Height => {
                let i = usize::from(self == Height);
                c.custom_frame[i + 2] = n;
                c.custom_frame[i] = c.custom_frame[i].min(100 - n)
            }
        }
    }
}

impl Settings {
    pub(super) fn tone(&self, l: u32, d: u32) -> Rgba {
        rgb(if self.cfg.dark { d } else { l })
    }
    pub(super) fn muted(&self) -> Rgba {
        self.tone(0x65656a, 0xb6b6b7)
    }
    pub(super) fn accent(&self) -> Rgba {
        rgb(self.cfg.accent_rgb())
    }
    pub(super) fn control_accent(&self) -> Rgba {
        if !self.active && !self.demo {
            self.tone(0xadadaf, 0x515151)
        } else if self.cfg.system_accent {
            self.tone(0x007aff, 0x0a84ff)
        } else {
            self.accent()
        }
    }
    pub(super) fn material(&self) -> Rgba {
        if self.active || self.demo {
            self.tone(0xeeeeef, 0x4f5155)
        } else {
            self.tone(0xf6f6f6, 0x2d2d2d)
        }
    }
    pub(super) fn line(&self) -> Rgba {
        self.tone(0x141418, 0xffffff).alpha(0.1)
    }
    pub(super) fn fill(&self) -> Rgba {
        self.tone(0x202026, 0xffffff).alpha(0.05)
    }
    pub(super) fn selection(&self) -> Rgba {
        self.tone(0x151519, 0xffffff).alpha(0.075)
    }
    pub(super) fn title(&self, text: &'static str) -> Div {
        div()
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .h(px(17.))
            .line_height(px(17.))
            .mx(px(10.))
            .when(crate::i18n::is_rtl(), |d| d.text_right())
            .text_color(self.muted())
            .child(text)
    }
    pub(super) fn group(&self) -> Div {
        stack()
            .rounded(px(12.))
            .border_1()
            .border_color(self.line())
            .overflow_hidden()
            .bg(self.fill())
    }
    pub(super) fn section(&self, title: &'static str, content: Div) -> Div {
        stack().gap(px(5.)).child(self.title(title)).child(content)
    }
    pub(super) fn row(&self) -> Div {
        div()
            .flex()
            .when(crate::i18n::is_rtl(), |row| {
                row.flex_row_reverse().text_right()
            })
            .items_center()
            .justify_between()
            .px(px(12.))
            .h(px(38.))
            .flex_none()
    }
    pub(super) fn permission_row(
        &self,
        id: &'static str,
        label: &'static str,
        ready: bool,
        badge: Div,
    ) -> Div {
        self.row()
            .id(id)
            .pr(px(4.))
            .justify_start()
            .gap(px(7.))
            .when(ready, |row| {
                row.child(symbol(
                    "checkmark.seal.fill",
                    "M12 2l3 2 4 .5.6 4L22 12l-2.4 3.5-.6 4-4 .5-3 2-3-2-4-.5-.6-4L2 12l2.4-3.5.6-4L9 4z M8 12l3 3 5-6",
                    0x31d158,
                    14.,
                ))
            })
            .child(label)
            .child(div().flex_1())
            .child(if ready { badge } else { self.pill(tr("请求…")) })
    }

    pub(super) fn caption(&self, txt: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(11.5))
            .when(crate::i18n::is_rtl(), |d| d.text_right())
            .line_height(px(17.))
            .text_color(self.muted())
            .child(txt.into())
    }
    pub(super) fn separator(&self) -> Div {
        div().flex_none().h(px(1.)).bg(self.line())
    }
    pub(super) fn rows(&self, content: impl IntoIterator<Item = Div>) -> Div {
        let mut group = self.group();
        for (i, row) in content.into_iter().enumerate() {
            if i > 0 {
                group = group.child(self.separator())
            }
            group = group.child(row);
        }
        group
    }
    pub(super) fn empty(&self, title: &'static str, hint: &'static str) -> Div {
        center()
            .flex_col()
            .h(px(92.))
            .text_color(self.muted())
            .gap(px(4.))
            .child(div().text_size(px(15.)).child(title))
            .child(self.caption(hint))
    }
    pub(super) fn switch(&self, on: bool) -> Div {
        div()
            .flex_none()
            .w(px(44.))
            .h(px(20.))
            .rounded_full()
            .p(px(2.))
            .flex()
            .items_center()
            .bg(if on {
                self.control_accent()
            } else {
                self.tone(0x000000, 0xffffff).alpha(0.09)
            })
            .when(on, |d| d.justify_end())
            .child(
                div()
                    .w(px(26.))
                    .h(px(16.))
                    .rounded_full()
                    .bg(white().alpha(0.85))
                    .shadow_sm(),
            )
    }
    pub(super) fn toggle(
        &self,
        label: &'static str,
        on: bool,
        f: fn(&mut Config),
        cx: &mut Cx,
    ) -> Div {
        self.toggle_with_accessory(label, on, f, None, cx)
    }

    fn toggle_row(&self, label: &'static str, on: bool, accessory: Option<AnyElement>) -> Div {
        self.row()
            .id(label)
            .min_h(px(38.))
            .h_auto()
            .py(px(8.))
            .gap(px(8.))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .when(crate::i18n::is_rtl(), |d| d.flex_row_reverse())
                    .child(div().min_w_0().child(label))
                    .when_some(accessory, |d, icon| d.child(icon)),
            )
            .child(self.switch(on))
    }

    pub(super) fn disabled_toggle(&self, label: &'static str) -> Div {
        // Keep the same layout without installing a hover or click handler.
        div().child(self.toggle_row(label, false, None).opacity(0.45))
    }

    pub(super) fn toggle_with_accessory(
        &self,
        label: &'static str,
        on: bool,
        f: fn(&mut Config),
        accessory: Option<AnyElement>,
        cx: &mut Cx,
    ) -> Div {
        let hover = self.fill();
        div().child(
            self.toggle_row(label, on, accessory)
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if s.ui.typing.take().is_some() {
                        s.ui.query.clear();
                    }
                    let custom = s.cfg.custom_radial;
                    f(&mut s.cfg);
                    if custom != s.cfg.custom_radial {
                        s.choice = Choice::default();
                        s.choice.pointer(Some(0), false, false, &s.cfg);
                        s.ui.selected = None;
                        s.ui.cycle_step = 0;
                    }
                    s.save(cx)
                })),
        )
    }
    pub(super) fn unavailable(&self, label: &'static str, hint: &'static str) -> Div {
        self.row()
            .text_color(self.muted())
            .child(label)
            .child(self.caption(hint))
    }
    pub(super) fn key_plate(&self) -> Div {
        center()
            .min_w(px(27.))
            .h(px(27.))
            .rounded(px(8.))
            .border_1()
            .border_color(self.line())
            .bg(self.fill())
            .text_size(px(12.))
    }

    pub(super) fn pill(&self, label: impl Into<SharedString>) -> Div {
        center()
            .flex_none()
            .px(px(8.))
            .min_h(px(30.))
            .rounded(px(8.))
            .border_1()
            .border_color(self.line())
            .bg(self.fill())
            .font_weight(FontWeight::SEMIBOLD)
            .child(label.into())
    }
    pub(super) fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        cx: &mut Cx,
        f: impl Fn(&mut Settings, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        self.window_button(id, label, cx, move |s, _, cx| f(s, cx))
    }

    pub(super) fn primary_button(
        &self,
        id: &'static str,
        label: &'static str,
        cx: &mut Cx,
        f: impl Fn(&mut Settings, &mut Cx) + 'static,
    ) -> Div {
        // The custom accent can be pure white. Keep the caption legible on
        // both the resting button and its hover background.
        let accent = self.accent();
        let theme = if self.cfg.dark {
            cpui::Theme::dark()
        } else {
            cpui::Theme::light()
        }
        .with_accent(accent);
        self.button(id, label, cx, f)
            .bg(accent)
            .text_color(theme.accent_foreground)
            .hover(|d| d.bg(theme.accent_hover))
    }

    /// Scale the illustration before sacrificing any of the editable fields
    /// when the settings window is shorter than its default height.
    pub(super) fn sheet_preview_height(&self, preferred: f32) -> f32 {
        let shortage = (652. - self.ui.view_height).max(0.);
        (preferred - shortage).max(60.)
    }

    pub(super) fn window_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        cx: &mut Cx,
        f: impl Fn(&mut Settings, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let hover = self.selection();
        center()
            .id(id)
            .h(px(30.))
            .flex_1()
            .cursor_pointer()
            .rounded(px(8.))
            .hover(move |d| d.bg(hover))
            .child(label.into())
            .on_click(cx.listener(move |s, _, w, cx| {
                f(s, w, cx);
                cx.notify()
            }))
    }
    pub(super) fn open_row(
        &self,
        title: &'static str,
        button: impl Into<SharedString>,
        sheet: Sheet,
        cx: &mut Cx,
    ) -> Div {
        let hover = self.fill();
        div().child(
            self.row()
                .id(title)
                .when(crate::i18n::is_rtl(), |d| d.pl(px(4.)))
                .when(!crate::i18n::is_rtl(), |d| d.pr(px(4.)))
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .child(title)
                .child(self.pill(button))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.open(sheet);
                    cx.notify()
                })),
        )
    }
    pub(super) fn segments(
        &self,
        id: &'static str,
        options: &[&'static str],
        active: usize,
        cx: &mut Cx,
        set: impl Fn(&mut Settings, usize) + Copy + 'static,
    ) -> Div {
        let mut row = div().flex().p(px(4.)).gap(px(3.));
        for (i, &label) in options.iter().enumerate() {
            row = row.child(
                self.button((id, i), label, cx, move |s, cx| {
                    set(s, i);
                    if !matches!(s.ui.sheet, Some(Sheet::Gesture(_))) {
                        s.save(cx)
                    }
                })
                .text_size(px(12.))
                .h(px(28.))
                .bg(if i == active {
                    self.accent().alpha(0.15)
                } else {
                    self.fill()
                })
                .border_1()
                .border_color(if i == active { self.accent() } else { rgba(0) }),
            );
        }
        row
    }
    pub(super) fn binary(
        &self,
        title: &'static str,
        b: bool,
        labels: [&'static str; 2],
        f: fn(&mut Config),
        cx: &mut Cx,
    ) -> Div {
        let fill = self.fill();
        div().child(
            self.row()
                .id(title)
                .cursor_pointer()
                .hover(move |v| v.bg(fill))
                .child(title)
                .child(self.pill(format!("{}    ⌄", labels[usize::from(b)])))
                .on_click(cx.listener(move |s, _, _, cx| {
                    f(&mut s.cfg);
                    s.save(cx)
                })),
        )
    }

    pub(super) fn slider(&self, t: Slider, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let (name, value, min, max, unit) = t.info(c);
        let name = crate::i18n::tr(name);
        let unit = crate::i18n::tr(unit);
        let width = t.track_width(c);
        let raw = match t {
            Slider::Corner => c.corner as f32,
            Slider::Step => c.step as f32,
            _ => value as f32,
        };
        let ticks = t.steps();
        let ratio = ((raw - min as f32) / (max - min) as f32).clamp(0., 1.);
        let fill = 10. + (width - 20.) * ticks.map_or(ratio, |n| (ratio * n).round() / n);
        let editing = self.ui.typing == Some(t);
        let label = if editing {
            format!("{}│", self.ui.query)
        } else if t == Slider::Animation {
            crate::i18n::tr(["即刻", "轻快", "利落", "松垮", "流动"][value as usize]).into()
        } else if t == Slider::Delay {
            format!("{:.1}{unit}", value as f32 / 1000.)
        } else {
            format!("{value}{unit}")
        };
        let number = center()
            .id(format!("number-{name}"))
            .px(px(7.))
            .h(px(24.))
            .rounded_full()
            .bg(self.fill())
            .border_1()
            .border_color(if editing { self.accent() } else { self.line() })
            .when(t != Slider::Animation, |d| {
                d.cursor_text().on_click(cx.listener(move |s, _, _, cx| {
                    s.ui.typing = Some(t);
                    s.ui.query.clear();
                    cx.notify()
                }))
            })
            .child(
                div()
                    .when(t != Slider::Animation, |d| {
                        d.when(cfg!(target_os = "macos"), |d| d.font_family("Menlo"))
                    })
                    .child(label),
            );
        let track = div()
            .relative()
            .id(format!("slider-{name}"))
            .h(px(24.))
            .w(px(width))
            .flex_none()
            .cursor_pointer()
            .child(
                div()
                    .absolute()
                    .top(px(9.))
                    .w_full()
                    .h(px(6.))
                    .rounded_full()
                    .bg(self.tone(0x000000, 0xffffff).alpha(0.1)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(9.))
                    .w(px(fill))
                    .h(px(6.))
                    .rounded_full()
                    .bg(self.control_accent()),
            )
            .when_some(ticks, |mut d, ticks| {
                for i in 0..=ticks as u32 {
                    d = d.child(
                        div()
                            .absolute()
                            .top(px(18.))
                            .left(px(9. + (width - 20.) * (i as f32 / ticks)))
                            .size(px(2.))
                            .rounded_full()
                            .bg(self.tone(0x000000, 0xffffff).alpha(0.22)),
                    );
                }
                d
            })
            .child(
                div()
                    .absolute()
                    .left(px(fill - 10.))
                    .top(px(4.))
                    .w(px(20.))
                    .h(px(16.))
                    .rounded_full()
                    .bg(self.tone(0xffffff, 0xe6e6e6))
                    .shadow_sm(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    s.ui.typing = None;
                    s.drag = Some(t);
                    t.change(&mut s.cfg, e.position.x, w);
                    cx.notify();
                }),
            );
        if width == COMPACT_TRACK {
            self.row()
                .child(div().w(px(86.)).child(name))
                .child(track)
                .child(div().flex().w(px(86.)).justify_end().child(number))
        } else {
            stack()
                .h(px(78.))
                .pt(px(15.))
                .gap(px(7.))
                .child(self.row().h(px(24.)).child(name).child(number))
                .child(center().child(track))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, Slider};
    #[cfg(target_os = "windows")]
    #[test]
    fn taskbar_background_drag_reaches_both_track_ends() {
        struct Drag(Config);
        impl cpui::App for Drag {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                let window = super::Window::new(ui);
                let slider = Slider::TaskbarBackgroundOpacity;
                let middle = super::NAV + (super::PANE - 1.) * 0.5;
                let travel = slider.track_width(&self.0) * 0.5 - 10.;
                for (offset, alpha) in [(travel, 255), (0., 128), (-travel, 0)] {
                    slider.change(&mut self.0, middle + offset, &window);
                    assert_eq!(self.0.tools.bar.color[3], alpha);
                }
            }
        }
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut frame = cpui::Offscreen::new(super::RAIL, 546., 1.).unwrap();
        let mut drag = Drag(Config::default());
        drag.0.tools.bar.color = [11, 54, 112, 92];
        ctx.frame(&mut frame, &mut drag);
        assert_eq!(drag.0.tools.bar.color, [11, 54, 112, 0]);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn taskbar_background_opacity_round_trips_every_percent_without_touching_rgb() {
        let mut c = Config::default();
        c.tools.bar.color = [26, 132, 250, 0];
        let slider = Slider::TaskbarBackgroundOpacity;
        for percent in 0..=100 {
            slider.set(&mut c, percent);
            assert_eq!(slider.info(&c), ("背景不透明度", percent, 0, 100, "%"));
            assert_eq!(&c.tools.bar.color[..3], &[26, 132, 250]);
        }
    }
    #[test]
    fn radius_and_thickness_cannot_cross() {
        let mut c = Config::default();
        Slider::Thickness.set(&mut c, 35);
        Slider::Radius.set(&mut c, 30);
        assert_eq!((c.radius, c.thickness), (30, 29));
        Slider::Thickness.set(&mut c, 35);
        assert_eq!((c.radius, c.thickness), (36, 35));
    }
    #[test]
    fn editing_frame_keeps_it_inside_the_display() {
        let mut c = Config::default();
        for (slider, n) in [
            (Slider::X, 99),
            (Slider::Y, 90),
            (Slider::Width, 100),
            (Slider::Height, 50),
        ] {
            slider.set(&mut c, n);
            let [x, y, w, h] = c.custom_frame;
            assert!(x + w <= 100 && y + h <= 100 && w > 0 && h > 0);
        }
    }
    #[test]
    fn release_slider_ranges_and_animation_order() {
        let mut c = Config::default();
        for n in 0..=4 {
            Slider::Animation.set(&mut c, n);
            assert_eq!(c.animation, 4 - n as usize);
            assert_eq!(Slider::Animation.info(&c).1, n);
        }
        Slider::Peek.set(&mut c, 200);
        Slider::Delay.set(&mut c, 1200);
        Slider::ExternalBar.set(&mut c, 30);
        assert_eq!((c.stash_padding, c.delay, c.external_bar), (200, 1200, 30));
        c.validate().unwrap();
    }
}
