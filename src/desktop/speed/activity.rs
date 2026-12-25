//! Recent, non-loopback TCP and UDP flows. This optional real-time ETW
//! consumer runs only while the meter is open. No files or network probes.
use std::{
    collections::HashMap,
    hash::BuildHasher,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    ptr::null,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};
use windows_sys::{
    Win32::System::{
        Diagnostics::Etw::*,
        Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
    },
    core::{GUID, PCWSTR, w},
};

const NAME: PCWSTR = w!("Xoop Network Activity");
const NETWORK: GUID = GUID::from_u128(0x7dd42a49_5329_4832_8dfd_43d979153a88);
const DATA_IDS: [u16; 8] = [10, 11, 26, 27, 42, 43, 58, 59];
// Stop on overload instead of spending unbounded CPU or memory on a meter.
const MAX_EVENTS_PER_SAMPLE: usize = 100_000;
const MAX_FLOWS: usize = 16_384;

#[derive(Default)]
struct Recent {
    // Physical local addresses are refreshed by the sampler. For remote
    // peers only session-local flow hashes and QPC ticks survive a callback.
    link: Option<u64>,
    local: Vec<IpAddr>,
    seen: HashMap<u64, i64>,
    events: usize,
}

fn endpoint(address: &[u8], port: &[u8]) -> Option<(IpAddr, u16)> {
    let ip = match address.len() {
        4 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(address).ok()?)),
        16 => {
            let v6 = Ipv6Addr::from(<[u8; 16]>::try_from(address).ok()?);
            v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4)
        }
        _ => return None,
    };
    (!ip.is_loopback()).then_some((ip, u16::from_be_bytes(port.try_into().ok()?)))
}

impl Recent {
    fn set_local(&mut self, link: Option<u64>, local: &[IpAddr]) {
        // DHCP can assign the same address to a different physical port.
        if self.link != link || self.local.as_slice() != local {
            self.link = link;
            self.local.clear();
            self.local.extend_from_slice(local);
            self.seen.clear();
        }
    }

    // Microsoft-Windows-Kernel-Network manifest v0, common send/receive
    // prefix: PID, size, daddr, saddr, dport, sport. Ignore the trailing
    // sequence/timing/connection fields, whose layout varies by event.
    fn token(&self, id: u16, bytes: &[u8]) -> Option<u64> {
        let width = match id {
            10 | 11 | 42 | 43 => 4,
            26 | 27 | 58 | 59 => 16,
            _ => return None,
        };
        if bytes.get(4..8)? == [0; 4] {
            return None;
        }
        let ports = 8 + 2 * width;
        let dst = endpoint(bytes.get(8..8 + width)?, bytes.get(ports..ports + 2)?)?;
        let src = endpoint(
            bytes.get(8 + width..ports)?,
            bytes.get(ports + 2..ports + 4)?,
        )?;
        if !self.local.contains(&src.0) && !self.local.contains(&dst.0) {
            return None;
        }
        // Keep address and port paired. This handles both an unchanged
        // local/remote order and a reversal on reception without guessing.
        Some(
            self.seen
                .hasher()
                .hash_one((id < 42, src.min(dst), src.max(dst))),
        )
    }

    fn record(&mut self, id: u16, bytes: &[u8], tick: i64) {
        if self.overloaded() {
            return;
        }
        self.events += 1;
        if let Some(key) = self.token(id, bytes) {
            let last = self.seen.entry(key).or_insert(tick);
            *last = (*last).max(tick);
        }
    }

    fn overloaded(&self) -> bool {
        self.events > MAX_EVENTS_PER_SAMPLE || self.seen.len() > MAX_FLOWS
    }

    fn count(&mut self, cutoff: i64) -> Option<u32> {
        if self.overloaded() {
            return None;
        }
        self.events = 0;
        self.seen.retain(|_, tick| *tick > cutoff);
        super::trim_flow_cache(&mut self.seen);
        Some(self.seen.len() as u32)
    }
}

unsafe extern "system" fn receive(raw: *mut EVENT_RECORD) {
    // ETW owns the record and its data only for this callback. Activity
    // keeps the context alive until ProcessTrace has returned.
    let event = unsafe { &*raw };
    let header = &event.EventHeader;
    let guid = header.ProviderId;
    if guid.data1 != NETWORK.data1
        || guid.data2 != NETWORK.data2
        || guid.data3 != NETWORK.data3
        || guid.data4 != NETWORK.data4
        || header.EventDescriptor.Version != 0
        || event.UserData.is_null()
        || event.UserContext.is_null()
    {
        return;
    }
    let recent = unsafe { &*event.UserContext.cast::<Mutex<Recent>>() };
    let bytes = unsafe {
        std::slice::from_raw_parts(event.UserData.cast::<u8>(), event.UserDataLength as usize)
    };
    if let Ok(mut recent) = recent.lock() {
        recent.record(header.EventDescriptor.Id, bytes, header.TimeStamp);
    }
}

#[repr(C)]
struct Properties {
    trace: EVENT_TRACE_PROPERTIES,
    name: [u16; 64],
}

impl Properties {
    fn new() -> Self {
        let mut trace = EVENT_TRACE_PROPERTIES::default();
        trace.Wnode.BufferSize = size_of::<Self>() as u32;
        trace.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        trace.LoggerNameOffset = std::mem::offset_of!(Self, name) as u32;
        Self {
            trace,
            name: [0; 64],
        }
    }
}

struct Session(CONTROLTRACE_HANDLE);

impl Session {
    fn start() -> Option<Self> {
        let mut props = Properties::new();
        props.trace.Wnode.ClientContext = 1; // QPC
        props.trace.LogFileMode =
            EVENT_TRACE_REAL_TIME_MODE | EVENT_TRACE_NO_PER_PROCESSOR_BUFFERING;
        props.trace.BufferSize = 64;
        props.trace.MinimumBuffers = 2;
        props.trace.MaximumBuffers = 8;
        props.trace.FlushTimer = 1;
        let mut handle = CONTROLTRACE_HANDLE::default();
        if unsafe { StartTraceW(&mut handle, NAME, (&raw mut props).cast()) } != 0 {
            // No permission, no slots or name in use. Never adopt or stop
            // an existing session, including another instance of Xoop.
            return None;
        }
        let session = Self(handle);
        // EVENT_FILTER_EVENT_ID with space for its variable length tail.
        #[repr(C)]
        struct IdFilter {
            include: bool,
            reserved: u8,
            count: u16,
            ids: [u16; DATA_IDS.len()],
        }
        let ids = IdFilter {
            include: true,
            reserved: 0,
            count: DATA_IDS.len() as u16,
            ids: DATA_IDS,
        };
        let mut filter = EVENT_FILTER_DESCRIPTOR {
            Ptr: (&raw const ids) as u64,
            Size: size_of::<IdFilter>() as u32,
            Type: EVENT_FILTER_TYPE_EVENT_ID,
        };
        let enable = ENABLE_TRACE_PARAMETERS {
            Version: ENABLE_TRACE_PARAMETERS_VERSION_2,
            EnableFilterDesc: &mut filter,
            FilterDescCount: 1,
            ..Default::default()
        };
        let status = unsafe {
            EnableTraceEx2(
                handle,
                &NETWORK,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER,
                TRACE_LEVEL_INFORMATION as u8,
                0x10 | 0x20,
                0,
                100,
                &enable,
            )
        };
        (status == 0).then_some(session)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut props = Properties::new();
        unsafe {
            ControlTraceW(
                self.0,
                null(),
                (&raw mut props).cast(),
                EVENT_TRACE_CONTROL_STOP,
            )
        };
    }
}

pub(super) struct Activity {
    recent: Arc<Mutex<Recent>>,
    window: i64,
    controller: CONTROLTRACE_HANDLE,
    consumer: PROCESSTRACE_HANDLE,
    worker: Option<JoinHandle<()>>,
}

impl Activity {
    pub(super) fn start() -> Option<Self> {
        let mut frequency = 0;
        if unsafe { QueryPerformanceFrequency(&mut frequency) } == 0 || frequency <= 0 {
            return None;
        }
        let window = frequency.checked_mul(3)?;
        let session = Session::start()?;
        let controller = session.0;
        let recent = Arc::new(Mutex::new(Recent::default()));
        let mut log = EVENT_TRACE_LOGFILEW {
            LoggerName: NAME.cast_mut(),
            Context: Arc::as_ptr(&recent).cast_mut().cast(),
            ..Default::default()
        };
        log.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME
            | PROCESS_TRACE_MODE_EVENT_RECORD
            | PROCESS_TRACE_MODE_RAW_TIMESTAMP;
        log.Anonymous2.EventRecordCallback = Some(receive);
        let consumer = unsafe { OpenTraceW(&mut log) };
        if consumer.Value == usize::MAX as u64 {
            return None;
        }
        let worker = thread::Builder::new()
            .name("Xoop network activity".into())
            .spawn(move || {
                unsafe { ProcessTrace(&consumer, 1, null(), null()) };
                drop(session);
            });
        let Ok(worker) = worker else {
            unsafe { CloseTrace(consumer) };
            return None;
        };
        Some(Self {
            recent,
            window,
            controller,
            consumer,
            worker: Some(worker),
        })
    }

    /// Called once per second on the sampler. None means retire this
    /// consumer and use the local transport tables for this meter instead.
    pub(super) fn count(&self, link: Option<u64>, local: &[IpAddr]) -> Option<u32> {
        let mut props = Properties::new();
        let mut now = 0;
        if self.worker.as_ref()?.is_finished()
            || unsafe {
                ControlTraceW(
                    self.controller,
                    null(),
                    (&raw mut props).cast(),
                    EVENT_TRACE_CONTROL_QUERY,
                )
            } != 0
            || props.trace.EventsLost != 0
            || props.trace.RealTimeBuffersLost != 0
            || unsafe { QueryPerformanceCounter(&mut now) } == 0
        {
            return None;
        }
        // Buffers may arrive late. Age by the event timestamp, not delivery.
        let mut recent = self.recent.lock().ok()?;
        recent.set_local(link, local);
        recent.count(now.saturating_sub(self.window))
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        // CloseTrace also wakes an idle real-time ProcessTrace. It may still
        // drain queued events, so join before releasing the callback context.
        unsafe { CloseTrace(self.consumer) };
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(a: IpAddr, b: IpAddr, x: u16, y: u16) -> Vec<u8> {
        let mut bytes = vec![0; 8];
        bytes[4] = 50;
        for ip in [a, b] {
            match ip {
                IpAddr::V4(v4) => bytes.extend(v4.octets()),
                IpAddr::V6(v6) => bytes.extend(v6.octets()),
            }
        }
        bytes.extend(x.to_be_bytes());
        bytes.extend(y.to_be_bytes());
        bytes
    }

    fn with_links() -> Recent {
        let mut recent = Recent::default();
        recent.set_local(
            Some(1),
            &["192.0.2.1".parse().unwrap(), "2001:db8::1".parse().unwrap()],
        );
        recent
    }

    #[test]
    fn virtual_only_traffic_is_excluded_and_previous_links_expire() {
        let mut recent = with_links();
        let physical = data([192, 0, 2, 1].into(), [203, 0, 113, 7].into(), 1, 2);
        let virtual_only = data([10, 0, 0, 2].into(), [203, 0, 113, 7].into(), 1, 2);
        recent.record(10, &physical, 1);
        recent.record(42, &virtual_only, 1);
        assert_eq!(recent.count(0), Some(1));
        let reused = recent.local.clone();
        recent.set_local(Some(2), &reused);
        assert_eq!(recent.count(0), Some(0));
        recent.set_local(None, &[]);
        recent.record(11, &physical, 2);
        assert_eq!(recent.count(0), Some(0));
    }

    #[test]
    fn send_and_receive_share_a_flow_with_or_without_endpoint_reversal() {
        let mut recent = with_links();
        for (send, a, b) in [
            (10, "192.0.2.1", "192.0.2.2"),
            (26, "2001:db8::1", "2001:db8::2"),
            (42, "192.0.2.1", "192.0.2.2"),
            (58, "2001:db8::1", "2001:db8::2"),
        ] {
            let (a, b) = (a.parse().unwrap(), b.parse().unwrap());
            recent.record(send, &data(a, b, 1000, 2000), 1);
            recent.record(send + 1, &data(a, b, 1000, 2000), 2);
            recent.record(send + 1, &data(b, a, 2000, 1000), 3);
            // Same addresses, different pairing of ports means another flow.
            recent.record(send, &data(a, b, 2000, 1000), 1);
        }
        assert_eq!(recent.count(0), Some(8));
        assert_eq!(recent.count(2), Some(4));
        assert_eq!(recent.count(3), Some(0));
    }

    #[test]
    fn reject_other_events_loopback_empty_or_truncated_data() {
        let recent = with_links();
        for (id, a, b, local) in [
            (10, "192.0.2.1", "192.0.2.2", "127.1.2.3"),
            (59, "2001:db8::1", "2001:db8::2", "::1"),
            (26, "2001:db8::1", "2001:db8::2", "::ffff:127.0.0.1"),
        ] {
            let (a, b, local) = (
                a.parse().unwrap(),
                b.parse().unwrap(),
                local.parse().unwrap(),
            );
            let mut good = data(a, b, 1, 2);
            assert!(recent.token(id, &good).is_some());
            for end in 0..good.len() {
                assert!(recent.token(id, &good[..end]).is_none());
            }
            for other in [12, 13, 14, 15, 18, 28, 29, 30, 31, 34, 49] {
                assert!(recent.token(other, &good).is_none());
            }
            assert!(recent.token(id, &data(a, local, 1, 2)).is_none());
            assert!(recent.token(id, &data(local, a, 1, 2)).is_none());
            good[4] = 0;
            assert!(recent.token(id, &good).is_none());
        }
    }

    #[test]
    fn sparse_traffic_ages_by_latest_event_even_with_reordered_batches() {
        let mut recent = with_links();
        let bytes = data([192, 0, 2, 1].into(), [192, 0, 2, 2].into(), 1, 2);
        for n in 1..100 {
            let now = n * 2;
            recent.record(42, &bytes, now);
            recent.record(43, &bytes, now - 4);
            assert_eq!(recent.count(now - 3), Some(1));
            assert_eq!(recent.count(now - 2), Some(1));
        }
        assert_eq!(recent.count(198), Some(0));
        recent.events = MAX_EVENTS_PER_SAMPLE;
        recent.record(42, &bytes, 200);
        assert_eq!(recent.count(197), None);
    }
}
