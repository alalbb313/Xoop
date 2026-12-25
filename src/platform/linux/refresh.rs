use crate::layout::Rect;
use std::time::Duration;
use x11rb::protocol::randr::{ConnectionExt as _, GetCrtcInfoReply, ModeFlag, ModeInfo, SetConfig};

pub(crate) fn scale(_: Rect) -> f32 {
    std::env::var("WINIT_X11_SCALE_FACTOR")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|s| (0.5..=8.).contains(s))
        .unwrap_or(1.)
}

/// Query the actual output under the popup, including fractional modes.
pub(crate) fn interval(bounds: Rect) -> Option<Duration> {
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
        Ok(select_interval(bounds, &screen.modes, crtcs))
    })
    .ok()
    .flatten()
}

fn select_interval(
    bounds: Rect,
    modes: &[ModeInfo],
    crtcs: impl IntoIterator<Item = GetCrtcInfoReply>,
) -> Option<Duration> {
    let mut target = None;
    let mut largest = 0.;
    for crtc in crtcs {
        if crtc.status != SetConfig::SUCCESS || crtc.mode == 0 {
            continue;
        }
        let Some(interval) = modes.iter().find(|m| m.id == crtc.mode).and_then(period) else {
            continue;
        };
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
    target
}

fn period(mode: &ModeInfo) -> Option<Duration> {
    let total = u64::from(mode.htotal) * u64::from(mode.vtotal);
    let mut hz = f64::from(mode.dot_clock) / total as f64;
    if mode.mode_flags.contains(ModeFlag::INTERLACE) {
        hz *= 2.;
    }
    if mode.mode_flags.contains(ModeFlag::DOUBLE_SCAN) {
        hz *= 0.5;
    }
    (1.0..=1000.0)
        .contains(&hz)
        .then(|| Duration::from_secs_f64(1. / hz))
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
    fn fractional_rates_include_scan_flags() {
        let mut m = mode(1, 119_880_000);
        for (flags, hz) in [
            (ModeFlag::default(), 59.94),
            (ModeFlag::INTERLACE, 119.88),
            (ModeFlag::DOUBLE_SCAN, 29.97),
        ] {
            m.mode_flags = flags;
            assert_eq!(period(&m), Some(Duration::from_secs_f64(1. / hz)));
        }
        assert_eq!(period(&mode(1, 0)), None);
        m.htotal = 0;
        assert_eq!(period(&m), None);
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
            select_interval(bounds, &modes, outputs()),
            Some(Duration::from_secs_f64(1. / 144.))
        );
        let outside = Rect::new(1920., 0., 100., 100.);
        assert_eq!(select_interval(outside, &modes, outputs()), None);
    }
}
