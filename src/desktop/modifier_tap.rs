//! Only active while a canvas has a modifier-only magnifier binding. The
//! platform monitors report a modifier family or an interruption, never text.
use super::Binding;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_SHIFT};

#[derive(Default)]
struct Taps {
    pressed: bool,
    first: Option<Instant>,
}

impl Taps {
    fn advance(&mut self, target: bool, down: bool, now: Instant) -> bool {
        if !target {
            if down {
                self.first = None;
            }
            return false;
        }
        if std::mem::replace(&mut self.pressed, down) || !down {
            return false;
        }
        if self
            .first
            .take()
            .is_some_and(|t| now.saturating_duration_since(t) <= Duration::from_millis(450))
        {
            return true;
        }
        self.first = Some(now);
        false
    }
}

struct Session {
    binding: Binding,
    taps: Taps,
    pending: bool,
    wake: cpui::Waker,
}
static ACTIVE: AtomicBool = AtomicBool::new(false);
static SESSION: Mutex<Option<Session>> = Mutex::new(None);

pub(super) fn clear() {
    if ACTIVE.swap(false, Ordering::Relaxed) {
        *SESSION.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

pub(super) fn sync(binding: Option<Binding>, wake: cpui::Waker) -> Option<Binding> {
    let Some(binding) = binding else {
        clear();
        return None;
    };
    let mut state = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = state.as_mut()
        && s.binding == binding
    {
        return std::mem::take(&mut s.pending).then_some(binding);
    }
    *state = Some(Session {
        binding,
        taps: Taps::default(),
        pending: false,
        wake,
    });
    ACTIVE.store(true, Ordering::Relaxed);
    None
}

pub(crate) enum Key {
    Control,
    Alt,
    Shift,
    Other,
}

pub(crate) fn event(key: Key, down: bool) {
    if !ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    let bit = match key {
        Key::Control => MOD_CONTROL,
        Key::Alt => MOD_ALT,
        Key::Shift => MOD_SHIFT,
        Key::Other => 0,
    };
    let wake = {
        let mut state = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(s) = state.as_mut() else {
            return;
        };
        if !s.taps.advance(bit == s.binding.mods, down, Instant::now()) {
            return;
        }
        s.pending = true;
        s.wake.clone()
    };
    wake.wake();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_distinct_taps_without_an_intervening_shortcut() {
        let t = Instant::now();
        let mut taps = Taps::default();
        for (target, down) in [
            (true, true),
            (true, true),
            (false, true),
            (true, false),
            (true, true),
            (true, false),
        ] {
            assert!(!taps.advance(target, down, t));
        }
        let later = t + Duration::from_millis(451);
        assert!(!taps.advance(true, true, later));
        assert!(!taps.advance(true, false, later));
        assert!(taps.advance(true, true, later + Duration::from_millis(450)));
    }
}
