//! The settings view owns Xoop's listener. Order its native window out on
//! close so the same GPUI view can be reopened from the Dock or status menu.
use super::{CHECK_FOR_UPDATES, REPOSITORY_URL, Settings};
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
use objc2_foundation::{NSBundle, NSData, NSObject, NSString, NSURL};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

struct SettingsHost {
    item: Retained<NSStatusItem>,
    target: Retained<XoopMenuTarget>,
    settings: gpui::WeakEntity<Settings>,
    icon: Option<usize>,
}

thread_local! {
    // Defer GPUI work until AppKit has finished dispatching the menu event.
    static CHECK_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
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
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Xoop"));
    menu.setAutoenablesItems(false);
    let this = XoopMenuTarget::alloc(mtm).set_ivars(window);
    let delegate: Retained<XoopMenuTarget> = unsafe { msg_send![super(this), init] };
    // SAFETY: Each selector has one sender parameter. AppKit does not
    // retain menu targets, so the GPUI release callback owns the delegate.
    unsafe {
        let add = |name: &str, action, key: &str| {
            menu.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(name),
                action,
                &NSString::from_str(key),
            )
        };
        add("捐赠", Some(sel!(openXoopSponsors:)), "").setTarget(Some(&delegate));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add(concat!("版本 ", env!("CARGO_PKG_VERSION")), None, "").setEnabled(false);
        add(CHECK_FOR_UPDATES, Some(sel!(checkXoopUpdates:)), "").setTarget(Some(&delegate));
        add("设置…", Some(sel!(openXoopSettings:)), ",").setTarget(Some(&delegate));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add("退出 Xoop", Some(sel!(terminate:)), "q")
            .setTarget(Some(&NSApplication::sharedApplication(mtm)));
    }
    item.setMenu(Some(&menu));
    HOST.with(|host| {
        host.replace(Some(SettingsHost {
            item,
            target: delegate,
            settings: cx.weak_entity(),
            icon: None,
        }))
    });
    cx.on_release(move |_, _| {
        if let Some(host) = HOST.with(|h| h.take()) {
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
            // Clearing a previous override restores the native, appearance-aware
            // Classic icon. Don't flatten it into a Finder custom icon at launch.
            && (index != 0 || std::path::Path::new(&path.to_string()).join("Icon\r").is_file())
            && !NSWorkspace::sharedWorkspace().setIcon_forFile_options(
                (index != 0).then_some(&**image),
                &path,
                NSWorkspaceIconCreationOptions::empty(),
            )
        {
            eprintln!("无法同步 Xoop 的访达图标，请检查应用包是否可写");
        }
    }

    // Classic uses the system's native rendering, including Tahoe appearances.
    let image = (index != 0 || catalog.is_none()).then(|| dock_image(index, catalog.as_deref()));
    // SAFETY: NSApplication retains the image for as long as it is in use.
    unsafe { app.setApplicationIconImage(image.as_deref()) }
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
        "请从 Xoop.app 设置登录启动"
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
                "无法更改登录项，请在系统设置中检查 Xoop 的权限"
            );
        }
        let status: isize = msg_send![&*service, status];
        ensure!(status != 2, "请在系统设置的「登录项与扩展」中允许 Xoop");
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
