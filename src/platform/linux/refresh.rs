use crate::layout::Rect;
use raw_window_handle::RawWindowHandle;
use std::time::Duration;
use x11rb::{
    connection::Connection,
    protocol::{
        randr::{ConnectionExt as _, GetCrtcInfoReply, ModeFlag, ModeInfo, SetConfig},
        xproto::{ConnectionExt as _, EXPOSE_EVENT, EventMask, ExposeEvent},
    },
};

/// Query once when placing a popup. X11 exposes one GPUI display for all
/// monitors on the same X screen, so Window::refresh_interval returns None.
pub(crate) fn intervals(bounds: Rect) -> Option<(Duration, Duration)> {
    super::display(|x| {
        let screen = x.conn.randr_get_screen_resources_current(x.root)?.reply()?;
        // Pipeline the requests while preserving RandR's CRTC order.
        let requests = screen
            .crtcs
            .iter()
            .map(|&id| x.conn.randr_get_crtc_info(id, screen.config_timestamp))
            .collect::<Result<Vec<_>, _>>()?;
        let crtcs = requests
            .into_iter()
            .filter_map(|request| request.reply().ok());
        Ok(select_intervals(bounds, &screen.modes, crtcs))
    })
    .ok()
    .flatten()
}

fn select_intervals(
    bounds: Rect,
    modes: &[ModeInfo],
    crtcs: impl IntoIterator<Item = GetCrtcInfoReply>,
) -> Option<(Duration, Duration)> {
    let mut first = None;
    let mut target = None;
    let mut largest = 0.;
    for crtc in crtcs {
        if crtc.status != SetConfig::SUCCESS || crtc.mode == 0 {
            continue;
        }
        let Some((interval, timer)) = modes.iter().find(|m| m.id == crtc.mode).and_then(periods)
        else {
            continue;
        };
        first.get_or_insert(timer);
        // CRTC dimensions already include rotation. Mirror ties use the first.
        let x = f32::from(crtc.x);
        let y = f32::from(crtc.y);
        let w = (bounds.x + bounds.w).min(x + f32::from(crtc.width)) - bounds.x.max(x);
        let h = (bounds.y + bounds.h).min(y + f32::from(crtc.height)) - bounds.y.max(y);
        let area = w.max(0.) * h.max(0.);
        if area > largest {
            largest = area;
            target = Some(interval);
        }
    }
    target.zip(first)
}

fn periods(mode: &ModeInfo) -> Option<(Duration, Duration)> {
    let total = u64::from(mode.htotal) * u64::from(mode.vtotal);
    // Match gpui_platform_linux 0.3's mode_refresh_rate for its timer. It
    // truncates to millihertz and then microseconds, ignoring scan flags.
    let millihertz = (u64::from(mode.dot_clock) * 1_000).checked_div(total)?;
    let timer = Duration::from_micros(1_000_000_000_u64.checked_div(millihertz)?);
    let mut hz = f64::from(mode.dot_clock) / total as f64;
    if mode.mode_flags.contains(ModeFlag::INTERLACE) {
        hz *= 2.;
    }
    if mode.mode_flags.contains(ModeFlag::DOUBLE_SCAN) {
        hz *= 0.5;
    }
    let interval = gpui::refresh_interval_from_hz(hz)?;
    (!interval.is_zero() && !timer.is_zero()).then_some((interval, timer))
}

pub(crate) fn invalidate(handle: RawWindowHandle) -> anyhow::Result<()> {
    let window = super::xid(handle)?;
    super::display(|x| {
        // GPUI coalesces Expose by window and redraws the entire scene.
        let event = ExposeEvent {
            response_type: EXPOSE_EVENT,
            window,
            width: 1,
            height: 1,
            ..Default::default()
        };
        // The popup can disappear in flight. Don't wait for a server round trip.
        x.conn
            .send_event(false, window, EventMask::EXPOSURE, event)?
            .ignore_error();
        Ok(x.conn.flush()?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(id: u32, dot_clock: u32) -> ModeInfo {
        ModeInfo {
            id,
            dot_clock,
            htotal: 2000,
            vtotal: 1000,
            ..Default::default()
        }
    }

    #[test]
    fn fractional_rates_and_scan_flags_preserve_the_gpui_timer() {
        let mut m = mode(1, 119_880_000);
        let timer = Duration::from_micros(16_683);
        for (flags, hz) in [
            (ModeFlag::default(), 59.94),
            (ModeFlag::INTERLACE, 119.88),
            (ModeFlag::DOUBLE_SCAN, 29.97),
        ] {
            m.mode_flags = flags;
            assert_eq!(periods(&m), Some((Duration::from_secs_f64(1. / hz), timer)));
        }
        assert_eq!(periods(&mode(1, 0)), None);
        m.htotal = 0;
        assert_eq!(periods(&m), None);
    }

    #[test]
    fn largest_overlap_selects_target_independently_of_the_first_active_crtc() {
        let modes = [mode(1, 120_000_000), mode(2, 288_000_000)];
        let outputs = || {
            let crtc = |mode, x| GetCrtcInfoReply {
                mode,
                x,
                width: 1920,
                height: 1080,
                ..Default::default()
            };
            [crtc(0, 0), crtc(1, -1920), crtc(2, 0)]
        };
        let bounds = Rect::new(-200., 0., 1920., 1080.);
        assert_eq!(
            select_intervals(bounds, &modes, outputs()),
            Some((
                Duration::from_secs_f64(1. / 144.),
                Duration::from_micros(16_666)
            ))
        );
        let outside = Rect::new(1920., 0., 100., 100.);
        assert_eq!(select_intervals(outside, &modes, outputs()), None);
    }
}
