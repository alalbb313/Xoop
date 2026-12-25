//! Native handles are borrowed from the current CPUI frame.
use crate::platform;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::process::Command;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

// Finder and login launchers often omit locally installed tools from PATH.
pub(super) fn installed(name: &str) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::MetadataExt;
    [
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
        "/opt/homebrew/bin",
        "/usr/local/bin",
    ]
    .into_iter()
    .map(|dir| std::path::Path::new(dir).join(name))
    .find(|p| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
    })
}

pub(crate) fn command(name: &str) -> Command {
    installed(name)
        .map(Command::new)
        .unwrap_or_else(|| Command::new(name))
}

pub(crate) fn window_hwnd(ui: &cpui::Ui<'_>) -> Option<usize> {
    match ui.window_handle().ok()?.as_raw() {
        #[cfg(target_os = "macos")]
        RawWindowHandle::AppKit(raw) => {
            use objc2_app_kit::NSView;
            let view = unsafe { raw.ns_view.cast::<NSView>().as_ref() };
            view.window().map(|w| (&*w as *const _) as usize)
        }
        #[cfg(target_os = "linux")]
        RawWindowHandle::Xlib(raw) => Some(raw.window as usize),
        #[cfg(target_os = "linux")]
        RawWindowHandle::Xcb(raw) => Some(raw.window.get() as usize),
        _ => None,
    }
}

pub(crate) fn pointer() -> Option<(i32, i32)> {
    platform::desktop_pointer().map(|p| (p.0, p.1))
}

pub(crate) fn key_down(vk: u16) -> bool {
    if matches!(vk, VK_LBUTTON | VK_RBUTTON | VK_MBUTTON) {
        return platform::desktop_pointer().is_some_and(|p| match vk {
            VK_LBUTTON => p.2,
            VK_RBUTTON => p.3,
            _ => p.4,
        });
    }
    pressed(vk, platform::recording_keys())
}

pub(super) fn pressed(vk: u16, down: impl Fn(&str) -> bool) -> bool {
    match vk {
        VK_CONTROL => down("left-control") || down("right-control"),
        VK_MENU => down("left-alt") || down("right-alt"),
        VK_SHIFT => down("left-shift") || down("right-shift"),
        VK_LCONTROL => down("left-control"),
        VK_RCONTROL => down("right-control"),
        VK_LMENU => down("left-alt"),
        VK_RMENU => down("right-alt"),
        VK_LSHIFT => down("left-shift"),
        VK_RSHIFT => down("right-shift"),
        VK_LWIN => down("left-command"),
        VK_RWIN => down("right-command"),
        VK_ESCAPE => down("escape"),
        _ => super::hotkeys::key_name(vk).is_some_and(|name| {
            let name = name.to_ascii_lowercase();
            if let Some(tail) = name.strip_prefix("num") {
                down(&format!("numpad-{tail}"))
            } else {
                down(&name)
            }
        }),
    }
}

pub(crate) fn pick_color(_owner: usize, initial: u32) -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        let channels = [16, 8, 0].map(|n| ((initial >> n) & 255) * 257);
        let script = format!(
            "choose color default color {{{},{},{}}}",
            channels[0], channels[1], channels[2]
        );
        let out = command("osascript").args(["-e", &script]).output().ok()?;
        if !out.status.success() {
            return None;
        }
        let mut parts = std::str::from_utf8(&out.stdout).ok()?.split(',');
        let mut val = 0;
        for _ in 0..3 {
            val = (val << 8) + (parts.next()?.trim().parse::<u16>().ok()? as u32 + 128) / 257;
        }
        Some(val)
    }
    #[cfg(target_os = "linux")]
    {
        let hex = format!("#{initial:06x}");
        let out = command("zenity")
            .args(["--color-selection", "--color", &hex])
            .output()
            .or_else(|_| {
                command("kcolorchooser")
                    .args(["--print", "--color", &hex])
                    .output()
            })
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let value = std::str::from_utf8(&out.stdout).ok()?.trim();
        if let Some(hex) = value.strip_prefix('#') {
            return u32::from_str_radix(hex, 16).ok();
        }
        let mut color = 0;
        let mut parts = value.strip_prefix("rgb(")?.strip_suffix(')')?.split(',');
        for _ in 0..3 {
            color = (color << 8) + u32::from(parts.next()?.trim().parse::<u8>().ok()?);
        }
        Some(color)
    }
}
