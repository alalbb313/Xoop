use super::checked;
use crate::layout::Rect;
use anyhow::{Context, Result, bail};
use raw_window_handle::RawWindowHandle;
use std::{
    ptr::{null, null_mut},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::{
        Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo, UNSIGNED_RATIO},
        Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint, RDW_INVALIDATE, RedrawWindow},
    },
};

// A default Windows timer tick can cover several high-refresh frames.
// Hold the shorter resolution only while the interactive popup exists.
pub(crate) struct TimerResolution;

impl TimerResolution {
    pub(crate) fn acquire() -> Option<Self> {
        (unsafe { windows_sys::Win32::Media::timeBeginPeriod(1) } == 0).then(|| Self)
    }
}

impl Drop for TimerResolution {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Media::timeEndPeriod(1) };
    }
}

pub(crate) fn overlay_display(bounds: Rect) -> Option<gpui::DisplayId> {
    let (x, y) = bounds.center();
    if !x.is_finite() || !y.is_finite() || bounds.w <= 0. || bounds.h <= 0. {
        return None;
    }
    let center = POINT {
        x: x.floor() as i32,
        y: y.floor() as i32,
    };
    // GPUI's WindowsDisplay uses the HMONITOR itself as the display ID.
    let monitor = unsafe { MonitorFromPoint(center, MONITOR_DEFAULTTONULL) };
    (!monitor.is_null()).then(|| gpui::DisplayId::new(monitor as u64))
}

pub(crate) fn invalidate(handle: RawWindowHandle) -> Result<()> {
    let RawWindowHandle::Win32(window) = handle else {
        bail!("需要 Win32 预览窗口");
    };
    // GPUI lends a live, non-null HWND. Let Windows coalesce WM_PAINT
    // messages instead of re-entering the renderer from this callback.
    let hwnd = window.hwnd.get() as HWND;
    checked(unsafe { RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE) })
        .context("RedrawWindow")
}

fn interval(rate: UNSIGNED_RATIO) -> Option<Duration> {
    // Keep fractional rates such as 60000/1001. Reject invalid or implausibly
    // fast clocks so an unavailable compositor cannot cause a busy loop.
    let hz = f64::from(rate.uiNumerator) / f64::from(rate.uiDenominator);
    if !(1.0..=1000.0).contains(&hz) {
        return None;
    }
    gpui::refresh_interval_from_hz(hz)
}

pub(crate) fn compositor_interval() -> Option<Duration> {
    let mut timing = DWM_TIMING_INFO {
        cbSize: size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    // DWM reports the desktop clock with a null HWND, independent of the
    // target monitor. Both rates come from the same timing sample.
    if unsafe { DwmGetCompositionTimingInfo(null_mut(), &mut timing) } < 0 {
        return None;
    }
    interval(timing.rateRefresh).or_else(|| interval(timing.rateCompose))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_refresh_periods_and_unavailable_clocks() {
        let period = |n, d| {
            interval(UNSIGNED_RATIO {
                uiNumerator: n,
                uiDenominator: d,
            })
        };
        assert_eq!(period(60_000, 1001), Some(Duration::from_nanos(16_683_333)));
        assert_eq!(period(144, 1), Some(Duration::from_nanos(6_944_444)));
        for (n, d) in [(0, 0), (0, 1), (60, 0), (u32::MAX, 1)] {
            assert_eq!(period(n, d), None);
        }
    }
}
