//! Windows 10 classic Explorer. Only the background accent is applied to a
//! taskbar. The optional Show Desktop control has its own visibility state.
use super::{
    BarConfig, Effect, Report,
    rules::{self, Bar},
};
use crate::platform::{visible, window_pid};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::HWND,
        System::LibraryLoader::{GetModuleHandleA, GetProcAddress},
        UI::WindowsAndMessaging::{
            FindWindowExW, PostMessageW, SW_HIDE, SW_SHOWNA, ShowWindowAsync,
            WM_DWMCOMPOSITIONCHANGED,
        },
    },
    core::{s, w},
};

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_DISABLED: [u32; 4] = [0; 4];

#[repr(C)]
struct Attribute {
    kind: u32,
    policy: *mut [u32; 4],
    bytes: usize,
}

type CompositionAttribute = unsafe extern "system" fn(HWND, *mut Attribute) -> i32;

fn policy(effect: Effect, mut rgba: [u8; 4]) -> Option<[u32; 4]> {
    let state = match effect {
        Effect::Normal => return None,
        Effect::Opaque => 1,
        Effect::Clear => 2,
        Effect::Blur => 3,
        Effect::Acrylic => {
            rgba[3] = rgba[3].max(1);
            4
        }
    };
    Some([
        state,
        if state == 4 { 0 } else { 2 },
        u32::from_le_bytes(rgba),
        0,
    ])
}

impl Bar {
    fn background(self, mut policy: [u32; 4]) -> Result<()> {
        ensure!(self.alive(), "未找到系统任务栏");
        let mut data = Attribute {
            kind: WCA_ACCENT_POLICY,
            policy: &mut policy,
            bytes: size_of_val(&policy),
        };
        // SAFETY: user32 is linked for the process lifetime. The policy
        // lives through the synchronous call and contains only accent data.
        unsafe {
            let dll = GetModuleHandleA(s!("user32.dll"));
            let proc = GetProcAddress(dll, s!("SetWindowCompositionAttribute"))
                .context("系统不支持任务栏材质")?;
            let set: CompositionAttribute = std::mem::transmute(proc);
            ensure!(set(self.hwnd, &mut data) != 0, "无法设置任务栏效果");
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Peek {
    bar: Bar,
    button: HWND,
}

impl Peek {
    fn find(bar: Bar) -> Option<Self> {
        if !bar.primary || !bar.alive() {
            return None;
        }
        // Never pass a missing parent to FindWindowExW. That would search
        // the desktop for an unrelated top-level window of the same name.
        let tray = unsafe { FindWindowExW(bar.hwnd, null_mut(), w!("TrayNotifyWnd"), null()) };
        if tray.is_null() || window_pid(tray) != bar.pid {
            return None;
        }
        let button =
            unsafe { FindWindowExW(tray, null_mut(), w!("TrayShowDesktopButtonWClass"), null()) };
        if button.is_null() || window_pid(button) != bar.pid {
            return None;
        }
        Some(Self { bar, button })
    }

    fn show(self, show: bool) -> bool {
        // Only this specific child may receive a show/hide request. Do not
        // touch the notification area, task buttons or the enclosing bar.
        Self::find(self.bar) == Some(self)
            && unsafe { ShowWindowAsync(self.button, if show { SW_SHOWNA } else { SW_HIDE }) != 0 }
    }
}

#[derive(Default)]
pub(super) struct Shell {
    accents: HashMap<Bar, ([u32; 4], Instant)>,
    hidden_peek: Option<Peek>,
}

impl Shell {
    fn set_accent(&mut self, bar: Bar, effect: Effect, color: [u8; 4]) -> Result<()> {
        let Some(policy) = policy(effect, color) else {
            return self.restore_accent(bar);
        };
        // Explorer may reset a material while retaining the same HWND.
        // Changes to the requested appearance are applied immediately.
        if self.accents.get(&bar).is_some_and(|(prev, time)| {
            *prev == policy && time.elapsed() < Duration::from_millis(750)
        }) {
            return Ok(());
        }
        bar.background(policy)?;
        self.accents.insert(bar, (policy, Instant::now()));
        Ok(())
    }

    fn restore_accent(&mut self, bar: Bar) -> Result<()> {
        if self.accents.contains_key(&bar) && bar.alive() {
            // A composition notification alone can leave our old accent in
            // place. Remove it first, then let Explorer reapply its theme.
            bar.background(ACCENT_DISABLED)
                .context("无法还原系统任务栏材质")?;
            if !bar.alive() {
                self.accents.remove(&bar);
                return Ok(());
            }
            ensure!(
                unsafe { PostMessageW(bar.hwnd, WM_DWMCOMPOSITIONCHANGED, 1, 0) } != 0,
                "无法还原系统任务栏材质"
            );
        }
        self.accents.remove(&bar);
        Ok(())
    }

    fn peek(&mut self, hide: Option<Peek>) -> Result<()> {
        if self.hidden_peek != hide
            && let Some(previous) = self.hidden_peek
        {
            // Queue restoration even if our earlier hide is still pending.
            // Keep the handle for a retry if the same button still exists.
            ensure!(
                previous.show(true) || Peek::find(previous.bar) != Some(previous),
                "无法还原系统任务栏材质"
            );
            self.hidden_peek = None;
        }
        if let Some(peek) = hide
            && visible(peek.button)
            && peek.show(false)
        {
            // Only own a button that we actually requested to hide. Leave
            // pre-existing hidden controls alone on disable and shutdown.
            self.hidden_peek = Some(peek);
        }
        Ok(())
    }

    pub(super) fn release_accents(&mut self) {
        self.accents.clear();
        let _ = self.peek(None);
    }

    pub(super) fn refresh(&mut self, style: &BarConfig) -> Result<Option<Report>> {
        let resolved = rules::styles(style);
        let Some(&(main, primary)) = resolved.iter().find(|(bar, _)| bar.primary) else {
            // Explorer may be stopped temporarily during updates or login.
            self.restore()?;
            return Ok(None);
        };
        for old in self.accents.keys().copied().collect::<Vec<_>>() {
            if !resolved.iter().any(|(bar, _)| *bar == old) {
                self.restore_accent(old)?;
            }
        }
        for (bar, effect) in resolved {
            if !bar.alive() {
                self.restore()?;
                return Ok(None);
            }
            self.set_accent(bar, effect, style.color)?;
        }
        self.peek(if style.show_peek {
            None
        } else {
            Peek::find(main)
        })?;
        Ok(Some(Report {
            xaml: false,
            primary,
        }))
    }

    pub(super) fn restore(&mut self) -> Result<()> {
        let mut result = self.peek(None);
        for bar in self.accents.keys().copied().collect::<Vec<_>>() {
            result = result.and(self.restore_accent(bar));
        }
        result
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::SimulatedBar;
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongW, IsWindowVisible,
    };

    #[test]
    fn accent_is_abgr_and_only_acrylic_requires_nonzero_alpha() {
        let rgba = [0x12, 0x34, 0xab, 0];
        assert_eq!(policy(Effect::Acrylic, rgba), Some([4, 0, 0x01ab3412, 0]));
        assert_eq!(policy(Effect::Clear, rgba), Some([2, 2, 0x00ab3412, 0]));
        assert_eq!(policy(Effect::Opaque, rgba), Some([1, 2, 0x00ab3412, 0]));
        assert_eq!(policy(Effect::Blur, rgba), Some([3, 2, 0x00ab3412, 0]));
        assert_eq!(policy(Effect::Normal, rgba), None);
    }

    #[test]
    fn transparent_colors_change_only_the_accent_policy_payload() {
        assert_eq!(WCA_ACCENT_POLICY, 19);
        for effect in [Effect::Clear, Effect::Opaque, Effect::Blur, Effect::Acrylic] {
            let a = policy(effect, [1, 2, 3, 7]).unwrap();
            let b = policy(effect, [1, 2, 3, 255]).unwrap();
            assert_eq!(a[2], 0x07030201);
            assert_eq!(b[2], 0xff030201);
            assert_eq!([a[0], a[1], a[3]], [b[0], b[1], b[3]]);
        }
    }

    #[test]
    fn native_simulated_reused_handle_is_never_styled_or_shown() {
        let hwnd = SimulatedBar::new();
        let stale = Bar {
            hwnd: hwnd.0,
            pid: window_pid(hwnd.0),
            primary: true,
        };
        let original = unsafe { GetWindowLongW(hwnd.0, GWL_EXSTYLE) };
        let mut shell = Shell::default();
        for effect in [Effect::Clear, Effect::Opaque, Effect::Blur, Effect::Acrylic] {
            assert!(shell.set_accent(stale, effect, [1, 2, 3, 4]).is_err());
        }
        assert!(Peek::find(stale).is_none());
        assert!(
            !Peek {
                bar: stale,
                button: hwnd.0
            }
            .show(true)
        );
        shell.accents.insert(stale, ([0; 4], Instant::now()));
        shell.restore().unwrap();
        assert!(shell.accents.is_empty());
        assert_eq!(unsafe { IsWindowVisible(hwnd.0) }, 0);
        assert_eq!(unsafe { GetWindowLongW(hwnd.0, GWL_EXSTYLE) }, original);
    }
}
