//! Read just the foreground selection for a user-initiated quick action.
//! Do not overwrite the system clipboard by simulating Copy.
use super::history::Content;

fn text(value: String) -> Option<Content> {
    (!value.trim().is_empty() && value.len() <= 1 << 20).then_some(Content::Text(value))
}

fn files(paths: Vec<std::path::PathBuf>) -> Option<Content> {
    if !(1..=512).contains(&paths.len()) {
        return None;
    }
    let names = paths
        .into_iter()
        .map(|p| {
            if !p.is_absolute() {
                return None;
            }
            p.into_os_string().into_string().ok()
        })
        .collect::<Option<Vec<_>>>()?;
    (names.iter().map(|s| s.len() + 1).sum::<usize>() <= 1 << 20).then_some(Content::Files(names))
}

#[cfg(target_os = "macos")]
pub(super) fn foreground() -> Option<Content> {
    use objc2_application_services::{AXError, AXUIElement};
    use objc2_core_foundation::{CFArray, CFRetained, CFString, CFType, CFURL, ConcreteType};
    use std::ptr::NonNull;
    fn get<T: ConcreteType>(element: &AXUIElement, name: &str) -> Option<CFRetained<T>> {
        let mut value = std::ptr::null();
        // Copy retains a value. Check the CoreFoundation type before use.
        unsafe {
            let code =
                element.copy_attribute_value(&CFString::from_str(name), NonNull::from(&mut value));
            if code != AXError::Success {
                return None;
            }
            CFRetained::from_raw(NonNull::new(value.cast_mut())?)
                .downcast::<T>()
                .ok()
        }
    }
    let system = unsafe { AXUIElement::new_system_wide() };
    unsafe {
        system.set_messaging_timeout(0.15);
    }
    let focus = get::<AXUIElement>(&system, "AXFocusedUIElement")?;
    unsafe {
        focus.set_messaging_timeout(0.15);
    }
    if get::<CFString>(&focus, "AXSubrole").is_some_and(|r| r.to_string() == "AXSecureTextField") {
        return None;
    }
    if let Some(selected) =
        get::<CFString>(&focus, "AXSelectedText").and_then(|s| text(s.to_string()))
    {
        return Some(selected);
    }
    // A Finder view may expose rows or icons. Accept only file URLs on
    // selected children, without opening files or synthesizing a Copy.
    let items = get::<CFArray>(&focus, "AXSelectedChildren")
        .or_else(|| get::<CFArray>(&focus, "AXSelectedRows"))?;
    if !(1..=512).contains(&items.count()) {
        return None;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
    let mut paths = Vec::new();
    for i in 0..items.count() {
        if std::time::Instant::now() > deadline {
            return None;
        }
        // SAFETY: AXSelectedChildren and AXSelectedRows are arrays of CF
        // objects. Check the concrete element type with the array alive.
        let item = unsafe { items.value_at_index(i).cast::<CFType>().as_ref() }?
            .downcast_ref::<AXUIElement>()?;
        unsafe {
            item.set_messaging_timeout(0.05);
        }
        let uri = get::<CFURL>(item, "AXURL")?.string().to_string();
        paths.push(url::Url::parse(&uri).ok()?.to_file_path().ok()?);
    }
    files(paths)
}

#[cfg(target_os = "linux")]
pub(super) fn foreground() -> Option<Content> {
    use arboard::{Clipboard, GetExtLinux, LinuxClipboardKind};
    let mut clip = Clipboard::new().ok()?;
    let selected = LinuxClipboardKind::Primary;
    if let Ok(paths) = clip.get().clipboard(selected).file_list()
        && let Some(content) = files(paths)
    {
        return Some(content);
    }
    text(clip.get().clipboard(selected).text().ok()?)
}

#[cfg(test)]
#[test]
fn quick_selection_is_bounded_and_never_resolves_relative_files() {
    assert!(text("   ".into()).is_none());
    assert!(text("a".repeat((1 << 20) + 1)).is_none());
    assert!(files(vec!["relative.png".into()]).is_none());
    assert!(files(vec!["/tmp/image.png".into(); 513]).is_none());
    assert!(matches!(
        files(vec!["/tmp/image.png".into()]),
        Some(Content::Files(_))
    ));
}
