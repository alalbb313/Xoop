//! Position-based scrolling avoids a second easing curve in document viewers.
//! COM objects live only on the page driver thread, including pattern discovery.
use super::{CHANGED, Target, pulse::Motion};
use anyhow::{Result, ensure};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::POINT,
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    },
    UI::Accessibility::*,
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
struct Scroll {
    pattern: IUIAutomationScrollPattern,
    extent: i32,
    view: f64,
    position: f64,
    origin: f64,
    probe: Option<Instant>,
}

pub(super) struct Driver {
    scroll: Option<Scroll>,
    // Last field so COM objects are released before the apartment.
    _apartment: Option<Apartment>,
}
impl Driver {
    pub fn new(target: Target, region: [i32; 4]) -> Self {
        let apartment =
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok() }.map(|_| Apartment);
        Self {
            scroll: apartment.as_ref().and_then(|_| Self::find(target, region)),
            _apartment: apartment,
        }
    }
    fn find(target: Target, [x, y, w, h]: [i32; 4]) -> Option<Scroll> {
        let start = Instant::now();
        unsafe {
            let client: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
            client.SetConnectionTimeout(200).ok()?;
            client.SetTransactionTimeout(200).ok()?;
            let walker = client.ControlViewWalker().ok()?;
            let mut element = client
                .ElementFromPoint(POINT {
                    x: x + w / 2,
                    y: y + h / 2,
                })
                .ok()?;
            for _ in 0..10 {
                if start.elapsed() > Duration::from_millis(250) {
                    break;
                }
                let kind = element.CurrentControlType().ok()?;
                if [
                    UIA_DocumentControlTypeId,
                    UIA_PaneControlTypeId,
                    UIA_ListControlTypeId,
                    UIA_TreeControlTypeId,
                    UIA_TableControlTypeId,
                    UIA_DataGridControlTypeId,
                    UIA_GroupControlTypeId,
                ]
                .contains(&kind)
                    && element.CurrentProcessId().ok()? as u32 == target.pid
                    && let Ok(pattern) = element
                        .GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
                    && pattern
                        .CurrentVerticallyScrollable()
                        .is_ok_and(|yes| yes.as_bool())
                    && let Ok(r) = element.CurrentBoundingRectangle()
                    && r.bottom - r.top > 32
                    && let Ok(position) = pattern.CurrentVerticalScrollPercent()
                    && let Ok(view) = pattern.CurrentVerticalViewSize()
                    && destination(position, view, 1, r.bottom - r.top).is_some()
                {
                    return Some(Scroll {
                        pattern,
                        extent: r.bottom - r.top,
                        view,
                        position,
                        origin: position,
                        probe: Some(Instant::now()),
                    });
                }
                element = walker.GetParentElement(&element).ok()?;
            }
        }
        None
    }
    pub fn advance(
        &mut self,
        target: Target,
        region: [i32; 4],
        step: Motion,
        stop: &AtomicBool,
    ) -> Result<()> {
        let valid = || !stop.load(Ordering::Acquire) && Target::at(region) == Some(target);
        if let Some(scroll) = &mut self.scroll {
            // Some providers acknowledge SetScrollPercent without scrolling.
            // Check once after several ticks. Polling on every step stalls the
            // page and restarts the viewer's easing animation.
            let mut supported = true;
            if scroll
                .probe
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(160))
            {
                scroll.probe = None;
                supported = unsafe { scroll.pattern.CurrentVerticalScrollPercent() }
                    .is_ok_and(|pct| pct > scroll.origin + 1e-4);
            }
            ensure!(valid(), CHANGED);
            if supported {
                if step.pixels == 0 || scroll.position >= 100. {
                    return Ok(());
                }
                if let Some(to) =
                    destination(scroll.position, scroll.view, step.pixels, scroll.extent)
                    && unsafe { scroll.pattern.SetScrollPercent(-1., to) }.is_ok()
                {
                    scroll.position = to;
                    return Ok(());
                }
            }
            self.scroll = None;
        }
        // Target::step resolves the current child and validates the original
        // root, PID and frame again. Never redirect a wheel to another app.
        if step.wheel != 0 {
            ensure!(
                !stop.load(Ordering::Acquire) && target.step(region, step.wheel),
                CHANGED
            );
        }
        Ok(())
    }
}

fn destination(pct: f64, view: f64, pixels: i32, extent: i32) -> Option<f64> {
    if !(0.0..=100.0).contains(&pct) || !(0.0 < view && view < 100.0) || pixels <= 0 || extent <= 0
    {
        return None;
    }
    // UIA positions use scrollable distance, but view sizes use total height.
    let fraction = pixels as f64 / extent as f64;
    Some((pct + view * fraction / (1. - view / 100.)).min(100.))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_is_bounded_and_invalid_providers_fall_back() {
        assert_eq!(destination(100., 30., 150, 150), Some(100.));
        assert_eq!(destination(95., 30., 150, 150), Some(100.));
        assert_eq!(destination(-1., 30., 150, 150), None);
        assert_eq!(destination(20., 100., 180, 180), None);
        assert_eq!(destination(42., 10., 112, 1120), Some(42. + 10. / 9.));
        assert_eq!(destination(0., 50., 112, 560), Some(20.));
        assert!((destination(0., 50., 8, 1000).unwrap() - 0.8).abs() < 1e-9);
    }
}
