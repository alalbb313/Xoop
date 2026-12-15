use super::*;

pub(in crate::app) use crate::config::ICON_UNLOCKS as UNLOCKS;
// A single order for the unlock grid, embedded fallback images and Dock catalog.
macro_rules! icon_set {
    ($($name:literal),+ $(,)?) => {
        const ICONS: [(&str, &[u8]); UNLOCKS.len()] = [
            $((concat!("AppIcon-", $name), include_bytes!(concat!("../../../assets/icons/", $name, ".png")))),+
        ];
    };
}
icon_set!(
    "Classic",
    "Holo",
    "Rose Pine",
    "Meta Loop",
    "Keycap",
    "White",
    "Black",
    "Daylight",
    "Neon",
    "Synthwave Sunset",
    "Black Hole",
    "Summer",
    "Loop Master",
);

pub(in crate::app) fn icon_bytes(index: usize) -> &'static [u8] {
    ICONS.get(index).unwrap_or(&ICONS[0]).1
}

#[cfg(target_os = "macos")]
pub(in crate::app) fn icon_asset(index: usize) -> &'static str {
    ICONS.get(index).unwrap_or(&ICONS[0]).0
}

#[cfg(not(target_os = "macos"))]
pub(super) fn app_image(index: usize, points: f32) -> Img {
    use std::sync::OnceLock;
    static CACHE: [OnceLock<Arc<Image>>; 13] = [const { OnceLock::new() }; 13];
    let cached = CACHE[index].get_or_init(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            icon_bytes(index).to_vec(),
        ))
    });
    img(cached.clone()).size(px(points))
}

#[cfg(target_os = "macos")]
pub(super) fn app_image(index: usize, points: f32) -> Img {
    use std::{cell::RefCell, collections::HashMap};
    type Cache = HashMap<(usize, u32, u8), Arc<RenderImage>>;
    thread_local! { static ICON_CACHE: RefCell<Cache> = RefCell::default(); }

    // The image source runs on the window thread, including when a window is
    // moved between displays. Resolve the appropriate AppKit representation
    // once per size and appearance, outside the cache borrow.
    img(move |w: &mut Window, cx: &mut App| {
        let pixels = (points * w.scale_factor()).round() as u32;
        let appearance = w.appearance();
        let key = (index, pixels, appearance as u8);
        if let Some(rendered) = ICON_CACHE.with_borrow(|icons| icons.get(&key).cloned()) {
            return Some(Ok(rendered));
        }

        let icon = catalog_icon(index, pixels, appearance)
            .unwrap_or_else(|| Image::from_bytes(ImageFormat::Png, icon_bytes(index).to_vec()));
        let rendered = icon
            .to_image_data(cx.svg_renderer())
            .map_err(ImageCacheError::from);
        if let Ok(image) = &rendered {
            ICON_CACHE.with_borrow_mut(|icons| icons.insert(key, image.clone()));
        }
        Some(rendered)
    })
    .size(px(points))
}

#[cfg(target_os = "macos")]
fn catalog_icon(index: usize, pixels: u32, appearance: WindowAppearance) -> Option<Image> {
    use block2::{RcBlock, StackBlock};
    use objc2::runtime::Bool;
    use objc2_app_kit::{
        NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSAppearanceNameVibrantDark,
        NSAppearanceNameVibrantLight, NSBitmapImageFileType, NSBitmapImageRep,
        NSCompositingOperation, NSImage,
    };
    use objc2_core_foundation::{CGRect, CGSize};
    use objc2_foundation::{NSDictionary, NSString};
    use std::cell::Cell;

    // SAFETY: These four immutable AppKit constants exist on macOS 13+.
    let name = unsafe {
        match appearance {
            WindowAppearance::Light => NSAppearanceNameAqua,
            WindowAppearance::Dark => NSAppearanceNameDarkAqua,
            WindowAppearance::VibrantLight => NSAppearanceNameVibrantLight,
            WindowAppearance::VibrantDark => NSAppearanceNameVibrantDark,
        }
    };
    let appearance = NSAppearance::appearanceNamed(name)?;
    let icon = NSImage::imageNamed(&NSString::from_str(icon_asset(index)))?;
    let draw = RcBlock::new(move |rect: CGRect| {
        icon.drawInRect_fromRect_operation_fraction(
            rect,
            CGRect::ZERO,
            NSCompositingOperation::SourceOver,
            1.,
        );
        Bool::YES
    });
    let target = NSImage::imageWithSize_flipped_drawingHandler(
        CGSize::new(pixels.into(), pixels.into()),
        false,
        &draw,
    );
    let data = Cell::new(None);
    appearance.performAsCurrentDrawingAppearance(&StackBlock::new(|| {
        data.set(target.TIFFRepresentation());
    }));
    let rep = NSBitmapImageRep::imageRepWithData(data.into_inner()?.as_ref())?;
    // SAFETY: No custom bitmap properties are supplied.
    let png = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())?
    };
    Some(Image::from_bytes(ImageFormat::Png, png.to_vec()))
}

fn tahoe() -> bool {
    #[cfg(target_os = "macos")]
    return objc2::available!(macos = 26.0);
    #[cfg(not(target_os = "macos"))]
    false
}

pub(super) const LOCKED_MESSAGES: [&str; 28] = [
    "你还没拥有它呢！",
    "你以为自己有多大权力，还想看这些绝密图标？",
    "耐心是一种美德，也是获得这个图标的关键。",
    "这东西被锁住了，可是你的潜力没有！",
    "继续环绕，速速将此图标收入囊中！",
    "保密工作进行中，敬请期待！",
    "有些东西值得更久的等待，难道不是吗？",
    "现在还不行，但是比昨天的你更接近了！",
    "解锁这个图标的奥义全在于花点时间环绕。",
    "精美的图标正如美酒，需要时间的品尝。",
    "保持好奇心！收入手掌心！",
    "落实优良作风，打通图标奖励链路。",
    "这个图标被预留给那些最勤奋的环绕者了。",
    "路漫漫其修远兮，吾将拿下此图标。",
    "天赐良机，图标浮现。",
    "保持耐心，年轻的沙门！图标即在不远处。",
    "千里之行，始于环绕。",
    "每次环绕都带你向着那宝藏更进一步！",
    "此锁长眠，无绕不醒。",
    "环绕、环绕、环绕！用毅力浇筑成功之门的钥匙！",
    "这些图标并不是简简单单被解锁了而已；他们是被你挣得的，用一次次的环绕。",
    "随着环绕次数增加，你的图标收集也在增加！",
    "图标似谜，环绕即是谜底。",
    "只有坚持环绕的你才有资格获得这些图标。",
    "环绕吧，绕过障碍！奖励就在不远处！",
    "每次环绕都为图标的生长施肥。",
    "有如月相，图标在不断的环绕中若隐若现。",
    "图标静待，隐匿于环绕所织成的面纱之后。",
];

// Present each localized message once before shuffling the next set.
fn locked_message() -> usize {
    use std::{
        cell::RefCell,
        hash::{BuildHasher, RandomState},
    };
    thread_local! {
        static PENDING: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    }
    PENDING.with_borrow_mut(|pending| {
        if pending.is_empty() {
            pending.extend(0..LOCKED_MESSAGES.len());
            let random = RandomState::new();
            pending.sort_by_cached_key(|&i| random.hash_one(i));
        }
        pending.pop().unwrap_or_default()
    })
}

struct ThemeHint(&'static str, bool);
impl Render for ThemeHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(rgb(if self.1 { 0x38393d } else { 0xffffff }))
            .text_color(rgb(if self.1 { 0xe7e7e8 } else { 0x202026 }))
            .border_1()
            .border_color(rgba(0xffffff1a))
            .rounded(px(9.))
            .text_size(px(13.))
            .p(px(8.))
            .shadow_md()
            .child(self.0)
    }
}

const EYEDROPPER: &str = "M3 21l1-5L15 5l4 4L8 20Zm8-15 7 7M15 5l2-2q3-3 5 1l-4 5";

impl Settings {
    fn help_dot(&self, message: &'static str) -> Div {
        let dark = self.cfg.dark;
        div().absolute().size(px(12.)).child(
            center()
                .id(message)
                .size_full()
                .child(div().size(px(4.)).rounded_full().bg(self.accent()))
                .tooltip(move |_, cx| cx.new(|_| ThemeHint(message, dark)).into()),
        )
    }

    // Luminare rounds only those corners that meet the outer section.
    fn picker_cell(&self, active: bool, top_left: bool, top_right: bool) -> Div {
        center()
            .flex_1()
            .relative()
            .rounded(px(2.))
            .when(top_left, |d| d.rounded_tl(px(8.)))
            .when(top_right, |d| d.rounded_tr(px(8.)))
            .border_1()
            // GPUI snaps border widths to whole device pixels. Layer the half
            // pixel highlight over the inside edge to match the picker stroke.
            .when(active, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(1.))
                        .when(top_left, |d| d.rounded_tl(px(7.)))
                        .when(top_right, |d| d.rounded_tr(px(7.)))
                        .border_1()
                        .border_color(self.accent().alpha(0.5)),
                )
            })
            .border_color(if active { self.accent() } else { self.line() })
            .bg(if active {
                self.accent().blend(self.fill().alpha(0.22)).alpha(0.19)
            } else {
                self.fill()
            })
    }

    pub(super) fn icon_page(&self, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let mut grid = self.group().p(px(4.)).gap(px(4.));
        let next = UNLOCKS.iter().position(|&n| n > c.times_looped);
        for row in 0..4 {
            let mut line = div().flex().gap(px(4.));
            for col in 0..4 {
                let i = row * 4 + col;
                let mut cell = self
                    .picker_cell(c.icon == i, i == 0, i == 3)
                    .h(px(86.))
                    .flex_col()
                    .when(i == 12, |d| d.rounded_bl(px(8.)))
                    .when(i == 15, |d| d.rounded_br(px(8.)));
                let Some(&threshold) = UNLOCKS.get(i) else {
                    line = line.child(cell.bg(rgba(0)));
                    continue;
                };
                if c.icon_unlocked(i) {
                    cell = cell.child(app_image(i, 66.));
                    if ICONS[i].0 == "AppIcon-Classic" && tahoe() {
                        cell = cell.child(
                            self.help_dot("支持macOS Tahoe液态玻璃效果")
                                .right(px(1.))
                                .top(px(1.)),
                        );
                    }
                } else {
                    let lock =
                        "M7 10V7a5 5 0 0 1 10 0v3M6 10h12q2 0 2 2v8q0 2-2 2H6q-2 0-2-2v-8q0-2 2-2Z";
                    cell = cell
                        .opacity(0.5)
                        .gap(px(1.))
                        .child(symbol(
                            "lock",
                            lock,
                            if c.dark { 0xbebfc2 } else { 0x68686b },
                            13.,
                        ))
                        .child(
                            self.caption(if next == Some(i) {
                                format!("还需环绕{}次", threshold - c.times_looped)
                            } else {
                                "未解锁".into()
                            })
                            .text_size(px(10.))
                            .line_height(px(12.)),
                        );
                }
                let hover = self.selection();
                line = line.child(
                    cell.id(("icon", i))
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if s.cfg.select_icon(i) {
                                s.save(cx)
                            } else {
                                s.open(Sheet::Locked(locked_message()));
                                cx.notify()
                            }
                        })),
                );
            }
            grid = grid.child(line);
        }
        let options = self.rows([
            #[cfg(target_os = "macos")]
            self.toggle(
                "在程序坞中显示",
                c.show_dock,
                |c| c.show_dock = !c.show_dock,
                cx,
            ),
            self.toggle(
                "在解锁新图标时发送通知",
                c.notify_unlock,
                |c| c.notify_unlock = !c.notify_unlock,
                cx,
            ),
        ]);
        column().child(grid).child(self.section("选项", options))
    }

    pub(super) fn accent_page(&self, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let mode = if c.system_accent {
            0
        } else if c.wallpaper_accent {
            1
        } else {
            2
        };
        let mut picker = div().p(px(4.)).flex().gap(px(4.));
        for (i, (title, name, path)) in [
            (
                "系统",
                "apple.logo",
                "M12 3a9 9 0 1 0 .1 0M12 3v18M15 5v14M18 7v10",
            ),
            (
                "墙纸",
                "photo",
                "M3 4h18v16H3z M4 17l5-6 4 4 3-3 5 5 M16 7a1 1 0 1 0 .1 0",
            ),
            ("自定义", "eyedropper.halffull", EYEDROPPER),
        ]
        .into_iter()
        .enumerate()
        {
            let hover = self.selection();
            picker = picker.child(
                self.picker_cell(i == mode, i == 0, i == 2)
                    .id(("mode", i))
                    .h(px(90.))
                    .flex_col()
                    .gap(px(6.))
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .child(symbol(
                        name,
                        path,
                        if c.dark { 0xe7e7e8 } else { 0x2a2a2d },
                        16.,
                    ))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(px(18.))
                            .child(title),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.ui.color = None;
                        s.cfg.system_accent = i == 0;
                        s.cfg.wallpaper_accent = i == 1;
                        s.save(cx)
                    })),
            );
        }
        let mut options = self.rows([
            picker,
            self.toggle("渐变", c.gradient, |c| c.gradient = !c.gradient, cx),
        ]);
        if mode == 1 {
            let sync = self
                .button("match-wallpaper", "同步墙纸", cx, |s, cx| {
                    if s.ui.wallpaper_synced {
                        return;
                    }
                    #[cfg(target_os = "macos")]
                    let refreshed = crate::wallpaper::refresh().is_some();
                    #[cfg(not(target_os = "macos"))]
                    let refreshed = false;
                    if !refreshed {
                        s.open(Sheet::Message("无法读取桌面墙纸。"));
                        return;
                    }
                    s.ui.wallpaper_synced = true;
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(2))
                            .await;
                        let _ = this.update(cx, |s, cx| {
                            s.ui.wallpaper_synced = false;
                            cx.notify();
                        });
                    })
                    .detach();
                })
                .when(self.ui.wallpaper_synced, |d| {
                    d.gap(px(6.))
                        .child(div().text_color(rgb(0x30d158)).child("✓"))
                });
            options = options
                .child(self.separator())
                .child(div().p(px(4.)).flex().child(sync));
        }
        let mut view = column().child(options);
        if mode == 2 {
            let mut colors = self.group().child(self.color_well(0, cx));
            if c.gradient {
                colors = colors.child(self.separator()).child(self.color_well(1, cx));
            }
            view = view.child(self.section("颜色", colors))
        }
        view
    }

    pub(super) fn preview_page(&self, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let mut v = vec![
            self.toggle(
                "在环绕窗口时显示预览",
                c.preview,
                |c| {
                    c.preview = !c.preview;
                    if !c.preview {
                        c.move_cursor = false;
                    }
                },
                cx,
            )
            .when(!c.preview, |d| {
                d.relative().child(
                    self.help_dot("窗口贴靠将仍然使用预览。")
                        .left(px(143.))
                        .top(px(4.)),
                )
            }),
            self.slider(Slider::Inset, cx),
        ];
        if !tahoe() {
            v.push(self.slider(Slider::Corner, cx));
        }
        v.push(self.slider(Slider::Border, cx));
        let mut view = column().child(self.rows(v));
        if tahoe() {
            let corners = self.rows([
                self.toggle(
                    "优先使用已选窗口的圆角半径",
                    c.match_corner,
                    |c| c.match_corner = !c.match_corner,
                    cx,
                ),
                self.slider(Slider::Corner, cx),
            ]);
            view = view.child(self.section("圆角半径", corners));
        }
        let bg = self.rows([
            self.toggle(
                "Enable blur",
                c.blur,
                |c| {
                    c.blur = !c.blur;
                    c.background_style = 1;
                },
                cx,
            ),
            self.slider(Slider::Opacity, cx),
        ]);
        view.child(self.section("Background", bg))
    }

    pub(super) fn radial_page(&self, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let mut rows = vec![self.toggle("环形菜单", c.radial, |c| c.radial = !c.radial, cx)];
        for slider in [Slider::Radius, Slider::Thickness] {
            let control = self.slider(slider, cx);
            rows.push(if c.radial {
                control
            } else {
                div()
                    .relative()
                    .opacity(0.5)
                    .child(control)
                    .child(div().absolute().inset_0().block_mouse_except_scroll())
            });
        }
        let mut view = column().child(self.rows(rows));
        if c.custom_radial {
            let mut list = self.group().child(self.toolbar(cx));
            for (i, cycle) in c.cycles.iter().enumerate() {
                use Action::*;
                let name = match cycle.as_slice() {
                    [Top, TopThird, TopTwo] => "顶部循环",
                    [Right, RightThird, RightTwo] => "右侧循环",
                    [Bottom, BottomThird, BottomTwo] => "底部循环",
                    [Left, LeftThird, LeftTwo] => "左侧循环",
                    [Maximize, MacCenter] => "最大化 + macOS屏幕中心",
                    [action] => Self::key_action_label(*action),
                    _ => "循环",
                };
                let settings = match cycle.as_slice() {
                    [Custom] => Some((
                        Sheet::Frame,
                        "slider.horizontal.3",
                        "M2 5h20M2 12h20M2 19h20M8 3v4M16 10v4M8 17v4",
                    )),
                    [a] if *a != Cycle => None,
                    _ => Some((
                        Sheet::Cycle,
                        "repeat",
                        "M3 11q0-6 6-6h10l-3-3M21 13q0 6-6 6H5l3 3",
                    )),
                };
                let hover = self.fill();
                let row = self
                    .list_item(i, cx)
                    .gap(px(8.))
                    .child(
                        div()
                            .id(("slot", i))
                            .flex()
                            .items_center()
                            .h(px(26.))
                            .gap(px(8.))
                            .rounded(px(7.))
                            .px(px(4.))
                            .ml(px(-4.))
                            .hover(move |d| d.bg(hover))
                            .child(self.binding_icon(c.cycle(i)[0]))
                            .child(div().truncate().child(name))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                cx.stop_propagation();
                                s.focus_sector(i);
                                s.open(Sheet::Action(Target::Ring(i)));
                                cx.notify();
                            })),
                    )
                    .when_some(settings, |row, (sheet, icon, path)| {
                        row.child(
                            center()
                                .id(("configure-slot", i))
                                .size(px(20.))
                                .child(symbol(
                                    icon,
                                    path,
                                    if c.dark { 0xb6b6b7 } else { 0x65656a },
                                    15.,
                                ))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    cx.stop_propagation();
                                    s.focus_sector(i);
                                    s.open(sheet);
                                    cx.notify();
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .children([true, false].map(|up| {
                        self.move_button(i, up, false, cx)
                            .size(px(27.))
                            .bg(self.fill())
                            .border_1()
                            .border_color(self.line())
                    }));
                list = list.child(self.separator()).child(row);
            }
            view = view
                .child(self.section("Actions", list))
                .child(self.caption("Left-click to step through cycle actions."))
        }
        view
    }
}

// Hex entry and the color well share the same transaction. Hue is kept even
// for black and gray so dragging the saturation handle back restores the hue.
pub(super) struct ColorEdit {
    slot: usize,
    picker: bool,
    channel: Option<usize>,
    draft: String,
    original: Option<u32>,
    hue: f32,
    saturation: f32,
    brightness: f32,
}

impl ColorEdit {
    fn new(slot: usize, color: u32, original: Option<u32>, picker: bool) -> Self {
        let c = rgb(color);
        let brightness = c.r.max(c.g).max(c.b);
        let saturation = if brightness == 0. {
            0.
        } else {
            1. - c.r.min(c.g).min(c.b) / brightness
        };
        Self {
            slot,
            picker,
            channel: None,
            draft: String::new(),
            original,
            hue: Hsla::from(c).h,
            saturation,
            brightness,
        }
    }

    fn rgb(&self) -> u32 {
        let pure = Rgba::from(hsla(self.hue, 1., 0.5, 1.));
        let component = |v| {
            let v: f32 = self.brightness * (1. - self.saturation * (1. - v));
            (v * 255.).round() as u32
        };
        component(pure.r) << 16 | component(pure.g) << 8 | component(pure.b)
    }

    fn value(&self) -> Option<u32> {
        if let Some(channel) = self.channel {
            let byte = self.draft.parse::<u8>().ok()?;
            let shift = (2 - channel) * 8;
            Some((self.rgb() & !(255 << shift)) | (u32::from(byte) << shift))
        } else {
            let hex = self.draft.trim().trim_start_matches('#');
            match hex.len() {
                6 => u32::from_str_radix(hex, 16).ok(),
                3 => {
                    let n = u32::from_str_radix(hex, 16).ok()?;
                    Some(((n & 0xf00) << 8 | (n & 0xf0) << 4 | (n & 0xf)) * 17)
                }
                _ => None,
            }
        }
    }
}

impl Settings {
    fn finish_color(&mut self, cancel: bool, cx: &mut Cx) {
        let Some(edit) = self.ui.color.take() else {
            return;
        };
        let value = if cancel {
            edit.original
        } else {
            edit.value().or(self.cfg.custom_colors[edit.slot])
        };
        if value != self.cfg.custom_colors[edit.slot] || value != edit.original {
            self.cfg.custom_colors[edit.slot] = value;
            self.save(cx);
        }
        cx.notify();
    }

    pub(super) fn color_key(&mut self, e: &KeyDownEvent, cx: &mut Cx) -> bool {
        let Some(edit) = self.ui.color.as_mut() else {
            return false;
        };
        let k = e.keystroke.key.as_str();
        let mods = e.keystroke.modifiers;
        let shortcut = mods.control || mods.platform;
        let channel = edit.channel.is_some();
        if edit.picker && !channel && !matches!(k, "escape" | "enter") {
            return true;
        }
        let valid = |c: char| {
            if channel {
                c.is_ascii_digit()
            } else {
                c.is_ascii_hexdigit()
            }
        };
        let limit = if channel { 3 } else { 6 };
        match k {
            "escape" | "enter" => self.finish_color(k == "escape", cx),
            "backspace" | "delete" => {
                edit.draft.pop();
            }
            "a" if shortcut => edit.draft.clear(),
            "c" if shortcut => {
                let text = if !edit.draft.is_empty() {
                    edit.draft.clone()
                } else if let Some(i) = edit.channel {
                    ((edit.rgb() >> (16 - 8 * i)) & 255).to_string()
                } else {
                    format!("#{:06x}", edit.rgb())
                };
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            "v" if shortcut => {
                if let Some(text) = cx.read_from_clipboard().and_then(|v| v.text()) {
                    let text = text.trim().trim_start_matches('#');
                    if text.len() <= limit && text.chars().all(valid) {
                        edit.draft = text.to_ascii_lowercase();
                    }
                }
            }
            _ if k.len() == 1 && edit.draft.len() < limit && k.chars().all(valid) => {
                edit.draft.push_str(k);
            }
            _ => {}
        }
        cx.notify();
        true
    }

    fn color_well(&self, slot: usize, cx: &mut Cx) -> Div {
        let c = &self.cfg;
        let color = c.custom_colors[slot].unwrap_or(
            COLORS[if slot == 0 {
                c.accent
            } else {
                c.gradient_color
            }],
        );
        let current = self.ui.color.as_ref().filter(|edit| edit.slot == slot);
        let name = match current {
            Some(edit) if !edit.picker => format!("#{}│", edit.draft),
            _ => format!("#{color:06x}"),
        };
        let field = div()
            .id(("color-hex", slot))
            .flex()
            .items_center()
            .h_full()
            .flex_1()
            .cursor_text()
            .pl(px(8.))
            .font_family("Menlo")
            .child(name)
            .on_click(cx.listener(move |s, _, _, cx| {
                s.ui.color = Some(ColorEdit::new(
                    slot,
                    color,
                    s.cfg.custom_colors[slot],
                    false,
                ));
                cx.notify();
            }))
            .when(current.is_some_and(|edit| !edit.picker), |d| {
                d.on_mouse_down_out(cx.listener(|s, _, _, cx| s.finish_color(false, cx)))
            });
        let well = center()
            .id(("color-well", slot))
            .size(px(30.))
            .rounded(px(8.))
            .cursor_pointer()
            .bg(self.fill())
            .border_1()
            .border_color(self.line())
            .child(div().size(px(22.)).rounded(px(4.)).bg(rgb(color)))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.ui.color = Some(ColorEdit::new(slot, color, s.cfg.custom_colors[slot], true));
                cx.notify();
            }));
        let mut row = self.row().px(px(4.)).relative().child(field).child(well);
        if let Some(edit) = current.filter(|edit| edit.picker) {
            row = row.child(deferred(self.color_picker(edit, cx)).with_priority(2));
        }
        row
    }

    fn color_picker(&self, edit: &ColorEdit, cx: &mut Cx) -> Div {
        let mut inputs = div().flex().gap(px(4.));
        for (i, title) in ["红色", "绿色", "蓝色"].into_iter().enumerate() {
            let value = if edit.channel == Some(i) {
                format!("{}│", edit.draft)
            } else {
                ((edit.rgb() >> (16 - 8 * i)) & 255).to_string()
            };
            inputs = inputs.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap(px(4.))
                    .child(self.caption(title))
                    .child(
                        center()
                            .id(("color-channel", i))
                            .h(px(30.))
                            .rounded(px(8.))
                            .cursor_text()
                            .bg(self.fill())
                            .border_1()
                            .border_color(if edit.channel == Some(i) {
                                self.accent()
                            } else {
                                self.line()
                            })
                            .child(value)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(edit) = s.ui.color.as_mut() {
                                    if let Some(rgb) = edit.value() {
                                        s.cfg.custom_colors[edit.slot] = Some(rgb);
                                        *edit = ColorEdit::new(edit.slot, rgb, edit.original, true);
                                    }
                                    edit.channel = Some(i);
                                    edit.draft.clear();
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        #[cfg(target_os = "macos")]
        {
            inputs = inputs.child(
                center()
                    .id("color-sample")
                    .size(px(30.))
                    .self_end()
                    .cursor_pointer()
                    .bg(self.fill())
                    .rounded(px(8.))
                    .child(symbol(
                        "eyedropper.halffull",
                        EYEDROPPER,
                        if self.cfg.dark { 0xe7e7e8 } else { 0x2a2a2d },
                        16.,
                    ))
                    .on_click(cx.listener(|s, _, _, cx| s.sample_color(cx))),
            );
        }
        stack()
            .absolute()
            .top(px(40.))
            .right(px(0.))
            .w(px(276.))
            .p(px(8.))
            .rounded(px(20.))
            .bg(self.tone(0xf1f1f2, 0x44464a))
            .gap(px(8.))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|s, _, _, cx| s.finish_color(false, cx)))
            .child(
                self.group()
                    .p(px(4.))
                    .gap(px(2.))
                    .child(self.color_track(edit, false, cx))
                    .child(self.color_track(edit, true, cx)),
            )
            .child(inputs)
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(
                        self.button("cancel-color", "取消", cx, |s, cx| {
                            s.finish_color(true, cx)
                        })
                        .text_color(rgb(0xff453a)),
                    )
                    .child(self.button("apply-color", "完成", cx, |s, cx| {
                        s.finish_color(false, cx)
                    })),
            )
    }

    fn color_track(&self, edit: &ColorEdit, hue: bool, cx: &mut Cx) -> Div {
        use std::{cell::Cell, rc::Rc};
        const WIDTH: f32 = 250.;
        let height = if hue { 16. } else { 128. };
        let mut track = div()
            .relative()
            .w(px(WIDTH))
            .h(px(height))
            .rounded(px(6.))
            .overflow_hidden();
        let pure = |h| hsla(h, 1., 0.5, 1.);
        if hue {
            track = track.flex();
            for i in 0..6 {
                track = track.child(div().flex_1().h_full().bg(linear_gradient(
                    90.,
                    linear_color_stop(pure(i as f32 / 6.), 0.),
                    linear_color_stop(pure((i + 1) as f32 / 6.), 1.),
                )));
            }
        } else {
            track = track
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(white(), 0.),
                    linear_color_stop(pure(edit.hue), 1.),
                ))
                .child(div().absolute().inset_0().bg(linear_gradient(
                    180.,
                    linear_color_stop(rgba(0), 0.),
                    linear_color_stop(black(), 1.),
                )));
        }
        let (x, y) = if hue {
            (edit.hue, 0.5)
        } else {
            (edit.saturation, 1. - edit.brightness)
        };
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let down = bounds.clone();
        let drag = bounds.clone();
        div()
            .relative()
            .child(track)
            .child(
                div()
                    .absolute()
                    .left(px(x * WIDTH - 6.))
                    .top(px(y * height - 6.))
                    .size(px(12.))
                    .rounded_full()
                    .border_2()
                    .border_color(white())
                    .shadow_sm(),
            )
            .on_children_prepainted(move |children, _, _| bounds.set(children[0]))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    s.change_color(hue, e.position, down.get(), cx);
                }),
            )
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left) {
                    s.change_color(hue, e.position, drag.get(), cx);
                }
            }))
    }

    fn change_color(&mut self, hue: bool, p: Point<Pixels>, b: Bounds<Pixels>, cx: &mut Cx) {
        if let Some(edit) = &mut self.ui.color {
            let x = ((p.x - b.origin.x) / b.size.width).clamp(0., 1.);
            let y = ((p.y - b.origin.y) / b.size.height).clamp(0., 1.);
            if hue {
                edit.hue = x;
            } else {
                edit.saturation = x;
                edit.brightness = 1. - y;
            }
            edit.channel = None;
            edit.draft.clear();
            self.cfg.custom_colors[edit.slot] = Some(edit.rgb());
            cx.notify();
        }
    }

    #[cfg(target_os = "macos")]
    fn sample_color(&self, cx: &mut Cx) {
        use objc2_app_kit::{NSColor, NSColorSampler, NSColorSpace};
        let this = cx.weak_entity();
        let app = cx.to_async();
        let callback = block2::RcBlock::new(move |value: *mut NSColor| {
            // AppKit passes a borrowed color on the main thread, or nil on cancel.
            let Some(color) = (unsafe { value.as_ref() })
                .and_then(|color| color.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace()))
            else {
                return;
            };
            let byte = |v: f64| (v.clamp(0., 1.) * 255.).round() as u32;
            let value = byte(color.redComponent()) << 16
                | byte(color.greenComponent()) << 8
                | byte(color.blueComponent());
            let _ = this.update(&mut app.clone(), |s, cx| {
                if let Some(edit) = &mut s.ui.color {
                    s.cfg.custom_colors[edit.slot] = Some(value);
                    *edit = ColorEdit::new(edit.slot, value, edit.original, true);
                    cx.notify();
                }
            });
        });
        // The sampler retains its receiver and copies the block until dismissal.
        unsafe { NSColorSampler::new().showSamplerWithSelectionHandler(&callback) };
    }
}

#[cfg(test)]
mod tests {
    use super::{ColorEdit, ICONS, LOCKED_MESSAGES, UNLOCKS, icon_bytes, locked_message};

    #[test]
    fn classic_is_the_default_and_white_unlocks_at_400() {
        let config = crate::config::Config::default();
        assert_eq!(ICONS[config.icon].0, "AppIcon-Classic");
        assert_eq!(
            icon_bytes(config.icon),
            include_bytes!("../../../assets/icons/Classic.png")
        );
        assert_eq!(ICONS[5].0, "AppIcon-White");
        assert_eq!(UNLOCKS[5], 400);
    }

    #[test]
    fn locked_messages_do_not_repeat_before_the_deck_is_empty() {
        let count = LOCKED_MESSAGES.len();
        let shown = (0..count)
            .map(|_| locked_message())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(shown.len(), count);
        assert!(shown.iter().all(|i| *i < count));
    }

    #[test]
    fn color_picker_keeps_both_endpoints_and_arbitrary_rgb_values() {
        for color in [
            0x000000, 0xffffff, 0x007aff, 0x14191c, 0xff0000, 0xfcc554, 0x1eb821,
        ] {
            let edit = ColorEdit::new(0, color, Some(color), true);
            assert_eq!(edit.rgb(), color);
        }
    }
    #[test]
    fn hex_and_channel_entries_are_validated() {
        let mut edit = ColorEdit::new(1, 0xaaffee, None, false);
        for (input, value) in [
            ("#abc", Some(0xaabbcc)),
            ("00dfC8", Some(0xdfc8)),
            ("#12", None),
            ("!@", None),
        ] {
            edit.draft = input.into();
            assert_eq!(edit.value(), value);
        }
        edit.channel = Some(1);
        edit.draft = "123".into();
        assert_eq!(edit.value(), Some(0xaa7bee));
        edit.draft = "256".into();
        assert_eq!(edit.value(), None);
    }
}
