//! Only the settings window's recording session receives these AppKit events.
//! This precedes menu equivalents (notably Command-W and Command-Q).
use super::*;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::AnyObject, sel,
};
use objc2_app_kit::{
    NSEvent, NSEventMask, NSEventModifierFlags as Flags, NSEventType, NSMenu, NSMenuItem,
};
use objc2_foundation::{NSObject, NSString};
use std::{cell::Cell, ptr::NonNull};

pub(super) struct LocalKeys(Retained<AnyObject>);

impl Drop for LocalKeys {
    fn drop(&mut self) {
        // SAFETY: this is the one token returned for this local monitor.
        unsafe {
            NSEvent::removeMonitor(&self.0);
        }
    }
}

impl LocalKeys {
    pub(super) fn start(cx: &mut Cx) -> Option<Self> {
        let this = cx.weak_entity();
        let app = cx.clone();
        let handler = block2::RcBlock::new(move |raw: NonNull<NSEvent>| {
            // SAFETY: AppKit retains the event during the local monitor callback.
            let event = unsafe { raw.as_ref() };
            let kind = event.r#type();
            let down = kind == NSEventType::KeyDown;
            let code = event.keyCode();
            let flags = event.modifierFlags();
            let mut mods = Modifiers {
                platform: flags.contains(Flags::Command),
                control: flags.contains(Flags::Control),
                alt: flags.contains(Flags::Option),
                shift: flags.contains(Flags::Shift),
                function: flags.contains(Flags::Function),
            };
            let handled = this
                .update(&mut app.clone(), |s, cx| {
                    // A quick chord may be pressed and released entirely
                    // between CPUI frames. Preserve each local modifier edge
                    // while leaving AppKit's own modifier state intact.
                    if s.ui.sheet == Some(Sheet::Trigger) {
                        if kind == NSEventType::FlagsChanged {
                            if let Some((key, pressed)) =
                                platform::recorded_modifier(code, flags.0 as u64)
                            {
                                s.record_modifier_edge(key, pressed, mods, cx);
                            }
                        } else if platform::key_name(code) == Some("fn") {
                            mods.function = down;
                            s.record_modifier_edge("fn", down, mods, cx);
                            return true;
                        }
                        return false;
                    }
                    if kind == NSEventType::FlagsChanged || s.recording.is_none() {
                        return false;
                    }
                    if !down {
                        s.commit_keys(cx);
                    } else if !event.isARepeat() {
                        if code == 53 {
                            s.cancel_recording();
                            cx.notify();
                        } else if let Some(name) = platform::key_name(code) {
                            s.input_key(name, mods, cx);
                        }
                    }
                    true
                })
                .unwrap_or(false);
            if handled {
                std::ptr::null_mut()
            } else {
                raw.as_ptr()
            }
        });
        // SAFETY: AppKit copies the block, which returns either the same event
        // or null. It only runs on the main thread.
        unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(
                NSEventMask::KeyDown | NSEventMask::KeyUp | NSEventMask::FlagsChanged,
                &handler,
            )
        }
        .map(Self)
    }
}

define_class!(
    #[unsafe(super=NSObject)]
    #[thread_kind=MainThreadOnly]
    #[ivars=Cell<Option<bool>>]
    struct KeyMenuTarget;
    impl KeyMenuTarget {
        #[unsafe(method(toggleKeyLink:))]
        fn link(&self,_sender:&NSMenuItem){self.ivars().set(Some(false));}
        #[unsafe(method(clearKey:))]
        fn clear(&self,_sender:&NSMenuItem){self.ivars().set(Some(true));}
    }
);

pub(super) fn menu(i: usize, bypass: bool, cx: &mut Cx) {
    let point = NSEvent::mouseLocation();
    // AppKit runs a nested loop for menus. Release CPUI's view borrow first.
    cx.spawn(async move |this, cx| {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(""));
        menu.setAutoenablesItems(false);
        let target = KeyMenuTarget::alloc(mtm).set_ivars(Cell::new(None));
        let target: Retained<KeyMenuTarget> = unsafe { msg_send![super(target), init] };
        let title = if bypass {
            tr("关联触发键")
        } else {
            tr("解除与触发键的关联")
        };
        // SAFETY: both selectors take an NSMenuItem. The target stays alive
        // until synchronous menu tracking has returned.
        for (name, sel) in [
            (title, sel!(toggleKeyLink:)),
            (tr("清空快捷键"), sel!(clearKey:)),
        ] {
            unsafe {
                menu.addItemWithTitle_action_keyEquivalent(
                    &NSString::from_str(name),
                    Some(sel),
                    &NSString::from_str(""),
                )
                .setTarget(Some(&target));
            }
        }
        menu.popUpMenuPositioningItem_atLocation_inView(None, point, None);
        if let Some(clear) = target.ivars().get() {
            let _ = this.update(cx, |s, cx| s.link_action(i, clear, cx));
        }
    })
    .detach();
}

pub(super) fn translate(code: u16) -> Option<String> {
    use std::ffi::c_void;
    type Ref = *const c_void;
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> Ref;
        fn TISGetInputSourceProperty(source: Ref, key: Ref) -> Ref;
        static kTISPropertyUnicodeKeyLayoutData: Ref;
        fn LMGetKbdType() -> u8;
        fn UCKeyTranslate(
            layout: Ref,
            code: u16,
            action: u16,
            modifiers: u32,
            keyboard: u32,
            options: u32,
            dead_keys: *mut u32,
            capacity: usize,
            length: *mut usize,
            output: *mut u16,
        ) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataGetBytePtr(data: Ref) -> *const u8;
        fn CFRelease(source: Ref);
    }
    MainThreadMarker::new()?;
    let mut buffer = [0u16; 4];
    let mut length = 0;
    // SAFETY: the Copy retains the input source, including its borrowed CFData,
    // throughout the translation. No dead key state or typed input is consumed.
    let result = unsafe {
        let source = TISCopyCurrentASCIICapableKeyboardLayoutInputSource();
        if source.is_null() {
            return None;
        }
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        let layout = if data.is_null() {
            std::ptr::null()
        } else {
            CFDataGetBytePtr(data)
        };
        let status = if !layout.is_null() {
            const DISPLAY: u16 = 3;
            const NO_DEAD_KEYS: u32 = 1;
            UCKeyTranslate(
                layout.cast(),
                code,
                DISPLAY,
                0,
                LMGetKbdType().into(),
                NO_DEAD_KEYS,
                &mut 0,
                buffer.len(),
                &mut length,
                buffer.as_mut_ptr(),
            )
        } else {
            -1
        };
        CFRelease(source);
        status
    };
    (result == 0 && length > 0).then_some(())?;
    String::from_utf16(buffer.get(..length)?).ok()
}
