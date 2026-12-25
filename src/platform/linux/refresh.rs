use crate::layout::Rect;
use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};
use x11rb::protocol::randr::{ConnectionExt as _, GetCrtcInfoReply, ModeFlag, ModeInfo, SetConfig};

#[derive(Clone, Copy)]
struct Mapping {
    pixels: Rect,
    logical: Rect,
    dpi: f32,
}

thread_local! {
    static MAPPINGS: RefCell<Vec<Mapping>> = const { RefCell::new(Vec::new()) };
    static XFT: Cell<Option<(Instant, f32)>> = const { Cell::new(None) };
}

fn fallback_scale(env: &str, xft_dpi: impl FnOnce() -> Option<f32>) -> f32 {
    if env.eq_ignore_ascii_case("randr") {
        return 1.;
    }
    env.parse::<f32>()
        .ok()
        .or_else(|| xft_dpi().map(|dpi| dpi / 96.))
        .filter(|s| (0.5..=8.).contains(s))
        .unwrap_or(1.)
}

fn window_scale(screens: &[Mapping], bounds: Rect) -> Option<f32> {
    let mut largest = 0.;
    let mut dpi = None;
    for m in screens {
        let b = m.pixels;
        let width = (bounds.x + bounds.w).min(b.x + b.w) - bounds.x.max(b.x);
        let height = (bounds.y + bounds.h).min(b.y + b.h) - bounds.y.max(b.y);
        let area = width.max(0.) * height.max(0.);
        if area > largest {
            largest = area;
            dpi = Some(m.dpi);
        }
    }
    dpi
}

pub(crate) fn scale(bounds: Rect) -> f32 {
    if let Some(scale) = MAPPINGS.with_borrow(|screens| window_scale(screens, bounds)) {
        return scale;
    }
    // Before the first CPUI frame (or on a worker), consult the same X resource
    // as winit. Once the window mounts its XSettings/RandR result wins.
    if let Some((at, dpi)) = XFT.get()
        && at.elapsed() < Duration::from_secs(2)
    {
        return dpi;
    }
    let env = std::env::var("WINIT_X11_SCALE_FACTOR").unwrap_or_default();
    let dpi = fallback_scale(&env, || {
        super::display(|x| {
            let db = x11rb::resource_manager::new_from_default(&x.conn)?;
            Ok(db
                .get_string("Xft.dpi", "")
                .and_then(|v| v.parse::<f32>().ok()))
        })
        .ok()
        .flatten()
    });
    XFT.set(Some((Instant::now(), dpi)));
    dpi
}

fn bounds(m: &cpui::Monitor) -> Rect {
    let b = m.bounds;
    Rect::new(b.x, b.y, b.w, b.h)
}

// CPUI keeps adjoining monitors together in logical space. With two different
// scales, dividing an absolute X11 position by the target scale moves a popup
// to the wrong display. Pair the logical origins with winit's active CRTC order.
pub(crate) fn sync_monitors(ui: &cpui::Ui<'_>) {
    let monitors = ui.monitors();
    MAPPINGS.with_borrow_mut(|maps| {
        if maps.len() == monitors.len()
            && maps
                .iter()
                .zip(monitors)
                .all(|(m, s)| m.logical == bounds(s) && m.dpi == s.scale)
        {
            return;
        }
        let mixed = monitors.windows(2).any(|p| p[0].scale != p[1].scale);
        let outputs = if mixed {
            super::display(|x| {
                let resources = x.conn.randr_get_screen_resources_current(x.root)?.reply()?;
                let outputs = crtcs(x, &resources.crtcs, resources.config_timestamp)?;
                Ok(outputs
                    .into_iter()
                    .filter(|c| c.width != 0 && c.height != 0 && !c.outputs.is_empty())
                    .map(|c| Rect::new(c.x.into(), c.y.into(), c.width.into(), c.height.into()))
                    .collect::<Vec<_>>())
            })
            .unwrap_or_default()
        } else {
            Vec::new()
        };
        maps.clear();
        maps.extend(monitors.iter().enumerate().map(|(i, m)| {
            let logical = bounds(m);
            let dpi = m.scale;
            let scaled = Rect::new(
                logical.x * dpi,
                logical.y * dpi,
                logical.w * dpi,
                logical.h * dpi,
            );
            let pixels = outputs
                .get(i)
                .copied()
                .filter(|p| {
                    outputs.len() == monitors.len()
                        && (p.w - scaled.w).abs() < 1.
                        && (p.h - scaled.h).abs() < 1.
                })
                .unwrap_or(scaled);
            Mapping {
                pixels,
                logical,
                dpi,
            }
        }));
    });
}

fn convert(screens: &[Mapping], r: Rect, to_pixels: bool, fallback: f32) -> Rect {
    // CPUI places the top-left on its nearest monitor, whereas winit sizes
    // the whole window using the monitor with the largest physical overlap.
    let distance = |m: &Mapping| {
        let b = if to_pixels { m.logical } else { m.pixels };
        let dx = (b.x - r.x).max(r.x - b.x - b.w).max(0.);
        let dy = (b.y - r.y).max(r.y - b.y - b.h).max(0.);
        dx * dx + dy * dy
    };
    let screen = screens
        .iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)));
    let (src, dst, dpi) = match screen {
        Some(m) if to_pixels => (m.logical, m.pixels, m.dpi),
        Some(m) => (m.pixels, m.logical, m.dpi),
        None => (Rect::default(), Rect::default(), fallback),
    };
    let offset = |n: f32| if to_pixels { n * dpi } else { n / dpi };
    let size_dpi = if to_pixels {
        fallback
    } else {
        window_scale(screens, r).unwrap_or(dpi)
    };
    let length = |n: f32| {
        if to_pixels {
            n * size_dpi
        } else {
            n / size_dpi
        }
    };
    Rect::new(
        dst.x + offset(r.x - src.x),
        dst.y + offset(r.y - src.y),
        length(r.w),
        length(r.h),
    )
}

pub(crate) fn logical_frame(ui: &cpui::Ui<'_>, pixels: Rect) -> Rect {
    sync_monitors(ui);
    initial_frame(pixels, ui.scale_factor())
}

pub(crate) fn initial_frame(pixels: Rect, dpi: f32) -> Rect {
    MAPPINGS.with_borrow(|screens| convert(screens, pixels, false, dpi))
}

pub(crate) fn physical_frame(ui: &cpui::Ui<'_>, logical: Rect) -> Rect {
    sync_monitors(ui);
    MAPPINGS.with_borrow(|screens| convert(screens, logical, true, ui.scale_factor()))
}

fn crtcs(x: &super::X11, ids: &[u32], timestamp: u32) -> anyhow::Result<Vec<GetCrtcInfoReply>> {
    // Pipeline the requests while preserving RandR's CRTC order.
    let requests = ids
        .iter()
        .map(|&id| x.conn.randr_get_crtc_info(id, timestamp))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(requests
        .into_iter()
        .filter_map(|request| request.reply().ok())
        .collect())
}

/// Query the actual output under the popup, including fractional modes.
pub(crate) fn interval(bounds: Rect) -> Option<Duration> {
    super::display(|x| {
        let screen = x.conn.randr_get_screen_resources_current(x.root)?.reply()?;
        let crtcs = crtcs(x, &screen.crtcs, screen.config_timestamp)?;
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

    #[test]
    fn xft_uses_96_dpi_unless_winit_overrides_it() {
        assert_eq!(fallback_scale("", || Some(144.)), 1.5);
        assert_eq!(fallback_scale("1.25", || Some(192.)), 1.25);
        assert_eq!(fallback_scale("randr", || Some(192.)), 1.);
        assert_eq!(fallback_scale("", || Some(f32::NAN)), 1.);
    }

    #[test]
    fn popup_uses_the_logical_origin_of_the_second_monitor() {
        let displays = [
            Mapping {
                pixels: Rect::new(0., 0., 1920., 1080.),
                logical: Rect::new(0., 0., 1920., 1080.),
                dpi: 1.,
            },
            Mapping {
                pixels: Rect::new(1920., -200., 2560., 1440.),
                logical: Rect::new(1920., -200., 1280., 720.),
                dpi: 2.,
            },
        ];
        let physical = Rect::new(2020., -140., 760., 1100.);
        let logical = Rect::new(1970., -170., 380., 550.);
        assert_eq!(convert(&displays, physical, false, 1.), logical);
        assert_eq!(convert(&displays, logical, true, 2.), physical);
        let span = Rect::new(0., 0., 4480., 1080.);
        let logical = Rect::new(0., 0., 2240., 540.);
        assert_eq!(convert(&displays, span, false, 1.), logical);
        assert_eq!(convert(&displays, logical, true, 2.), span);
    }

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
