//! HDR-aware desktop capture. Route each intersecting output separately;
//! failure on one adapter cannot discard a valid scRGB frame from another.
mod dxgi;
pub(in crate::desktop) use dxgi::discard_pending_frames;
mod pixels;

use super::Gdi;
use pixels::{Patch, Rect};
use std::time::{Duration, Instant};
use windows::Win32::Devices::Display::*;
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
    UI::WindowsAndMessaging::MONITORINFOF_PRIMARY,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Display {
    rect: Rect,
    name: [u16; 32],
    primary: bool,
    // None is ordinary SDR. Some(1000) is an advanced-color output with
    // the reference white, including when the driver cannot report it.
    white: Option<u32>,
}

fn same_name(a: &[u16], b: &[u16]) -> bool {
    a.iter()
        .take_while(|&&v| v != 0)
        .eq(b.iter().take_while(|&&v| v != 0))
}

unsafe extern "system" fn collect(mon: HMONITOR, _: HDC, _: *mut RECT, context: isize) -> i32 {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(mon, std::ptr::from_mut(&mut info).cast()) } != 0 {
        let r = info.monitorInfo.rcMonitor;
        // EnumDisplayMonitors is synchronous; the list lives until it returns.
        let list = unsafe { &mut *(context as *mut Vec<Display>) };
        list.push(Display {
            rect: [
                r.left,
                r.top,
                r.right.saturating_sub(r.left),
                r.bottom.saturating_sub(r.top),
            ],
            name: info.szDevice,
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            white: None,
        });
    }
    1
}

fn active_paths() -> Vec<DISPLAYCONFIG_PATH_INFO> {
    // A hot-plug between the size query and the actual query is normal.
    for _ in 0..2 {
        let (mut n, mut m) = (0, 0);
        if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n, &mut m) }.0 != 0
            || n == 0
            || n > 4096
            || m > 16384
        {
            break;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); n as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); m as usize];
        if unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut n,
                paths.as_mut_ptr(),
                &mut m,
                modes.as_mut_ptr(),
                None,
            )
        }
        .0 == 0
        {
            paths.truncate(n as usize);
            return paths;
        }
    }
    vec![]
}

fn detect(rect: Rect) -> Vec<Display> {
    let mut displays: Vec<Display> = Vec::new();
    if unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(collect),
            std::ptr::from_mut(&mut displays) as isize,
        )
    } == 0
    {
        return Vec::new();
    }
    displays.retain(|d| super::intersect_rect(rect, d.rect).is_some());
    if displays.is_empty() {
        return displays;
    }
    for path in active_paths() {
        let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        // These are repr(C) packets. Windows fills the structure indicated
        // by the first member's type and size, not only the common header.
        if unsafe { DisplayConfigGetDeviceInfo(std::ptr::from_mut(&mut name).cast()) } != 0 {
            continue;
        }
        let Some(display) = displays
            .iter_mut()
            .find(|d| same_name(&d.name, &name.viewGdiDeviceName))
        else {
            continue;
        };
        let mut color = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            ..Default::default()
        };
        // Bit zero indicates support, bit one indicates that it is enabled.
        if unsafe { DisplayConfigGetDeviceInfo(std::ptr::from_mut(&mut color).cast()) } != 0
            || unsafe { color.Anonymous.value } & 2 == 0
        {
            continue;
        }
        let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                size: size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            ..Default::default()
        };
        display.white = Some(
            if unsafe { DisplayConfigGetDeviceInfo(std::ptr::from_mut(&mut white).cast()) } == 0
                && white.SDRWhiteLevel > 0
            {
                white.SDRWhiteLevel
            } else {
                1000
            },
        );
    }
    displays
}

struct Route {
    patch: Patch,
    gpu: Option<dxgi::Output>,
    gdi: Option<Gdi>,
}
impl Route {
    fn copy(&mut self, buf: &mut [u8], pitch: usize, fresh: bool) -> bool {
        if let Some(output) = &self.gpu
            && output.copy(self.patch, buf, pitch, fresh)
        {
            return true;
        }
        let [left, top, w, h] = self.patch.dest;
        let gdi = match &mut self.gdi {
            Some(gdi) => gdi,
            slot => {
                let Ok(gdi) = Gdi::new(self.patch.source, [w as i32, h as i32]) else {
                    return false;
                };
                slot.insert(gdi)
            }
        };
        let Ok(src) = gdi.bgra() else {
            self.gdi = None;
            return false;
        };
        for (i, row) in src.chunks_exact(w * 4).enumerate() {
            let pos = (top + i) * pitch + left * 4;
            let dst = &mut buf[pos..pos + w * 4];
            dst.copy_from_slice(row);
            for p in dst.chunks_exact_mut(4) {
                p[3] = 255;
            }
        }
        true
    }
}

fn routes(rect: Rect, size: [i32; 2]) -> Vec<Route> {
    let displays = detect(rect);
    // Primary SDR is the common path. Avoid even creating a DXGI factory.
    if displays.is_empty()
        || matches!(
            displays.as_slice(),
            [Display {
                primary: true,
                white: None,
                ..
            }]
        )
    {
        return vec![];
    }
    let advanced = displays.iter().any(|d| d.white.is_some());
    let Some(factory) = dxgi::Factory::new() else {
        return vec![];
    };
    let mut results = vec![];
    for d in displays {
        let Some(patch) = Patch::new(rect, size, d.rect) else {
            continue;
        };
        // With mixed color spaces use duplication throughout. SDR-only
        // monitors on another graphics adapter also need duplication.
        let gpu = factory.output(d, advanced);
        results.push(Route {
            patch,
            gpu,
            gdi: None,
        });
    }
    if !results.iter().any(|r| r.gpu.is_some()) {
        results.clear();
    }
    results
}

#[derive(Default)]
pub(super) struct Reader {
    pub(super) pixels: Vec<u8>,
    routes: Vec<Route>,
    checked: Option<Instant>,
}

impl Reader {
    pub(super) fn read(&mut self, rect: Rect, size @ [w, h]: [i32; 2]) -> bool {
        let first = self.checked.is_none();
        if self
            .checked
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
        {
            self.routes = routes(rect, size);
            self.checked = Some(Instant::now());
        }
        if self.routes.is_empty() {
            return false;
        }
        let pitch = w as usize * 4;
        self.pixels.resize(h as usize * pitch, 0);
        // Pixels in gaps between differently sized displays are opaque black.
        if self.routes.len() != 1 || self.routes[0].patch.dest != [0, 0, w as usize, h as usize] {
            for p in self.pixels.chunks_exact_mut(4) {
                p.copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        let mut copied = false;
        for route in &mut self.routes {
            copied |= route.copy(&mut self.pixels, pitch, first);
        }
        copied
    }
}
