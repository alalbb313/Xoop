//! Match adapter counters and address ownership by LUID, never by name.
use super::Counters;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    ptr::{addr_of, null_mut},
    slice,
};
use windows_sys::Win32::{
    NetworkManagement::{
        IpHelper::{
            FreeMibTable, GetBestInterfaceEx, GetIfEntry2, GetIfTable2, GetUnicastIpAddressTable,
            IF_TYPE_ATM_VIRTUAL, IF_TYPE_L2_VLAN, IF_TYPE_L3_IPVLAN, IF_TYPE_L3_IPXVLAN,
            IF_TYPE_MPLS_TUNNEL, IF_TYPE_PROP_VIRTUAL, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL,
            IF_TYPE_VIRTUALIPADDRESS, MIB_IF_ROW2, MIB_UNICASTIPADDRESS_ROW,
        },
        Ndis::{IfOperStatusUp, MediaConnectStateDisconnected, TUNNEL_TYPE_NONE},
    },
    Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC},
};

// MIB_IF_ROW2::InterfaceAndOperStatusFlags, in the order defined by netioapi.h.
const HARDWARE: u8 = 0x01;
const FILTER: u8 = 0x02;
const CONNECTOR: u8 = 0x04;
const DISCONNECTED: u8 = 0x10;
const ENDPOINT: u8 = 0x80;

fn active(row: &MIB_IF_ROW2) -> bool {
    let flags = row.InterfaceAndOperStatusFlags._bitfield;
    flags & (HARDWARE | CONNECTOR) == (HARDWARE | CONNECTOR)
        && flags & (FILTER | DISCONNECTED | ENDPOINT) == 0
        && row.OperStatus == IfOperStatusUp
        && row.MediaConnectState != MediaConnectStateDisconnected
        && row.TunnelType == TUNNEL_TYPE_NONE
        && !matches!(
            row.Type,
            IF_TYPE_SOFTWARE_LOOPBACK
                | IF_TYPE_TUNNEL
                | IF_TYPE_PROP_VIRTUAL
                | IF_TYPE_VIRTUALIPADDRESS
                | IF_TYPE_ATM_VIRTUAL
                | IF_TYPE_MPLS_TUNNEL
                | IF_TYPE_L2_VLAN
                | IF_TYPE_L3_IPVLAN
                | IF_TYPE_L3_IPXVLAN
        )
}

fn insert(row: &MIB_IF_ROW2, out: &mut Counters) {
    if active(row) {
        let id = unsafe { row.InterfaceLuid.Value };
        out.insert(id, (row.InOctets, row.OutOctets));
    }
}

struct Table<T>(*mut T);

impl<T> Drop for Table<T> {
    fn drop(&mut self) {
        unsafe { FreeMibTable(self.0.cast()) };
    }
}

pub(super) fn discover(out: &mut Counters) -> bool {
    let mut raw = null_mut();
    if unsafe { GetIfTable2(&mut raw) } != 0 || raw.is_null() {
        return false;
    }
    let table = Table(raw);
    // GetIfTable2 returns a variable length array. The binding's [T; 1]
    // only marks its start. All borrowed rows expire before FreeMibTable.
    let rows = unsafe {
        slice::from_raw_parts(
            addr_of!((*table.0).Table).cast::<MIB_IF_ROW2>(),
            (*table.0).NumEntries as usize,
        )
    };
    for row in rows {
        insert(row, out);
    }
    true
}

// Only query the known physical rows between discovery passes. Revalidate
// the flags each time so unplugging an adapter takes effect immediately.
pub(super) fn refresh(previous: &Counters, out: &mut Counters) {
    for &id in previous.keys() {
        let mut row = MIB_IF_ROW2::default();
        row.InterfaceLuid.Value = id;
        if unsafe { GetIfEntry2(&mut row) } == 0 && unsafe { row.InterfaceLuid.Value } == id {
            insert(&row, out);
        }
    }
}

// cFosSpeed's network entries expose the friendly name, not a Windows
// interface LUID. Only use the name to disambiguate its optional telemetry.
pub(in crate::desktop::speed) fn alias(id: u64) -> Option<String> {
    let mut row = MIB_IF_ROW2::default();
    row.InterfaceLuid.Value = id;
    if unsafe { GetIfEntry2(&mut row) } != 0 || !active(&row) {
        return None;
    }
    let end = row.Alias.iter().position(|&c| c == 0)?;
    String::from_utf16(&row.Alias[..end])
        .ok()
        .filter(|s| !s.is_empty())
}

// A hint for choosing an idle physical link. The actual echo always uses
// the system route, which may be a different adapter or a virtual link.
pub fn route(destination: &windows_sys::Win32::Networking::WinSock::SOCKADDR_INET) -> Option<u64> {
    let mut row = MIB_IF_ROW2::default();
    unsafe {
        (GetBestInterfaceEx(
            std::ptr::from_ref(destination).cast(),
            &mut row.InterfaceIndex,
        ) == 0
            && GetIfEntry2(&mut row) == 0
            && active(&row))
        .then(|| row.InterfaceLuid.Value)
    }
}

fn address(row: &MIB_UNICASTIPADDRESS_ROW) -> Option<IpAddr> {
    // The address family selects the active SOCKADDR_INET union member.
    unsafe {
        match row.Address.si_family {
            AF_INET => {
                Some(Ipv4Addr::from(row.Address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes()).into())
            }
            AF_INET6 => Some(Ipv6Addr::from(row.Address.Ipv6.sin6_addr.u.Byte).to_canonical()),
            _ => None,
        }
    }
}

fn collect_addresses(rows: &[MIB_UNICASTIPADDRESS_ROW], selected: u64, out: &mut Vec<IpAddr>) {
    let belongs = |row: &MIB_UNICASTIPADDRESS_ROW| unsafe { row.InterfaceLuid.Value == selected };
    for row in rows {
        if belongs(row)
            && let Some(ip) = address(row)
            && !ip.is_unspecified()
            && !ip.is_loopback()
        {
            out.push(ip);
        }
    }
    // ETW has no interface ID. Omit addresses shared with any other link.
    for row in rows {
        if !belongs(row)
            && let Some(ip) = address(row)
        {
            out.retain(|candidate| *candidate != ip);
        }
    }
    out.sort_unstable();
    out.dedup();
}

pub(super) fn addresses(selected: u64, out: &mut Vec<IpAddr>) {
    let mut raw = null_mut();
    if unsafe { GetUnicastIpAddressTable(AF_UNSPEC, &mut raw) } != 0 || raw.is_null() {
        return;
    }
    let table = Table(raw);
    let rows = unsafe {
        slice::from_raw_parts(
            addr_of!((*table.0).Table).cast::<MIB_UNICASTIPADDRESS_ROW>(),
            (*table.0).NumEntries as usize,
        )
    };
    collect_addresses(rows, selected, out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::{
        NetworkManagement::{
            IpHelper::{IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211, IF_TYPE_WWANPP},
            Ndis::IfOperStatusDown,
        },
        Networking::WinSock::{
            IN_ADDR, IN_ADDR_0, IN6_ADDR, IN6_ADDR_0, SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_INET,
        },
    };

    fn adapter(id: u64, kind: u32, flags: u8) -> MIB_IF_ROW2 {
        let mut row = MIB_IF_ROW2 {
            Type: kind,
            OperStatus: IfOperStatusUp,
            InOctets: 100,
            OutOctets: 25,
            ..Default::default()
        };
        row.InterfaceLuid.Value = id;
        row.InterfaceAndOperStatusFlags._bitfield = flags;
        row
    }

    #[test]
    fn ethernet_and_wifi_types_never_substitute_for_hardware() {
        let physical = HARDWARE | CONNECTOR;
        let mut counts = Counters::new();
        for kind in [IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211, IF_TYPE_WWANPP] {
            for flags in [
                0,
                HARDWARE,
                CONNECTOR,
                physical | FILTER,
                physical | ENDPOINT,
                physical | DISCONNECTED,
            ] {
                insert(&adapter(99, kind, flags), &mut counts);
            }
        }
        for kind in [
            IF_TYPE_SOFTWARE_LOOPBACK,
            IF_TYPE_TUNNEL,
            IF_TYPE_PROP_VIRTUAL,
            IF_TYPE_L2_VLAN,
        ] {
            insert(&adapter(99, kind, physical), &mut counts);
        }
        let mut offline = adapter(99, IF_TYPE_IEEE80211, physical);
        offline.OperStatus = IfOperStatusDown;
        insert(&offline, &mut counts);
        assert!(counts.is_empty());

        for (id, kind) in [
            (1, IF_TYPE_ETHERNET_CSMACD),
            (2, IF_TYPE_IEEE80211),
            (1, IF_TYPE_ETHERNET_CSMACD),
        ] {
            insert(&adapter(id, kind, physical), &mut counts);
        }
        assert_eq!(counts, Counters::from([(1, (100, 25)), (2, (100, 25))]));
    }

    fn ip_row(id: u64, ip: IpAddr) -> MIB_UNICASTIPADDRESS_ROW {
        let mut row = MIB_UNICASTIPADDRESS_ROW::default();
        row.InterfaceLuid.Value = id;
        row.Address = match ip {
            IpAddr::V4(addr) => SOCKADDR_INET {
                Ipv4: SOCKADDR_IN {
                    sin_family: AF_INET,
                    sin_addr: IN_ADDR {
                        S_un: IN_ADDR_0 {
                            S_addr: u32::from_ne_bytes(addr.octets()),
                        },
                    },
                    ..Default::default()
                },
            },
            IpAddr::V6(addr) => SOCKADDR_INET {
                Ipv6: SOCKADDR_IN6 {
                    sin6_family: AF_INET6,
                    sin6_addr: IN6_ADDR {
                        u: IN6_ADDR_0 {
                            Byte: addr.octets(),
                        },
                    },
                    ..Default::default()
                },
            },
        };
        row
    }

    #[test]
    fn duplicate_virtual_and_ambiguous_ip_addresses_are_filtered() {
        let v4 = "192.0.2.1".parse().unwrap();
        let v6 = "2001:db8::1".parse().unwrap();
        let vpn = "10.0.0.1".parse().unwrap();
        let shared = "192.0.2.5".parse().unwrap();
        let rows = [
            ip_row(1, v4),
            ip_row(1, v4),
            ip_row(1, v6),
            ip_row(2, vpn),
            ip_row(1, shared),
            ip_row(2, shared),
        ];
        let mut found = Vec::new();
        collect_addresses(&rows, 1, &mut found);
        assert_eq!(found, vec![v4, v6]);
        found.clear();
        collect_addresses(&rows, 2, &mut found);
        assert_eq!(found, vec![vpn]);
    }
}
