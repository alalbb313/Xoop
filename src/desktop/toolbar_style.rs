//! Shared by the settings preview and the capture window. Slot indices are
//! stable identifiers in the portable profile, independent of user ordering.
use serde::{Deserialize, Serialize};

pub const ITEMS: usize = 17;
const ORDER: [u8; ITEMS] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
const CANCEL: u8 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct ToolbarStyle {
    pub size: u8,
    pub align: u8,
    pub theme: u8,
    order: [u8; ITEMS],
    hidden: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    video_layout: Option<VideoLayout>,
    pub initial: Initial,
}
impl Default for ToolbarStyle {
    fn default() -> Self {
        Self {
            size: 1,
            align: 0,
            theme: 0,
            order: ORDER,
            hidden: 0,
            video_layout: None,
            initial: Initial::default(),
        }
    }
}

impl ToolbarStyle {
    pub fn slot(self) -> f32 {
        match self.size {
            0 => 48.,
            2 => 38.,
            _ => 42.,
        }
    }
    pub fn dark(self, system: bool) -> bool {
        match self.theme {
            1 => true,
            2 => false,
            _ => system,
        }
    }
    pub fn left(self, x: f32, w: f32, width: f32) -> f32 {
        x + match self.align {
            1 => w - width,
            2 => (w - width) * 0.5,
            _ => 0.,
        }
    }
    pub fn locked(id: u8) -> bool {
        id >= CANCEL
    }
    pub fn enabled(self, id: u8) -> bool {
        Self::locked(id) || self.hidden & (1 << id) == 0
    }
    pub fn toggle(&mut self, id: u8) {
        if !Self::locked(id) {
            self.hidden ^= 1 << id;
        }
    }
    // A duplicated or invalid ID in a manually edited settings file cannot
    // remove Confirm/Cancel or turn into an out-of-bounds button index.
    pub fn order(self) -> [u8; ITEMS] {
        let mut order = self.order;
        order.sort_unstable();
        if order == ORDER { self.order } else { ORDER }
    }
    pub fn move_to(&mut self, source: u8, destination: u8) {
        self.order = self.order();
        let Some(a) = self.order.iter().position(|i| *i == source) else {
            return;
        };
        let Some(b) = self.order.iter().position(|i| *i == destination) else {
            return;
        };
        if a < b {
            self.order[a..=b].rotate_left(1);
        }
        if a > b {
            self.order[b..=a].rotate_right(1);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum ToolbarKind {
    #[default]
    Capture,
    Video,
    Demo,
    Pin,
}

// ToolbarStore kind 3 has thirteen buttons, three dividers and one spare.
// The final two actions keep their stable indices even if moved to the left.
const PIN_ORDER: [u8; ITEMS] = [0, 1, 13, 2, 3, 4, 5, 6, 7, 8, 14, 9, 15, 10, 11, 12, 16];
const PIN_EXTRA: u8 = 16;

// The first 17 slots map to VIDEO_TOOLS. Four movable separators and
// one spare separator are unique to the recording layout. Keep the legacy
// capture/demo order arrays unchanged when loading older profiles.
const VIDEO_ORDER: [u8; 22] = [
    0, 17, 1, 2, 3, 4, 18, 5, 6, 7, 8, 9, 10, 11, 19, 12, 20, 13, 14, 15, 16, 21,
];
const EXTRA: u8 = 21;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
struct VideoLayout {
    order: [u8; 22],
    hidden: u32,
}
impl Default for VideoLayout {
    fn default() -> Self {
        Self {
            order: VIDEO_ORDER,
            hidden: 1 << EXTRA,
        }
    }
}
impl VideoLayout {
    fn normalized(self) -> Self {
        let mut ids = 0u32;
        for id in self.order {
            if id >= VIDEO_ORDER.len() as u8 || ids & (1 << id) != 0 {
                return Self::default();
            }
            ids |= 1 << id;
        }
        self
    }
}
impl ToolbarKind {
    pub fn defaults(self) -> ToolbarStyle {
        if self == Self::Pin {
            ToolbarStyle {
                align: 1,
                order: PIN_ORDER,
                hidden: 1 << PIN_EXTRA,
                ..Default::default()
            }
        } else {
            ToolbarStyle::default()
        }
    }

    pub fn locked(self, id: u8) -> bool {
        match self {
            Self::Pin => matches!(id, 11 | 12),
            Self::Demo => id == 14,
            Self::Video => matches!(id, 1 | 2 | 15 | 16),
            Self::Capture => ToolbarStyle::locked(id),
        }
    }
    pub fn slots(self, style: ToolbarStyle) -> Vec<u8> {
        match self {
            Self::Video => style
                .video_layout
                .unwrap_or_default()
                .normalized()
                .order
                .to_vec(),
            Self::Demo => style.order().into_iter().filter(|&id| id < 15).collect(),
            Self::Pin => style.pin_order().to_vec(),
            Self::Capture => style.order().to_vec(),
        }
    }
    pub fn enabled(self, style: ToolbarStyle, id: u8) -> bool {
        self.locked(id)
            || match self {
                Self::Pin => id <= PIN_EXTRA && style.hidden & (1 << id) == 0,
                Self::Video => {
                    id <= EXTRA
                        && style.video_layout.unwrap_or_default().normalized().hidden & (1 << id)
                            == 0
                }
                _ => style.enabled(id),
            }
    }
    pub fn toggle(self, style: &mut ToolbarStyle, id: u8) {
        if self.locked(id) {
            return;
        }
        if self == Self::Pin {
            if id <= PIN_EXTRA {
                style.order = style.pin_order();
                style.hidden ^= 1 << id;
                if id == PIN_EXTRA && self.enabled(*style, id) && style.order.last() == Some(&id) {
                    style.move_to(id, 10);
                }
            }
        } else if self == Self::Video {
            if id <= EXTRA {
                let mut layout = style.video_layout.unwrap_or_default().normalized();
                layout.hidden ^= 1 << id;
                if id == EXTRA
                    && layout.hidden & (1 << EXTRA) == 0
                    && layout.order.last() == Some(&EXTRA)
                {
                    // Activating the spare in the settings row places it before
                    // Save. Dragging it instead uses the explicit drop target.
                    if let Some(i) = layout.order.iter().position(|&slot| slot == 14) {
                        layout.order[i..].rotate_right(1);
                    }
                }
                style.video_layout = Some(layout);
            }
        } else {
            style.toggle(id)
        }
    }
    pub fn move_to(self, style: &mut ToolbarStyle, from: u8, to: u8) {
        if self == Self::Pin {
            if from <= PIN_EXTRA && to <= PIN_EXTRA {
                style.order = style.pin_order();
                style.move_to(from, to);
                if from == PIN_EXTRA {
                    style.hidden &= !(1 << PIN_EXTRA);
                }
            }
            return;
        }
        if self != Self::Video {
            return style.move_to(from, to);
        }
        let mut layout = style.video_layout.unwrap_or_default().normalized();
        let Some(a) = layout.order.iter().position(|&id| id == from) else {
            return;
        };
        let Some(b) = layout.order.iter().position(|&id| id == to) else {
            return;
        };
        if a < b {
            layout.order[a..=b].rotate_left(1)
        }
        if a > b {
            layout.order[b..=a].rotate_right(1)
        }
        if from == EXTRA {
            layout.hidden &= !(1 << EXTRA)
        }
        style.video_layout = Some(layout);
    }
}
impl ToolbarStyle {
    fn pin_order(self) -> [u8; ITEMS] {
        if self.order() == self.order {
            self.order
        } else {
            PIN_ORDER
        }
    }

    pub fn pin_slots(self, mut append: impl FnMut(usize, bool)) {
        let mut any = false;
        let mut split = false;
        for id in self.pin_order() {
            if !ToolbarKind::Pin.enabled(self, id) {
                continue;
            }
            if id >= 13 {
                split = any;
                continue;
            }
            append(id as usize, split);
            any = true;
            split = false;
        }
    }

    // ToolVideo::resolveSlots uses three separators without a saved
    // layout. ToolbarStore adds the fourth (before annotations) once edited.
    // Collapse adjacent/leading/trailing dividers after hidden slots vanish.
    pub fn video_slots(self, mut append: impl FnMut(usize, bool)) {
        let layout = self.video_layout.unwrap_or_default().normalized();
        let mut any = false;
        let mut split = false;
        for id in layout.order {
            if (id == 18 && self.video_layout.is_none())
                || (!ToolbarKind::Video.locked(id) && layout.hidden & (1 << id) != 0)
            {
                continue;
            }
            if id >= ITEMS as u8 {
                split = any;
                continue;
            }
            append(id as usize, split);
            any = true;
            split = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toolbar_geometry_matches_reference() {
        let mut s = ToolbarStyle::default();
        for (i, (size, x)) in [(48., 10.), (42., 210.), (38., 110.)]
            .into_iter()
            .enumerate()
        {
            s.size = i as u8;
            s.align = i as u8;
            assert_eq!(s.slot(), size);
            assert_eq!(s.left(10., 600., 400.), x);
        }
        assert!(s.dark(true));
        assert!(!s.dark(false));
        s.theme = 1;
        assert!(s.dark(false));
        s.theme = 2;
        assert!(!s.dark(true));
    }
    #[test]
    fn toolbar_reordering_and_visibility_are_independent() {
        let mut s = ToolbarStyle::default();
        s.toggle(0);
        s.move_to(0, 3);
        assert_eq!(&s.order()[..4], &[1, 2, 3, 0]);
        assert!(!s.enabled(0));
        s.move_to(0, 1);
        assert_eq!(s.order(), ORDER);
        for id in 15..=16 {
            s.toggle(id);
            assert!(s.enabled(id));
        }
        s.order = [255; ITEMS];
        assert_eq!(s.order(), ORDER);
    }
}

// ToolInitialDefs: the first item in each strip is the default form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Initial {
    order: [[u8; 6]; 7],
    numbers: [u16; 13],
    // Older profiles used the pen slot for both brushes. Keep the serialized
    // array length and inherit its value until either brush is edited.
    #[serde(skip_serializing_if = "Option::is_none")]
    laser_width: Option<u16>,
    pub cursor: bool,
    // The color well is a separate initial property, not a remembered tool
    // variant. Linking changes only the RGB part, never the opacity.
    pub color: u32,
    pub color_opacity: u8,
    pub color_link: bool,
    #[serde(with = "caption")]
    watermark: [char; 20],
}

mod caption {
    use serde::{Deserialize, Deserializer, Serializer};
    pub(super) fn serialize<S: Serializer>(value: &[char; 20], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&value.iter().take_while(|c| **c != '\0').collect::<String>())
    }
    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[char; 20], D::Error> {
        Ok(parse(&String::deserialize(d)?))
    }
    pub(super) fn parse(text: &str) -> [char; 20] {
        let mut chars = text.chars().filter(|ch| !ch.is_control());
        std::array::from_fn(|_| chars.next().unwrap_or_default())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Property {
    Arrow,
    Line,
    Rect,
    Pen,
    Number,
    Mosaic,
    Highlight,
    Text,
    Patina,
    Watermark,
    Laser,
    Cursor,
}
use Property::*;

const FORM_ORDER: [u8; 6] = [0, 1, 2, 3, 4, 5];
const NUMS: [(&str, u16, u16, u16); 13] = [
    ("线宽", 1, 64, 4),
    ("线宽", 1, 64, 4),
    ("线宽", 1, 64, 4),
    ("线宽", 1, 64, 4),
    ("大小", 6, 200, 24),
    ("强度", 0, 100, 30),
    ("线宽", 1, 64, 4),
    ("字号", 8, 333, 24),
    ("强度", 0, 100, 15),
    ("字号", 12, 200, 25),
    ("边数", 3, 20, 5),
    ("角数", 3, 20, 5),
    ("透明度", 10, 100, 30),
];
impl Default for Initial {
    fn default() -> Self {
        Self {
            order: [FORM_ORDER; 7],
            numbers: NUMS.map(|t| t.3),
            laser_width: None,
            cursor: false,
            color: 0xff272c,
            color_opacity: 100,
            color_link: false,
            watermark: ['\0'; 20],
        }
    }
}

impl Property {
    pub const ALL: [Property; 12] = [
        Cursor, Arrow, Line, Rect, Pen, Laser, Number, Text, Mosaic, Patina, Watermark, Highlight,
    ];
    pub fn name(self) -> &'static str {
        [
            "箭头",
            "标注",
            "形状",
            "画笔",
            "序号",
            "马赛克",
            "高亮",
            "文字",
            "包浆",
            "水印",
            "渐隐画笔",
            "显示光标",
        ][self as usize]
    }
    pub fn choices(self) -> &'static [&'static str] {
        match self {
            Arrow => &["箭头", "大箭头", "趣味箭头", "双箭头", "双向标注"],
            Line => &["尺寸", "气泡", "爆裂", "角度", "放大镜", "波浪线"],
            Rect => &["矩形", "椭圆", "多边形", "星形"],
            Pen => &["画笔", "荧光笔", "软笔"],
            Number => &["数字序号", "字母序号", "表情序号"],
            Mosaic => &["马赛克", "模糊"],
            Highlight => &["矩形", "椭圆"],
            _ => &[],
        }
    }
    pub fn specific(self, form: u8) -> Option<usize> {
        match (self, form) {
            (Rect, 2) => Some(10),
            (Rect, 3) => Some(11),
            (Pen, 1) => Some(12),
            _ => None,
        }
    }
    pub fn key(self) -> usize {
        if self == Laser {
            NUMS.len()
        } else {
            self as usize
        }
    }
    pub fn slot(self, demo: bool) -> Option<u8> {
        let id = match self {
            Cursor if !demo => 0,
            Rect => 1,
            Arrow | Line => 2,
            Pen => 3,
            Text => 4,
            Number => 5,
            Mosaic | Highlight | Watermark | Patina => 6,
            Laser if demo => return Some(9),
            _ => return None,
        };
        Some(id + demo as u8)
    }
}
impl Initial {
    pub fn forms(&self, tool: Property) -> [u8; 6] {
        let Some(&order) = self.order.get(tool as usize) else {
            return FORM_ORDER;
        };
        let count = tool.choices().len();
        let mut sorted = order;
        sorted[..count].sort_unstable();
        if sorted[..count] == FORM_ORDER[..count] {
            order
        } else {
            FORM_ORDER
        }
    }
    pub fn form(&self, tool: Property) -> u8 {
        self.forms(tool)[0]
    }
    pub fn reorder(&mut self, tool: Property, src: usize, dst: usize) {
        let count = tool.choices().len();
        if src >= count || dst >= count {
            return;
        }
        let mut order = self.forms(tool);
        if src < dst {
            order[src..=dst].rotate_left(1);
        }
        if src > dst {
            order[dst..=src].rotate_right(1);
        }
        self.order[tool as usize] = order;
    }
    pub fn info(&self, key: usize) -> (&'static str, u32, u32, u32) {
        let (index, value) = if key == Laser.key() {
            (
                Pen.key(),
                self.laser_width.unwrap_or(self.numbers[Pen.key()]),
            )
        } else {
            (key, self.numbers[key])
        };
        let (label, min, max, _) = NUMS[index];
        (label, value.clamp(min, max).into(), min.into(), max.into())
    }
    pub fn set(&mut self, key: usize, value: u32) {
        let (_, _, lo, hi) = self.info(key);
        let value = value.clamp(lo, hi) as u16;
        if key == Laser.key() {
            self.laser_width = Some(value);
        } else {
            if key == Pen.key() {
                self.laser_width.get_or_insert(self.numbers[key]);
            }
            self.numbers[key] = value;
        }
    }
    pub fn value(&self, tool: Property) -> f32 {
        self.info(tool.key()).1 as f32
    }
    pub fn text(&self) -> String {
        self.watermark.iter().take_while(|c| **c != '\0').collect()
    }
    pub fn set_text(&mut self, text: &str) {
        self.watermark = caption::parse(text);
    }
}

#[cfg(test)]
mod initial_tests {
    use super::*;
    #[test]
    fn legacy_defaults_and_reordered_properties_survive_save() {
        let mut t: ToolbarStyle = serde_json::from_str("{}").unwrap();
        assert_eq!(t.initial, Initial::default());
        t.initial.reorder(Rect, 2, 0);
        t.initial.set(10, 33);
        t.initial.set(Pen.key(), 15);
        t.initial.set_text("水印\n测试🌙");
        let s = serde_json::to_string(&t).unwrap();
        let stored: ToolbarStyle = serde_json::from_str(&s).unwrap();
        assert_eq!(stored.initial.forms(Rect)[..4], [2, 0, 1, 3]);
        assert_eq!(stored.initial.info(10).1, 20);
        assert_eq!(stored.initial.value(Pen), 15.);
        assert_eq!(stored.initial.value(Laser), 4.);
        assert_eq!(stored.initial.text(), "水印测试🌙");
    }

    #[test]
    fn legacy_pen_width_is_inherited_until_the_two_brushes_are_edited() {
        let mut old = serde_json::to_value(Initial::default()).unwrap();
        old["numbers"][Pen.key()] = 17.into();
        let mut initial: Initial = serde_json::from_value(old).unwrap();
        assert_eq!(initial.value(Laser), 17.);
        initial.set(Pen.key(), 5);
        assert_eq!(initial.value(Laser), 17.);
        initial.set(Laser.key(), 24);
        let saved = serde_json::to_string(&initial).unwrap();
        let reloaded: Initial = serde_json::from_str(&saved).unwrap();
        assert_eq!((reloaded.value(Pen), reloaded.value(Laser)), (5., 24.));
    }
}

#[cfg(test)]
mod recording_layout_tests {
    use super::*;
    #[test]
    fn pin_layout_has_its_own_separators_and_keeps_confirm_cancel() {
        let mode = ToolbarKind::Pin;
        let mut style = mode.defaults();
        let slots = |s: ToolbarStyle| {
            let mut list = Vec::new();
            s.pin_slots(|id, split| list.push((id, split)));
            list
        };
        assert_eq!(slots(style).len(), 13);
        assert_eq!(
            slots(style)
                .into_iter()
                .filter(|v| v.1)
                .map(|v| v.0)
                .collect::<Vec<_>>(),
            [2, 9, 10]
        );
        mode.move_to(&mut style, 10, 0);
        mode.toggle(&mut style, 1);
        mode.toggle(&mut style, 11);
        mode.toggle(&mut style, 12);
        mode.move_to(&mut style, PIN_EXTRA, 5);
        let resolved = slots(style);
        assert_eq!(resolved[0], (10, false));
        assert!(resolved.contains(&(5, true)));
        assert!(!resolved.iter().any(|v| v.0 == 1));
        assert!(resolved.iter().any(|v| v.0 == 11) && resolved.iter().any(|v| v.0 == 12));
        assert_eq!(
            slots(serde_json::from_str(&serde_json::to_string(&style).unwrap()).unwrap()),
            resolved
        );
        style.order = [255; ITEMS];
        assert_eq!(mode.slots(style), PIN_ORDER);
    }
    #[test]
    fn recording_separators_locking_and_persistence() {
        let mode = ToolbarKind::Video;
        let mut style = ToolbarStyle::default();
        let resolve = |s: ToolbarStyle| {
            let mut list = Vec::new();
            s.video_slots(|id, split| list.push((id, split)));
            list
        };
        let original = resolve(style);
        assert_eq!(original.len(), ITEMS);
        assert_eq!(original.iter().filter(|(_, split)| *split).count(), 3);
        for id in [1, 2, 15, 16] {
            mode.toggle(&mut style, id)
        }
        assert_eq!(resolve(style), original);
        mode.toggle(&mut style, 3);
        mode.move_to(&mut style, 13, 0);
        mode.move_to(&mut style, EXTRA, 10);
        let result = resolve(style);
        assert_eq!(result[0], (13, false));
        assert!(result.contains(&(10, true)));
        assert!(!result.iter().any(|&(id, _)| id == 3));
        let serialized = serde_json::to_string(&style).unwrap();
        assert_eq!(resolve(serde_json::from_str(&serialized).unwrap()), result);
        style.video_layout.as_mut().unwrap().order = [255; 22];
        let fallback = resolve(style);
        assert_eq!(fallback.len(), ITEMS);
        assert!(fallback.iter().any(|&(id, _)| id == 15));
    }
}
