use super::{Tray, TrayEvent};
use futures_lite::future::block_on;
use std::{sync::mpsc, time::Duration};
use zbus::blocking::{Proxy, connection, proxy};

struct Watcher(mpsc::Sender<String>);

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(&self, service: &str) {
        self.0.send(service.to_owned()).unwrap();
    }
}

#[test]
#[ignore = "requires a private session bus from dbus-run-session"]
fn linux_tray_dbus() -> anyhow::Result<()> {
    let timeout = Duration::from_secs(5);
    let (register, registered) = mpsc::channel();
    let bus = connection::Builder::session()?
        .method_timeout(timeout)
        .serve_at("/StatusNotifierWatcher", Watcher(register))?
        .name("org.kde.StatusNotifierWatcher")?
        .build()?;
    let (events, received) = async_channel::unbounded();
    let tray = block_on(Tray::install(events, true))?;
    let service = registered.recv_timeout(timeout)?;
    let item = proxy::Builder::<Proxy>::new(&bus)
        .destination(service.as_str())?
        .path("/StatusNotifierItem")?
        .interface("org.kde.StatusNotifierItem")?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()?;
    let read_mask = |shade: u8| -> zbus::Result<Vec<u8>> {
        let mut icons: Vec<(i32, i32, Vec<u8>)> = item.get_property("IconPixmap")?;
        icons.sort_by_key(|icon| icon.0);
        assert_eq!(
            icons.iter().map(|i| i.0).collect::<Vec<_>>(),
            [16, 20, 22, 24, 28, 32, 36, 40, 44, 48, 56, 64]
        );
        let mut mask = Vec::new();
        for (width, height, data) in icons {
            assert_eq!(width, height);
            assert_eq!(data.len(), (width * height * 4) as usize);
            // StatusNotifierItem pixmaps use ARGB in network byte order.
            let pixels = data.as_chunks::<4>().0;
            assert!(pixels.iter().any(|p| p[0] == 0));
            assert!(pixels.iter().any(|p| p[0] == 255));
            assert!(pixels.iter().all(|p| p[1..] == [shade; 3]));
            mask.extend(pixels.iter().map(|p| p[0]));
        }
        Ok(mask)
    };
    let mask = read_mask(255)?;
    block_on(tray.set_dark(false))?;
    assert_eq!(read_mask(0)?, mask);
    item.call::<_, _, ()>("Activate", &(0_i32, 0_i32))?;
    assert!(matches!(received.try_recv(), Ok(TrayEvent::Show)));
    Ok(())
}
