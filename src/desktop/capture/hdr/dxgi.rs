//! DXGI desktop duplication. A process may have only one duplication per
//! output. Serialize that output's immediate context across recording and
//! snapshots without holding the cache lock while waiting for the GPU.
use super::{
    Display, Patch,
    pixels::{Encoding, Rotation, Surface, lut},
    same_name,
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::*,
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
    core::Interface,
};

pub(super) struct Factory(IDXGIFactory1);
pub(super) struct Output {
    adapter: IDXGIAdapter1,
    output: IDXGIOutput,
    key: Identity,
    display: Display,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity(i32, u32, u32);

impl Factory {
    pub fn new() -> Option<Self> {
        unsafe { CreateDXGIFactory1().ok().map(Self) }
    }
    pub fn output(&self, display: Display, advanced: bool) -> Option<Output> {
        // DXGI enumerates the adapter with the primary output first.
        for n in 0..64 {
            let Ok(adapter) = (unsafe { self.0.EnumAdapters1(n) }) else {
                break;
            };
            let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
                continue;
            };
            for index in 0..64 {
                let Ok(output) = (unsafe { adapter.EnumOutputs(index) }) else {
                    break;
                };
                let Ok(info) = (unsafe { output.GetDesc() }) else {
                    continue;
                };
                let r = info.DesktopCoordinates;
                let rect = [
                    r.left,
                    r.top,
                    r.right.saturating_sub(r.left),
                    r.bottom.saturating_sub(r.top),
                ];
                if !info.AttachedToDesktop.as_bool()
                    || rect != display.rect
                    || !same_name(&info.DeviceName, &display.name)
                {
                    continue;
                }
                if !advanced && n == 0 {
                    return None;
                }
                let luid = desc.AdapterLuid;
                return Some(Output {
                    adapter,
                    output,
                    display,
                    key: Identity(luid.HighPart, luid.LowPart, index),
                });
            }
        }
        None
    }
}

const IDLE: Duration = Duration::from_secs(5);

#[derive(Default)]
struct State {
    session: Option<Session>,
    failed: Option<Instant>,
}
struct Slot {
    key: Identity,
    used: Instant,
    state: Arc<Mutex<State>>,
}
static SLOTS: Mutex<Vec<Slot>> = Mutex::new(Vec::new());
// Duplication can still hold a frame from before SW_HIDE. Reset the
// sessions after composition, outside the global registry lock.
pub(in crate::desktop) fn discard_pending_frames() {
    let states = match SLOTS.lock() {
        Ok(slots) => slots.iter().map(|s| s.state.clone()).collect::<Vec<_>>(),
        Err(_) => return,
    };
    for state in states {
        if let Ok(mut state) = state.lock() {
            state.session = None;
        }
    }
}

fn expire() {
    loop {
        std::thread::sleep(IDLE);
        let Ok(mut slots) = SLOTS.lock() else {
            return;
        };
        let expired: Vec<_> = slots
            .extract_if(.., |s| {
                s.used.elapsed() >= IDLE && Arc::strong_count(&s.state) == 1
            })
            .collect();
        let done = slots.is_empty();
        drop(slots);
        drop(expired);
        if done {
            return;
        }
    }
}

fn cached(key: Identity) -> Option<Arc<Mutex<State>>> {
    let mut slots = SLOTS.lock().ok()?;
    if let Some(s) = slots.iter_mut().find(|s| s.key == key) {
        s.used = Instant::now();
        return Some(s.state.clone());
    }
    let state = Arc::new(Mutex::new(State::default()));
    if !slots.is_empty()
        || std::thread::Builder::new()
            .name("Xoop DXGI cleanup".into())
            .spawn(expire)
            .is_ok()
    {
        slots.push(Slot {
            key,
            used: Instant::now(),
            state: state.clone(),
        });
    }
    Some(state)
}

impl Output {
    pub(super) fn copy(&self, patch: Patch, target: &mut [u8], pitch: usize, fresh: bool) -> bool {
        let Some(slot) = cached(self.key) else {
            return false;
        };
        let Ok(mut state) = slot.lock() else {
            return false;
        };
        if state
            .failed
            .is_some_and(|t| t.elapsed() < Duration::from_millis(750))
        {
            return false;
        }
        if state
            .session
            .as_ref()
            .is_some_and(|s| s.display != self.display)
        {
            state.session = None;
        }
        // Rebuild lost or initially blank sessions, but do not spin on
        // unsupported hardware or make every recording frame wait.
        let started = Instant::now();
        for _ in 0..=3 {
            if state.session.is_none() {
                state.session = Session::new(self);
            }
            let Some(session) = state.session.as_mut() else {
                break;
            };
            if session.copy(patch, target, pitch, fresh).is_some() {
                state.failed = None;
                return true;
            }
            state.session = None;
            if started.elapsed() >= Duration::from_millis(320) {
                break;
            }
        }
        state.failed = Some(Instant::now());
        false
    }
}

struct Session {
    display: Display,
    duplicate: IDXGIOutputDuplication,
    staging: Option<Staging>,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    rotation: Rotation,
    table: Option<Box<[u8]>>,
}

struct Staging {
    texture: ID3D11Texture2D,
    desc: D3D11_TEXTURE2D_DESC,
}

// Each successful acquire/map has exactly one release/unmap, including
// failed casts, malformed textures and unsupported pixel formats.
struct Frame<'a>(&'a IDXGIOutputDuplication);
impl Drop for Frame<'_> {
    fn drop(&mut self) {
        let _ = unsafe { self.0.ReleaseFrame() };
    }
}
struct Map<'a>(&'a ID3D11DeviceContext, &'a ID3D11Texture2D);
impl Drop for Map<'_> {
    fn drop(&mut self) {
        unsafe { self.0.Unmap(self.1, 0) };
    }
}

impl Session {
    fn new(source: &Output) -> Option<Self> {
        let levels = [
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
        ];
        let create = |levels: &[D3D_FEATURE_LEVEL]| {
            let (mut device, mut context) = (None, None);
            unsafe {
                D3D11CreateDevice(
                    &source.adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            }
            .ok()?;
            Some((device?, context?))
        };
        let (device, context) = create(&levels).or_else(|| create(&levels[1..]))?;
        let output = source.output.cast::<IDXGIOutput5>().ok()?;
        let formats = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM];
        let duplicate = unsafe {
            if source.display.white.is_some() {
                output
                    .DuplicateOutput1(&device, 0, &formats)
                    .or_else(|_| output.DuplicateOutput1(&device, 0, &formats[1..]))
            } else {
                output.DuplicateOutput1(&device, 0, &formats[1..])
            }
        }
        .ok()?;
        let rotation = match unsafe { duplicate.GetDesc() }.Rotation {
            DXGI_MODE_ROTATION_ROTATE90 => Rotation::Quarter,
            DXGI_MODE_ROTATION_ROTATE180 => Rotation::Half,
            DXGI_MODE_ROTATION_ROTATE270 => Rotation::ThreeQuarters,
            _ => Rotation::Normal,
        };
        // One composition pass helps a newly created duplication acquire a
        // real frame instead of DWM's provisional black surface.
        unsafe { windows_sys::Win32::Graphics::Dwm::DwmFlush() };
        Some(Self {
            display: source.display,
            device,
            context,
            duplicate,
            rotation,
            staging: None,
            table: None,
        })
    }

    fn copy(&mut self, patch: Patch, target: &mut [u8], pitch: usize, fresh: bool) -> Option<()> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        let wait = if self.staging.is_none() {
            120
        } else if fresh {
            20
        } else {
            0
        };
        match unsafe {
            self.duplicate
                .AcquireNextFrame(wait, &mut info, &mut resource)
        } {
            Ok(()) => {
                let _release = Frame(&self.duplicate);
                let texture = resource.take()?.cast::<ID3D11Texture2D>().ok()?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                unsafe { texture.GetDesc(&mut desc) };
                if !matches!(
                    desc.Format,
                    DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_B8G8R8A8_UNORM
                ) || desc.MipLevels != 1
                    || desc.ArraySize != 1
                    || desc.SampleDesc.Count != 1
                    || desc.SampleDesc.Quality != 0
                    || !(1..=16384).contains(&desc.Width)
                    || !(1..=16384).contains(&desc.Height)
                {
                    return None;
                }
                if self.staging.as_ref().is_none_or(|s| {
                    s.desc.Format != desc.Format
                        || s.desc.Width != desc.Width
                        || s.desc.Height != desc.Height
                }) {
                    desc.Usage = D3D11_USAGE_STAGING;
                    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                    desc.BindFlags = 0;
                    desc.MiscFlags = 0;
                    let mut staging = None;
                    unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut staging)) }.ok()?;
                    self.staging = Some(Staging {
                        texture: staging?,
                        desc,
                    });
                }
                unsafe {
                    self.context
                        .CopyResource(&self.staging.as_ref()?.texture, &texture)
                };
            }
            // A new screenshot may follow a window hide. Its first frame must
            // never reuse a texture from before that change. Let Output::copy
            // rebuild the session or fall back to GDI. A running recording can
            // still repeat an idle frame without blocking.
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT && !fresh && self.staging.is_some() => (),
            Err(_) => return None,
        }
        let stage = self.staging.as_ref()?;
        let encoding = if stage.desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
            let white = self.display.white.unwrap_or(1000);
            Encoding::ScRgb(self.table.get_or_insert_with(|| lut(white)))
        } else {
            Encoding::Bgra8
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .Map(&stage.texture, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .ok()?;
        let _unmap = Map(&self.context, &stage.texture);
        let (width, height) = (stage.desc.Width as usize, stage.desc.Height as usize);
        let row_pitch = mapped.RowPitch as usize;
        let len = width * encoding.bytes();
        if mapped.pData.is_null()
            || row_pitch < len
            || row_pitch.checked_mul(height)? > isize::MAX as usize
        {
            return None;
        }
        // Borrow only pixel bytes, never padding. The mapping remains alive
        // and read-only until after the final row has been converted.
        let rows = (0..height)
            .map(|row| unsafe {
                std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(row * row_pitch), len)
            })
            .collect();
        let surface = Surface {
            rows,
            width,
            encoding,
            rotation: self.rotation,
        };
        if surface.blank() {
            return None;
        }
        surface.copy(self.display.rect, patch, target, pitch)
    }
}
