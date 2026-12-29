//! StatusNotifierItem is separate from the taskbar's _NET_WM_ICON.
use crate::{
    i18n::tr,
    platform::status::{TrayTool, status_image, tray_tools, version_label},
    update::CHECK_FOR_UPDATES,
};
use anyhow::Result;
use async_channel::Sender;
use ksni::{Icon, MenuItem, TrayMethods, menu::StandardItem};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Show,
    CheckUpdates,
    Quit,
    Appearance(bool),
    Language,
    Tools(u32),
    Tool(TrayTool),
}

struct TrayItem {
    events: Sender<TrayEvent>,
    icons: Vec<Icon>,
    tools: u32,
}

impl TrayItem {
    fn new(events: Sender<TrayEvent>, dark: bool) -> Result<Self> {
        Ok(Self {
            events,
            icons: Self::icons(dark)?,
            tools: 0,
        })
    }

    fn icons(dark: bool) -> Result<Vec<Icon>> {
        [16, 20, 22, 24, 28, 32, 36, 40, 44, 48, 56, 64]
            .into_iter()
            .map(|size| {
                let mut data = status_image(size, if dark { 255 } else { 0 })?.into_raw();
                // The notifier protocol uses ARGB bytes in network order.
                for rgba in data.as_chunks_mut::<4>().0 {
                    rgba.rotate_right(1);
                }
                Ok(Icon {
                    width: size as i32,
                    height: size as i32,
                    data,
                })
            })
            .collect()
    }

    fn send(&self, event: TrayEvent) {
        let _ = self.events.try_send(event);
    }
}

impl ksni::Tray for TrayItem {
    fn id(&self) -> String {
        "app.xoop.gpui".into()
    }

    fn title(&self) -> String {
        "Xoop".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icons.clone()
    }

    fn activate(&mut self, _: i32, _: i32) {
        self.send(TrayEvent::Show);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let action = |label: &str, event| {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |item: &mut Self| item.send(event)),
                ..Default::default()
            }
            .into()
        };
        let submenu = tray_tools(self.tools)
            .map(|(_, tool, name)| action(tr(name), TrayEvent::Tool(tool)))
            .collect();
        vec![
            StandardItem {
                label: version_label(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            ksni::menu::SubMenu {
                label: tr("桌面工具").into(),
                submenu,
                ..Default::default()
            }
            .into(),
            action(tr(CHECK_FOR_UPDATES), TrayEvent::CheckUpdates),
            action(tr("打开设置"), TrayEvent::Show),
            MenuItem::Separator,
            action(tr("退出 Xoop"), TrayEvent::Quit),
        ]
    }
}

pub struct Tray(ksni::Handle<TrayItem>);

impl Tray {
    pub async fn install(events: Sender<TrayEvent>, dark: bool) -> Result<Self> {
        // The panel may appear after Xoop starts, or restart during a session.
        let item = TrayItem::new(events, dark)?;
        Ok(Self(item.assume_sni_available(true).spawn().await?))
    }

    pub async fn set_dark(&self, dark: bool) -> Result<()> {
        let icons = TrayItem::icons(dark)?;
        self.0.update(|item| item.icons = icons).await;
        Ok(())
    }

    pub async fn set_tools(&self, mask: u32) {
        self.0.update(move |item| item.tools = mask).await;
    }

    pub async fn refresh_menu(&self) {
        // The labels depend on the app language, not on the icon data.
        // Ask ksni to diff the current menu and notify the panel.
        self.0.update(|_| {}).await;
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        drop(self.0.shutdown());
    }
}

#[cfg(test)]
mod dbus_test;

#[cfg(test)]
mod tests {
    use super::*;
    use ksni::Tray as _;

    #[test]
    fn tools_menu_only_dispatches_enabled_actions() {
        let (tx, rx) = async_channel::unbounded();
        let mut item = TrayItem::new(tx, false).unwrap();
        let mut config = crate::desktop::ToolsConfig::default();
        for (capture, history, rack) in [
            (false, true, true),
            (true, false, false),
            (true, true, true),
        ] {
            config.capture_enabled = capture;
            config.history = history;
            config.rack.enabled = rack;
            item.tools = config.tray_mask();
            for entry in item.menu() {
                if let MenuItem::SubMenu(sub) = entry {
                    for entry in sub.submenu {
                        if let MenuItem::Standard(command) = entry {
                            (command.activate)(&mut item);
                        }
                    }
                }
            }
            for &(tool, _) in crate::desktop::ACTIONS {
                if config.allows(tool) {
                    assert_eq!(rx.try_recv(), Ok(TrayEvent::Tool(TrayTool::Action(tool))));
                }
            }
            assert_eq!(rx.try_recv(), Ok(TrayEvent::Tool(TrayTool::ToggleNetwork)));
            assert!(rx.is_empty());
        }
    }

    #[test]
    fn status_menu_and_click_dispatch_to_the_settings_window() {
        let (tx, rx) = async_channel::unbounded();
        let mut item = TrayItem::new(tx, false).unwrap();
        item.activate(0, 0);
        assert_eq!(rx.try_recv(), Ok(TrayEvent::Show));
        let menu = item.menu();
        let [
            MenuItem::Standard(version),
            MenuItem::SubMenu(tools),
            MenuItem::Standard(updates),
            MenuItem::Standard(settings),
            MenuItem::Separator,
            MenuItem::Standard(quit),
        ] = menu.as_slice()
        else {
            panic!("unexpected status menu");
        };
        assert_eq!(version.label, version_label());
        assert!(!version.enabled);
        assert_eq!(tools.label, tr("桌面工具"));
        assert_eq!(updates.label, tr("检查更新"));
        assert_eq!(settings.label, tr("打开设置"));
        for entry in [updates, settings, quit] {
            (entry.activate)(&mut item);
        }
        assert_eq!(rx.try_recv(), Ok(TrayEvent::CheckUpdates));
        assert_eq!(rx.try_recv(), Ok(TrayEvent::Show));
        assert_eq!(rx.try_recv(), Ok(TrayEvent::Quit));
        assert!(rx.is_empty());
    }
}
