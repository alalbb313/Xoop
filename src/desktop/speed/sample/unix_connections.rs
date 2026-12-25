//! macOS publishes per-socket byte totals. Linux /proc tables provide
//! established endpoints and queue state but no comparable UDP byte counters.
use std::net::IpAddr;
#[cfg(target_os = "macos")]
use std::{
    collections::HashMap,
    hash::BuildHasher,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Tracker {
    #[cfg(target_os = "macos")]
    traffic: HashMap<u64, (u128, Instant)>,
}

#[cfg(target_os = "macos")]
impl Tracker {
    pub(super) fn read(&mut self, local: &[IpAddr]) -> Option<u32> {
        let now = Instant::now();
        let mut current = HashMap::with_capacity(self.traffic.len());
        let mut count = 0u32;
        for proto in ["tcp", "udp"] {
            let out = crate::desktop::command("netstat")
                .env("LC_ALL", "C")
                .args(["-anvb", "-p", proto])
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            for line in String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|l| l.starts_with(proto))
            {
                let mut words = line.split_ascii_whitespace();
                let Some(endpoint) = words.nth(3) else {
                    continue;
                };
                let Some(peer) = words.next() else { continue };
                let Some(ip) = endpoint
                    .rsplit_once('.')
                    .and_then(|(a, _)| a.split('%').next()?.parse::<IpAddr>().ok())
                else {
                    continue;
                };
                if !local.contains(&ip.to_canonical()) {
                    continue;
                }
                if proto == "tcp" && words.next() != Some("ESTABLISHED") {
                    continue;
                }
                let mut next = || words.next()?.parse::<u64>().ok();
                let (Some(rx), Some(tx)) = (next(), next()) else {
                    continue;
                };
                let sum = u128::from(rx) + u128::from(tx);
                if sum == 0 {
                    continue;
                }
                let key = self.traffic.hasher().hash_one((proto, endpoint, peer));
                let at = match self.traffic.get(&key) {
                    Some(&(before, when)) if before == sum => when,
                    None if self.traffic.is_empty() => {
                        now.checked_sub(Duration::from_secs(3)).unwrap_or(now)
                    }
                    _ => now,
                };
                if current.insert(key, (sum, at)).is_none()
                    && now.duration_since(at) < Duration::from_secs(3)
                {
                    count += 1;
                }
            }
        }
        // Keep the hasher stable for the next snapshot, forget disappeared sockets.
        self.traffic.clear();
        self.traffic.extend(current);
        super::super::trim_flow_cache(&mut self.traffic);
        Some(count)
    }
}

#[cfg(target_os = "linux")]
fn address(s: &str) -> Option<IpAddr> {
    let (hex, _) = s.split_once(':')?;
    let word = |s: &str| u32::from_str_radix(s, 16).ok().map(u32::to_ne_bytes);
    match hex.len() {
        8 => Some(IpAddr::from(word(hex)?)),
        32 => {
            let mut addr = [0; 16];
            for (dst, src) in addr.chunks_exact_mut(4).zip(hex.as_bytes().chunks_exact(8)) {
                dst.copy_from_slice(&word(std::str::from_utf8(src).ok()?)?);
            }
            Some(IpAddr::from(addr).to_canonical())
        }
        _ => None,
    }
}

#[cfg(target_os = "linux")]
impl Tracker {
    pub(super) fn read(&mut self, local: &[IpAddr]) -> Option<u32> {
        let mut count = 0;
        let mut supported = false;
        for proto in ["tcp", "tcp6", "udp", "udp6"] {
            let Ok(text) = std::fs::read_to_string(format!("/proc/net/{proto}")) else {
                continue;
            };
            supported = true;
            for line in text.lines().skip(1) {
                let mut fields = line.split_ascii_whitespace().skip(1);
                let Some(ip) = fields.next().and_then(address) else {
                    continue;
                };
                let Some(peer) = fields.next().and_then(address) else {
                    continue;
                };
                if !local.contains(&ip) || peer.is_loopback() {
                    continue;
                }
                let state = fields.next();
                if state == Some("01")
                    || (proto.starts_with("udp")
                        && fields.next().is_some_and(|q| q != "00000000:00000000"))
                {
                    count += 1;
                }
            }
        }
        supported.then_some(count)
    }
}
