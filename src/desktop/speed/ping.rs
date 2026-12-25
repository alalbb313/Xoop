//! One echo per tick via the OS route. DNS and ICMP stay off the UI thread.
#[cfg(any(windows, test))]
use std::net::Ipv6Addr;
#[cfg(windows)]
use std::ptr::{null, null_mut};
use std::{
    net::{IpAddr, Ipv4Addr, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant},
};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    NetworkManagement::IpHelper::{
        ICMP_ECHO_REPLY, ICMPV6_ECHO_REPLY_LH, IP_SUCCESS, Icmp6CreateFile, Icmp6SendEcho2,
        IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
    },
    Networking::WinSock::{
        AF_INET, AF_INET6, IN_ADDR, IN_ADDR_0, IN6_ADDR, IN6_ADDR_0, SOCKADDR_IN, SOCKADDR_IN6,
        SOCKADDR_INET,
    },
    System::IO::IO_STATUS_BLOCK,
};

pub(crate) const DEFAULT_PING_HOST: &str = "223.5.5.5";
#[cfg(windows)]
const PAYLOAD: &[u8] = b"Xoop";
#[cfg(windows)]
const TIMEOUT_MS: u32 = 950;

fn unicast(ip: IpAddr) -> bool {
    !ip.is_multicast() && !ip.is_unspecified() && ip != IpAddr::V4(Ipv4Addr::BROADCAST)
}

/// Accept a single host without a scheme, port or path. The existing URL
/// library converts international domain names to their DNS representation.
pub(crate) fn normalize_ping_host(input: &str) -> Option<String> {
    let host = input.trim();
    if host.is_empty() {
        return Some(DEFAULT_PING_HOST.to_owned());
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        let ip = ip.to_canonical();
        return unicast(ip).then(|| ip.to_string());
    }
    if host.contains(['%', '/', '\\', '@', '?', '#']) || host.chars().any(char::is_whitespace) {
        return None;
    }
    match url::Host::parse(host).ok()? {
        url::Host::Domain(name) => {
            let bare = name.strip_suffix('.').unwrap_or(&name);
            let valid = bare.len() <= 253
                && bare.split('.').all(|label| {
                    (1..=63).contains(&label.len())
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                });
            valid.then_some(name)
        }
        url::Host::Ipv6(ip) => {
            let ip = IpAddr::V6(ip).to_canonical();
            unicast(ip).then(|| ip.to_string())
        }
        // Reject nonstandard numeric spellings such as 127.1.
        url::Host::Ipv4(_) => None,
    }
}

#[derive(Default)]
pub(super) struct Ping {
    cached: Option<(Arc<str>, Instant)>,
    addresses: Vec<IpAddr>,
}

impl Ping {
    fn resolve(&mut self, host: &Arc<str>) {
        if let Some((previous, at)) = &self.cached {
            let ttl = if self.addresses.is_empty() { 5 } else { 60 };
            if Arc::ptr_eq(previous, host) && at.elapsed() < Duration::from_secs(ttl) {
                return;
            }
        }
        self.addresses.clear();
        if let Ok(entries) = (host.as_ref(), 0).to_socket_addrs() {
            for entry in entries {
                let ip = entry.ip().to_canonical();
                if unicast(ip) && !self.addresses.contains(&ip) {
                    self.addresses.push(ip);
                }
            }
        }
        self.cached = Some((host.clone(), Instant::now()));
    }

    pub(super) fn read(
        &mut self,
        host: &Arc<str>,
        current: impl FnOnce() -> bool,
    ) -> (Option<u64>, Option<u32>) {
        self.resolve(host);
        // DNS can outlive a settings edit or the meter itself.
        if !current() {
            return (None, None);
        }
        self.probe(echo)
    }

    fn probe(
        &mut self,
        send: impl FnOnce(IpAddr) -> (Option<u64>, Option<u32>),
    ) -> (Option<u64>, Option<u32>) {
        let Some(&ip) = self.addresses.first() else {
            return (None, None);
        };
        let (route, ms) = send(ip);
        // Try the next A or AAAA record on the next tick.
        if ms.is_none() {
            self.addresses.rotate_left(1);
        }
        (route, ms)
    }
}

#[cfg(windows)]
#[repr(C, align(8))]
#[derive(Default)]
struct Response<T> {
    header: T,
    // Include the payload, ICMP error data, and IPv6 completion block.
    data: [u8; PAYLOAD.len() + 8 + size_of::<IO_STATUS_BLOCK>()],
}

#[cfg(windows)]
fn v6_socket(address: Ipv6Addr) -> SOCKADDR_IN6 {
    SOCKADDR_IN6 {
        sin6_family: AF_INET6,
        sin6_addr: IN6_ADDR {
            u: IN6_ADDR_0 {
                Byte: address.octets(),
            },
        },
        ..Default::default()
    }
}

#[cfg(windows)]
fn echo(ip: IpAddr) -> (Option<u64>, Option<u32>) {
    use super::sample::physical::route;
    match ip {
        IpAddr::V4(ip) => {
            let dest = u32::from_ne_bytes(ip.octets());
            let socket = SOCKADDR_INET {
                Ipv4: SOCKADDR_IN {
                    sin_family: AF_INET,
                    sin_addr: IN_ADDR {
                        S_un: IN_ADDR_0 { S_addr: dest },
                    },
                    ..Default::default()
                },
            };
            (route(&socket), echo_v4(dest))
        }
        IpAddr::V6(ip) => {
            let dest = v6_socket(ip);
            (route(&SOCKADDR_INET { Ipv6: dest }), echo_v6(&dest))
        }
    }
}

#[cfg(windows)]
fn echo_v4(dest: u32) -> Option<u32> {
    let mut reply = Response::<ICMP_ECHO_REPLY>::default();
    // Synchronous calls keep the reply and payload alive until completion.
    let count = unsafe {
        let handle = IcmpCreateFile();
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return None;
        }
        let count = IcmpSendEcho(
            handle,
            dest,
            PAYLOAD.as_ptr().cast(),
            PAYLOAD.len() as u16,
            null(),
            (&raw mut reply).cast(),
            size_of_val(&reply) as u32,
            TIMEOUT_MS,
        );
        IcmpCloseHandle(handle);
        count
    };
    (count != 0 && reply.header.Status == IP_SUCCESS && reply.header.Address == dest)
        .then_some(reply.header.RoundTripTime)
}

#[cfg(windows)]
fn echo_v6(dest: &SOCKADDR_IN6) -> Option<u32> {
    let mut reply = Response::<ICMPV6_ECHO_REPLY_LH>::default();
    // The unspecified source lets Windows choose the outgoing interface.
    let source = v6_socket(Ipv6Addr::UNSPECIFIED);
    let count = unsafe {
        let handle = Icmp6CreateFile();
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return None;
        }
        let count = Icmp6SendEcho2(
            handle,
            null_mut(),
            None,
            null(),
            &source,
            dest,
            PAYLOAD.as_ptr().cast(),
            PAYLOAD.len() as u16,
            null(),
            (&raw mut reply).cast(),
            size_of_val(&reply) as u32,
            TIMEOUT_MS,
        );
        IcmpCloseHandle(handle);
        count
    };
    // Copy the packed reply field before comparing it with the destination.
    let address = reply.header.Address.sin6_addr;
    (count != 0 && reply.header.Status == IP_SUCCESS && address == unsafe { dest.sin6_addr.u.Word })
        .then_some(reply.header.RoundTripTime)
}

#[cfg(unix)]
fn echo(ip: IpAddr) -> (Option<u64>, Option<u32>) {
    let route = super::sample::physical::route(ip);
    #[cfg(target_os = "macos")]
    let mut cmd = crate::desktop::command(if ip.is_ipv4() { "ping" } else { "ping6" });
    #[cfg(target_os = "linux")]
    let mut cmd = crate::desktop::command("ping");
    #[cfg(target_os = "macos")]
    {
        cmd.args(["-n", "-c", "1"]);
        // Darwin ping6 treats -W as a flag, so "950" would be a routing hop.
        if ip.is_ipv4() {
            cmd.args(["-W", "950"]);
        }
    }
    #[cfg(target_os = "linux")]
    cmd.args(["-n", "-c", "1", "-W", "1"]);
    let latency = cmd
        .env("LC_ALL", "C")
        .arg(ip.to_string())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| parse_reply(std::str::from_utf8(&o.stdout).ok()?));
    (route, latency)
}

#[cfg(unix)]
fn parse_reply(s: &str) -> Option<u32> {
    let part = s.split_once("time=").or_else(|| s.split_once("time<"))?.1;
    let ms = part.split_whitespace().next()?.parse::<f64>().ok()?;
    (ms.is_finite() && ms >= 0.).then(|| ms.round() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn native_ping_replies_need_a_timing_sample() {
        assert_eq!(
            parse_reply("64 bytes from host: icmp_seq=0 ttl=64 time=21.75 ms"),
            Some(22)
        );
        assert_eq!(parse_reply("time<1 ms"), Some(1));
        assert_eq!(parse_reply("100% packet loss"), None);
    }

    #[test]
    fn a_target_is_one_host_and_blank_restores_the_default() {
        for (text, expected) in [
            ("  ", DEFAULT_PING_HOST),
            (DEFAULT_PING_HOST, DEFAULT_PING_HOST),
            (" QQ.COM ", "qq.com"),
            ("router.home", "router.home"),
            ("192.168.1.1", "192.168.1.1"),
            ("[2001:db8::1]", "2001:db8::1"),
            ("::1", "::1"),
        ] {
            assert_eq!(normalize_ping_host(text).as_deref(), Some(expected));
        }
        for text in [
            "https://qq.com",
            "example.org/path",
            "user@example.org",
            "localhost:80",
            "a b",
            "a..b",
            "-example.com",
            "0.0.0.0",
            "127.1",
            "999.1.2.3",
            "255.255.255.255",
            "::",
            "ff02::1",
        ] {
            assert_eq!(normalize_ping_host(text), None, "{text}");
        }
    }

    #[test]
    fn timeouts_try_another_record_and_no_physical_route_still_allows_zero_ms() {
        let first = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let second = IpAddr::V6(Ipv6Addr::LOCALHOST);
        let mut ping = Ping {
            addresses: vec![first, second],
            ..Ping::default()
        };
        assert_eq!(
            ping.probe(|ip| {
                assert_eq!(ip, first);
                (Some(7), None)
            }),
            (Some(7), None)
        );
        for _ in 0..2 {
            assert_eq!(
                ping.probe(|ip| {
                    assert_eq!(ip, second);
                    (None, Some(0))
                }),
                (None, Some(0))
            );
        }
    }

    #[test]
    fn editing_the_target_expires_cached_addresses_before_their_ttl() {
        let mut ping = Ping::default();
        let old = Arc::from("127.0.0.1");
        let new = Arc::from("::1");
        assert_eq!(ping.read(&old, || false), (None, None));
        assert_eq!(ping.addresses, [IpAddr::V4(Ipv4Addr::LOCALHOST)]);
        assert_eq!(ping.read(&new, || false), (None, None));
        assert_eq!(ping.addresses, [IpAddr::V6(Ipv6Addr::LOCALHOST)]);
    }
}
