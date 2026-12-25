//! Liquid Crystal disp10, disp19 and disp20. Interface byte counters
//! cannot measure the gain produced by traffic shaping.
//! https://atlas-cfosspeed.com/web-api/ and https://atlas-cfosspeed.com/skin-reference/
#[cfg(windows)]
mod local;

use super::MeterState;
#[cfg(windows)]
use super::sample::physical;
#[cfg(any(windows, test))]
use serde::Deserialize;
#[cfg(any(windows, test))]
use serde_json::Value;
#[cfg(windows)]
use std::{
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

#[cfg(windows)]
const INTERVAL: Duration = Duration::from_millis(240);
#[cfg(windows)]
const RETRY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Status {
    // None means no provider. Some(false) is an explicit ping_val=0.
    pub ping_known: Option<bool>,
    pub tx: u8,
    pub rx: u8,
}

#[cfg(any(windows, test))]
#[derive(Deserialize, Default)]
#[serde(default)]
struct Port {
    open: Value,
    ping_val: Value,
    tx_shape_level: Value,
    rx_shape_level: Value,
}

#[cfg(any(windows, test))]
fn number(value: &Value) -> Option<u8> {
    let n = value.as_f64().or_else(|| value.as_str()?.parse().ok())?;
    (0.0..=100.0).contains(&n).then(|| n.round() as u8)
}

#[cfg(any(windows, test))]
fn status(body: &[u8]) -> Option<Status> {
    // The API returns one object per open port. A cFosSpeed port number
    // isn't a Windows interface index. Never add, rank or mix ports.
    let ports: Vec<Option<Port>> = serde_json::from_slice(body).ok()?;
    let mut open = ports.into_iter().flatten().filter(|p| {
        p.open.is_null() || p.open.as_bool() == Some(true) || number(&p.open) == Some(1)
    });
    let port = open.next()?;
    if open.next().is_some() {
        return None;
    }
    let ping = number(&port.ping_val).filter(|v| *v <= 3);
    let tx = number(&port.tx_shape_level);
    let rx = number(&port.rx_shape_level);
    (ping.is_some() || tx.is_some() || rx.is_some()).then_some(Status {
        ping_known: ping.map(|n| n != 0),
        tx: tx.unwrap_or(0),
        rx: rx.unwrap_or(0),
    })
}

#[cfg(any(windows, test))]
fn only_enabled(body: &[u8], alias: &str) -> bool {
    #[derive(Deserialize)]
    struct Entry {
        name: String,
        st: Value,
    }
    let Ok(entries) = serde_json::from_slice::<Vec<Entry>>(body) else {
        return false;
    };
    let mut enabled = entries.iter().filter(|e| number(&e.st) == Some(2));
    enabled
        .next()
        .is_some_and(|e| e.name.eq_ignore_ascii_case(alias))
        && enabled.next().is_none()
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Link {
    id: u64,
    single: bool,
}

impl MeterState {
    #[cfg(any(windows, test))]
    fn link(&self) -> Option<Link> {
        Some(Link {
            id: self.reading.selected?,
            single: self.single_link,
        })
    }

    pub(super) fn set_link(&mut self, selected: Option<u64>, single: bool) {
        if self.reading.selected != selected || self.single_link != single {
            self.reading.shaping = Status::default();
        }
        self.reading.selected = selected;
        self.single_link = single;
    }

    #[cfg(any(windows, test))]
    fn publish_status(&mut self, link: Link, sample: Option<Status>) {
        if self.link() == Some(link) {
            self.reading.shaping = sample.unwrap_or_default();
        }
    }
}

#[cfg(windows)]
#[derive(Default)]
struct Source {
    client: Option<local::Client>,
    matched: Option<(Link, Instant)>,
}

#[cfg(windows)]
impl Source {
    fn read(&mut self, link: Link) -> Option<Status> {
        if self.client.is_none() {
            self.client = local::Client::connect();
        }
        let client = self.client.as_mut()?;
        // On multi-NIC systems, require a unique enabled entry on the
        // selected adapter. Keep the name lookup off the 240ms path.
        if !link.single
            && !self
                .matched
                .is_some_and(|(old, at)| old == link && at.elapsed() < RETRY)
        {
            let alias = physical::alias(link.id)?;
            if !only_enabled(client.entries()?, &alias) {
                return None;
            }
            self.matched = Some((link, Instant::now()));
        }
        status(client.stats()?)
    }
}

#[cfg(windows)]
pub(super) fn watch(data: Arc<Mutex<MeterState>>) -> mpsc::Sender<()> {
    let (sender, stop) = mpsc::channel();
    // Synchronous local HTTP never holds the meter lock or delays the
    // adapter, Ping or CPUI threads. No resident worker without a provider.
    let _ = thread::Builder::new()
        .name("Xoop shaping".into())
        .spawn(move || {
            if !local::installed() {
                return;
            }
            let mut source = Source::default();
            let state = || data.lock().unwrap_or_else(|e| e.into_inner());
            while matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                let start = Instant::now();
                let link = state().link();
                let mut delay = INTERVAL;
                if let Some(link) = link {
                    let sample = source.read(link);
                    state().publish_status(link, sample);
                    if sample.is_none() {
                        source = Source::default();
                        delay = RETRY;
                    }
                } else {
                    source = Source::default();
                }
                if !matches!(
                    stop.recv_timeout(delay.saturating_sub(start.elapsed())),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
    sender
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_states_and_directional_gains_are_independent_of_speed() {
        for val in 0..=3 {
            let body = format!(
                r#"[{{"open":0}},{{"open":1,"ping_val":{val},"tx_shape_level":25,"rx_shape_level":"80","tx_speed":100,"rx_speed":0}}]"#
            );
            let sample = status(body.as_bytes()).unwrap();
            assert_eq!(sample.ping_known, Some(val != 0));
            assert_eq!((sample.tx, sample.rx), (25, 80));
        }
        let partial = status(br#"[{"tx_shape_level":100,"rx_shape_level":-1}]"#).unwrap();
        assert_eq!(
            partial,
            Status {
                ping_known: None,
                tx: 100,
                rx: 0
            }
        );
        assert_eq!(status(br#"[{"tx_speed":100,"rx_speed":100}]"#), None);
    }

    #[test]
    fn unknown_or_ambiguous_ports_never_supply_highlights() {
        for body in [
            "[]",
            "not JSON",
            "[null]",
            r#"[{"open":0,"ping_val":2}]"#,
            r#"[{"ping_val":9,"tx_shape_level":-1,"rx_shape_level":200}]"#,
            r#"[{"ping_val":1},{"ping_val":2}]"#,
        ] {
            assert_eq!(status(body.as_bytes()), None);
        }
        let entries = br#"[{"name":"Ethernet","st":2},{"name":"Wi-Fi","st":0}]"#;
        assert!(only_enabled(entries, "Ethernet"));
        assert!(!only_enabled(entries, "Wi-Fi"));
        assert!(!only_enabled(
            br#"[{"name":"Ethernet","st":2},{"name":"Wi-Fi","st":2}]"#,
            "Ethernet"
        ));
    }

    #[test]
    fn lost_provider_or_changed_link_clears_the_previous_status() {
        let mut state = MeterState::new("qq.com");
        state.set_link(Some(1), true);
        let link = state.link().unwrap();
        let sample = status(br#"[{"ping_val":1,"rx_shape_level":100}]"#);
        state.publish_status(link, sample);
        assert_eq!(state.reading.shaping.rx, 100);
        state.publish_status(link, None);
        assert_eq!(state.reading.shaping, Status::default());
        state.publish_status(link, sample);
        state.set_link(Some(2), false);
        state.publish_status(link, sample);
        assert_eq!(state.reading.shaping, Status::default());
        let next = state.link().unwrap();
        state.publish_status(next, sample);
        state.set_link(Some(2), true);
        assert_eq!(state.reading.shaping, Status::default());
    }
}
