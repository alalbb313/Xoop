//! The settings view owns Xoop's listener. Order its native window out on
//! close so the same GPUI view can be reopened from the Dock or status menu.
use super::{CHECK_FOR_UPDATES, REPOSITORY_URL, Settings};
use crate::i18n::tr;
use anyhow::{Context as _, Result};
use gpui::{ActivationPolicy, App, Context, Window};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained, sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBitmapImageRep, NSImage, NSMenu, NSMenuItem,
    NSStatusBar, NSStatusItem, NSView, NSWindow, NSWorkspace, NSWorkspaceIconCreationOptions,
};
use objc2_core_foundation::CGSize;
use objc2_foundation::{
    NSBundle, NSData, NSDistributedNotificationCenter, NSNotification,
    NSNotificationSuspensionBehavior, NSObject, NSString, NSURL,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::time::{Duration, Instant};

struct SettingsHost {
    item: Retained<NSStatusItem>,
    target: Retained<XoopMenuTarget>,
    settings: gpui::WeakEntity<Settings>,
    icon: Option<usize>,
}

thread_local! {
    // Defer GPUI work until AppKit has finished dispatching the menu event.
    static CHECK_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static AX_CHANGED: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static HOST: std::cell::RefCell<Option<SettingsHost>> = const { std::cell::RefCell::new(None) };
}

// End the borrow before AppKit can synchronously send activation callbacks.
fn settings_window() -> Option<Retained<NSWindow>> {
    HOST.with_borrow(|host| host.as_ref().map(|h| h.target.ivars().clone()))
}

pub(super) fn show_settings() {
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
}

pub(super) fn close_settings(cx: &mut App) {
    let Some(window) = settings_window() else {
        return;
    };
    if window.attachedSheet().is_some() {
        return;
    }
    let app = NSApplication::sharedApplication(window.mtm());
    window.orderOut(None);
    // Launch Services can promote an accessory app on a Finder reopen.
    // Once the settings window is gone, respect the user's Dock preference.
    let settings = HOST.with_borrow(|host| host.as_ref()?.settings.upgrade());
    if let Some(settings) = settings
        && !settings.read(cx).cfg.show_dock
        && app.activationPolicy() != NSApplicationActivationPolicy::Accessory
    {
        cx.set_activation_policy(ActivationPolicy::Accessory);
    }
    if app.isActive() && app.keyWindow().is_none() {
        app.hide(None);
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

fn open_link(link: &str) {
    if let Some(url) = NSURL::URLWithString(&NSString::from_str(link))
        && !NSWorkspace::sharedWorkspace().openURL(&url)
    {
        eprintln!("无法打开 {link}");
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

        #[unsafe(method(openXoopSettings:))]
        fn settings(&self,_sender:&NSMenuItem){
            show_settings();
        }
        #[unsafe(method(openXoopSponsors:))]
        fn sponsors(&self,_sender:&NSMenuItem){
            open_link(REPOSITORY_URL);
        }
        #[unsafe(method(checkXoopUpdates:))]
        fn updates(&self,_sender:&NSMenuItem){
            CHECK_PENDING.set(true);
            show_settings();
        }
    }
);

pub(super) fn install(w: &mut Window, cx: &mut Context<Settings>) -> Result<()> {
    let mtm = MainThreadMarker::new().context("状态栏需要在主线程创建")?;
    let handle = HasWindowHandle::window_handle(&*w).map_err(|e| anyhow::anyhow!("{e}"))?;
    let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
        anyhow::bail!("需要 AppKit")
    };
    // SAFETY: GPUI owns a live NSView for the duration of this borrow.
    let view = unsafe { raw.ns_view.cast::<NSView>().as_ref() };
    let window = view.window().context("未找到设置窗口")?;
    use objc2_app_kit::NSWindowButton;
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
    let this = XoopMenuTarget::alloc(mtm).set_ivars(window);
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
    HOST.with(|host| {
        host.replace(Some(SettingsHost {
            item,
            target: delegate,
            settings: cx.weak_entity(),
            icon: None,
        }))
    });
    update_menu();
    cx.on_release(move |_, _| {
        if let Some(host) = HOST.with(|h| h.take()) {
            // SAFETY: Same observer and notification as the registration above.
            unsafe {
                notifications.removeObserver_name_object(&host.target, Some(&name), None);
            }
            bar.removeStatusItem(&host.item);
        }
    })
    .detach();
    w.on_window_should_close(cx, |_, cx| {
        close_settings(cx);
        // Keep the GPUI settings entity and its background monitor alive.
        false
    });
    Ok(())
}

// GPUI's AppKit backend retains every action passed to set_menus. Keep its
// original actions and keyboard equivalents when only the titles change.
pub(super) fn relabel_app_menu(previous: [&str; 3]) -> Option<()> {
    let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
    let menu = app
        .mainMenu()?
        .itemWithTitle(&NSString::from_str("Xoop"))?
        .submenu()?;
    for (old, new) in previous.into_iter().zip(super::app_menu_labels()) {
        menu.itemWithTitle(&NSString::from_str(old))?
            .setTitle(&NSString::from_str(new));
    }
    Some(())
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
    // SAFETY: Each selector has one sender parameter. HOST retains the
    // target until GPUI's release callback removes the status item.
    unsafe {
        let add = |name: &str, action, key: &str| {
            menu.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(name),
                action,
                &NSString::from_str(key),
            )
        };
        add(tr("捐赠"), Some(sel!(openXoopSponsors:)), "").setTarget(Some(&delegate));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let version = format!("{} {}", tr("版本"), env!("CARGO_PKG_VERSION"));
        add(&version, None, "").setEnabled(false);
        add(tr(CHECK_FOR_UPDATES), Some(sel!(checkXoopUpdates:)), "").setTarget(Some(&delegate));
        add(tr("设置…"), Some(sel!(openXoopSettings:)), ",").setTarget(Some(&delegate));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add(tr("退出 Xoop"), Some(sel!(terminate:)), "q")
            .setTarget(Some(&NSApplication::sharedApplication(mtm)));
    }
    item.setMenu(Some(&menu));
}

pub(super) fn appearance(cfg: &crate::config::Config, cx: &mut App) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    if let Some(item) = HOST.with_borrow(|host| host.as_ref().map(|h| h.item.clone())) {
        item.setVisible(!cfg.hide_menu_bar_icon);
    }
    // This is invoked at launch and when the user changes icon preferences
    // in the settings window. close_settings applies the background policy.
    cx.set_activation_policy(ActivationPolicy::Regular);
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
/// skip GPUI's first resign-key notification. Consult the actual AppKit
/// key window before deciding whether to suspend the global monitor.
pub(super) fn settings_active() -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return true;
    };
    let app = NSApplication::sharedApplication(mtm);
    if !app.isActive() {
        return false;
    }
    if app.keyWindow().is_some() {
        return true;
    }
    // With an accessory app, minimizing the last window can leave Xoop
    // frontmost with no key window. Hide to hand activation back to the
    // previous application, but never when merely switching to a sheet.
    if !app.isHidden() && app.windows().to_vec().iter().any(|w| w.isMiniaturized()) {
        app.hide(None);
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
