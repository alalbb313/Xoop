//! Precision Touchpad reports from the digitizer usage only. Nothing here
//! registers for keyboard or mouse raw input or opens a device file.
use super::*;
use std::sync::Mutex;
use windows_sys::{
    Win32::{Devices::HumanInterfaceDevice::*, Foundation::HANDLE, UI::Input::*},
    core::w,
};

// Only one event sink can own a given raw input usage in the process.
// Rebinding may install a new sink while the old hook thread drains key-ups.
static OWNER: Mutex<Option<usize>> = Mutex::new(None);

pub(super) struct Pad {
    hwnd: HWND,
    device: Option<Device>,
    frame: Frame,
    stroke: Stroke,
}

struct Device {
    handle: HANDLE,
    // HID preparsed data requires stable, properly aligned storage.
    descriptor: Vec<usize>,
    links: Vec<u16>,
    size: [f32; 2],
}

#[derive(Default)]
struct Frame {
    remaining: u32,
    fingers: Vec<(f32, f32)>,
}

#[derive(Clone, Copy)]
struct Shape {
    count: u8,
    x: f32,
    y: f32,
    span: f32,
}

impl Shape {
    fn from_contacts(points: &[(f32, f32)]) -> Option<Self> {
        if !(2..=5).contains(&points.len()) {
            return None;
        }
        let n = points.len() as f32;
        let x = points.iter().map(|p| p.0).sum::<f32>() / n;
        let y = points.iter().map(|p| p.1).sum::<f32>() / n;
        let span = points.iter().map(|p| (p.0 - x).hypot(p.1 - y)).sum::<f32>() * 2. / n;
        Some(Self {
            count: points.len() as u8,
            x,
            y,
            span,
        })
    }
    fn touch(self, phase: Phase) -> Touch {
        Touch {
            phase,
            fingers: self.count,
            dx: 0.,
            dy: 0.,
            zoom: 0.,
        }
    }
    fn movement(self, prev: Self) -> Touch {
        Touch {
            dx: (self.x - prev.x) * 1000.,
            dy: (self.y - prev.y) * 1000.,
            zoom: self.span - prev.span,
            ..self.touch(Phase::Move)
        }
    }
}

#[derive(Default)]
struct Stroke {
    previous: Option<Shape>,
    lifting: bool,
}

impl Stroke {
    fn update(&mut self, contacts: &[(f32, f32)], mut emit: impl FnMut(Touch)) {
        if self.lifting {
            self.lifting = contacts.len() >= 2;
            return;
        }
        let next = Shape::from_contacts(contacts);
        let last = self.previous.take();
        match (last, next) {
            (Some(old), Some(new)) if old.count == new.count => emit(new.movement(old)),
            (Some(old), _) if contacts.len() < usize::from(old.count) => {
                // Fingers lift at slightly different times. Commit once, then
                // ignore any remaining contacts until this stroke is over.
                emit(old.touch(Phase::End));
                self.lifting = contacts.len() >= 2;
                return;
            }
            (old, next) => {
                if let Some(old) = old {
                    emit(old.touch(Phase::Cancel));
                }
                if let Some(new) = next {
                    emit(new.touch(Phase::Start));
                } else {
                    self.lifting = contacts.len() > 5;
                }
            }
        }
        self.previous = next;
    }
}

impl Device {
    fn load(handle: HANDLE) -> Option<Self> {
        let mut bytes = 0;
        unsafe {
            GetRawInputDeviceInfoW(handle, RIDI_PREPARSEDDATA, null_mut(), &mut bytes);
        }
        if bytes == 0 || bytes > 1024 * 1024 {
            return None;
        }
        let mut descriptor = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
        let raw = descriptor.as_mut_ptr();
        if unsafe { GetRawInputDeviceInfoW(handle, RIDI_PREPARSEDDATA, raw.cast(), &mut bytes) }
            == u32::MAX
        {
            return None;
        }
        let mut caps = HIDP_CAPS::default();
        if unsafe { HidP_GetCaps(raw as _, &mut caps) } != HIDP_STATUS_SUCCESS
            || caps.UsagePage != HID_USAGE_PAGE_DIGITIZER
            || caps.Usage != HID_USAGE_DIGITIZER_TOUCH_PAD
        {
            return None;
        }
        let mut n = caps.NumberInputValueCaps;
        let mut values = vec![HIDP_VALUE_CAPS::default(); n as usize];
        if unsafe { HidP_GetValueCaps(HidP_Input, values.as_mut_ptr(), &mut n, raw as _) }
            != HIDP_STATUS_SUCCESS
        {
            return None;
        }
        let mut links = vec![];
        let mut size = [0.; 2];
        for cap in &values[..n as usize] {
            if cap.LinkUsage != HID_USAGE_DIGITIZER_FINGER
                || cap.UsagePage != HID_USAGE_PAGE_GENERIC
            {
                continue;
            }
            // Usage and UsageMin occupy the first field of either union variant.
            let usage = unsafe { cap.Anonymous.NotRange.Usage };
            let max = if cap.IsRange {
                unsafe { cap.Anonymous.Range.UsageMax }
            } else {
                usage
            };
            for (index, axis) in [HID_USAGE_GENERIC_X, HID_USAGE_GENERIC_Y]
                .into_iter()
                .enumerate()
            {
                if (usage..=max).contains(&axis) {
                    size[index] = cap.LogicalMax as f32 - cap.LogicalMin as f32;
                    if !links.contains(&cap.LinkCollection) {
                        links.push(cap.LinkCollection);
                    }
                }
            }
        }
        if size.contains(&0.) || links.is_empty() {
            return None;
        }
        Some(Self {
            handle,
            descriptor,
            links,
            size,
        })
    }

    fn value(&self, report: &[u8], page: u16, link: u16, usage: u16) -> Option<u32> {
        let mut value = 0;
        let result = unsafe {
            HidP_GetUsageValue(
                HidP_Input,
                page,
                link,
                usage,
                &mut value,
                self.descriptor.as_ptr() as _,
                report.as_ptr(),
                report.len() as u32,
            )
        };
        (result == HIDP_STATUS_SUCCESS).then_some(value)
    }

    fn parse(&self, frame: &mut Frame, report: &mut [u8]) -> bool {
        // In hybrid mode the first report carries the frame's total contact
        // count and continuation reports have count zero.
        let Some(count) = self.value(report, HID_USAGE_PAGE_DIGITIZER, 0, 0x54) else {
            return false;
        };
        if count > 0 {
            frame.remaining = count.min(16);
            frame.fingers.clear();
        } else if frame.remaining == 0 {
            frame.fingers.clear();
            return true;
        }
        for &link in &self.links {
            if frame.remaining == 0 {
                break;
            }
            frame.remaining -= 1;
            let mut active = [0u16; 16];
            let mut n = active.len() as u32;
            let result = unsafe {
                HidP_GetUsages(
                    HidP_Input,
                    HID_USAGE_PAGE_DIGITIZER,
                    link,
                    active.as_mut_ptr(),
                    &mut n,
                    self.descriptor.as_ptr() as _,
                    report.as_mut_ptr(),
                    report.len() as u32,
                )
            };
            if result != HIDP_STATUS_SUCCESS
                || !active[..n as usize].contains(&HID_USAGE_DIGITIZER_TIP_SWITCH)
            {
                continue;
            }
            let x = self.value(report, HID_USAGE_PAGE_GENERIC, link, HID_USAGE_GENERIC_X);
            let y = self.value(report, HID_USAGE_PAGE_GENERIC, link, HID_USAGE_GENERIC_Y);
            if let (Some(x), Some(y)) = (x, y) {
                frame
                    .fingers
                    .push((x as f32 / self.size[0], y as f32 / self.size[1]));
            }
        }
        frame.remaining == 0
    }
}

impl Pad {
    pub(super) fn new() -> Option<Self> {
        // A message-only window on the hook thread receives WM_INPUT even if
        // another program has focus. Windows continues normal gesture routing.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        let mut owner = OWNER.lock().unwrap_or_else(|error| error.into_inner());
        let registration = RAWINPUTDEVICE {
            usUsagePage: HID_USAGE_PAGE_DIGITIZER,
            usUsage: HID_USAGE_DIGITIZER_TOUCH_PAD,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        };
        if unsafe { RegisterRawInputDevices(&registration, 1, size_of::<RAWINPUTDEVICE>() as u32) }
            == 0
        {
            unsafe {
                DestroyWindow(hwnd);
            }
            return None;
        }
        *owner = Some(hwnd as usize);
        Some(Self {
            hwnd,
            device: None,
            frame: Frame::default(),
            stroke: Stroke::default(),
        })
    }

    pub(super) fn input(&mut self, handle: HRAWINPUT, mut emit: impl FnMut(Touch)) {
        let mut bytes = 0;
        let header = size_of::<RAWINPUTHEADER>() as u32;
        unsafe {
            GetRawInputData(handle, RID_INPUT, null_mut(), &mut bytes, header);
        }
        let start = header as usize + std::mem::offset_of!(RAWHID, bRawData);
        if bytes as usize <= start || bytes > 65536 {
            return;
        }
        let mut buffer = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
        let raw = buffer.as_mut_ptr();
        let copied = unsafe { GetRawInputData(handle, RID_INPUT, raw.cast(), &mut bytes, header) };
        if copied == u32::MAX
            || copied as usize <= start
            || copied as usize > size_of_val(buffer.as_slice())
        {
            return;
        }
        let info = unsafe { *raw.cast::<RAWINPUTHEADER>() };
        if info.dwType != RIM_TYPEHID {
            return;
        }
        let data = unsafe { std::slice::from_raw_parts_mut(raw.cast::<u8>(), copied as usize) };
        let report_size =
            u32::from_ne_bytes(data[header as usize..start - 4].try_into().unwrap()) as usize;
        if report_size == 0 {
            return;
        }
        if self
            .device
            .as_ref()
            .is_none_or(|dev| dev.handle != info.hDevice)
        {
            if let Some(shape) = self.stroke.previous {
                emit(shape.touch(Phase::Cancel));
            }
            self.device = Device::load(info.hDevice);
            self.stroke = Stroke::default();
            self.frame = Frame::default();
        }
        let Some(dev) = self.device.as_ref() else {
            return;
        };
        for report in data[start..].chunks_exact_mut(report_size) {
            if !dev.parse(&mut self.frame, report) {
                continue;
            }
            self.stroke.update(&self.frame.fingers, &mut emit);
        }
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        let mut owner = OWNER.lock().unwrap_or_else(|error| error.into_inner());
        if *owner == Some(self.hwnd as usize) {
            let removal = RAWINPUTDEVICE {
                usUsagePage: HID_USAGE_PAGE_DIGITIZER,
                usUsage: HID_USAGE_DIGITIZER_TOUCH_PAD,
                dwFlags: RIDEV_REMOVE,
                hwndTarget: null_mut(),
            };
            unsafe {
                RegisterRawInputDevices(&removal, 1, size_of::<RAWINPUTDEVICE>() as u32);
            }
            *owner = None;
        }
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staggered_contact_lift_commits_once() {
        let mut stroke = Stroke::default();
        let mut events = vec![];
        let fingers = [(0.5, 0.5); 4];
        for n in [2, 4, 4, 3, 2, 1, 0, 2] {
            stroke.update(&fingers[..n], |t| events.push((t.fingers, t.phase)));
        }
        assert_eq!(
            events,
            [
                (2, Phase::Start),
                (2, Phase::Cancel),
                (4, Phase::Start),
                (4, Phase::Move),
                (4, Phase::End),
                (2, Phase::Start)
            ]
        );
    }
    #[test]
    fn touch_centroid_and_spread() {
        let start = Shape::from_contacts(&[(0.2, 0.3), (0.4, 0.3)]).unwrap();
        let next = Shape::from_contacts(&[(0.2, 0.4), (0.6, 0.4)]).unwrap();
        let t = next.movement(start);
        assert!((t.dx - 100.).abs() < 0.001 && (t.dy - 100.).abs() < 0.001);
        assert!((t.zoom - 0.2).abs() < 0.001);
        assert!(Shape::from_contacts(&[(0.5, 0.5)]).is_none());
    }
}
