//! Leave only the selected rectangle open to the target. CPUI still owns the
//! mask, preview and draggable controls, even on a full-screen crop.
use super::*;

#[derive(Default)]
pub(in crate::desktop::board) struct Aperture {
    #[cfg(windows)]
    current: Option<(usize, Region, Vec<Region>)>,
}

impl Aperture {
    #[cfg(windows)]
    pub(in crate::desktop::board) fn show(
        &mut self,
        hwnd: usize,
        full: Region,
        open: Option<Region>,
        scale: Point,
        controls: &[Rect],
    ) -> bool {
        use windows_sys::Win32::Graphics::Gdi::*;
        let native = hwnd as _;
        if hwnd == 0 {
            return false;
        }
        let Some(area) = open else {
            if self.current.is_some() {
                if unsafe { SetWindowRgn(native, std::ptr::null_mut(), 1) } == 0 {
                    return false;
                }
                self.current = None;
            }
            return true;
        };
        let reserves: Vec<_> = controls
            .iter()
            .filter_map(|r| {
                let r = r.inset(-2., -2.);
                Region::between(
                    full.clamp(((r.x / scale.0).floor(), (r.y / scale.1).floor())),
                    full.clamp(((r.right() / scale.0).ceil(), (r.bottom() / scale.1).ceil())),
                )
            })
            .filter(|r| {
                r.x < area.x + area.w
                    && r.x + r.w > area.x
                    && r.y < area.y + area.h
                    && r.y + r.h > area.y
            })
            .collect();
        let key = (hwnd, area, reserves);
        if self.current.as_ref() == Some(&key) {
            return true;
        }
        // On success USER32 takes ownership of result, never of the operands.
        unsafe {
            let create = |r: Region| {
                CreateRectRgn(
                    r.x as i32,
                    r.y as i32,
                    (r.x + r.w) as i32,
                    (r.y + r.h) as i32,
                )
            };
            let result = create(full);
            if result.is_null() {
                return false;
            }
            let combine = |r, mode| {
                let mask = create(r);
                if mask.is_null() {
                    return false;
                }
                let ok = CombineRgn(result, result, mask, mode) != 0;
                DeleteObject(mask);
                ok
            };
            if !combine(area, RGN_DIFF)
                || !key.2.iter().all(|&r| combine(r, RGN_OR))
                || SetWindowRgn(native, result, 1) == 0
            {
                DeleteObject(result);
                return false;
            }
        }
        self.current = Some(key);
        true
    }
}
