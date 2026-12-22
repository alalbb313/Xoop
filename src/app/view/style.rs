use super::*;
use taffy::prelude::{auto, length, percent};
use taffy::{AlignItems, Dimension, FlexDirection, FlexWrap, JustifyContent, Overflow, Position};

/// Use percentages only for fractions, never for a one-point hairline.
pub struct Relative(f32);
pub fn relative(n: f32) -> Relative {
    Relative(n)
}
pub trait Width {
    fn dimension(self) -> Dimension;
}
impl Width for f32 {
    fn dimension(self) -> Dimension {
        length(self)
    }
}
impl Width for Relative {
    fn dimension(self) -> Dimension {
        percent(self.0)
    }
}

#[derive(Default, Copy, Clone)]
pub(super) struct TextStyle {
    pub size: Option<f32>,
    pub weight: Option<FontWeight>,
    pub line_height: Option<f32>,
    pub color: Option<Rgba>,
    pub align: Option<cpui::Align>,
    pub mono: bool,
    pub truncate: bool,
}
impl TextStyle {
    pub fn inherit(&mut self, parent: TextStyle) {
        self.size = self.size.or(parent.size);
        self.weight = self.weight.or(parent.weight);
        self.line_height = self.line_height.or(parent.line_height);
        self.color = self.color.or(parent.color);
        self.align = self.align.or(parent.align);
        self.mono |= parent.mono;
        self.truncate |= parent.truncate;
    }
    pub fn font(self) -> cpui::Font {
        let px = self.size.unwrap_or(13.);
        let font = if self.mono {
            cpui::Font::mono(px)
        } else {
            cpui::Font::ui(px)
        };
        font.weight(self.weight.unwrap_or_default())
    }
    pub fn height(self) -> f32 {
        self.line_height.unwrap_or(16.)
    }
}

#[derive(Default, Clone, Copy)]
pub struct Hover {
    pub(super) bg: Option<Rgba>,
    pub(super) border: Option<Rgba>,
    pub(super) opacity: Option<f32>,
}
impl Hover {
    pub fn bg(mut self, c: Rgba) -> Self {
        self.bg = Some(c);
        self
    }
    pub fn border_color(mut self, c: Rgba) -> Self {
        self.border = Some(c);
        self
    }
    pub fn visible(self) -> Self {
        self.opacity(1.)
    }
    pub fn opacity(mut self, v: f32) -> Self {
        self.opacity = Some(v);
        self
    }
}

macro_rules! properties {
    ($( $name:ident => $($field:ident).+ = $value:expr; )*) => {
        $(pub fn $name(mut self)->Self {self.$($field).+ = $value;self})*
    };
}

macro_rules! dimensions {
    ($( $name:ident => $($group:ident.$field:ident),+; )*) => {
        $(pub fn $name(mut self,v:Pixels)->Self { $(self.layout.$group.$field = length(v);)+ self})*
    };
}

macro_rules! corners {
    ($($name:ident),+) => {
        $(pub fn $name(mut self,v:Pixels)->Self{ self.visual=self.visual.$name(v);self })*
    };
}

impl Div {
    properties! {
        absolute => layout.position = Position::Absolute;
        relative => layout.position = Position::Relative;
        flex => layout.display = taffy::Display::Flex;
        flex_col => layout.flex_direction = FlexDirection::Column;
        flex_row_reverse => layout.flex_direction = FlexDirection::RowReverse;
        flex_wrap => layout.flex_wrap = FlexWrap::Wrap;
        justify_center => layout.justify_content = JustifyContent::CENTER;
        justify_start => layout.justify_content = JustifyContent::FLEX_START;
        justify_end => layout.justify_content = JustifyContent::FLEX_END;
        justify_between => layout.justify_content = JustifyContent::SPACE_BETWEEN;
        items_center => layout.align_items = AlignItems::CENTER;
        items_end => layout.align_items = AlignItems::FLEX_END;
        self_start => layout.align_self = Some(AlignItems::FLEX_START);
        w_full => layout.size.width = percent(1.);
        h_full => layout.size.height = percent(1.);
        h_auto => layout.size.height = auto();
        min_w_0 => layout.min_size.width = length(0.);
        min_h_0 => layout.min_size.height = length(0.);
        min_h_full => layout.min_size.height = percent(1.);
        inset_0 => layout.inset = length(0.);
        cursor_pointer => cursor = Some(cpui::CursorIcon::Pointer);
        cursor_default => cursor = Some(cpui::CursorIcon::Default);
        cursor_text => cursor = Some(cpui::CursorIcon::Text);
        text_center => text.align = Some(cpui::Align::Center);
        text_right => text.align = Some(cpui::Align::End);
    }
    dimensions! {
        top => inset.top;
        left => inset.left;
        right => inset.right;
        bottom => inset.bottom;
        px => padding.left, padding.right;
        py => padding.top, padding.bottom;
        pl => padding.left;
        pr => padding.right;
        pt => padding.top;
        pb => padding.bottom;
        mx => margin.left,margin.right;
        ml => margin.left;
        mt => margin.top;
        mb => margin.bottom;
        h => size.height;
        min_w => min_size.width;
        min_h => min_size.height;
        max_h => max_size.height;
    }
    corners!(
        rounded, rounded_t, rounded_b, rounded_l, rounded_r, rounded_tl, rounded_tr, rounded_bl,
        rounded_br
    );
    #[cfg(target_os = "macos")]
    pub fn self_end(mut self) -> Self {
        self.layout.align_self = Some(AlignItems::FLEX_END);
        self
    }
    pub fn flex_none(mut self) -> Self {
        self.layout.flex_grow = 0.;
        self.layout.flex_shrink = 0.;
        self.layout.flex_basis = auto();
        self
    }
    pub fn flex_1(mut self) -> Self {
        self.layout.flex_grow = 1.;
        self.layout.flex_shrink = 1.;
        self.layout.flex_basis = percent(0.);
        self
    }
    pub fn p(mut self, n: Pixels) -> Self {
        self.layout.padding = length(n);
        self
    }
    pub fn gap(mut self, n: Pixels) -> Self {
        self.layout.gap = length(n);
        self
    }
    pub fn w(mut self, v: impl Width) -> Self {
        self.layout.size.width = v.dimension();
        self
    }
    pub fn size(self, v: Pixels) -> Self {
        self.w(v).h(v)
    }
    pub fn size_full(self) -> Self {
        self.w_full().h_full()
    }
    pub fn rounded_full(self) -> Self {
        self.rounded(999.)
    }
    pub fn text_size(mut self, sz: f32) -> Self {
        self.text.size = Some(sz);
        self
    }
    pub fn text_color(mut self, c: Rgba) -> Self {
        self.text.color = Some(c);
        self
    }
    pub fn line_height(mut self, v: f32) -> Self {
        self.text.line_height = Some(v);
        self
    }
    pub fn font_weight(mut self, v: FontWeight) -> Self {
        self.text.weight = Some(v);
        self
    }
    pub fn font_family(mut self, name: &str) -> Self {
        self.text.mono = name == "Menlo";
        self
    }
    pub fn truncate(mut self) -> Self {
        self.text.truncate = true;
        self.min_w_0().overflow_hidden()
    }
    pub fn opacity(mut self, v: f32) -> Self {
        self.visual.opacity = v;
        self
    }
    pub fn invisible(self) -> Self {
        self.opacity(0.)
    }
    pub fn bg(mut self, c: impl Into<Background>) -> Self {
        self.bg = Some(c.into());
        self
    }
    pub fn border_color(mut self, c: Rgba) -> Self {
        self.border = Some(c);
        self
    }
    pub fn border(mut self, n: f32) -> Self {
        self.edges = taffy::Rect {
            left: n,
            right: n,
            top: n,
            bottom: n,
        };
        self.layout.border = length(n);
        self
    }
    pub fn border_1(self) -> Self {
        self.border(1.)
    }
    pub fn border_2(self) -> Self {
        self.border(2.)
    }
    pub fn border_b_1(mut self) -> Self {
        self.layout.border.bottom = length(1.);
        self.edges.bottom = 1.;
        self
    }
    pub fn border_t_1(mut self) -> Self {
        self.layout.border.top = length(1.);
        self.edges.top = 1.;
        self
    }
    pub fn border_r_1(mut self) -> Self {
        self.layout.border.right = length(1.);
        self.edges.right = 1.;
        self
    }
    pub fn overflow_hidden(mut self) -> Self {
        self.layout.overflow = taffy::Point {
            x: Overflow::Hidden,
            y: Overflow::Hidden,
        };
        self.visual.clip = true;
        self
    }
    pub fn overflow_y_scroll(mut self) -> Self {
        self.layout.overflow.y = Overflow::Scroll;
        self.visual.clip = true;
        self
    }
    fn shadow(mut self, blur: f32, y: f32, alpha: f32) -> Self {
        self.visual = self.visual.shadow(blur, y, black().alpha(alpha));
        self
    }
    pub fn shadow_sm(self) -> Self {
        self.shadow(2., 1., 0.19)
    }
    pub fn shadow_md(self) -> Self {
        self.shadow(6., 2., 0.2)
    }
    pub fn shadow_lg(self) -> Self {
        self.shadow(12., 4., 0.22)
    }
    pub fn shadow_xl(self) -> Self {
        self.shadow(22., 7., 0.24)
    }
}
