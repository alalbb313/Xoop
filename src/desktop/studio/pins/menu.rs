//! PinMenu. Owned CPUI windows let even a 50-DIP thumbnail display
//! both tiers, without a blocking Win32 menu loop or a desktop-wide hook.
use super::{Command, Payload, Pin, tr};
#[cfg(windows)]
use crate::desktop::window_hwnd;
use cpui::{AppControl, Color, Font, Key, Options, Painter, Rect, Style, Ui, Window};
use std::time::Duration;
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON},
        WindowsAndMessaging::*,
    },
};

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Default)]
struct Point {
    x: i32,
    y: i32,
}
#[cfg(unix)]
use Point as POINT;

#[cfg(unix)]
fn monitor(pt: POINT) -> Option<(Frame, f32)> {
    let screens = crate::platform::screens().ok()?;
    let r = screens
        .iter()
        .find(|s| s.bounds.contains(pt.x as f32, pt.y as f32))
        .or(screens.first())?
        .work;
    Some((
        Frame {
            x: r.x as i32,
            y: r.y as i32,
            w: r.w as i32,
            h: r.h as i32,
        },
        crate::platform::refresh::scale(r),
    ))
}

#[cfg(unix)]
fn cursor() -> Option<POINT> {
    crate::desktop::pointer().map(|(x, y)| POINT { x, y })
}

#[cfg(unix)]
fn buttons() -> u8 {
    [1, 2, 4].into_iter().fold(0, |mask, vk| {
        (mask << 1) | u8::from(crate::desktop::key_down(vk))
    })
}
const WIDTH: f32 = 168.;
const ROW: f32 = 28.;
const SEP: f32 = 11.;
const PAD: f32 = 4.;
const INSET: f32 = 16.;

fn window(child: bool) -> Window {
    Window::named(("xoop-pin-menu", child))
}

struct Item {
    text: String,
    enabled: bool,
    checked: bool,
    cmd: Option<Command>,
    children: Vec<Item>,
}

impl Item {
    fn new(label: &str, cmd: Command) -> Self {
        Self {
            text: tr(label).into(),
            cmd: Some(cmd),
            enabled: true,
            checked: false,
            children: vec![],
        }
    }

    fn caption(label: &str, zh: &str, hant: &str, cmd: Command) -> Self {
        let mut item = Self::new(label, cmd);
        match crate::i18n::active_code() {
            "zh" => item.text = zh.into(),
            "zh_hant" => item.text = hant.into(),
            _ => {}
        }
        item
    }

    fn checked(mut self, value: bool) -> Self {
        self.checked = value;
        self
    }
    fn enabled(mut self, value: bool) -> Self {
        self.enabled = value;
        self
    }
    fn branch(label: &str, children: Vec<Self>) -> Self {
        Self {
            text: tr(label).into(),
            enabled: true,
            checked: false,
            cmd: None,
            children,
        }
    }
    fn separator() -> Self {
        Self {
            text: String::new(),
            enabled: false,
            checked: false,
            cmd: None,
            children: vec![],
        }
    }
    fn height(&self) -> f32 {
        if self.text.is_empty() { SEP } else { ROW }
    }
}

fn items(pin: &Pin, focused: bool) -> Vec<Item> {
    use Command::*;
    let v = &pin.view;
    let image = matches!(&pin.payload, Payload::Image(_));
    let mut list = vec![if image {
        Item::caption("复制", "复制贴图", "複製貼圖", Copy)
    } else {
        Item::new("复制", Copy)
    }];
    if image {
        list.push(Item::new("以文件复制", CopyFile));
        list.push(Item::caption("保存", "保存为文件", "儲存為檔案", Save));
        if pin.motion.playing().is_none() {
            list.push(
                Item::caption("文字识别", "开启文本识别", "開啟文字辨識", Ocr)
                    .enabled(v.original.is_none() && !pin.motion.loading())
                    .checked(v.text.active()),
            );
        }
        list.push(Item::separator());
        list.push(Item::new("导入图片编辑", Import));
        list.push(Item::new("编辑贴图", Edit).enabled(!v.locked));
        list.push(Item::branch(
            "变换",
            vec![
                Item::new("逆时针旋转 90°", Rotate(false)),
                Item::new("顺时针旋转 90°", Rotate(true)),
                Item::new("水平翻转", Flip(true)),
                Item::new("垂直翻转", Flip(false)),
            ],
        ));
        list.push(Item::separator());
        if let Some(playing) = pin.motion.playing() {
            list.push(Item::new("播放动画", Play).checked(playing));
        }
        list.push(Item::new("缩略模式", Thumbnail).checked(v.original.is_some()));
    }
    list.push(Item::caption("聚焦", "专注模式", "專注模式", Focus).checked(focused));
    list.push(Item::new("窗口置顶", Top).checked(v.top));
    if image {
        list.push(Item::new("显示边框", Border).checked(v.border));
        list.push(Item::separator());
        list.push(Item::branch(
            "不透明度",
            [25, 50, 75, 100]
                .into_iter()
                .map(|n| Item::new(&format!("{n}%"), Opacity(n)).checked(v.opacity == n))
                .collect(),
        ));
        let mut zoom = Item::branch(
            "缩放",
            vec![
                Item::new("光标中心缩放", Crop(false)).checked(v.crop.is_none()),
                Item::new("贴图内部缩放", Crop(true)).checked(v.crop.is_some()),
            ],
        );
        match crate::i18n::active_code() {
            "zh" => zoom.text = "缩放模式".into(),
            "zh_hant" => zoom.text = "縮放模式".into(),
            _ => {}
        }
        list.push(zoom);
    }
    list.push(Item::separator());
    list.push(Item::new("销毁贴图", Destroy));
    list.push(Item::new(if image { "关闭贴图" } else { "关闭" }, Close));
    list
}

fn height(items: &[Item]) -> f32 {
    PAD * 2. + items.iter().map(Item::height).sum::<f32>()
}
fn top(items: &[Item], index: usize) -> f32 {
    PAD + items[..index].iter().map(Item::height).sum::<f32>()
}

fn hit(items: &[Item], width: f32, (x, y): (f32, f32)) -> Option<usize> {
    if x < PAD || x >= width - PAD || y < PAD {
        return None;
    }
    let mut at = PAD;
    items.iter().position(|row| {
        at += row.height();
        y < at
    })
}

fn step(items: &[Item], current: Option<usize>, forward: bool) -> Option<usize> {
    let n = items.len();
    let from = current.unwrap_or(if forward { n.saturating_sub(1) } else { 0 });
    (1..=n)
        .map(|i| {
            if forward {
                (from + i) % n
            } else {
                (from + n - i) % n
            }
        })
        .find(|i| items[*i].enabled)
}

// Absolute monitor coordinates stay in physical pixels, including negative
// origins. Round each edge once to keep adjacent windows connected at 125%.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
impl Frame {
    fn contains(self, p: POINT) -> bool {
        (self.x..self.x + self.w).contains(&p.x) && (self.y..self.y + self.h).contains(&p.y)
    }
    fn place(area: Self, point: POINT, parent: Option<Self>, w: i32, h: i32) -> Self {
        let w = w.min(area.w);
        let h = h.min(area.h);
        let mut x = point.x;
        let mut y = point.y;
        if x + w > area.x + area.w {
            x = parent.map_or(point.x, |r| r.x) - w;
        }
        if parent.is_none() && y + h > area.y + area.h {
            y -= h;
        }
        Self {
            x: x.clamp(area.x, area.x + area.w - w),
            y: y.clamp(area.y, area.y + area.h - h),
            w,
            h,
        }
    }
}

#[cfg(windows)]
fn monitor(pt: POINT) -> Option<(Frame, f32)> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as _,
        ..Default::default()
    };
    let (mut dx, mut dy) = (96, 96);
    unsafe {
        let m = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        if m.is_null() || GetMonitorInfoW(m, &mut info) == 0 {
            return None;
        }
        if GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) < 0 {
            dx = 96;
        }
    }
    let r = info.rcMonitor;
    Some((
        Frame {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        },
        dx.max(1) as f32 / 96.,
    ))
}

#[cfg(windows)]
fn cursor() -> Option<POINT> {
    let mut point = POINT::default();
    (unsafe { GetCursorPos(&mut point) } != 0).then_some(point)
}

#[cfg(windows)]
fn buttons() -> u8 {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .into_iter()
        .fold(0, |mask, key| {
            (mask << 1) | u8::from(unsafe { GetAsyncKeyState(key.into()) } < 0)
        })
}

#[derive(Clone, Copy)]
struct Placement {
    frame: Frame,
    dpi: f32,
}
impl Placement {
    fn new(at: POINT, width: f32, items: &[Item], parent: Option<Frame>) -> Option<Self> {
        let (screen, dpi) = monitor(at)?;
        let frame = Frame::place(
            screen,
            at,
            parent,
            (width * dpi).ceil() as i32,
            (height(items) * dpi).round() as i32,
        );
        Some(Self { frame, dpi })
    }
    fn options(self, owner: Window) -> Options {
        let rect = self.frame;
        #[cfg(target_os = "linux")]
        let (x, y) = {
            let r = crate::platform::refresh::initial_frame(
                crate::layout::Rect::new(
                    rect.x as f32,
                    rect.y as f32,
                    rect.w as f32,
                    rect.h as f32,
                ),
                self.dpi,
            );
            (r.x, r.y)
        };
        #[cfg(not(target_os = "linux"))]
        let (x, y) = (rect.x as f32 / self.dpi, rect.y as f32 / self.dpi);
        Options::new(tr("贴图"))
            .parent(owner)
            .position(x, y)
            .size(rect.w as f32 / self.dpi, rect.h as f32 / self.dpi)
            .min_size(1., 1.)
            .decorations(false)
            .transparent(true)
            .skip_taskbar(true)
            .focused(false)
            .always_on_top(true)
            .resizable(false)
    }

    #[cfg(windows)]
    fn mount(self, ui: &Ui<'_>) {
        let Some(hwnd) = window_hwnd(ui) else {
            return;
        };
        let Frame { x, y, w, h } = self.frame;
        // CPUI creates the HWND hidden and reveals it after presenting.
        // Never show it early or steal the pin's keyboard focus.
        unsafe {
            let old = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let style = (old | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) & !WS_EX_APPWINDOW;
            let mut r = RECT::default();
            if old != style {
                SetWindowLongW(hwnd, GWL_EXSTYLE, style as _);
            }
            if old != style
                || GetWindowRect(hwnd, &mut r) == 0
                || [r.left, r.top, r.right - r.left, r.bottom - r.top] != [x, y, w, h]
            {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
        }
    }
}

fn draw(p: &mut Painter<'_>, items: &[Item], selected: Option<usize>, scale: f32) {
    let (w, h) = p.size();
    let dark = p.theme().is_dark();
    let color = |light, dark_color| Color::hex(if dark { dark_color } else { light });
    let bg = color(0xffffff, 0x1f1f1f);
    let border = color(0, 0xffffff).alpha(26. / 255.);
    let rule = color(0, 0xffffff).alpha(if dark { 20. / 255. } else { 13. / 255. });
    let fg = color(0x0b0c0e, 0xf5f5f5).alpha(if dark { 230. / 255. } else { 224. / 255. });
    let hover = color(0xf4f4f5, 0x363635);
    let rect = Rect::new(0., 0., w, h);
    let mut edge = cpui::Path::new();
    edge.rounded_rect(rect.inset(0.5, 0.5), 8. * scale);
    p.rounded(rect, 8. * scale, bg);
    p.stroke_path(&edge, cpui::StrokeStyle::new(1.), border);
    let mut y = PAD;
    for (i, item) in items.iter().enumerate() {
        let mid = (y + item.height() * 0.5) * scale;
        if item.text.is_empty() {
            p.rect(Rect::new(10., mid - 0.5, w - 20., 1.), rule);
        } else {
            if selected == Some(i) && item.enabled {
                p.rounded(
                    Rect::new(PAD, y * scale, w - PAD * 2., ROW * scale),
                    4. * scale,
                    hover,
                );
            }
            let ink = if item.enabled {
                fg
            } else {
                Color::hex(0x888888).alpha(136. / 255.)
            };
            let text_x = if crate::i18n::is_rtl() {
                w - INSET - p.measure(Font::ui(12. * scale), &item.text)
            } else {
                INSET
            };
            p.text(
                Font::ui(12. * scale),
                (text_x, mid - 7.5 * scale),
                &item.text,
                ink,
            );
            let dir = if crate::i18n::is_rtl() { -1. } else { 1. };
            let x = if dir > 0. { w - 24. } else { 24. };
            if !item.children.is_empty() {
                for dy in [-3., 3.] {
                    p.line(
                        (x - dir * 1.5, mid + dy * scale),
                        (x + dir * 1.5, mid),
                        1.25 * scale,
                        ink,
                    );
                }
            } else if item.checked {
                crate::desktop::board::toolbar::symbol(p, '\u{e616}', (x, mid), 14. * scale, ink);
            }
        }
        y += item.height();
    }
}

struct Menu {
    owner: Window,
    items: Vec<Item>,
    parent: Placement,
    child: Option<(usize, Placement)>,
    child_width: f32,
    selected: [Option<usize>; 2],
    press: Option<(bool, usize)>,
    last_pointer: Option<(i32, i32)>,
    mouse: u8,
    opened: bool,
}
impl Menu {
    fn new(ui: &mut Ui<'_>, pin: &Pin, focused: bool) -> Option<Self> {
        let items = items(pin, focused);
        // Measure with the pin's active font before opening either window.
        // The original width is enough in Chinese. Other locales may need more.
        let mut width = WIDTH;
        let mut child_width = WIDTH;
        ui.container(Style::row().absolute().left(0.).top(0.).size(1., 1.))
            .children(|ui| {
                ui.canvas(1., 1.).pointer_events_none().paint(|p| {
                    let size =
                        |row: &Item| p.measure(Font::ui(12.), &row.text).ceil() + INSET * 2. + 22.;
                    for row in &items {
                        width = width.max(size(row));
                        for nested in &row.children {
                            child_width = child_width.max(size(nested));
                        }
                    }
                });
            });
        let point = cursor()?;
        let parent = Placement::new(point, width, &items, None)?;
        Some(Self {
            owner: ui.window(),
            items,
            parent,
            child: None,
            child_width,
            selected: [None; 2],
            press: None,
            last_pointer: Some((point.x, point.y)),
            mouse: buttons(),
            opened: false,
        })
    }

    fn panel(&self, child: bool) -> Option<(Placement, &[Item])> {
        if child {
            let (at, panel) = self.child?;
            Some((panel, &self.items[at].children))
        } else {
            Some((self.parent, &self.items))
        }
    }

    fn expand(&mut self, at: Option<usize>) {
        if self.child.map(|(i, _)| i) == at {
            return;
        }
        self.child = None;
        self.selected[1] = None;
        let Some(i) = at else {
            return;
        };
        let row = &self.items[i];
        if row.children.is_empty() {
            return;
        }
        let f = self.parent.frame;
        let scale = self.parent.dpi.min(f.h as f32 / height(&self.items));
        let pt = POINT {
            x: f.x + f.w,
            y: f.y + (top(&self.items, i) * scale).round() as i32,
        };
        self.child = Placement::new(pt, self.child_width, &row.children, Some(f)).map(|p| (i, p));
    }

    fn keyboard(&mut self, ui: &Ui<'_>) -> Response {
        let child = self.child.is_some() && self.selected[1].is_some();
        let k = child as usize;
        let Some((_, rows)) = self.panel(child) else {
            return Response::Keep;
        };
        if ui.key_pressed(Key::Escape) || ui.key_pressed(Key::Left) {
            if self.child.is_some() {
                self.expand(None);
            } else if ui.key_pressed(Key::Escape) {
                return Response::Dismiss;
            }
        } else if ui.key_pressed(Key::Up) || ui.key_pressed(Key::Down) {
            self.selected[k] = step(rows, self.selected[k], ui.key_pressed(Key::Down));
            if !child {
                self.expand(None);
            }
        } else if (ui.key_pressed(Key::Enter)
            || ui.key_pressed(Key::Right)
            || ui.key_pressed(Key::Space))
            && let Some(i) = self.selected[k]
        {
            if let Some(cmd) = rows[i].cmd {
                if !ui.key_pressed(Key::Right) && rows[i].enabled {
                    return Response::Choose(cmd);
                }
            } else if !child {
                self.expand(Some(i));
                self.selected[1] = step(&self.items[i].children, None, true);
            }
        } else {
            return Response::Keep;
        }
        ui.waker().wake();
        Response::Keep
    }

    fn outside_press(&mut self) -> bool {
        let down = buttons();
        let pressed = down & !self.mouse;
        self.mouse = down;
        pressed != 0
            && cursor().is_some_and(|pt| {
                !self.parent.frame.contains(pt)
                    && self.child.is_none_or(|(_, p)| !p.frame.contains(pt))
            })
    }

    fn show(&mut self, ui: &mut Ui<'_>, child: bool) -> Response {
        if !child {
            if self.outside_press() {
                return Response::Dismiss;
            }
            // Only while a menu is visible. No global input hook or capture,
            // so the outside click still reaches the intended application.
            ui.request_repaint_after(Duration::from_millis(16));
        }
        let Some((placement, rows)) = self.panel(child) else {
            ui.close_window();
            return Response::Keep;
        };
        #[cfg(windows)]
        placement.mount(ui);
        let (w, h) = ui.window_size();
        let scale = (h / height(rows)).min(1.).max(0.1);
        let k = child as usize;
        let point = cursor().filter(|pt| placement.frame.contains(*pt));
        let at = point.and_then(|pt| {
            let x = (pt.x - placement.frame.x) as f32 / placement.dpi;
            let y = (pt.y - placement.frame.y) as f32 / placement.dpi;
            hit(rows, w, (x, y / scale))
        });
        let hover = at.filter(|i| rows[*i].enabled);
        let cmd = hover.and_then(|i| rows[i].cmd);
        if let Some(pt) = point {
            let xy = (pt.x, pt.y);
            if self.last_pointer != Some(xy) || ui.input().pressed {
                self.last_pointer = Some(xy);
                if self.selected[k] != hover {
                    self.selected[k] = hover;
                    if !child {
                        self.expand(hover);
                    }
                    ui.waker().wake();
                }
            }
        }
        if ui.input().pressed {
            self.press = hover.map(|i| (child, i));
        }
        if ui.input().cancel {
            self.press = None;
        }
        if ui.input().released
            && self.press.take() == hover.map(|i| (child, i))
            && let Some(command) = cmd
        {
            return Response::Choose(command);
        }
        if ui.input().secondary {
            return Response::Dismiss;
        }
        if let Some((_, rows)) = self.panel(child) {
            ui.canvas(w, h)
                .track_pointer()
                .paint(|p| draw(p, rows, self.selected[k], scale));
        }
        self.keyboard(ui)
    }
}

enum Response {
    Keep,
    Dismiss,
    Choose(Command),
}

#[derive(Default)]
pub(super) struct State {
    current: Option<Menu>,
    pending: Option<(Window, Command)>,
}

impl State {
    pub fn open(&mut self, ui: &mut Ui<'_>, pin: &Pin, focused: bool) {
        self.current = Menu::new(ui, pin, focused);
        ui.waker().wake();
    }
    pub fn clear(&mut self, app: &mut AppControl<'_>) {
        self.current = None;
        self.pending = None;
        if app.windows().contains(&window(false)) {
            app.close_window(window(false));
        }
    }
    pub fn update(&mut self, app: &mut AppControl<'_>, hidden: bool, focus: Option<Window>) {
        let visible =
            |id: Window| !hidden && focus.is_none_or(|f| f == id) && app.windows().contains(&id);
        if self.pending.is_some_and(|(id, _)| !visible(id)) {
            self.pending = None;
        }
        let open = app.windows().contains(&window(false));
        let child = app.windows().contains(&window(true));
        if self
            .current
            .as_ref()
            .is_some_and(|m| !visible(m.owner) || m.opened && !open)
        {
            self.current = None;
        }
        let Some(menu) = &mut self.current else {
            if open {
                app.close_window(window(false));
            }
            return;
        };
        if !open {
            app.open_window(window(false), menu.parent.options(menu.owner));
            menu.opened = true;
        }
        match (menu.child, child) {
            (Some((_, placement)), false) => {
                app.open_window(window(true), placement.options(window(false)))
            }
            (None, true) => app.close_window(window(true)),
            _ => {}
        }
    }

    fn apply(&mut self, ui: &Ui<'_>, answer: Response) {
        if matches!(answer, Response::Keep) {
            return;
        }
        if let Some(menu) = self.current.take()
            && let Response::Choose(cmd) = answer
        {
            // Commands that resize, close, save or topmost a pin must run
            // with the owner's HWND, never the transient menu's HWND.
            self.pending = Some((menu.owner, cmd));
        }
        ui.waker().wake();
    }
    pub fn draw(&mut self, ui: &mut Ui<'_>) -> bool {
        let child = ui.window() == window(true);
        if !child && ui.window() != window(false) {
            return false;
        }
        if let Some(menu) = &mut self.current {
            let response = menu.show(ui, child);
            self.apply(ui, response);
        } else {
            ui.close_window();
        }
        true
    }
    pub fn command(&mut self, id: Window) -> Option<Command> {
        if self.pending.is_some_and(|(owner, _)| owner == id) {
            self.pending.take().map(|(_, cmd)| cmd)
        } else {
            None
        }
    }

    pub fn intercept(&mut self, ui: &Ui<'_>) -> bool {
        let Some(menu) = &mut self.current else {
            return false;
        };
        if ui.input().pressed || ui.input().secondary {
            self.apply(ui, Response::Dismiss);
            return ui.input().secondary;
        }
        if menu.owner != ui.window() {
            return false;
        }
        let answer = menu.keyboard(ui);
        self.apply(ui, answer);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::{View, view};
    use super::*;

    fn sample() -> Pin {
        Pin {
            payload: Payload::Image(
                cpui::Bitmap::from_rgba(80, 60, vec![255; 80 * 60 * 4]).unwrap(),
            ),
            motion: Default::default(),
            ink: Default::default(),
            palette: Default::default(),
            position: None,
            size: (80., 60.),
            view: View {
                opacity: 75,
                ..View::default()
            },
        }
    }

    #[test]
    fn pin_menu_has_reference_order_checkmarks_and_thumbnail_gate() {
        use Command::*;
        let mut pin = sample();
        let rows = items(&pin, true);
        let actions = |entries: &[Item]| entries.iter().filter_map(|r| r.cmd).collect::<Vec<_>>();
        assert_eq!(height(&rows), 444. + ROW);
        assert_eq!(
            actions(&rows),
            [
                Copy, CopyFile, Save, Ocr, Import, Edit, Thumbnail, Focus, Top, Border, Destroy,
                Close
            ]
        );
        assert_eq!(
            actions(&rows[7].children),
            [Rotate(false), Rotate(true), Flip(true), Flip(false)]
        );
        assert_eq!(
            actions(&rows[14].children),
            [Opacity(25), Opacity(50), Opacity(75), Opacity(100)]
        );
        assert_eq!(actions(&rows[15].children), [Crop(false), Crop(true)]);
        assert!(rows[14].children[2].checked);
        assert!(rows[10].checked && rows[11].checked && rows[12].checked);
        assert_eq!(step(&rows, None, false), Some(18));
        assert_eq!(step(&rows, Some(18), true), Some(0));
        pin.view.original = Some(view::Frame {
            origin: (0., 0.),
            size: pin.size,
        });
        let rows = items(&pin, false);
        assert!(!rows[3].enabled && rows[9].checked && !rows[10].checked);
        assert_eq!(step(&rows, Some(2), true), Some(5));
        assert_eq!(hit(&rows, WIDTH, (20., top(&rows, 7) + 4.)), Some(7));
        assert_eq!(hit(&rows, WIDTH, (3., top(&rows, 7) + 4.)), None);
    }

    #[test]
    fn right_and_bottom_edges_reverse_placement_without_a_gap_or_extra_scale() {
        let screen = Frame {
            x: -1920,
            y: -240,
            w: 1920,
            h: 1080,
        };
        let root = Frame::place(screen, POINT { x: -4, y: 812 }, None, 252, 666);
        assert_eq!((root.x, root.y), (-256, 146));
        let branch = Frame::place(
            screen,
            POINT {
                x: root.x + root.w,
                y: 760,
            },
            Some(root),
            252,
            180,
        );
        assert_eq!(branch.x + branch.w, root.x);
        assert_eq!(branch.y + branch.h, 840);
        assert!(branch.contains(POINT {
            x: root.x - 1,
            y: 760
        }));
        assert!(!branch.contains(POINT { x: root.x, y: 760 }));
    }

    #[test]
    fn selection_is_consumed_once_on_its_pin() {
        let mut state = State {
            pending: Some((Window::MAIN, Command::Close)),
            ..Default::default()
        };
        assert_eq!(state.command(window(false)), None);
        assert_eq!(state.command(Window::MAIN), Some(Command::Close));
        assert_eq!(state.command(Window::MAIN), None);
    }

    #[test]
    fn both_menu_themes_keep_transparent_corners_and_an_opaque_shell() {
        struct Preview(Vec<Item>);
        impl cpui::App for Preview {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                ui.canvas(WIDTH, height(&self.0))
                    .paint(|p| draw(p, &self.0, Some(7), 1.));
            }
        }
        let mut app = Preview(items(&sample(), false));
        for theme in [cpui::Theme::dark(), cpui::Theme::light()] {
            let mut cx = cpui::Context::new(theme);
            let mut view = cpui::Offscreen::new_transparent(WIDTH, height(&app.0), 1.).unwrap();
            cx.frame(&mut view, &mut app);
            let image = view.snapshot();
            assert_eq!(image.pixels[0] >> 24, 0);
            let pixel = |x: usize, y: usize| image.pixels[y * image.width as usize + x];
            assert_eq!(pixel(8, 20) >> 24, 255);
            assert_ne!(pixel(8, 20), pixel(8, top(&app.0, 7) as usize + 12));
        }
    }
}
