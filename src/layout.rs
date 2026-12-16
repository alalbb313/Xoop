#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

impl Rect {
    pub fn center(self) -> (f32, f32) {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }

    pub fn inset(self, n: f32) -> Self {
        let n = n.min((self.w.min(self.h) - 1.) / 2.).max(0.);
        Self::new(self.x + n, self.y + n, self.w - 2. * n, self.h - 2. * n)
    }
    pub fn bounded(self, work: Self) -> Self {
        let w = self.w.min(work.w).max(1.);
        let h = self.h.min(work.h).max(1.);
        Self::new(
            self.x.clamp(work.x, work.x + (work.w - w)),
            self.y.clamp(work.y, work.y + (work.h - h)),
            w,
            h,
        )
    }
    pub fn rounded(self) -> Self {
        Self::new(
            self.x.round(),
            self.y.round(),
            ((self.x + self.w).round() - self.x.round()).max(1.),
            ((self.y + self.h).round() - self.y.round()).max(1.),
        )
    }
    pub fn near(self, other: Self) -> bool {
        (self.x - other.x).abs() < 2.
            && (self.y - other.y).abs() < 2.
            && (self.w - other.w).abs() < 2.
            && (self.h - other.h).abs() < 2.
    }
}

macro_rules! actions {
    ($($name:ident => $id:literal, $label:literal);* $(;)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
        // Preserve the Swift NoAction name for the explicit empty binding.
        #[allow(clippy::enum_variant_names)]
        pub enum Action {
            $(#[serde(rename=$id)] $name,)*
        }
        impl Action {
            pub const ALL: &'static [Self] = &[$(Self::$name,)*];
            pub fn id(self) -> &'static str { match self { $(Self::$name => $id,)* } }
            pub fn label(self) -> &'static str {
                crate::i18n::tr(match self { $(Self::$name => $label,)* })
            }
            pub fn parse(id:&str) -> Option<Self> { Self::ALL.iter().copied().find(|a| a.id()==id) }
        }
    };
}

actions! {
    Maximize => "maximize", "最大化";
    Fullscreen => "fullscreen", "全屏";
    Center => "center", "居中";
    MacCenter => "macos-center", "macOS 居中";
    Almost => "almost-maximize", "接近最大化";
    Tall => "maximize-height", "高度最大化";
    Wide => "maximize-width", "宽度最大化";
    Left => "left-half", "左半屏";
    Right => "right-half", "右半屏";
    Top => "top-half", "上半屏";
    Bottom => "bottom-half", "下半屏";
    MiddleX => "horizontal-center-half", "水平居中 ½";
    MiddleY => "vertical-center-half", "垂直居中 ½";
    NW => "top-left-quarter", "左上角";
    NE => "top-right-quarter", "右上角";
    SW => "bottom-left-quarter", "左下角";
    SE => "bottom-right-quarter", "右下角";
    LeftThird => "left-third", "左侧 ⅓";
    LeftTwo => "left-two-thirds", "左侧 ⅔";
    CenterThirdX => "horizontal-center-third", "水平居中 ⅓";
    RightThird => "right-third", "右侧 ⅓";
    RightTwo => "right-two-thirds", "右侧 ⅔";
    TopThird => "top-third", "上方 ⅓";
    TopTwo => "top-two-thirds", "上方 ⅔";
    CenterThirdY => "vertical-center-third", "垂直居中 ⅓";
    BottomThird => "bottom-third", "下方 ⅓";
    BottomTwo => "bottom-two-thirds", "下方 ⅔";
    First => "first-fourth", "第一列 ¼";
    Second => "second-fourth", "第二列 ¼";
    Third => "third-fourth", "第三列 ¼";
    Fourth => "fourth-fourth", "第四列 ¼";
    LeftThree => "left-three-fourths", "左侧 ¾";
    RightThree => "right-three-fourths", "右侧 ¾";
    Larger => "larger", "放大";
    Smaller => "smaller", "缩小";
    MoveUp => "move-up", "上移";
    MoveDown => "move-down", "下移";
    MoveLeft => "move-left", "左移";
    MoveRight => "move-right", "右移";
    Next => "next-screen", "下一显示器";
    Prev => "previous-screen", "上一显示器";
    Minimize => "minimize", "最小化";
    Undo => "undo", "撤销";
    Initial => "initial-frame", "恢复初始大小";
    Stash => "stash", "收至屏幕边缘";
    NoAction => "no-action", "无操作";
    Hide => "hide", "隐藏应用";
    MinimizeOthers => "minimize-others", "最小化其他窗口";
    FillAvailableSpace => "fill-available-space", "填充可用空间";
    ScaleUp => "scale-up", "等比放大";
    ScaleDown => "scale-down", "等比缩小";
    FocusNextInStack => "focus-next-in-stack", "聚焦堆叠中的下一个窗口";
    NextSpace => "next-space", "下一个空间";
    PreviousSpace => "previous-space", "上一个空间";
    Custom => "custom", "自定义";
    Cycle => "cycle", "循环";
    GrowLeft => "grow-left", "扩展左边缘";
    ShrinkLeft => "shrink-left", "收缩左边缘";
    LeftScreen => "left-screen", "左方显示器";
    FocusLeft => "focus-left", "聚焦左方窗口";
    GrowRight => "grow-right", "扩展右边缘";
    ShrinkRight => "shrink-right", "收缩右边缘";
    RightScreen => "right-screen", "右方显示器";
    FocusRight => "focus-right", "聚焦右方窗口";
    GrowTop => "grow-top", "扩展上边缘";
    ShrinkTop => "shrink-top", "收缩上边缘";
    TopScreen => "top-screen", "上方显示器";
    FocusUp => "focus-up", "聚焦上方窗口";
    GrowBottom => "grow-bottom", "扩展下边缘";
    ShrinkBottom => "shrink-bottom", "收缩下边缘";
    BottomScreen => "bottom-screen", "下方显示器";
    FocusDown => "focus-down", "聚焦下方窗口";
    GrowHorizontal => "grow-horizontal", "扩展横向";
    ShrinkHorizontal => "shrink-horizontal", "收缩横向";
    GrowVertical => "grow-vertical", "扩展纵向";
    ShrinkVertical => "shrink-vertical", "收缩纵向";
    MoveToSpace1 => "move-to-space1", "移到空间 1";
    MoveToSpace2 => "move-to-space2", "移到空间 2";
    MoveToSpace3 => "move-to-space3", "移到空间 3";
    MoveToSpace4 => "move-to-space4", "移到空间 4";
    MoveToSpace5 => "move-to-space5", "移到空间 5";
    MoveToSpace6 => "move-to-space6", "移到空间 6";
    MoveToSpace7 => "move-to-space7", "移到空间 7";
    MoveToSpace8 => "move-to-space8", "移到空间 8";
    MoveToSpace9 => "move-to-space9", "移到空间 9";
    MoveToSpace10 => "move-to-space10", "移到空间 10";
    MoveToSpace11 => "move-to-space11", "移到空间 11";
    MoveToSpace12 => "move-to-space12", "移到空间 12";
    MoveToSpace13 => "move-to-space13", "移到空间 13";
    MoveToSpace14 => "move-to-space14", "移到空间 14";
    MoveToSpace15 => "move-to-space15", "移到空间 15";
    MoveToSpace16 => "move-to-space16", "移到空间 16";
    Unstash => "unstash", "取回收起的窗口";
}

use Action::*;
pub const DIRECTIONS: [&str; 9] = ["↑", "↗", "→", "↘", "↓", "↙", "←", "↖", "◎"];
pub const CYCLES: [&[Action]; 9] = [
    &[Top, TopThird, TopTwo],
    &[NE],
    &[Right, RightThird, RightTwo],
    &[SE],
    &[Bottom, BottomThird, BottomTwo],
    &[SW],
    &[Left, LeftThird, LeftTwo],
    &[NW],
    &[Maximize, MacCenter],
];

pub fn angle_slot(dx: f32, dy: f32, n: usize, swipe: bool) -> usize {
    let pos = (dx.atan2(-dy) / std::f32::consts::TAU * n as f32 + 0.5).rem_euclid(n as f32);
    let i = pos.floor() as usize % n;
    // In the default eight-way menu Loop slightly widens the cardinal
    // directions for finger swipes. Mouse sectors remain equal.
    if swipe && n == 8 && !i.is_multiple_of(2) {
        if pos.fract() < 0.05 {
            return i - 1;
        }
        if pos.fract() > 0.95 {
            return (i + 1) % n;
        }
    }
    i
}

/// Clockwise from north. A small dead zone lets the user release without acting.
pub fn sector(dx: f32, dy: f32, thickness: f32) -> Option<usize> {
    let d = dx.hypot(dy);
    if d <= 10. {
        None
    } else if d <= 50. - thickness {
        Some(8)
    } else {
        Some(
            (dx.atan2(-dy) / std::f32::consts::FRAC_PI_4 + 0.5)
                .floor()
                .rem_euclid(8.) as usize,
        )
    }
}

impl Action {
    pub fn space(self) -> Option<i32> {
        match self {
            NextSpace => Some(0),
            PreviousSpace => Some(-1),
            _ => self.id().strip_prefix("move-to-space")?.parse().ok(),
        }
    }
    pub fn changes_screen(self) -> bool {
        matches!(
            self,
            Next | Prev | TopScreen | RightScreen | BottomScreen | LeftScreen
        )
    }
    pub fn adjusts(self) -> bool {
        matches!(
            self,
            Larger | Smaller | ScaleUp | ScaleDown | MoveLeft | MoveRight | MoveUp | MoveDown
        ) || self.id().starts_with("grow-")
            || self.id().starts_with("shrink-")
    }
    pub fn focuses(self) -> bool {
        matches!(
            self,
            FocusUp | FocusDown | FocusLeft | FocusRight | FocusNextInStack
        )
    }
    pub fn fraction(self) -> Option<Rect> {
        let t = 1. / 3.;
        let (x, y, w, h) = match self {
            Maximize | Fullscreen => (0., 0., 1., 1.),
            Almost => (0.05, 0.05, 0.9, 0.9),
            Left => (0., 0., 0.5, 1.),
            Right => (0.5, 0., 0.5, 1.),
            Top => (0., 0., 1., 0.5),
            Bottom => (0., 0.5, 1., 0.5),
            MiddleX => (0.25, 0., 0.5, 1.),
            MiddleY => (0., 0.25, 1., 0.5),
            NW => (0., 0., 0.5, 0.5),
            NE => (0.5, 0., 0.5, 0.5),
            SW => (0., 0.5, 0.5, 0.5),
            SE => (0.5, 0.5, 0.5, 0.5),
            LeftThird => (0., 0., t, 1.),
            LeftTwo => (0., 0., 2. * t, 1.),
            CenterThirdX => (t, 0., t, 1.),
            RightThird => (2. * t, 0., t, 1.),
            RightTwo => (t, 0., 2. * t, 1.),
            TopThird => (0., 0., 1., t),
            TopTwo => (0., 0., 1., 2. * t),
            CenterThirdY => (0., t, 1., t),
            BottomThird => (0., 2. * t, 1., t),
            BottomTwo => (0., t, 1., 2. * t),
            First => (0., 0., 0.25, 1.),
            Second => (0.25, 0., 0.25, 1.),
            Third => (0.5, 0., 0.25, 1.),
            Fourth => (0.75, 0., 0.25, 1.),
            LeftThree => (0., 0., 0.75, 1.),
            RightThree => (0.25, 0., 0.75, 1.),
            _ => return None,
        };
        Some(Rect::new(x, y, w, h))
    }

    /// The very same destination is used for preview and commit. Round shared
    /// boundaries, not lengths, so odd screen sizes don't leave a seam.
    pub fn frame(self, work: Rect, origin: Rect, gap: f32, step: f32) -> Rect {
        let a = work.inset(gap);
        if let Some(f) = self.fraction() {
            let g = gap.min(a.w.min(a.h) / 6.);
            return Rect::new(
                a.x + f.x * (a.w + g),
                a.y + f.y * (a.h + g),
                f.w * (a.w + g) - g,
                f.h * (a.h + g) - g,
            )
            .rounded();
        }
        let mut r = origin.bounded(a);
        match self {
            Center | MacCenter | Next | Prev | TopScreen | BottomScreen | LeftScreen
            | RightScreen => {
                r.x = a.x + (a.w - r.w) * 0.5;
                r.y = a.y + (a.h - r.h) * if self == MacCenter { 0.25 } else { 0.5 };
            }
            Tall => {
                r.y = a.y;
                r.h = a.h;
            }
            Wide => {
                r.x = a.x;
                r.w = a.w;
            }
            Larger | Smaller | ScaleUp | ScaleDown | GrowLeft | GrowRight | GrowTop
            | GrowBottom | GrowHorizontal | GrowVertical | ShrinkLeft | ShrinkRight | ShrinkTop
            | ShrinkBottom | ShrinkHorizontal | ShrinkVertical => {
                let mut edges = match self {
                    ShrinkLeft | GrowLeft => [true, false, false, false],
                    ShrinkRight | GrowRight => [false, false, true, false],
                    ShrinkTop | GrowTop => [false, true, false, false],
                    ShrinkBottom | GrowBottom => [false, false, false, true],
                    ShrinkHorizontal | GrowHorizontal => [true, false, true, false],
                    ShrinkVertical | GrowVertical => [false, true, false, true],
                    _ => [
                        r.x - a.x > 1.,
                        r.y - a.y > 1.,
                        a.x + a.w - r.x - r.w > 1.,
                        a.y + a.h - r.y - r.h > 1.,
                    ],
                };
                if !edges.contains(&true) {
                    edges = [true; 4];
                }
                let d = if matches!(self, Larger | ScaleUp) || self.id().starts_with("grow-") {
                    step
                } else {
                    -step
                };
                if matches!(self, ScaleUp | ScaleDown) && edges == [true; 4] {
                    let scale = ((r.w + 2. * d) / r.w)
                        .min((r.h + 2. * d) / r.h)
                        .max(110. / r.w.min(r.h));
                    r.x += r.w * (1. - scale) / 2.;
                    r.y += r.h * (1. - scale) / 2.;
                    r.w *= scale;
                    r.h *= scale;
                } else {
                    let [l, t, right, bottom] = edges.map(|edge| if edge { d } else { 0. });
                    let (x, y) = r.center();
                    r.x -= l;
                    r.y -= t;
                    r.w += l + right;
                    r.h += t + bottom;
                    if r.w < 110. {
                        r.x = x - 55.;
                        r.w = 110.;
                    }
                    if r.h < 110. {
                        r.y = y - 55.;
                        r.h = 110.;
                    }
                }
                r.w = (r.x + r.w).min(a.x + a.w) - r.x.max(a.x);
                r.h = (r.y + r.h).min(a.y + a.h) - r.y.max(a.y);
                r.x = r.x.max(a.x);
                r.y = r.y.max(a.y);
            }
            MoveUp => r.y -= step,
            MoveDown => r.y += step,
            MoveLeft => r.x -= step,
            MoveRight => r.x += step,
            Stash => {
                r.x = if r.center().0 < a.center().0 {
                    work.x - r.w + 20.
                } else {
                    work.x + work.w - 20.
                };
                return r.rounded();
            }
            _ => {}
        }
        r.bounded(a).rounded()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ring_hit_test() {
        assert_eq!(sector(10., 0., 22.), None);
        assert_eq!(sector(-28., 0., 22.), Some(8));
        for (i, (x, y)) in [
            (0., -50.),
            (50., -50.),
            (50., 0.),
            (50., 50.),
            (0., 50.),
            (-50., 50.),
            (-50., 0.),
            (-50., -50.),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(sector(x, y, 22.), Some(i));
        }
    }
    #[test]
    fn odd_sizes_and_negative_origin() {
        let a = Rect::new(-1513., 25., 1513., 921.);
        let place = |act: Action| act.frame(a, a, 9., 20.);
        let (l, r) = (place(Left), place(Right));
        assert_eq!(l.x + l.w + 9., r.x);
        assert_eq!(r.x + r.w, -9.);
        assert_eq!(
            place(LeftThird).x + place(LeftThird).w + 9.,
            place(RightTwo).x
        );
        for action in Action::ALL.iter().filter(|a| a.fraction().is_some()) {
            let f = place(*action);
            assert_eq!(f, f.bounded(a.inset(9.)), "{action:?}");
        }
    }
    #[test]
    fn mac_center_and_stash() {
        let a = Rect::new(0., 20., 1000., 800.);
        let r = Rect::new(0., 20., 600., 400.);
        assert_eq!(
            MacCenter.frame(a, r, 0., 20.),
            Rect::new(200., 120., 600., 400.)
        );
        assert_eq!(Stash.frame(a, r, 0., 20.).x, -580.);
    }
}
