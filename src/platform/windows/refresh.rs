use crate::layout::Rect;
use std::{ptr::null_mut, time::Duration};
use windows_sys::Win32::{
    Foundation::POINT,
    Graphics::{
        Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo, UNSIGNED_RATIO},
        Gdi::{
            DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW, HMONITOR,
            MONITOR_DEFAULTTONULL, MONITORINFOEXW, MonitorFromPoint,
        },
    },
    UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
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

fn monitor(bounds: Rect) -> Option<HMONITOR> {
    let (x, y) = bounds.center();
    if !x.is_finite() || !y.is_finite() || bounds.w <= 0. || bounds.h <= 0. {
        return None;
    }
    let center = POINT {
        x: x.floor() as i32,
        y: y.floor() as i32,
    };
    let monitor = unsafe { MonitorFromPoint(center, MONITOR_DEFAULTTONULL) };
    (!monitor.is_null()).then_some(monitor)
}

pub(crate) fn scale(bounds: Rect) -> f32 {
    let (mut x, mut y) = (0, 0);
    if let Some(monitor) = monitor(bounds)
        && unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) } >= 0
        && x > 0
    {
        x as f32 / 96.
    } else {
        1.
    }
}

pub(crate) fn display_interval(bounds: Rect) -> Option<Duration> {
    let monitor = monitor(bounds)?;
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: both output structures have their sizes set, and szDevice
    // contains the display name read from this monitor.
    if unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) } == 0
        || unsafe { EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) }
            == 0
    {
        return None;
    }
    let hz = mode.dmDisplayFrequency;
    (2..=1000)
        .contains(&hz)
        .then(|| Duration::from_secs_f64(1. / f64::from(hz)))
}

fn interval(rate: UNSIGNED_RATIO) -> Option<Duration> {
    // Keep fractional rates such as 60000/1001. Reject invalid or implausibly
    // fast clocks so an unavailable compositor cannot cause a busy loop.
    let hz = f64::from(rate.uiNumerator) / f64::from(rate.uiDenominator);
    if !(1.0..=1000.0).contains(&hz) {
        return None;
    }
    Some(Duration::from_secs_f64(1. / hz))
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
