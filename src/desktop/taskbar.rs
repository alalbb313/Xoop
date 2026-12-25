//! All shell calls and engine management run off the CPUI thread.
//! The monitor owns only visual overrides and releases them on shutdown.
use super::{BarConfig, Effect};
use anyhow::{Context, Result};
use std::{
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread::{self, JoinHandle},
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, GetLastError},
        System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE},
    },
    core::w,
};

mod legacy;
#[cfg(target_pointer_width = "64")]
mod modern;
#[cfg(target_pointer_width = "64")]
#[path = "../../crates/xoop-taskbar/src/protocol.rs"]
mod protocol;
mod rules;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Report {
    pub xaml: bool,
    pub primary: Effect,
}

#[derive(Clone, Copy)]
enum Command {
    Apply(BarConfig),
    Restore,
}

#[derive(Default)]
struct State {
    next: Option<Command>,
    applying: bool,
    shutdown: bool,
    report: Report,
    error: Option<String>,
}

#[derive(Default)]
struct Mailbox {
    state: Mutex<State>,
    wake: Condvar,
}

impl Mailbox {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn send(&self, command: Command) {
        let mut state = self.lock();
        // Turning the effect off supersedes any queued slider changes.
        state.next = Some(command);
        state.error = None;
        self.wake.notify_one();
    }

    fn run(&self, ui: cpui::Waker) -> Result<()> {
        let mut shell = Shell::default();
        let xaml = xaml_supported();
        let mut active: Option<BarConfig> = None;
        let mut failures = 0;
        loop {
            let dynamic = active.as_ref().is_some_and(|s| {
                s.visible.is_some()
                    || s.maximized.is_some()
                    || s.start.is_some()
                    || s.search.is_some()
                    || s.task_view.is_some()
            });
            let delay = Duration::from_millis(if xaml && self.lock().applying {
                120
            } else if dynamic || failures > 0 {
                300
            } else {
                750
            });
            let command = {
                let idle = |s: &mut State| !s.shutdown && s.next.is_none();
                let mut state = if active.is_some() {
                    self.wake
                        .wait_timeout_while(self.lock(), delay, idle)
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                } else {
                    // Keep the worker available for retry without polling the
                    // desktop while the effects are disabled.
                    self.wake
                        .wait_while(self.lock(), idle)
                        .unwrap_or_else(|e| e.into_inner())
                };
                if state.shutdown {
                    break;
                }
                if state.next.is_some() {
                    failures = 0;
                    state.applying = true;
                }
                state.next.take()
            };
            match command {
                Some(Command::Apply(style)) => active = Some(style),
                Some(Command::Restore) => {
                    active = None;
                    let result = shell.restore();
                    let mut state = self.lock();
                    state.applying = false;
                    state.report = Report::default();
                    if state.next.is_none() {
                        state.error = result.err().map(|e| e.to_string());
                    }
                    drop(state);
                    ui.wake();
                    continue;
                }
                None => {}
            }
            let Some(style) = &active else { continue };
            // Never hold the mailbox lock across User32 or shell calls.
            let conflict = another_instance();
            let result = if conflict {
                shell.classic.release_accents();
                Err(anyhow::anyhow!("请先退出独立运行的 TranslucentTB"))
            } else {
                shell.refresh(style)
            };
            match result {
                Ok(Some(report)) => {
                    failures = 0;
                    let mut state = self.lock();
                    let changed = state.applying || state.report != report;
                    state.report = report;
                    state.applying = false;
                    drop(state);
                    if changed {
                        ui.wake();
                    }
                }
                Ok(None) => {
                    // Login and a shell restart can temporarily leave no
                    // taskbar. Keep the requested style until Explorer returns.
                    failures = 0;
                    let mut state = self.lock();
                    let changed = !state.applying;
                    state.applying = true;
                    state.report = Report::default();
                    drop(state);
                    if changed {
                        ui.wake();
                    }
                }
                Err(error) => {
                    failures += 1;
                    if !xaml && !conflict && failures < 6 {
                        let mut state = self.lock();
                        let changed = !state.applying;
                        state.applying = true;
                        drop(state);
                        if changed {
                            ui.wake();
                        }
                        continue;
                    }
                    // A failed Windows 11 engine is never replaced with
                    // a window opacity override or a restart loop.
                    active = None;
                    failures = 0;
                    let error = shell.restore().err().unwrap_or(error);
                    let mut state = self.lock();
                    state.applying = false;
                    state.report = Report::default();
                    if state.next.is_none() {
                        state.error = Some(error.to_string());
                    }
                    drop(state);
                    ui.wake();
                }
            }
        }
        shell.restore()
    }
}

// A 32-bit process cannot host the Windows 11 taskbar extension. Keep the
// classic Explorer background path available for native 32-bit Windows.
fn xaml_supported() -> bool {
    #[cfg(target_pointer_width = "64")]
    return modern::supported();
    #[cfg(target_pointer_width = "32")]
    false
}

#[derive(Default)]
struct Shell {
    classic: legacy::Shell,
    #[cfg(target_pointer_width = "64")]
    xaml: Option<modern::Engine>,
}

impl Shell {
    fn refresh(&mut self, style: &BarConfig) -> Result<Option<Report>> {
        #[cfg(target_pointer_width = "64")]
        if xaml_supported() {
            return self
                .xaml
                .get_or_insert_with(modern::Engine::default)
                .refresh(style);
        }
        self.classic.refresh(style)
    }

    // Keep failed overrides so the existing Retry button can restore them.
    fn restore(&mut self) -> Result<()> {
        #[cfg(target_pointer_width = "64")]
        if let Some(current) = &mut self.xaml {
            current.restore()?;
            self.xaml = None;
        }
        self.classic.restore()
    }
}

struct Worker {
    mailbox: Arc<Mailbox>,
    thread: JoinHandle<Result<()>>,
}

#[derive(Default)]
pub(super) struct Taskbar {
    worker: Option<Worker>,
}

impl Taskbar {
    pub(super) fn xaml(&self) -> bool {
        xaml_supported()
    }
    pub(super) fn report(&self) -> Report {
        self.worker
            .as_ref()
            .map(|w| w.mailbox.lock().report)
            .unwrap_or_default()
    }

    pub(super) fn running(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|w| !w.thread.is_finished())
    }

    pub(super) fn pending(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| {
            let state = w.mailbox.lock();
            state.applying || state.next.is_some()
        })
    }

    pub(super) fn take_error(&mut self) -> Option<String> {
        self.worker.as_ref()?.mailbox.lock().error.take()
    }

    pub(super) fn apply(&mut self, style: &BarConfig, ui: cpui::Waker) -> Result<()> {
        if !self.running() {
            self.stop()?;
            let mailbox = Arc::new(Mailbox::default());
            let state = mailbox.clone();
            let thread = thread::Builder::new()
                .name("Xoop taskbar".into())
                .spawn(move || state.run(ui))?;
            self.worker = Some(Worker { mailbox, thread });
        }
        self.worker
            .as_ref()
            .context("任务栏控制器未启动")?
            .mailbox
            .send(Command::Apply(*style));
        Ok(())
    }

    pub(super) fn disable(&mut self) -> Result<()> {
        if !self.running() {
            return self.stop();
        }
        if let Some(worker) = &self.worker {
            worker.mailbox.send(Command::Restore);
        }
        Ok(())
    }

    pub(super) fn stop(&mut self) -> Result<()> {
        if let Some(worker) = self.worker.take() {
            worker.mailbox.lock().shutdown = true;
            worker.mailbox.wake.notify_one();
            worker
                .thread
                .join()
                .map_err(|_| anyhow::anyhow!("任务栏控制器异常退出"))??;
        }
        Ok(())
    }
}

impl Drop for Taskbar {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

// Read-only coexistence check using the standalone app's single-instance ID.
fn another_instance() -> bool {
    let mutex = unsafe {
        OpenMutexW(
            SYNCHRONIZATION_SYNCHRONIZE,
            0,
            w!("344635E9-9AE4-4E60-B128-D53E25AB70A7"),
        )
    };
    if mutex.is_null() {
        return unsafe { GetLastError() } != ERROR_FILE_NOT_FOUND;
    }
    unsafe { CloseHandle(mutex) };
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, IsWindowVisible, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_POPUP,
        },
    };

    // Exercise the real User32 calls on hidden, nonactivating test HWNDs.
    // These tests never enumerate or modify Explorer windows.
    pub(super) struct SimulatedBar(pub(super) HWND);
    impl SimulatedBar {
        pub(super) fn new() -> Self {
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("STATIC"),
                    null(),
                    WS_POPUP,
                    0,
                    0,
                    4,
                    4,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                )
            };
            assert!(!hwnd.is_null());
            assert_eq!(unsafe { IsWindowVisible(hwnd) }, 0);
            Self(hwnd)
        }
    }

    impl Drop for SimulatedBar {
        fn drop(&mut self) {
            unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn settings_can_submit_a_new_color_before_the_previous_request_finishes() {
        let mailbox = Mailbox::default();
        mailbox.lock().applying = true;
        let mut style = BarConfig::default();
        for alpha in 0..=255 {
            style.color[3] = alpha;
            mailbox.send(Command::Apply(style));
        }
        let state = mailbox.lock();
        let Some(Command::Apply(next)) = state.next else {
            panic!("missing color")
        };
        assert_eq!(next.color[3], 255);
        assert!(state.applying);
    }

    #[test]
    fn disabling_supersedes_queued_styles_and_can_be_retried_or_reenabled() {
        let mailbox = Mailbox::default();
        mailbox.send(Command::Apply(BarConfig::default()));
        mailbox.send(Command::Restore);
        assert!(matches!(mailbox.lock().next.take(), Some(Command::Restore)));
        mailbox.lock().error = Some("restore failed".into());
        mailbox.send(Command::Restore);
        assert!(mailbox.lock().error.is_none());
        assert!(matches!(mailbox.lock().next, Some(Command::Restore)));
        mailbox.send(Command::Apply(BarConfig::default()));
        assert!(matches!(mailbox.lock().next, Some(Command::Apply(_))));
    }
}
