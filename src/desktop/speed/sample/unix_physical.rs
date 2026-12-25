//! Read 64-bit counters for connected hardware only.
use super::Counters;
use std::ffi::CStr;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};

#[cfg(target_os = "linux")]
pub(super) fn discover(out: &mut Counters) -> bool {
    use std::{fs, path::Path};
    let Ok(data) = fs::read_to_string("/proc/net/dev") else {
        return false;
    };
    for line in data.lines().skip(2) {
        let Some((name, values)) = line.split_once(':') else {
            continue;
        };
        let dir = Path::new("/sys/class/net").join(name.trim());
        // Linux virtual devices, including veth, tun and bridges, have no physical parent.
        if !dir.join("device").exists()
            || !fs::read_to_string(dir.join("carrier")).is_ok_and(|v| v.trim() == "1")
        {
            continue;
        }
        let Some(id) = fs::read_to_string(dir.join("ifindex"))
            .ok()
            .and_then(|v| v.trim().parse().ok())
        else {
            continue;
        };
        let mut fields = values.split_ascii_whitespace();
        if let (Some(rx), Some(tx)) = (fields.next(), fields.nth(7))
            && let (Ok(rx), Ok(tx)) = (rx.parse(), tx.parse())
        {
            out.insert(id, (rx, tx));
        }
    }
    true
}

#[cfg(target_os = "macos")]
pub(super) fn discover(out: &mut Counters) -> bool {
    use std::{mem::size_of, ptr};
    let mut mib = [libc::CTL_NET, libc::PF_ROUTE, 0, 0, libc::NET_RT_IFLIST2, 0];
    let mut size = 0;
    // NET_RT_IFLIST2 returns variable length messages with 64-bit counters.
    // Copy complete headers only, without assuming message alignment.
    let mut fetch = |buf: *mut libc::c_void, len: &mut usize| unsafe {
        libc::sysctl(mib.as_mut_ptr(), 6, buf, len, ptr::null_mut(), 0) == 0
    };
    if !fetch(ptr::null_mut(), &mut size) || size > 16 * 1024 * 1024 {
        return false;
    }
    let mut bytes = vec![0u8; size];
    if !fetch(bytes.as_mut_ptr().cast(), &mut size) || size > bytes.len() {
        return false;
    }
    let mut rest = &bytes[..size];
    while rest.len() >= 4 {
        let len = u16::from_ne_bytes([rest[0], rest[1]]) as usize;
        if !(4..=rest.len()).contains(&len) {
            return false;
        }
        if rest[3] == libc::RTM_IFINFO2 as u8 && len >= size_of::<libc::if_msghdr2>() {
            let item = unsafe { ptr::read_unaligned(rest.as_ptr().cast::<libc::if_msghdr2>()) };
            let flags = item.ifm_flags;
            let index = item.ifm_index;
            let mut name = [0; libc::IF_NAMESIZE];
            let both = libc::IFF_UP | libc::IFF_RUNNING;
            if flags & both == both
                && flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) == 0
                && matches!(item.ifm_data.ifi_type, 6 | 71)
                && !unsafe { libc::if_indextoname(index.into(), name.as_mut_ptr()) }.is_null()
                && let Some(n) = unsafe { CStr::from_ptr(name.as_ptr()) }
                    .to_bytes()
                    .strip_prefix(b"en")
                && !n.is_empty()
                && n.iter().all(u8::is_ascii_digit)
            {
                out.insert(
                    index.into(),
                    (item.ifm_data.ifi_ibytes, item.ifm_data.ifi_obytes),
                );
            }
        }
        rest = &rest[len..];
    }
    true
}
pub(super) fn refresh(previous: &Counters, out: &mut Counters) {
    if discover(out) {
        out.retain(|id, _| previous.contains_key(id));
    }
}

fn interfaces(mut visit: impl FnMut(u64, IpAddr)) {
    let mut list = std::ptr::null_mut();
    // getifaddrs owns the linked list until the matching freeifaddrs.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return;
    }
    let mut cur = list;
    while let Some(item) = unsafe { cur.as_ref() } {
        cur = item.ifa_next;
        let Some(address) = (unsafe { item.ifa_addr.as_ref() }) else {
            continue;
        };
        if item.ifa_name.is_null() {
            continue;
        }
        let name = unsafe { CStr::from_ptr(item.ifa_name) };
        let id = unsafe { libc::if_nametoindex(name.as_ptr()) };
        let ip = match i32::from(address.sa_family) {
            libc::AF_INET => IpAddr::V4(Ipv4Addr::from(
                unsafe { (*item.ifa_addr.cast::<libc::sockaddr_in>()).sin_addr.s_addr }
                    .to_ne_bytes(),
            )),
            libc::AF_INET6 => IpAddr::V6(Ipv6Addr::from(unsafe {
                (*item.ifa_addr.cast::<libc::sockaddr_in6>())
                    .sin6_addr
                    .s6_addr
            }))
            .to_canonical(),
            _ => continue,
        };
        if id != 0 && !ip.is_loopback() && !ip.is_unspecified() {
            visit(u64::from(id), ip);
        }
    }
    unsafe { libc::freeifaddrs(list) };
}

pub(super) fn addresses(id: u64, out: &mut Vec<IpAddr>) {
    interfaces(|index, ip| {
        if index == id && !out.contains(&ip) {
            out.push(ip)
        }
    });
}

pub(in crate::desktop::speed) fn route(destination: IpAddr) -> Option<u64> {
    // A connected UDP socket chooses a source address without sending data.
    let bind = if destination.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(bind).ok()?;
    socket.connect((destination, 9)).ok()?;
    let src = socket.local_addr().ok()?.ip();
    let mut id = None;
    interfaces(|index, ip| {
        if ip == src {
            id = Some(index)
        }
    });
    id
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_interface_inventory_excludes_loopback() {
        let mut out = Counters::default();
        assert!(discover(&mut out));
        for id in out.keys() {
            let mut ips = vec![];
            addresses(*id, &mut ips);
            assert!(ips.iter().all(|ip| !ip.is_loopback()));
        }
    }
}
