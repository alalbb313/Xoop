//! The settings view owns Xoop's listener. Order its native window out on
//! close so the same CPUI view can be reopened from the Dock or status menu.
use super::{CHECK_FOR_UPDATES, Settings, settings};
use crate::i18n::tr;
use anyhow::{Context as _, Result};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained, runtime::AnyObject, sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBitmapImageRep, NSEvent, NSEventMask, NSFont,
    NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSView, NSWindow, NSWindowButton,
    NSWindowStyleMask, NSWorkspace, NSWorkspaceIconCreationOptions,
};
use objc2_core_foundation::{CGPoint, CGSize};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};
use objc2_foundation::{
    NSBundle, NSData, NSDistributedNotificationCenter, NSNotification,
    NSNotificationSuspensionBehavior, NSObject, NSString, NSUserDefaults,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::RefCell,
    ptr::NonNull,
    rc::Rc,
    time::{Duration, Instant},
};

struct SettingsHost {
    item: Retained<NSStatusItem>,
    target: Retained<XoopMenuTarget>,
    show_dock: bool,
    wake: cpui::Waker,
    icon: Option<usize>,
}

thread_local! {
    // Defer CPUI work until AppKit has finished dispatching the menu event.
    static TOOL_MASK: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static TOOL_PENDING: std::cell::Cell<Option<crate::desktop::Action>> = const { std::cell::Cell::new(None) };
    static CHECK_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static VISIBILITY: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static HIDE_DOCK_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static AX_CHANGED: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static HOST: std::cell::RefCell<Option<SettingsHost>> = const { std::cell::RefCell::new(None) };
}

// End the borrow before AppKit can synchronously send activation callbacks.
fn settings_window() -> Option<Retained<NSWindow>> {
    HOST.with_borrow(|host| host.as_ref().map(|h| h.target.ivars().clone()))
}

// AppKit and CPUI track visibility independently. Order the window in/out
// immediately, then suspend or resume CPUI drawing on its next update.
fn set_visibility(visible: bool) {
    VISIBILITY.set(Some(visible));
    HOST.with_borrow(|h| {
        if let Some(host) = h {
            host.wake.wake();
        }
    });
}

pub(super) fn set_tools(mask: u32) {
    if TOOL_MASK.replace(mask) != mask {
        update_menu();
    }
}

pub(super) fn take_tool() -> Option<crate::desktop::Action> {
    TOOL_PENDING.take()
}

pub(super) fn take_visibility() -> Option<bool> {
    VISIBILITY.take()
}

pub(super) fn show_settings() {
    HIDE_DOCK_PENDING.set(false);
    let Some(window) = settings_window() else {
        return;
    };
    let app = NSApplication::sharedApplication(window.mtm());
    // The Settings window participates in the Dock while it is open. The
    // preference controls whether the icon persists after the window closes.
    if app.activationPolicy() != NSApplicationActivationPolicy::Regular {
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    }
    // A new Dock tile can be created after the accessory policy is lifted.
    if let Some(index) = HOST.with_borrow(|host| host.as_ref()?.icon) {
        apply_icon(&app, index, false);
    }
    if app.isHidden() {
        app.unhideWithoutActivation();
    }
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    if window.isMiniaturized() {
        window.deminiaturize(None);
    }
    window.makeKeyAndOrderFront(None);
    set_visibility(true);
}

pub(super) fn close_settings(show_dock: bool) {
    let Some(window) = settings_window() else {
        return;
    };
    if window.attachedSheet().is_some() {
        return;
    }
    let app = NSApplication::sharedApplication(window.mtm());
    window.orderOut(None);
    set_visibility(false);
    // Let AppKit return focus to the previous app before removing the Dock
    // tile. A windowless Accessory app can otherwise stay in the foreground.
    HIDE_DOCK_PENDING.set(!show_dock);
    if app.isActive() && app.keyWindow().is_none() {
        // A process-wide hide would also remove the speed panel and pinned images.
        app.deactivate();
    }
}

pub(super) fn take_update_request() -> bool {
    CHECK_PENDING.replace(false)
}

// Loop's distributed notification can arrive before AX reflects the new
// grant. Treat it as a hint only and keep polling if the OS doesn't send it.
const AX_NOTIFICATION: &str = "com.apple.accessibility.api";

pub(super) fn permission_check_due(last_check: Instant, now: Instant) -> bool {
    if AX_CHANGED
        .get()
        .is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_millis(250))
    {
        AX_CHANGED.set(None);
        return true;
    }
    now.saturating_duration_since(last_check) >= Duration::from_millis(750)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_drag_covers_the_visible_header_in_both_window_sizes() {
        for width in [settings::RAIL, settings::WIDTH] {
            let size = CGSize::new(width.into(), 652.);
            let hit = |x, y| title_background(CGPoint::new(x, 652. - y), size, 593.);
            for x in [125., 282., 452., size.width - 1.] {
                for y in [0., 25., 49.5] {
                    assert!(hit(x, y));
                }
                assert!(!hit(x, 50.));
                assert!(!hit(x, 89.));
            }
            assert!(!hit(-1., 25.));
            assert!(!hit(size.width, 25.));
        }
    }

    #[test]
    fn inspector_is_clickable_in_both_directions_without_losing_the_bar_above_it() {
        let size = CGSize::new(1152., 720.);
        for left in [253., 593.] {
            let hit = |x, y| title_background(CGPoint::new(x, 720. - y), size, left);
            assert!(!hit(left, 12.));
            assert!(!hit(left + 13., 25.));
            assert!(!hit(left + 25.5, 37.5));
            assert!(hit(left + 13., 11.5));
            assert!(hit(left + 13., 38.));
            assert!(hit(left + 26., 25.));
        }
    }

    #[test]
    fn permission_notifications_coalesce_and_wait_for_the_system() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        AX_CHANGED.set(Some(start));
        AX_CHANGED.set(Some(at(100)));
        assert!(!permission_check_due(start, at(349)));
        assert!(permission_check_due(start, at(350)));
        assert!(!permission_check_due(at(350), at(351)));
        assert!(permission_check_due(at(350), at(1100)));
    }

    #[test]
    fn a_poll_before_the_grant_settles_keeps_the_delayed_recheck() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        AX_CHANGED.set(Some(at(700)));
        assert!(permission_check_due(start, at(750)));
        assert!(permission_check_due(at(750), at(950)));
        assert!(!permission_check_due(at(950), at(960)));
    }
}

define_class!(
    // SAFETY: AppKit delivers menu commands on the main thread.
    #[unsafe(super=NSObject)]
    #[thread_kind=MainThreadOnly]
    #[ivars=Retained<NSWindow>]
    struct XoopMenuTarget;
    impl XoopMenuTarget{
        #[unsafe(method(xoopAccessibilityChanged:))]
        fn accessibility_changed(&self, _notification: &NSNotification) {
            AX_CHANGED.set(Some(Instant::now()));
        }

        #[unsafe(method(closeXoopSettings:))]
        fn close(&self,_sender:&NSObject){
            close_settings(HOST.with_borrow(|h|h.as_ref().is_some_and(|host|host.show_dock)));
        }
        #[unsafe(method(openXoopSettings:))]
        fn settings(&self,_sender:&NSMenuItem){
            show_settings();
        }
        #[unsafe(method(runXoopTool:))]
        fn tool(&self,sender:&NSMenuItem) {
            if let Some(&(action,_))=crate::desktop::ACTIONS.get(sender.tag() as usize) {
                TOOL_PENDING.set(Some(action));
                HOST.with_borrow(|h|if let Some(host)=h {host.wake.wake()});
            }
        }
        #[unsafe(method(checkXoopUpdates:))]
        fn updates(&self,_sender:&NSMenuItem){
            CHECK_PENDING.set(true);
            show_settings();
        }
        // A direct terminate: action gives only this row an automatic icon
        // on newer macOS, reserving an icon column across the whole menu.
        #[unsafe(method(quitXoopFromStatus:))]
        fn quit_from_status(&self, sender: &NSMenuItem) {
            NSApplication::sharedApplication(self.mtm()).terminate(Some(sender));
        }
    }
);

pub(super) fn install(w: &cpui::Ui<'_>) -> Result<()> {
    let mtm = MainThreadMarker::new().context("状态栏需要在主线程创建")?;
    let handle = HasWindowHandle::window_handle(w).map_err(|e| anyhow::anyhow!("{e}"))?;
    let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
        anyhow::bail!("需要 AppKit")
    };
    // SAFETY: CPUI owns a live NSView for the duration of this borrow.
    let view = unsafe { raw.ns_view.cast::<NSView>().as_ref() };
    let window = view.window().context("未找到设置窗口")?;
    // The release settings window only exposes its close control.
    for button in [
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ] {
        if let Some(button) = window.standardWindowButton(button) {
            button.setEnabled(false);
        }
    }
    // Give AppKit an exact 1x and 2x representation at the same point size.
    // Keep template tinting native when the menu bar switches appearance.
    let size = CGSize::new(16., 16.);
    let icon = NSImage::initWithSize(NSImage::alloc(), size);
    let small = crate::platform::status::status_png(16, 0)?;
    for png in [small.as_slice(), include_bytes!("../../assets/status.png")] {
        let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(png))
            .context("状态栏图像加载失败")?;
        rep.setSize(size);
        icon.addRepresentation(&rep);
    }
    icon.setTemplate(true);
    let bar = NSStatusBar::systemStatusBar();
    // Give the template 8 pt of padding per side. AppKit adds a 1 pt inset.
    let item = bar.statusItemWithLength(icon.size().width + 16.);
    let button = item.button(mtm).context("未找到状态栏按钮")?;
    button.setImage(Some(&icon));
    button.setToolTip(Some(&NSString::from_str("Xoop")));
    let this = XoopMenuTarget::alloc(mtm).set_ivars(window.clone());
    let delegate: Retained<XoopMenuTarget> = unsafe { msg_send![super(this), init] };
    let notifications = NSDistributedNotificationCenter::defaultCenter();
    let name = NSString::from_str(AX_NOTIFICATION);
    // SAFETY: The selector takes one notification. HOST retains the target
    // until the release callback unregisters it below.
    unsafe {
        notifications.addObserver_selector_name_object_suspensionBehavior(
            &delegate,
            sel!(xoopAccessibilityChanged:),
            Some(&name),
            None,
            NSNotificationSuspensionBehavior::DeliverImmediately,
        );
    }
    // Route the red close control to orderOut. CPUI calls close_requested
    // for a whole-app Quit as well, so do not veto that callback.
    unsafe {
        if let Some(button) = window.standardWindowButton(NSWindowButton::CloseButton) {
            button.setTarget(Some(&delegate));
            button.setAction(Some(sel!(closeXoopSettings:)));
        }
    }
    HOST.with(|host| {
        host.replace(Some(SettingsHost {
            item,
            target: delegate,
            show_dock: true,
            wake: w.waker(),
            icon: None,
        }))
    });
    update_menu();
    Ok(())
}

const GET_URL: u32 = u32::from_be_bytes(*b"GURL");

define_class!(
    // SAFETY: AppKit sends the event and reply descriptors on the main thread.
    #[unsafe(super=NSObject)]
    #[thread_kind=MainThreadOnly]
    #[ivars=std::sync::mpsc::Sender<crate::ipc::Job>]
    struct XoopUrlTarget;
    impl XoopUrlTarget {
        #[unsafe(method(xoopOpenURL:withReplyEvent:))]
        fn open_url(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            if let Some(url) = event.paramDescriptorForKeyword(u32::from_be_bytes(*b"----"))
                .and_then(|d| d.stringValue())
            {
                let _ = self.ivars().send(crate::ipc::Job::url(url.to_string()));
            }
        }
    }
);

/// A link that launches Xoop can arrive before CPUI draws the first frame.
/// Register separately from the settings window and its status item.
pub(super) struct UrlHandler {
    _target: Retained<XoopUrlTarget>,
}

impl UrlHandler {
    pub(super) fn new(tx: std::sync::mpsc::Sender<crate::ipc::Job>) -> Self {
        let mtm = MainThreadMarker::new().expect("CPUI main thread");
        let this = XoopUrlTarget::alloc(mtm).set_ivars(tx);
        // SAFETY: NSObject init on our allocated target. The registration
        // stays live until Drop unregisters this selector before releasing it.
        unsafe {
            let target: Retained<XoopUrlTarget> = msg_send![super(this), init];
            NSAppleEventManager::sharedAppleEventManager()
                .setEventHandler_andSelector_forEventClass_andEventID(
                    &target,
                    sel!(xoopOpenURL:withReplyEvent:),
                    GET_URL,
                    GET_URL,
                );
            Self { _target: target }
        }
    }
}

impl Drop for UrlHandler {
    fn drop(&mut self) {
        NSAppleEventManager::sharedAppleEventManager()
            .removeEventHandlerForEventClass_andEventID(GET_URL, GET_URL);
    }
}

fn native_window(ui: &cpui::Ui<'_>) -> Option<Retained<NSWindow>> {
    let RawWindowHandle::AppKit(raw) = ui.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: CPUI supplies a live AppKit view on the main thread.
    unsafe { raw.ns_view.cast::<NSView>().as_ref() }.window()
}

// AppKit's locationInWindow is in points from the bottom left. Our header
// includes a one-point bottom rule and a centered 26 pt inspector button.
fn title_background(at: CGPoint, size: CGSize, toggle: f64) -> bool {
    let height = f64::from(settings::HEADER_HEIGHT - 1.);
    let top = size.height - at.y;
    let inset = (height - 26.) / 2.;
    (0.0..size.width).contains(&at.x)
        && (0.0..height).contains(&top)
        && !((toggle..toggle + 26.).contains(&at.x) && (inset..inset + 26.).contains(&top))
}

fn can_drag(window: &NSWindow, event: &NSEvent) -> bool {
    if event.windowNumber() != window.windowNumber()
        || window.styleMask().contains(NSWindowStyleMask::FullScreen)
        || window.attachedSheet().is_some()
        || !window.isMovable()
    {
        return false;
    }
    let at = event.locationInWindow();
    title_background(
        at,
        window.frame().size,
        settings::inspector_toggle_x().into(),
    ) && ![
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ]
    .into_iter()
    .filter_map(|kind| window.standardWindowButton(kind))
    .any(|button| {
        !button.isHiddenOrHasHiddenAncestor()
            && button.mouse_inRect(button.convertPoint_fromView(at, None), button.bounds())
    })
}

// CPUI prevents AppKit from dragging the integrated title bar by default.
// Hand the original left mouse down to the window server before the next
// frame can replace it with a move event. AppKit may keep the mouse up.
pub(super) struct TitleDrag(Retained<AnyObject>);

impl TitleDrag {
    pub(super) fn install(ui: &cpui::Ui<'_>, owner: &Rc<RefCell<Settings>>) -> Option<Self> {
        let window = native_window(ui)?;
        let owner = Rc::downgrade(owner);
        let handler = block2::RcBlock::new(move |raw: NonNull<NSEvent>| {
            // SAFETY: AppKit retains this event for the callback.
            let event = unsafe { raw.as_ref() };
            if !can_drag(&window, event)
                || !owner.upgrade().is_some_and(|owner| {
                    owner
                        .try_borrow()
                        .is_ok_and(|s| !s.ui.editing() && s.recording.is_none())
                })
            {
                return raw.as_ptr();
            }
            if !window.isKeyWindow() {
                window.makeKeyAndOrderFront(None);
            }
            if event.clickCount() == 2 {
                // Follow CPUI's handling of the user's title-bar preference.
                let key = NSString::from_str("AppleActionOnDoubleClick");
                let action = NSUserDefaults::standardUserDefaults().stringForKey(&key);
                match action.map(|s| s.to_string()).as_deref() {
                    Some("Minimize") => window.miniaturize(None),
                    Some("None") => {}
                    _ => window.zoom(None),
                }
            } else {
                window.performWindowDragWithEvent(event);
            }
            std::ptr::null_mut()
        });
        // SAFETY: AppKit copies the block, calls it on the main thread and
        // expects either the original event or null if we handled the press.
        unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(
                NSEventMask::LeftMouseDown,
                &handler,
            )
        }
        .map(Self)
    }
}

impl Drop for TitleDrag {
    fn drop(&mut self) {
        // SAFETY: the token belongs to this single registration.
        unsafe { NSEvent::removeMonitor(&self.0) };
    }
}

/// Keep the traffic lights centered in the 50 pt settings header. AppKit
/// resets their frames when resizing, changing the display or leaving zoom.
pub(super) fn layout_title_bar(ui: &cpui::Ui<'_>) {
    let Some(window) = native_window(ui) else {
        return;
    };
    if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
        return;
    }
    let [Some(close), Some(mini), Some(zoom)] = [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ]
    .map(|kind| window.standardWindowButton(kind)) else {
        return;
    };
    // SAFETY: These are retained superviews of this window's close button.
    let Some(bar) = (unsafe { close.superview().and_then(|v| v.superview()) }) else {
        return;
    };
    let first = close.frame();
    let stride = mini.frame().origin.x - first.origin.x;
    let mut frame = bar.frame();
    let height = first.size.height + 36.;
    let top = window.frame().size.height - height;
    if frame.size.height == height
        && frame.origin.y == top
        && first.origin == CGPoint::new(19., 18.)
    {
        return;
    }
    frame.size.height = height;
    frame.origin.y = top;
    bar.setFrame(frame);
    for (i, button) in [close, mini, zoom].iter().enumerate() {
        button.setFrameOrigin(CGPoint::new(19. + stride * i as f64, 18.));
        button.updateTrackingAreas();
    }
    bar.updateTrackingAreas();
}

pub(super) fn uninstall() {
    if let Some(host) = HOST.with(|h| h.take()) {
        let name = NSString::from_str(AX_NOTIFICATION);
        unsafe {
            NSDistributedNotificationCenter::defaultCenter().removeObserver_name_object(
                &host.target,
                Some(&name),
                None,
            );
        }
        NSStatusBar::systemStatusBar().removeStatusItem(&host.item);
    }
}

// Replace only the localized menu. Keep the existing status item, window
// delegate and accessibility observer when the user changes languages.
pub(super) fn update_menu() {
    let Some((item, delegate)) =
        HOST.with_borrow(|host| host.as_ref().map(|h| (h.item.clone(), h.target.clone())))
    else {
        return;
    };
    let mtm = delegate.mtm();
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Xoop"));
    menu.setAutoenablesItems(false);
    // Let AppKit measure localized labels and key equivalents together.
    // None of these commands uses a checkmark or a mixed state.
    menu.setShowsStateColumn(false);
    let size = (NSFont::menuFontOfSize(0.).pointSize() - 1.).max(NSFont::smallSystemFontSize());
    // SAFETY: The font is non-null. Each selector takes one sender parameter.
    // HOST retains the target until CPUI removes the status item.
    unsafe {
        menu.setFont(Some(&NSFont::menuFontOfSize(size)));
        let add = |name: &str, action, key: &str| {
            menu.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(name),
                action,
                &NSString::from_str(key),
            )
        };
        let version = format!("{} {}", tr("版本"), env!("CARGO_PKG_VERSION"));
        add(&version, None, "").setEnabled(false);
        let mask = TOOL_MASK.get();
        if mask != 0 {
            let name = tr("桌面工具");
            let tools = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(name));
            tools.setAutoenablesItems(false);
            tools.setShowsStateColumn(false);
            tools.setFont(Some(&NSFont::menuFontOfSize(size)));
            for (i, &(_, label)) in crate::desktop::ACTIONS.iter().enumerate() {
                if mask & (1 << i) == 0 {
                    continue;
                }
                let entry = tools.addItemWithTitle_action_keyEquivalent(
                    &NSString::from_str(tr(label)),
                    Some(sel!(runXoopTool:)),
                    &NSString::from_str(""),
                );
                entry.setTag(i as isize);
                entry.setTarget(Some(&delegate));
            }
            add(name, None, "").setSubmenu(Some(&tools));
        }
        add(tr(CHECK_FOR_UPDATES), Some(sel!(checkXoopUpdates:)), "").setTarget(Some(&delegate));
        add(tr("设置…"), Some(sel!(openXoopSettings:)), ",").setTarget(Some(&delegate));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add(tr("退出 Xoop"), Some(sel!(quitXoopFromStatus:)), "q").setTarget(Some(&delegate));
    }
    item.setMenu(Some(&menu));
    let app = NSApplication::sharedApplication(mtm);
    let main = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Xoop"));
    let root = NSMenuItem::new(mtm);
    let submenu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Xoop"));
    // The delegate and selectors are the same ones retained for the status item.
    unsafe {
        let add = |name: &str, action, key: &str| {
            submenu.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(name),
                Some(action),
                &NSString::from_str(key),
            )
        };
        add(tr(CHECK_FOR_UPDATES), sel!(checkXoopUpdates:), "").setTarget(Some(&delegate));
        submenu.addItem(&NSMenuItem::separatorItem(mtm));
        add(tr("最小化"), sel!(performMiniaturize:), "m");
        submenu.addItem(&NSMenuItem::separatorItem(mtm));
        add(tr("退出 Xoop"), sel!(terminate:), "q").setTarget(Some(&app));
    }
    root.setSubmenu(Some(&submenu));
    main.addItem(&root);
    app.setMainMenu(Some(&main));
}

pub(super) fn appearance(cfg: &crate::config::Config) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    if let Some(item) = HOST.with_borrow(|host| host.as_ref().map(|h| h.item.clone())) {
        item.setVisible(!cfg.hide_menu_bar_icon);
    }
    // This is invoked at launch and when the user changes icon preferences
    // in the settings window. close_settings applies the background policy.
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    HOST.with_borrow_mut(|h| {
        if let Some(host) = h {
            host.show_dock = cfg.show_dock;
        }
    });
    let changed = HOST.with_borrow_mut(|host| {
        host.as_mut()
            .is_none_or(|h| h.icon.replace(cfg.icon) != Some(cfg.icon))
    });
    apply_icon(&app, cfg.icon, changed);
}

fn dock_image(index: usize, catalog: Option<&NSImage>) -> Retained<NSImage> {
    let artwork = crate::icons::icon(index);
    let tile = NSImage::initWithSize(NSImage::alloc(), CGSize::new(128., 128.));
    // Keep the original high-resolution catalog for magnification. Replace
    // only the two representations AppKit uses for its 128pt live Dock tile.
    if let Some(catalog) = catalog {
        for rep in catalog.representations().to_vec() {
            if rep.size().width == 128.
                && let Ok(png) = artwork.taskbar_png(rep.pixelsWide() as u32)
                && let Some(scaled) = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&png))
            {
                scaled.setSize(rep.size());
                tile.addRepresentation(&scaled);
            } else {
                tile.addRepresentation(&rep);
            }
        }
    } else {
        // Standalone builds have no AppKit catalog.
        for &(_, png) in artwork.sizes {
            if let Some(rep) = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(png)) {
                tile.addRepresentation(&rep);
            }
        }
    }
    tile
}

fn apply_icon(app: &NSApplication, index: usize, update_finder: bool) {
    let name = crate::icons::icon(index).name;
    let catalog = NSImage::imageNamed(&NSString::from_str(name));
    // The Finder and Launch Services icon is separate from the live Dock tile.
    // Only touch our own installed app, never the CLI's enclosing directory.
    if update_finder && let Some(image) = &catalog {
        let bundle = NSBundle::mainBundle();
        let path = bundle.bundlePath();
        if path.to_string().ends_with(".app")
            && bundle
                .bundleIdentifier()
                .is_some_and(|id| id.to_string() == super::APP_ID)
            && !NSWorkspace::sharedWorkspace().setIcon_forFile_options(
                Some(image),
                &path,
                NSWorkspaceIconCreationOptions::empty(),
            )
        {
            eprintln!("无法同步 Xoop 的访达图标，请检查应用包是否可写");
        }
    }

    // Resetting either icon to nil would show the download's White artwork.
    // Keep Classic's appearance-aware catalog image on the live Dock tile.
    let image = match (index, catalog) {
        (0, Some(classic)) => classic,
        (_, catalog) => dock_image(index, catalog.as_deref()),
    };
    // SAFETY: NSApplication retains the image for as long as it is in use.
    unsafe { app.setApplicationIconImage(Some(&image)) }
}

/// Only the user-facing switch invokes Service Management. No LaunchAgent,
/// link, shell command, or file is installed by the app.
pub(super) fn login_item(change: Option<bool>) -> Result<bool> {
    use anyhow::ensure;
    use objc2::{
        class, msg_send,
        rc::Retained,
        runtime::{AnyObject, Bool},
    };
    #[link(name = "ServiceManagement", kind = "framework")]
    unsafe extern "C" {}
    let exe = std::env::current_exe()?;
    ensure!(
        exe.ancestors()
            .any(|a| a.extension().is_some_and(|ext| ext == "app")),
        tr("请从 Xoop.app 设置登录启动")
    );
    // SAFETY: SMAppService.mainAppService is available from the minimum
    // supported version (macOS 13). The optional NSError** may be NULL.
    unsafe {
        let service: Retained<AnyObject> = msg_send![class!(SMAppService), mainAppService];
        if let Some(enable) = change {
            let error = std::ptr::null_mut::<*mut AnyObject>();
            let result: Bool = if enable {
                msg_send![&*service,registerAndReturnError:error]
            } else {
                msg_send![&*service,unregisterAndReturnError:error]
            };
            ensure!(
                result.as_bool(),
                tr("无法更改登录项，请在系统设置中检查 Xoop 的权限")
            );
        }
        let status: isize = msg_send![&*service, status];
        ensure!(status != 2, tr("请在系统设置的「登录项与扩展」中允许 Xoop"));
        Ok(status == 1)
    }
}

pub(super) fn present(message: &str) {
    if let Some(mtm) = MainThreadMarker::new() {
        let alert = objc2_app_kit::NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str("Xoop"));
        alert.setInformativeText(&NSString::from_str(message));
        alert.runModal();
    }
}

/// Switching the activation policy to Accessory during first launch can
/// skip CPUI's first resign-key notification. Consult the actual AppKit
/// key window before deciding whether to suspend the global monitor.
pub(super) fn settings_active() -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return true;
    };
    let app = NSApplication::sharedApplication(mtm);
    if !app.isActive() {
        if HIDE_DOCK_PENDING.replace(false) {
            app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        }
        return false;
    }
    if app.keyWindow().is_some() {
        return true;
    }
    if !app.isHidden() && settings_window().is_some_and(|w| w.isMiniaturized()) {
        // A process-wide hide would also remove the speed panel and pinned images.
        app.deactivate();
    }
    false
}

/// Only open a registered, local application explicitly identified by its
/// bundle ID. Never pass a request to a shell or open arbitrary paths or URLs.
pub(super) fn open_if_stopped(id: &str) -> bool {
    use objc2_app_kit::NSWorkspaceOpenConfiguration;
    if !id.contains('.')
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
    {
        return false;
    }
    let workspace = NSWorkspace::sharedWorkspace();
    if workspace.runningApplications().to_vec().iter().any(|a| {
        a.bundleIdentifier()
            .is_some_and(|s| s.to_string().eq_ignore_ascii_case(id))
    }) {
        return false;
    }
    let Some(url) = workspace
        .URLForApplicationWithBundleIdentifier(&NSString::from_str(id))
        .filter(|u| u.isFileURL())
    else {
        return false;
    };
    let config = NSWorkspaceOpenConfiguration::configuration();
    config.setActivates(true);
    workspace.openApplicationAtURL_configuration_completionHandler(&url, &config, None);
    true
}
