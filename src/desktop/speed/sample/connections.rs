//! Read-only IP Helper fallback. Windows exposes TCP payload counters only when
//! EStats is already enabled. UDP tables describe local bindings, not flows.
use std::{
    collections::{HashMap, VecDeque},
    ffi::c_void,
    hash::{BuildHasher, Hash},
    mem::offset_of,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    ptr::null_mut,
    slice,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::ERROR_INSUFFICIENT_BUFFER,
    NetworkManagement::IpHelper::*,
    Networking::WinSock::{AF_INET, AF_INET6},
};

const RECENT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct Tracker {
    // Only keep per-meter randomized fingerprints and counters. The native
    // tables (including UDP ownership metadata) die with each read.
    measured: HashMap<u64, Traffic>,
    segments: [PacketWindow; 4],
}

// Even when EStats is disabled, an active flow must have transferred at
// least one segment/datagram. Keep separate bounds for TCP/UDP and v4/v6
// so e.g. a TCP download cannot make every idle UDP endpoint count.
#[derive(Default)]
struct PacketWindow {
    previous: Option<(Instant, u32)>,
    recent: VecDeque<(Instant, u32)>,
}

impl PacketWindow {
    fn limit(&mut self, now: Instant, total: Option<u32>, candidates: Option<u32>) -> Option<u32> {
        let Some(total) = total else {
            *self = Self::default();
            return candidates;
        };
        let last = self.previous.replace((now, total));
        self.recent
            .retain(|(time, _)| now.duration_since(*time) < RECENT);
        if let Some((then, previous)) = last
            && now.duration_since(then) <= RECENT
        {
            // IP Helper exports wrapping 32-bit segment counters.
            self.recent.push_back((now, total.wrapping_sub(previous)));
        }
        let packets = self
            .recent
            .iter()
            .fold(0u32, |sum, (_, n)| sum.saturating_add(*n));
        candidates.map(|n| n.min(packets))
    }
}

fn tcp_packets(family: u16) -> Option<u32> {
    let mut stats = MIB_TCPSTATS_LH::default();
    (unsafe { GetTcpStatisticsEx(&mut stats, family.into()) } == 0)
        .then(|| stats.dwInSegs.wrapping_add(stats.dwOutSegs))
}

fn udp_packets(family: u16) -> Option<u32> {
    let mut stats = MIB_UDPSTATS::default();
    (unsafe { GetUdpStatisticsEx(&mut stats, family.into()) } == 0)
        .then(|| stats.dwInDatagrams.wrapping_add(stats.dwOutDatagrams))
}

struct Traffic {
    bytes: (u64, u64),
    sampled: Instant,
    changed: Option<Instant>,
}

impl Tracker {
    pub(super) fn read(&mut self, addresses: &[IpAddr]) -> Option<u32> {
        if addresses.is_empty() {
            *self = Self::default();
            return None;
        }
        let now = Instant::now();
        // IP Helper allocates a complete protocol table even if every row
        // belongs to a VPN. Skip families with no physical local address.
        let mut counts = [None; 4];
        let mut packets = [None; 4];
        if addresses.iter().any(IpAddr::is_ipv4) {
            counts[0] = self.tcp4(now, addresses);
            counts[2] = udp4(addresses);
            packets[0] = tcp_packets(AF_INET);
            packets[2] = udp_packets(AF_INET);
        }
        if addresses.iter().any(IpAddr::is_ipv6) {
            counts[1] = self.tcp6(now, addresses);
            counts[3] = udp6(addresses);
            packets[1] = tcp_packets(AF_INET6);
            packets[3] = udp_packets(AF_INET6);
        }
        self.measured.retain(|_, v| v.sampled == now);
        super::super::trim_flow_cache(&mut self.measured);
        self.segments
            .iter_mut()
            .zip(packets)
            .zip(counts)
            .filter_map(|((window, total), count)| window.limit(now, total, count))
            .reduce(u32::saturating_add)
    }

    fn established(&mut self, now: Instant, key: impl Hash, bytes: Option<(u64, u64)>) -> bool {
        // Reading EStats never enables it. Without a per-connection counter
        // use the actual ESTABLISHED state, never infer traffic from a NIC.
        let Some(bytes) = bytes else { return true };
        let id = self.measured.hasher().hash_one(key);
        let changed = self.measured.get(&id).and_then(|last| {
            if now.saturating_duration_since(last.sampled) > RECENT
                || bytes.0 < last.bytes.0
                || bytes.1 < last.bytes.1
            {
                return None;
            }
            if bytes != last.bytes {
                Some(now)
            } else {
                last.changed
                    .filter(|t| now.saturating_duration_since(*t) < RECENT)
            }
        });
        self.measured.insert(
            id,
            Traffic {
                bytes,
                sampled: now,
                changed,
            },
        );
        changed.is_some()
    }

    fn tcp4(&mut self, now: Instant, addresses: &[IpAddr]) -> Option<u32> {
        let table = Table::read(|p, n| unsafe { GetTcpTable(p.cast(), n, 0) })?;
        let rows = unsafe { table.rows::<MIB_TCPROW_LH>(offset_of!(MIB_TCPTABLE, table))? };
        let mut count = 0;
        for row in rows {
            let local = v4(row.dwLocalAddr);
            if !addresses.contains(&local)
                || !connected(unsafe { row.Anonymous.State }, local, v4(row.dwRemoteAddr))
            {
                continue;
            }
            let key = (
                AF_INET,
                row.dwLocalAddr,
                row.dwLocalPort,
                row.dwRemoteAddr,
                row.dwRemotePort,
            );
            let bytes = payload(|rw, data| unsafe {
                GetPerTcpConnectionEStats(
                    row,
                    TcpConnectionEstatsData,
                    rw,
                    0,
                    RW,
                    null_mut(),
                    0,
                    0,
                    data,
                    0,
                    ROD,
                )
            });
            count += u32::from(self.established(now, key, bytes));
        }
        Some(count)
    }

    fn tcp6(&mut self, now: Instant, addresses: &[IpAddr]) -> Option<u32> {
        let table = Table::read(|p, n| unsafe { GetTcp6Table(p.cast(), n, 0) })?;
        let rows = unsafe { table.rows::<MIB_TCP6ROW>(offset_of!(MIB_TCP6TABLE, table))? };
        let mut count = 0;
        for row in rows {
            let local = unsafe { row.LocalAddr.u.Byte };
            let remote = unsafe { row.RemoteAddr.u.Byte };
            if !addresses.contains(&v6(local)) || !connected(row.State, v6(local), v6(remote)) {
                continue;
            }
            let key = (
                AF_INET6,
                local,
                row.dwLocalScopeId,
                row.dwLocalPort,
                remote,
                row.dwRemoteScopeId,
                row.dwRemotePort,
            );
            let bytes = payload(|rw, data| unsafe {
                GetPerTcp6ConnectionEStats(
                    row,
                    TcpConnectionEstatsData,
                    rw,
                    0,
                    RW,
                    null_mut(),
                    0,
                    0,
                    data,
                    0,
                    ROD,
                )
            });
            count += u32::from(self.established(now, key, bytes));
        }
        Some(count)
    }
}

const RW: u32 = size_of::<TCP_ESTATS_DATA_RW_v0>() as u32;
const ROD: u32 = size_of::<TCP_ESTATS_DATA_ROD_v0>() as u32;

fn payload(read: impl FnOnce(*mut u8, *mut u8) -> u32) -> Option<(u64, u64)> {
    let mut rw = TCP_ESTATS_DATA_RW_v0::default();
    let mut data = TCP_ESTATS_DATA_ROD_v0::default();
    if read((&raw mut rw).cast(), (&raw mut data).cast()) == 0 && rw.EnableCollection {
        Some((data.DataBytesIn, data.DataBytesOut))
    } else {
        None
    }
}

fn v4(address: u32) -> IpAddr {
    Ipv4Addr::from(address.to_ne_bytes()).into()
}

fn v6(address: [u8; 16]) -> IpAddr {
    Ipv6Addr::from(address).to_canonical()
}

fn unicast(address: IpAddr) -> bool {
    !address.is_unspecified()
        && !address.is_loopback()
        && !address.is_multicast()
        && address != Ipv4Addr::BROADCAST
}

fn connected(state: MIB_TCP_STATE, local: IpAddr, remote: IpAddr) -> bool {
    state == MIB_TCP_STATE_ESTAB && unicast(local) && unicast(remote) && local != remote
}

fn udp_candidate(address: IpAddr, port: u32, flags: i32) -> bool {
    // SpecificPortBind is bit 0. Only count automatically assigned ports
    // with a concrete source address. This excludes wildcard listeners and
    // fixed service ports, but cannot distinguish every idle UDP binding.
    port != 0 && flags & 1 == 0 && unicast(address)
}

fn udp4(addresses: &[IpAddr]) -> Option<u32> {
    let table = Table::read(|p, n| unsafe {
        GetExtendedUdpTable(p, n, 0, AF_INET.into(), UDP_TABLE_OWNER_MODULE, 0)
    })?;
    let rows = unsafe {
        table.rows::<MIB_UDPROW_OWNER_MODULE>(offset_of!(MIB_UDPTABLE_OWNER_MODULE, table))?
    };
    Some(
        rows.iter()
            .filter(|row| {
                let local = v4(row.dwLocalAddr);
                addresses.contains(&local)
                    && udp_candidate(local, row.dwLocalPort, unsafe { row.Anonymous.dwFlags })
            })
            .count() as u32,
    )
}

fn udp6(addresses: &[IpAddr]) -> Option<u32> {
    let table = Table::read(|p, n| unsafe {
        GetExtendedUdpTable(p, n, 0, AF_INET6.into(), UDP_TABLE_OWNER_MODULE, 0)
    })?;
    let rows = unsafe {
        table.rows::<MIB_UDP6ROW_OWNER_MODULE>(offset_of!(MIB_UDP6TABLE_OWNER_MODULE, table))?
    };
    Some(
        rows.iter()
            .filter(|row| {
                let local = v6(row.ucLocalAddr);
                addresses.contains(&local)
                    && udp_candidate(local, row.dwLocalPort, unsafe { row.Anonymous.dwFlags })
            })
            .count() as u32,
    )
}

// IP Helper tables are DWORD counts followed by variable-length arrays.
// The UDP owner-module rows include 64-bit fields and padding after the count.
struct Table {
    words: Vec<u64>,
    bytes: usize,
}

impl Table {
    fn read(mut query: impl FnMut(*mut c_void, *mut u32) -> u32) -> Option<Self> {
        let mut words = Vec::<u64>::new();
        let mut bytes = 0u32;
        // The size can grow between the query and the actual read.
        for _ in 0..4 {
            let p = if words.is_empty() {
                null_mut()
            } else {
                words.as_mut_ptr().cast()
            };
            match query(p, &mut bytes) {
                0 if bytes as usize <= words.len() * size_of::<u64>() => {
                    return Some(Self {
                        words,
                        bytes: bytes as usize,
                    });
                }
                ERROR_INSUFFICIENT_BUFFER if bytes != 0 => {
                    let len = (bytes as usize).div_ceil(size_of::<u64>());
                    words
                        .try_reserve_exact(len.saturating_sub(words.len()))
                        .ok()?;
                    words.resize(len, 0);
                }
                _ => return None,
            }
        }
        None
    }

    // SAFETY: R and offset must match the native table returned by query.
    unsafe fn rows<R>(&self, offset: usize) -> Option<&[R]> {
        if self.bytes < size_of::<u32>() {
            return None;
        }
        let count = unsafe { self.words.as_ptr().cast::<u32>().read() } as usize;
        if count > self.bytes.checked_sub(offset)? / size_of::<R>() {
            return None;
        }
        let start = unsafe { self.words.as_ptr().cast::<u8>().add(offset).cast::<R>() };
        debug_assert!(start.is_aligned());
        Some(unsafe { slice::from_raw_parts(start, count) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_transports_expire_even_when_sockets_stay_open() {
        let start = Instant::now();
        let mut window = PacketWindow::default();
        let mut count =
            |s, packets| window.limit(start + Duration::from_secs(s), packets, Some(40));
        assert_eq!(count(0, Some(u32::MAX)), Some(0));
        assert_eq!(count(1, Some(1)), Some(2));
        assert_eq!(count(2, Some(2)), Some(3));
        assert_eq!(count(4, Some(2)), Some(1));
        assert_eq!(count(5, Some(2)), Some(0));
        assert_eq!(count(6, Some(500)), Some(40));
        assert_eq!(count(12, Some(900)), Some(0));
        assert_eq!(count(13, None), Some(40));
        assert_eq!(count(14, Some(1000)), Some(0));
    }

    #[test]
    fn established_excludes_half_closed_local_and_listening_tcp() {
        let local = v4(u32::from_ne_bytes([192, 0, 2, 1]));
        let remote = v4(u32::from_ne_bytes([192, 0, 2, 2]));
        assert!(connected(MIB_TCP_STATE_ESTAB, local, remote));
        for state in [
            MIB_TCP_STATE_LISTEN,
            MIB_TCP_STATE_CLOSE_WAIT,
            MIB_TCP_STATE_TIME_WAIT,
            MIB_TCP_STATE_SYN_SENT,
        ] {
            assert!(!connected(state, local, remote));
        }
        assert!(!connected(MIB_TCP_STATE_ESTAB, local, local));
        let mapped = v6(Ipv4Addr::LOCALHOST.to_ipv6_mapped().octets());
        assert!(!connected(MIB_TCP_STATE_ESTAB, local, mapped));
    }

    #[test]
    fn counters_track_both_directions_independently_and_expire() {
        let mut tracker = Tracker::default();
        let t = Instant::now();
        let mut sample =
            |s, id: u32, bytes| tracker.established(t + Duration::from_secs(s), id, bytes);
        assert!(sample(0, 1, None));
        assert!(!sample(0, 2, Some((100, 50))));
        assert!(!sample(0, 3, Some((0, 0))));
        assert!(sample(1, 2, Some((101, 50))));
        assert!(!sample(1, 3, Some((0, 0))));
        assert!(sample(2, 3, Some((0, 5))));
        assert!(sample(3, 2, Some((101, 50))));
        assert!(!sample(4, 2, Some((101, 50))));
        assert!(!sample(4, 3, Some((1, 0))));
        assert!(!sample(12, 2, Some((500, 60))));
    }

    #[test]
    fn udp_requires_a_concrete_source_and_system_assigned_port() {
        let v4addr = v4(u32::from_ne_bytes([192, 0, 2, 10]));
        let v6addr = v6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1).octets());
        for addr in [v4addr, v6addr] {
            assert!(udp_candidate(addr, 123, 0));
            assert!(!udp_candidate(addr, 0, 0));
            assert!(!udp_candidate(addr, 123, 1));
        }
        for addr in [
            v4(0),
            v6([0; 16]),
            v4(u32::from_ne_bytes([127, 0, 0, 1])),
            v6(Ipv6Addr::LOCALHOST.octets()),
            v4(u32::from_ne_bytes([224, 0, 0, 1])),
        ] {
            assert!(!udp_candidate(addr, 123, 0));
        }
    }

    #[test]
    fn table_handles_growth_and_checks_the_returned_row_count() {
        let mut requests = 0;
        let table = Table::read(|p, n| unsafe {
            requests += 1;
            match requests {
                1 | 2 => {
                    *n = requests * 8;
                    ERROR_INSUFFICIENT_BUFFER
                }
                _ => {
                    p.cast::<u32>().write(1);
                    p.cast::<u64>().add(1).write(42);
                    0
                }
            }
        })
        .unwrap();
        assert_eq!(requests, 3);
        assert_eq!(unsafe { table.rows::<u64>(8) }, Some(&[42][..]));
        let truncated = Table { bytes: 15, ..table };
        assert!(unsafe { truncated.rows::<u64>(8) }.is_none());
    }
}
