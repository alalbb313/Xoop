// Added for Xoop. Keep the system caption and render the client with premultiplied alpha.
use super::{HWND, ID3D11Device, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, swap_chain_desc};
use windows::Win32::Graphics::{
    DirectComposition::{
        DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
    },
    Dwm::DwmExtendFrameIntoClientArea,
    Dxgi::{Common::DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_SWAP_CHAIN_DESC1},
    Gdi::{BLACKNESS, GetDC, PatBlt, ReleaseDC},
};
use windows::Win32::System::{
    LibraryLoader::{GetModuleHandleA, GetProcAddress},
    SystemInformation::OSVERSIONINFOW,
};
use windows::Win32::UI::{Controls::MARGINS, WindowsAndMessaging::IsWindow};
use windows::core::{BOOL, Interface, s};

/// A swap chain for composition has no HWND of its own. The target attaches
/// it to the client of the existing window without changing its input routing.
pub(super) struct Composition {
    hwnd: HWND,
    set_attribute: SetAttribute,
    target: IDCompositionTarget,
    device: IDCompositionDevice,
}

fn descriptor(width: u32, height: u32) -> DXGI_SWAP_CHAIN_DESC1 {
    DXGI_SWAP_CHAIN_DESC1 {
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        Flags: 0,
        ..swap_chain_desc(width, height)
    }
}

impl Composition {
    pub(super) fn new(
        factory: &IDXGIFactory2,
        device: &ID3D11Device,
        hwnd: HWND,
        width: u32,
        height: u32,
    ) -> Option<(IDXGISwapChain1, Self)> {
        let set_attribute = acrylic_api()?;
        let dxgi = device.cast::<IDXGIDevice>().ok()?;
        let desc = descriptor(width, height);
        // SAFETY: the swap chain and the composition device use the same live D3D device.
        // The target belongs to the calling thread's winit window. SetRoot retains the
        // visual and SetContent retains the chain until we detach on drop.
        let (chain, layer) = unsafe {
            let chain = factory
                .CreateSwapChainForComposition(device, &desc, None)
                .ok()?;
            let device: IDCompositionDevice = DCompositionCreateDevice(&dxgi).ok()?;
            let target = device.CreateTargetForHwnd(hwnd, false).ok()?;
            let visual = device.CreateVisual().ok()?;
            visual.SetContent(&chain).ok()?;
            target.SetRoot(&visual).ok()?;
            device.Commit().ok()?;
            (
                chain,
                Self {
                    hwnd,
                    set_attribute,
                    target,
                    device,
                },
            )
        };
        // winit already created the HWND with a redirection bitmap. Extend glass under
        // the client rather than trying to add WS_EX_NOREDIRECTIONBITMAP after creation.
        let margins = MARGINS {
            cxLeftWidth: -1,
            ..Default::default()
        };
        // SAFETY: the client is still attached and the call only borrows the margins.
        unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins).ok()? };
        (layer.clear_client(width, height) && layer.set_accent(true)).then_some((chain, layer))
    }

    /// winit has no background brush. Clear the GDI bitmap under the `DComp` visual to
    /// transparent black, including any newly exposed area after a resize or DPI change.
    pub(super) fn clear_client(&self, width: u32, height: u32) -> bool {
        // SAFETY: GetDC clips drawing to the client, excluding native title bar and
        // borders. The DC is released on this same thread, even on failure.
        unsafe {
            let dc = GetDC(Some(self.hwnd));
            if dc.is_invalid() {
                return false;
            }
            let ok = PatBlt(dc, 0, 0, width as i32, height as i32, BLACKNESS);
            ReleaseDC(Some(self.hwnd), dc);
            ok.as_bool()
        }
    }

    pub(super) fn valid(&self) -> bool {
        // SAFETY: the live device writes its validity to a temporary BOOL.
        unsafe { self.device.CheckDeviceState().is_ok_and(|ok| ok.as_bool()) }
    }

    fn set_accent(&self, enabled: bool) -> bool {
        // Xoop 0.0.7's Blurred material used almost-clear black. A zero alpha
        // instead disables the Acrylic effect on some Windows versions.
        const WCA_ACCENT_POLICY: i32 = 19;
        const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;
        let mut policy = if enabled {
            [ACCENT_ENABLE_ACRYLICBLURBEHIND, 0, 0x01000000, 0]
        } else {
            [0; 4]
        };
        let mut data = Attribute {
            kind: WCA_ACCENT_POLICY,
            bytes: size_of_val(&policy),
            policy: &mut policy,
        };
        // SAFETY: for WCA_ACCENT_POLICY user32 reads the four 32-bit fields synchronously.
        unsafe { (self.set_attribute)(self.hwnd, &mut data).as_bool() }
    }
}

impl Drop for Composition {
    fn drop(&mut self) {
        // SAFETY: the target and device are still owned here. Reset the client for
        // the opaque presenter even after a failed commit, resize, or device loss.
        unsafe {
            let _ = self.target.SetRoot(None::<&IDCompositionVisual>);
            let _ = self.device.Commit();
            if IsWindow(Some(self.hwnd)).as_bool() {
                self.set_accent(false);
                let _ = DwmExtendFrameIntoClientArea(self.hwnd, &MARGINS::default());
            }
        }
    }
}

#[repr(C)]
struct Attribute {
    kind: i32,
    policy: *mut [u32; 4],
    bytes: usize,
}

type SetAttribute = unsafe extern "system" fn(HWND, *mut Attribute) -> BOOL;

fn acrylic_api() -> Option<SetAttribute> {
    type Version = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: both system DLLs stay loaded for the life of the GUI process.
    // Signatures match the named exports. RtlGetVersion reads the buffer size
    // and reports the real build even without a compatibility manifest.
    unsafe {
        let ntdll = GetModuleHandleA(s!("ntdll.dll")).ok()?;
        let version: Version = std::mem::transmute(GetProcAddress(ntdll, s!("RtlGetVersion"))?);
        if version(&mut info) < 0 || info.dwBuildNumber < 17763 {
            return None;
        }
        let user32 = GetModuleHandleA(s!("user32.dll")).ok()?;
        let set: SetAttribute =
            std::mem::transmute(GetProcAddress(user32, s!("SetWindowCompositionAttribute"))?);
        Some(set)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::{
        Common::DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SCALING_STRETCH, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    };

    #[test]
    fn client_uses_premultiplied_bgra_at_physical_resolution() {
        let desc = descriptor(1440, 815);
        assert_eq!((desc.Width, desc.Height), (1440, 815));
        assert_eq!(desc.Format, DXGI_FORMAT_B8G8R8A8_UNORM);
        assert_eq!(desc.AlphaMode, DXGI_ALPHA_MODE_PREMULTIPLIED);
        assert_eq!(desc.Scaling, DXGI_SCALING_STRETCH);
        assert_eq!(desc.SwapEffect, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL);
        assert_eq!(desc.BufferCount, 2);
        assert_eq!(desc.Flags, 0);
    }
}
