// Fixed-size taskbar properties. No pointers cross the UI boundary.
pub const CLASS: u128 = 0xb273ae71_ac88_4bb9_bfa4_7ad84cea144b;
pub const SYSTEM: u8 = 1;
pub const CLEAR: u8 = 2;
pub const OPAQUE: u8 = 3;
pub const BLUR: u8 = 4;
pub const ACRYLIC: u8 = 5;
pub const FAILURE: usize = 1 << 31;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Style {
    pub material: u8,
    pub line: bool,
    pub rgba: [u8; 4],
}
impl Style {
    pub fn pack(self, sequence: u32) -> usize {
        ((u32::from_be_bytes(self.rgba) as usize) << 32)
            | (((sequence as usize) & 0x07ff_ffff) << 4)
            | (usize::from(self.line) << 3)
            | self.material as usize
    }
    pub fn unpack(value: usize) -> Option<Self> {
        let material = (value & 7) as u8;
        if !matches!(material, SYSTEM | CLEAR | OPAQUE | BLUR | ACRYLIC) || value & FAILURE != 0 {
            return None;
        }
        let mut rgba = ((value >> 32) as u32).to_be_bytes();
        if material == OPAQUE {
            rgba[3] = 255;
        }
        Some(Self {
            material,
            line: value & 8 != 0 || material == SYSTEM,
            rgba,
        })
    }
}
pub fn fresh(now: usize, pulse: usize) -> bool {
    pulse != 0 && now.wrapping_sub(pulse) <= 5000
}
pub fn confirmed(request: usize, reply: usize, updated: usize, time: usize) -> bool {
    request == reply && Style::unpack(reply).is_some() && fresh(time, updated)
}
#[cfg(windows)]
pub mod window {
    use windows_sys::Win32::{
        Foundation::HWND,
        System::SystemInformation::GetTickCount64,
        UI::WindowsAndMessaging::{GetPropW, RemovePropW, SetPropW},
    };

    use windows_sys::core::PCWSTR;
    pub const REQUEST: PCWSTR = windows_sys::w!("Xoop.Bar.Style.v1");
    pub const PULSE: PCWSTR = windows_sys::w!("Xoop.Bar.Pulse.v1");
    pub const REPLY: PCWSTR = windows_sys::w!("Xoop.Bar.Applied.v1");
    pub const UPDATED: PCWSTR = windows_sys::w!("Xoop.Bar.Updated.v1");
    pub fn now() -> usize {
        unsafe { GetTickCount64() as usize }.max(1)
    }
    pub fn read(hwnd: HWND, key: PCWSTR) -> usize {
        unsafe { GetPropW(hwnd, key) as usize }
    }
    pub fn write(hwnd: HWND, key: PCWSTR, value: usize) -> bool {
        unsafe {
            if value == 0 {
                RemovePropW(hwnd, key);
                true
            } else {
                SetPropW(hwnd, key, value as _) != 0
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_display_needs_a_recent_reply_for_the_current_color() {
        let style = Style {
            material: CLEAR,
            line: false,
            rgba: [0; 4],
        };
        let first = style.pack(5);
        let second = style.pack(6);
        let changed = Style {
            rgba: [0, 0, 0, 127],
            ..style
        }
        .pack(7);
        assert!(confirmed(first, first, 10, 20));
        assert!(!confirmed(second, first, 10, 20));
        assert!(!confirmed(changed, second, 10, 20));
        assert!(!confirmed(second, second | FAILURE, 10, 20));
        assert!(!confirmed(second, second, 10, 6000));
        assert!(!confirmed(0, 0, 10, 20));
        assert!(confirmed(changed, changed, 6010, 6020));
    }
    #[test]
    fn all_background_opacities_round_trip() {
        for alpha in 0..=255 {
            for material in SYSTEM..=ACRYLIC {
                for line in [false, true] {
                    let s = Style {
                        material,
                        line,
                        rgba: [255, 17, 0, alpha],
                    };
                    let req = s.pack(u32::MAX);
                    let actual = Style::unpack(req).unwrap();
                    assert_eq!(
                        actual.rgba,
                        [255, 17, 0, if material == OPAQUE { 255 } else { alpha }]
                    );
                    assert_eq!(actual.material, material);
                    assert_eq!(actual.line, line || material == SYSTEM);
                    assert_ne!(req, s.pack(0));
                    assert_eq!(Style::unpack(req | FAILURE), None);
                }
            }
        }
    }
    #[test]
    fn stale_requests_revert_and_invalid_styles_are_ignored() {
        assert!(!fresh(50, 0));
        assert!(fresh(5200, 200));
        assert!(!fresh(5201, 200));
        assert!(!fresh(5201, 8500));
        for value in [0, 6, 7, 8, usize::MAX] {
            assert!(Style::unpack(value).is_none());
        }
    }
}
