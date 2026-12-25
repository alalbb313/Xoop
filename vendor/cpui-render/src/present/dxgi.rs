// Modified for Xoop for decorated Acrylic windows and bounded frame waits.
//! Presentation through a DXGI flip-model swap chain, which desktop composition takes whole and
//! in step with the display, instead of a GDI copy that can land partway through a refresh.

#![allow(unsafe_code)] // Direct3D and DXGI calls

mod composition;

use composition::Composition;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HMODULE, HWND, RECT, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_WAS_STILL_DRAWING, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT_DO_NOT_WAIT,
    DXGI_PRESENT_PARAMETERS, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1,
    IDXGISwapChain2,
};
use windows::Win32::System::Threading::WaitForSingleObjectEx;
use windows::core::{BOOL, Interface};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::draw::canvas::{Canvas, IRect};
use crate::region::{self, Region};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Frame {
    Presented,
    Busy,
    Failed,
}

fn outcome(result: windows::core::HRESULT) -> Frame {
    if result == DXGI_ERROR_WAS_STILL_DRAWING {
        Frame::Busy
    } else if result.is_ok() {
        Frame::Presented
    } else {
        Frame::Failed
    }
}

// Never block the event loop or retry a stalled swap chain forever. A
// continuous half second with no progress selects the software presenter.
fn busy(since: &mut Option<Instant>, now: Instant) -> Frame {
    if now.duration_since(*since.get_or_insert(now)) >= Duration::from_millis(500) {
        Frame::Failed
    } else {
        Frame::Busy
    }
}

/// A swap chain showing the frames drawn on the CPU, presented in step with the display.
pub(crate) struct Dxgi {
    /// Only decorated Acrylic windows have a composition target. Drop it before the chain.
    composition: Option<Composition>,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain1,
    /// Dropped while hidden. The swap chain still owns its displayed frame.
    upload: Option<Upload>,
    /// Frame-latency waitable object bounding queued frames to 1, closed on drop.
    waitable: Option<HANDLE>,
    width: u32,
    height: u32,
    busy_since: Option<Instant>,
}

/// The two copies used to update the swap chain always have the same age and size.
struct Upload {
    texture: ID3D11Texture2D,
    /// `width * height` `0xAARRGGBB` pixels, top row first.
    pixels: Vec<u32>,
    /// Whether `pixels` holds the last frame presented, for partial painting.
    drawn: bool,
}

impl Upload {
    fn new(device: &ID3D11Device, width: u32, height: u32) -> Option<Self> {
        Some(Self {
            texture: create_texture(device, width, height)?,
            pixels: vec![0; width as usize * height as usize],
            drawn: false,
        })
    }
}

impl Dxgi {
    /// Creates a flip-model swap chain for `window` at `width` × `height` physical pixels, or
    /// `None` if the system cannot provide one.
    pub(crate) fn new(window: &Window, width: u32, height: u32) -> Option<Dxgi> {
        Self::create(hwnd(window)?, width, height, false)
    }

    /// Like `new`, with a translucent client area over a native Acrylic backdrop.
    #[cfg(feature = "acrylic")]
    pub(crate) fn acrylic(window: &Window, width: u32, height: u32) -> Option<Dxgi> {
        Self::create(hwnd(window)?, width, height, true)
    }

    #[cfg(feature = "acrylic")]
    pub(crate) fn is_acrylic(&self) -> bool {
        self.composition.is_some()
    }

    fn create(hwnd: HWND, width: u32, height: u32, acrylic: bool) -> Option<Dxgi> {
        let (width, height) = (width.max(1), height.max(1));
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: the out parameters are valid, no adapter or software module is given, and the
        // feature levels are a static slice of levels.
        unsafe {
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[
                    D3D_FEATURE_LEVEL_11_0,
                    D3D_FEATURE_LEVEL_10_1,
                    D3D_FEATURE_LEVEL_10_0,
                ]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .ok()?;
        }
        let (device, context) = (device?, context?);
        // SAFETY: the device is live; the casts and parent lookups are COM calls on it.
        let factory: IDXGIFactory2 = unsafe {
            let dxgi: IDXGIDevice = device.cast().ok()?;
            let adapter = dxgi.GetAdapter().ok()?;
            adapter.GetParent().ok()?
        };
        let upload = Upload::new(&device, width, height)?;
        let (swap_chain, composition) = if acrylic {
            let (chain, target) = Composition::new(&factory, &device, hwnd, width, height)?;
            (chain, Some(target))
        } else {
            let desc = swap_chain_desc(width, height);
            // SAFETY: `hwnd` is the live window's, and the device and descriptor are valid for
            // the call. Alt+Enter cannot take the window full screen behind the app's back.
            unsafe {
                let chain =
                    factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None).ok()?;
                let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
                (chain, None)
            }
        };
        let waitable = if acrylic {
            None
        } else {
            // SAFETY: the swap chain is live. The returned handle is closed on drop.
            unsafe {
                swap_chain.cast::<IDXGISwapChain2>().ok().and_then(|chain2| {
                    let _ = chain2.SetMaximumFrameLatency(1);
                    let handle = chain2.GetFrameLatencyWaitableObject();
                    (!handle.is_invalid()).then_some(handle)
                })
            }
        };
        Some(Dxgi {
            composition,
            device,
            context,
            swap_chain,
            upload: Some(upload),
            waitable,
            width,
            height,
            busy_since: None,
        })
    }

    pub(crate) fn discard_frame(&mut self) {
        self.upload = None;
        self.busy_since = None;
    }

    /// Sizes the swap chain and its texture anew; returns whether they took the new size.
    pub(crate) fn resize(&mut self, width: u32, height: u32) -> bool {
        let (width, height) = (width.max(1), height.max(1));
        if (width, height) == (self.width, self.height) {
            return true;
        }
        let flags = if let Some(target) = &self.composition {
            if !target.clear_client(width, height) {
                return false;
            }
            DXGI_SWAP_CHAIN_FLAG(0)
        } else {
            DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT
        };
        // SAFETY: no back buffer reference is held between frames; the sizes and format are
        // those the swap chain takes, and the call is made on the window's thread.
        let resized = unsafe {
            self.swap_chain.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, flags).is_ok()
        };
        if !resized {
            return false;
        }
        // A DPI change can resize a hidden window. Keep its upload buffers
        // released until the first frame at the new size.
        if self.upload.is_some() {
            self.upload = Upload::new(&self.device, width, height);
            if self.upload.is_none() {
                return false;
            }
        }
        self.width = width;
        self.height = height;
        self.busy_since = None;
        true
    }

    /// Keep the settings event loop available for native input while DWM
    /// owns the previous frame. CPUI retries a busy presenter at the next tick.
    pub(crate) fn frame(
        &mut self,
        paint: impl FnOnce(Canvas<'_>, Option<u32>) -> Option<Region>,
    ) -> Frame {
        if self.composition.as_ref().is_some_and(|target| !target.valid()) {
            return Frame::Failed;
        }
        if let Some(handle) = self.waitable {
            // SAFETY: `handle` is the live swap chain's frame-latency waitable object, closed on
            // drop. Waiting before painting keeps at most one frame queued ahead of the display.
            match unsafe { WaitForSingleObjectEx(handle, 0, false) } {
                WAIT_OBJECT_0 => {}
                WAIT_TIMEOUT => return busy(&mut self.busy_since, Instant::now()),
                _ => return Frame::Failed,
            }
        }
        if self.upload.is_none() {
            self.upload = Upload::new(&self.device, self.width, self.height);
        }
        let Some(upload) = &mut self.upload else {
            return Frame::Failed;
        };
        let (width, height) = (self.width as usize, self.height as usize);
        let age = upload.drawn.then_some(1);
        let painted = paint(Canvas::new(&mut upload.pixels[..], width, height, width), age);
        let mut dirty = [RECT::default(); region::MAX];
        let rects = if upload.drawn {
            damage(painted, (self.width, self.height), &mut dirty)
        } else {
            None
        };
        let row_pitch = self.width * 4;
        // SAFETY: the texture and the back buffer have the same size and format, and `pixels`
        // holds `width * height` `0xAARRGGBB` pixels, which `B8G8R8A8_UNORM` reads in that
        // order, with a row pitch of `row_pitch` bytes. Every rectangle in `rects` is non-empty
        // and clamped to `(width, height)`, so `pixels[offset..]` and `dst` stay in bounds.
        // Acrylic has no waitable object. Request nonblocking presentation on
        // both paths, including the first frame after a focus or size change.
        let result = unsafe {
            match rects {
                Some(rects) => {
                    for &rect in rects {
                        let offset = rect.top as usize * width + rect.left as usize;
                        let dst = D3D11_BOX {
                            left: rect.left as u32,
                            top: rect.top as u32,
                            front: 0,
                            right: rect.right as u32,
                            bottom: rect.bottom as u32,
                            back: 1,
                        };
                        self.context.UpdateSubresource(
                            &upload.texture,
                            0,
                            Some(&dst),
                            upload.pixels[offset..].as_ptr().cast(),
                            row_pitch,
                            0,
                        );
                    }
                }
                None => {
                    self.context.UpdateSubresource(
                        &upload.texture,
                        0,
                        None,
                        upload.pixels.as_ptr().cast(),
                        row_pitch,
                        0,
                    );
                }
            }
            let Ok(back) = self.swap_chain.GetBuffer::<ID3D11Texture2D>(0) else {
                return Frame::Failed;
            };
            self.context.CopyResource(&back, &upload.texture);
            match rects {
                Some(rects) if !rects.is_empty() => {
                    let params = DXGI_PRESENT_PARAMETERS {
                        DirtyRectsCount: rects.len() as u32,
                        pDirtyRects: rects.as_ptr().cast_mut(),
                        pScrollRect: std::ptr::null_mut(),
                        pScrollOffset: std::ptr::null_mut(),
                    };
                    self.swap_chain.Present1(1, DXGI_PRESENT_DO_NOT_WAIT, &params)
                }
                _ => self.swap_chain.Present(1, DXGI_PRESENT_DO_NOT_WAIT),
            }
        };
        let frame = outcome(result);
        // Dirty rectangles from an unpresented image cannot be reused.
        upload.drawn = frame == Frame::Presented;
        if frame == Frame::Busy {
            return busy(&mut self.busy_since, Instant::now());
        }
        self.busy_since = None;
        frame
    }
}

impl Drop for Dxgi {
    fn drop(&mut self) {
        if let Some(handle) = self.waitable {
            // SAFETY: `handle` was returned by `GetFrameLatencyWaitableObject` and is owned here.
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
    }
}

fn hwnd(window: &Window) -> Option<HWND> {
    let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    Some(HWND(handle.hwnd.get() as _))
}

/// Non-empty dirty rectangles of `painted`, clamped to `(width, height)`; `None` when the whole
/// texture must be uploaded.
fn damage(
    painted: Option<Region>,
    (width, height): (u32, u32),
    out: &mut [RECT; region::MAX],
) -> Option<&[RECT]> {
    let all = IRect::new(0, 0, width as i32, height as i32);
    let mut count = 0;
    for rect in painted?.iter().map(|rect| rect.intersect(all)) {
        if !rect.is_empty() {
            out[count] = RECT {
                left: rect.x0,
                top: rect.y0,
                right: rect.x1,
                bottom: rect.y1,
            };
            count += 1;
        }
    }
    Some(&out[..count])
}

/// The swap chain of an opaque window: a two-buffer flip model in the pixel order of the frames.
fn swap_chain_desc(width: u32, height: u32) -> DXGI_SWAP_CHAIN_DESC1 {
    DXGI_SWAP_CHAIN_DESC1 {
        Width: width,
        Height: height,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        Stereo: BOOL(0),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_IGNORE,
        Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
    }
}

/// Creates a `B8G8R8A8_UNORM` texture of `width` × `height` pixels to upload frames into.
fn create_texture(device: &ID3D11Device, width: u32, height: u32) -> Option<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: 0,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture: Option<ID3D11Texture2D> = None;
    // SAFETY: the descriptor is valid and the out parameter is writable.
    unsafe {
        device.CreateTexture2D(&desc, None, Some(&mut texture)).ok()?;
    }
    texture
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_queue_is_retried_without_rebuilding_the_device() {
        assert_eq!(outcome(windows::core::HRESULT(0)), Frame::Presented);
        assert_eq!(outcome(DXGI_ERROR_WAS_STILL_DRAWING), Frame::Busy);
        assert_eq!(outcome(windows::core::HRESULT(-1)), Frame::Failed);
        let start = Instant::now();
        let mut since = None;
        assert_eq!(busy(&mut since, start), Frame::Busy);
        assert_eq!(busy(&mut since, start + Duration::from_millis(499)), Frame::Busy);
        assert_eq!(busy(&mut since, start + Duration::from_millis(500)), Frame::Failed);
    }

    #[cfg(feature = "acrylic")]
    #[test]
    #[ignore = "requires Windows 10 1809+ with DWM and a hardware D3D11 device"]
    fn acrylic_keeps_the_native_frame_through_resize_and_detach() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetWindowLongW,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos, WS_EX_LAYERED,
            WS_OVERLAPPEDWINDOW,
        };
        use windows::core::w;

        // SAFETY: this test owns a hidden top-level window on its own thread.
        // Destroy it only after the presentation resources have been released.
        unsafe {
            let hwnd = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!(""),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                480,
                320,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let check_style = || {
                let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
                let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                assert_eq!(style & WS_OVERLAPPEDWINDOW.0, WS_OVERLAPPEDWINDOW.0);
                assert_eq!(ex & WS_EX_LAYERED.0, 0);
            };
            let size = || {
                let mut area = RECT::default();
                GetClientRect(hwnd, &mut area).unwrap();
                (area.right as u32, area.bottom as u32)
            };
            let (w, h) = size();
            let mut dxgi = Dxgi::create(hwnd, w, h, true).expect("Acrylic unavailable");
            assert!(dxgi.is_acrylic());
            check_style();
            let draw = |canvas: Canvas<'_>, age: Option<u32>| {
                // Every frame in this test follows creation, a resize or a purge.
                assert_eq!(age, None);
                canvas.px.fill(0x8080_0000);
                None
            };
            let present = |chain: &mut Dxgi| {
                let start = std::time::Instant::now();
                while start.elapsed() < std::time::Duration::from_secs(2) {
                    match chain.frame(draw) {
                        Frame::Presented => return,
                        Frame::Busy => std::thread::sleep(std::time::Duration::from_millis(5)),
                        Frame::Failed => panic!("swap chain failed"),
                    }
                }
                panic!("frame never reached the display");
            };
            present(&mut dxgi);
            dxgi.discard_frame();
            assert!(dxgi.upload.is_none());
            assert!(dxgi.is_acrylic());
            check_style();
            present(&mut dxgi);
            dxgi.discard_frame();
            SetWindowPos(hwnd, None, 0, 0, 720, 480, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE)
                .unwrap();
            let (w, h) = size();
            assert!(dxgi.resize(w, h));
            assert!(dxgi.upload.is_none());
            present(&mut dxgi);
            assert_eq!(dxgi.upload.as_ref().unwrap().pixels.len(), w as usize * h as usize);
            check_style();
            drop(dxgi);
            check_style();
            let mut fallback = Dxgi::create(hwnd, w, h, false).unwrap();
            assert!(!fallback.is_acrylic());
            present(&mut fallback);
            fallback.discard_frame();
            assert!(fallback.upload.is_none());
            present(&mut fallback);
            drop(fallback);
            DestroyWindow(hwnd).unwrap();
        }
    }

    #[test]
    fn frames_are_presented_by_a_two_buffer_flip_model_in_bgra() {
        let desc = swap_chain_desc(800, 600);
        assert_eq!(desc.Format, DXGI_FORMAT_B8G8R8A8_UNORM);
        assert_eq!(desc.SwapEffect, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL);
        assert_eq!(desc.BufferCount, 2);
        assert_eq!(desc.AlphaMode, DXGI_ALPHA_MODE_IGNORE);
        assert_eq!(
            desc.Flags,
            DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32
        );
        assert_eq!((desc.Width, desc.Height), (800, 600));
    }

    #[test]
    fn damage_clamps_dirty_rects_and_keeps_none_for_full_frames() {
        let mut out = [RECT::default(); region::MAX];
        assert!(damage(None, (800, 600), &mut out).is_none());
        assert_eq!(
            damage(Some(Region::EMPTY), (800, 600), &mut out).unwrap().len(),
            0
        );
        let mut region = Region::EMPTY;
        region.add(IRect::new(-10, 5, 40, 25));
        region.add(IRect::new(780, 590, 900, 700));
        let rects = damage(Some(region), (800, 600), &mut out).unwrap();
        assert_eq!(rects.len(), 2);
        assert_eq!(
            (rects[0].left, rects[0].top, rects[0].right, rects[0].bottom),
            (0, 5, 30, 30)
        );
        assert_eq!(
            (rects[1].left, rects[1].top, rects[1].right, rects[1].bottom),
            (780, 590, 800, 600)
        );
    }
}
