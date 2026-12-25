//! Only restore the explicit pre-panel target. Never substitute whichever
//! window has happened to take focus.
use super::output::Batch;
use super::*;
use windows_sys::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Target {
    root: usize,
    focus: usize,
    pid: u32,
    thread: u32,
    focus_thread: u32,
}

pub(super) fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

fn idle() -> bool {
    [
        VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_V, VK_LBUTTON, VK_RBUTTON, VK_MBUTTON,
    ]
    .into_iter()
    .all(|vk| unsafe { GetAsyncKeyState(vk.into()) } >= 0)
}

fn editing(focus: HWND) -> bool {
    let name = crate::platform::class_name(focus).to_ascii_lowercase();
    name == "edit" || name.starts_with("richedit") || name.starts_with("windowsforms10.edit.")
}

impl Target {
    pub fn from_history(history: &History) -> Option<Self> {
        Self::inspect(history.paste_target, history.paste_focus)
    }

    fn inspect(root: usize, focus: usize) -> Option<Self> {
        if root == 0 || focus == 0 {
            return None;
        }
        let (window, field) = (root as HWND, focus as HWND);
        let mut pid = 0;
        let mut field_pid = 0;
        unsafe {
            let thread = GetWindowThreadProcessId(window, &mut pid);
            let focus_thread = GetWindowThreadProcessId(field, &mut field_pid);
            if pid == 0
                || pid == std::process::id()
                || field_pid != pid
                || thread == 0
                || focus_thread == 0
                || GetAncestor(window, GA_ROOT) != window
                || GetAncestor(field, GA_ROOT) != window
                || IsWindowVisible(window) == 0
                || IsWindowVisible(field) == 0
                || IsIconic(window) != 0
                || IsWindowEnabled(window) == 0
                || IsWindowEnabled(field) == 0
                || matches!(
                    crate::platform::class_name(window).as_str(),
                    "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
                )
                || (editing(field)
                    && GetWindowLongW(field, GWL_STYLE) & (ES_PASSWORD | ES_READONLY) != 0)
            {
                return None;
            }
            Some(Self {
                root,
                focus,
                pid,
                thread,
                focus_thread,
            })
        }
    }

    pub fn ready(self, owner: usize) -> bool {
        owner != 0
            && crate::platform::window_pid(owner as HWND) == std::process::id()
            && Self::inspect(self.root, self.focus) == Some(self)
            && unsafe { GetForegroundWindow() as usize } == owner
    }

    pub fn refocus(self, owner: usize) -> bool {
        self.ready(owner) && unsafe { SetForegroundWindow(self.root as HWND) } != 0
    }

    pub fn restoring(self, owner: usize) -> bool {
        unsafe { GetForegroundWindow() as usize == owner }
    }

    fn accepts(
        self,
        live: Option<Self>,
        foreground: usize,
        active: usize,
        focused: usize,
        busy: bool,
    ) -> bool {
        !busy
            && live == Some(self)
            && self.root == foreground
            && self.root == active
            && self.focus == focused
    }

    pub fn focused(self) -> bool {
        let live = Self::inspect(self.root, self.focus);
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            if GetGUIThreadInfo(0, &mut info) == 0 {
                return false;
            }
            self.accepts(
                live,
                GetForegroundWindow() as usize,
                info.hwndActive as usize,
                info.hwndFocus as usize,
                !info.hwndCapture.is_null()
                    || info.flags
                        & (GUI_INMENUMODE
                            | GUI_INMOVESIZE
                            | GUI_SYSTEMMENUMODE
                            | GUI_POPUPMENUMODE)
                        != 0,
            )
        }
    }

    // None is retryable only before touching the clipboard. Once it is
    // cleared, no failure can safely be retried, including a paste timeout.
    pub fn send(self, owner: usize, previous: u32, batch: &Batch) -> Result<Option<u32>> {
        ensure!(owner != 0 && crate::platform::window_pid(owner as HWND) == std::process::id());
        // Avoid allocating another image while a known owner holds the lock.
        // OpenClipboard still decides the result for anonymous readers.
        if !unsafe { GetOpenClipboardWindow() }.is_null() {
            return Ok(None);
        }
        let mut blocks = Vec::new();
        if let Some(data) = &batch.html {
            let html = unsafe { RegisterClipboardFormatW(w!("HTML Format")) };
            ensure!(html != 0);
            blocks.push((html, Block::from_bytes(data)?));
        }
        for part in &batch.parts {
            ensure!(matches!(part.format, CF_UNICODETEXT | CF_DIBV5 | CF_HDROP));
            blocks.push((part.format.into(), Block::from_bytes(&part.data)?));
        }
        ensure!(!blocks.is_empty());
        // Take ownership only after preparing all the data and re-checking
        // inside OpenClipboard. Never paste an earlier clipboard payload.
        let Some(open) = Open::new(owner as HWND) else {
            return Ok(None);
        };
        ensure!(previous == sequence() && idle() && self.focused());
        ensure!(unsafe { EmptyClipboard() } != 0);
        for (format, block) in blocks {
            ensure!(!unsafe { SetClipboardData(format, block.0) }.is_null());
            std::mem::forget(block);
        }
        drop(open);
        let written = sequence();
        let direct = editing(self.focus as HWND);
        ensure!(written != 0 && written != previous && idle() && self.focused());
        ensure!(unsafe { GetClipboardOwner() } == owner as HWND && sequence() == written);
        if direct {
            // A timeout cannot be retried: the first message may have arrived.
            let mut result = 0;
            ensure!(
                unsafe {
                    SendMessageTimeoutW(
                        self.focus as HWND,
                        WM_PASTE,
                        0,
                        0,
                        SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT | SMTO_BLOCK,
                        180,
                        &mut result,
                    )
                } != 0
            );
        } else {
            // Browsers and other custom editors usually ignore WM_PASTE.
            // Send a single chord, never after a WM_PASTE attempt.
            let event = |key, up| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: key,
                        dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                        ..Default::default()
                    },
                },
            };
            let input = [
                event(VK_CONTROL, false),
                event(VK_V, false),
                event(VK_V, true),
                event(VK_CONTROL, true),
            ];
            ensure!(unsafe { SendInput(4, input.as_ptr(), size_of::<INPUT>() as i32) } == 4);
        }
        Ok(Some(written))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn focus_checks_fail_closed_without_sending_input() {
        let t = Target {
            root: 11,
            focus: 12,
            pid: 13,
            thread: 14,
            focus_thread: 15,
        };
        assert!(t.accepts(Some(t), 11, 11, 12, false));
        for other in [
            None,
            Some(Target { pid: 77, ..t }),
            Some(Target { thread: 77, ..t }),
            Some(Target {
                focus_thread: 77,
                ..t
            }),
        ] {
            assert!(!t.accepts(other, 11, 11, 12, false));
        }
        assert!(!t.accepts(Some(t), 99, 11, 12, false));
        assert!(!t.accepts(Some(t), 11, 77, 12, false));
        assert!(!t.accepts(Some(t), 11, 11, 13, false));
        assert!(!t.accepts(Some(t), 11, 11, 12, true));
    }
}
