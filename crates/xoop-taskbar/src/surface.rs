//! Taskbar XAML lives in per-thread islands. Match each island by its root
//! content, then verify its actual Explorer window before changing any brush.
use super::{
    blur,
    protocol::{self as wire, window::*, Style},
};
use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows::{
    core::{IUnknown, Interface, Result},
    Win32::{
        Foundation::E_FAIL, System::WinRT::Xaml::IDesktopWindowXamlSourceNative,
        UI::Xaml::Diagnostics::IXamlDiagnostics,
    },
    UI::{
        Color,
        Xaml::{
            DependencyObject, FrameworkElement,
            Hosting::DesktopWindowXamlSource,
            Media::{
                AcrylicBackgroundSource, AcrylicBrush, Brush, SolidColorBrush, VisualTreeHelper,
            },
            Shapes::Shape,
            UIElement,
        },
    },
};
use windows_sys::Win32::{
    Foundation::HWND, System::Threading::GetCurrentProcessId, UI::WindowsAndMessaging::*,
};

fn taskbar(hwnd: HWND) -> bool {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != GetCurrentProcessId() {
            return false;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        let class = &class[..len as usize];
        class.iter().copied().eq("Shell_TrayWnd".encode_utf16())
            || class
                .iter()
                .copied()
                .eq("Shell_SecondaryTrayWnd".encode_utf16())
    }
}

fn find_bar(
    shape: &Shape,
    parent: u64,
    diagnostics: &IXamlDiagnostics,
    sources: &[u64],
) -> Result<HWND> {
    let mut node = unsafe { diagnostics.GetIInspectableFromHandle(parent) }
        .and_then(|el| el.cast::<DependencyObject>())
        .or_else(|_| VisualTreeHelper::GetParent(shape))?;
    for _ in 0..48 {
        if let Ok(name) = node.cast::<FrameworkElement>().and_then(|el| el.Name()) {
            if name == "TaskbarFrame" {
                let content = node.cast::<UIElement>()?.XamlRoot()?.Content()?;
                for &id in sources {
                    let source = unsafe { diagnostics.GetIInspectableFromHandle(id) }
                        .and_then(|s| s.cast::<DesktopWindowXamlSource>());
                    let Ok(source) = source else { continue };
                    if source.Content().as_ref().ok() != Some(&content) {
                        continue;
                    }
                    let native = source.cast::<IDesktopWindowXamlSourceNative>()?;
                    let hwnd = unsafe { GetAncestor(native.WindowHandle()?.0 as HWND, GA_ROOT) };
                    if taskbar(hwnd) {
                        return Ok(hwnd);
                    }
                }
                break;
            }
        }
        node = VisualTreeHelper::GetParent(&node)?;
    }
    Err(E_FAIL.into())
}

struct Override {
    previous: Brush,
    ours: Brush,
    style: Style,
    blur: Option<blur::Blur>,
}
struct Layer {
    id: u64,
    hwnd: HWND,
    border: bool,
    shape: Shape,
    active: Option<Override>,
}

fn solid(color: Color) -> Result<Brush> {
    let brush = SolidColorBrush::new()?;
    brush.SetColor(color)?;
    brush.cast()
}

impl Layer {
    fn has_brush(&self, brush: &Brush) -> Result<bool> {
        match self.shape.Fill() {
            Ok(current) => Ok(current == *brush
                || current.cast::<IUnknown>()?.as_raw() == brush.cast::<IUnknown>()?.as_raw()),
            // A null fill means the shell has already removed our brush.
            Err(error) if error.code().0 == 0 => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn restore(&mut self) -> Result<()> {
        if let Some(active) = &self.active {
            // When Explorer replaces a brush on a theme change it becomes
            // the new baseline. Never overwrite another owner's brush.
            if self.has_brush(&active.ours)? {
                self.shape.SetFill(&active.previous)?;
                if !self.has_brush(&active.previous)? {
                    return Err(E_FAIL.into());
                }
            }
            if let Some(blur) = &active.blur {
                blur.detach()?;
            }
            self.active = None;
        }
        Ok(())
    }

    fn apply(&mut self, style: Style) -> Result<()> {
        if style.material == wire::SYSTEM || (self.border && style.line) {
            return self.restore();
        }
        if let Some(active) = &self.active {
            if active.style == style
                && self.has_brush(&active.ours)?
                && active.blur.as_ref().is_none_or(blur::Blur::attached)
            {
                return Ok(());
            }
            self.restore()?;
        }
        let previous = self.shape.Fill()?;
        let [r, g, b, a] = style.rgba;
        let tint = Color {
            R: r,
            G: g,
            B: b,
            A: a,
        };
        let mut backdrop = None;
        let ours = if self.border {
            solid(Color::default())?
        } else if style.material == wire::ACRYLIC {
            let acrylic = AcrylicBrush::new()?;
            acrylic.SetBackgroundSource(AcrylicBackgroundSource::Backdrop)?;
            acrylic.SetTintColor(tint)?;
            acrylic.cast()?
        } else if style.material == wire::BLUR {
            backdrop = Some(blur::attach(&self.shape, tint)?);
            solid(Color::default())?
        } else {
            solid(tint)?
        };
        self.shape.SetFill(&ours)?;
        self.active = Some(Override {
            previous,
            ours: ours.clone(),
            style,
            blur: backdrop,
        });
        if !self.has_brush(&ours)?
            || self
                .active
                .as_ref()
                .and_then(|active| active.blur.as_ref())
                .is_some_and(|b| !b.attached())
        {
            return Err(E_FAIL.into());
        }
        Ok(())
    }
}
impl Drop for Layer {
    fn drop(&mut self) {
        let _ = self.restore();
        if !self.border && taskbar(self.hwnd) {
            write(self.hwnd, UPDATED, 0);
        }
    }
}

// A rectangle's Add notification can precede its visual parent, root content,
// native island HWND or original brush. Resolve on that same UI thread later.
struct Candidate {
    diagnostics: IXamlDiagnostics,
    sources: Arc<Mutex<Vec<u64>>>,
    id: u64,
    parent: u64,
    border: bool,
    since: Instant,
}
impl Candidate {
    fn resolve(&self) -> Result<Layer> {
        let shape =
            unsafe { self.diagnostics.GetIInspectableFromHandle(self.id) }?.cast::<Shape>()?;
        let sources = self
            .sources
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let hwnd = find_bar(&shape, self.parent, &self.diagnostics, &sources)?;
        // A null fill has no brush to restore. Keep waiting until XAML
        // supplies it, including for optional borders on a theme change.
        shape.Fill()?;
        Ok(Layer {
            id: self.id,
            hwnd,
            border: self.border,
            shape,
            active: None,
        })
    }
}
#[derive(Default)]
struct Surfaces {
    pending: Vec<Candidate>,
    layers: Vec<Layer>,
    timer: usize,
    interval: u32,
}
thread_local! {
    static SURFACES: RefCell<Surfaces> = RefCell::default();
}

impl Surfaces {
    fn restore_bar(&mut self, hwnd: HWND) -> bool {
        let mut ok = true;
        // Attempt both layers on every pass even if the first one failed.
        for layer in self.layers.iter_mut().filter(|l| l.hwnd == hwnd) {
            ok &= layer.restore().is_ok();
        }
        ok
    }

    fn update(&mut self) {
        self.layers.retain(|l| taskbar(l.hwnd));
        let layers = &mut self.layers;
        self.pending.retain(|candidate| {
            if let Ok(layer) = candidate.resolve() {
                layers.retain(|old| {
                    old.id != layer.id && (old.hwnd != layer.hwnd || old.border != layer.border)
                });
                layers.push(layer);
                false
            } else {
                candidate.since.elapsed() < Duration::from_secs(6)
            }
        });
        let mut busy = !self.pending.is_empty();
        for index in 0..self.layers.len() {
            let hwnd = self.layers[index].hwnd;
            // One snapshot and one reply per taskbar. The border can arrive
            // before or after its background in the visual tree.
            if self.layers[..index].iter().any(|l| l.hwnd == hwnd) {
                continue;
            }
            let has_fill = self.layers.iter().any(|l| l.hwnd == hwnd && !l.border);
            let req = read(hwnd, REQUEST);
            let pulse = read(hwnd, PULSE);
            let time = now();
            // During a theme change only the stroke may remain. A reset
            // can still restore it and acknowledge every surviving layer.
            let Some(style) = Style::unpack(req)
                .filter(|s| (has_fill || s.material == wire::SYSTEM) && wire::fresh(time, pulse))
            else {
                let restored = self.restore_bar(hwnd);
                busy |= !restored;
                if restored && read(hwnd, REQUEST) == req && read(hwnd, REPLY) != 0 {
                    write(hwnd, REPLY, 0);
                    write(hwnd, UPDATED, 0);
                }
                continue;
            };
            busy = true;
            let ok = if style.material == wire::SYSTEM {
                self.restore_bar(hwnd)
            } else {
                let mut ok = true;
                for layer in self.layers.iter_mut().filter(|l| l.hwnd == hwnd) {
                    // A temporarily missing stroke need not disable the fill.
                    ok &= layer.apply(style).is_ok() || layer.border;
                }
                ok
            };
            let current = read(hwnd, REQUEST);
            if current != req {
                // Disable can race SetFill, including before the first reply.
                // Undo the stale change on this same XAML tick.
                if Style::unpack(current).is_none_or(|s| s.material == wire::SYSTEM) {
                    self.restore_bar(hwnd);
                }
                continue;
            }
            let reply = if ok { req } else { req | wire::FAILURE };
            if read(hwnd, REPLY) != reply {
                write(hwnd, UPDATED, time);
                write(hwnd, REPLY, reply);
            } else if time.saturating_sub(read(hwnd, UPDATED)) >= 750 {
                write(hwnd, UPDATED, time);
            }
        }
        self.sync_timer(busy);
    }
    fn sync_timer(&mut self, busy: bool) {
        let interval = if self.layers.is_empty() && self.pending.is_empty() {
            0
        } else if busy {
            100
        } else {
            300
        };
        unsafe {
            if self.interval == interval && self.timer != 0 {
                return;
            }
            if self.timer != 0 {
                KillTimer(null_mut(), self.timer);
                self.timer = 0;
            }
            self.interval = interval;
            if interval != 0 {
                self.timer = SetTimer(null_mut(), 0, interval, Some(tick));
            }
        }
    }
}

unsafe extern "system" fn tick(_: HWND, _: u32, id: usize, _: u32) {
    let _ = SURFACES.try_with(|cell| {
        if let Ok(mut state) = cell.try_borrow_mut() {
            if state.timer == id {
                state.update();
            }
        }
    });
}

pub fn queue(
    diagnostics: &IXamlDiagnostics,
    sources: Arc<Mutex<Vec<u64>>>,
    id: u64,
    parent: u64,
    border: bool,
) {
    let _ = SURFACES.try_with(|cell| {
        if let Ok(mut state) = cell.try_borrow_mut() {
            state.pending.retain(|p| p.id != id);
            state.pending.push(Candidate {
                diagnostics: diagnostics.clone(),
                sources,
                id,
                parent,
                border,
                since: Instant::now(),
            });
            state.sync_timer(true);
        }
    });
}
pub fn remove(id: u64) {
    let _ = SURFACES.try_with(|cell| {
        if let Ok(mut state) = cell.try_borrow_mut() {
            state.pending.retain(|p| p.id != id && p.parent != id);
            state.layers.retain(|l| l.id != id);
            if state.pending.is_empty() && state.layers.is_empty() {
                state.sync_timer(false);
            }
        }
    });
}
