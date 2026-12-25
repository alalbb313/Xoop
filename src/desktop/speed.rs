//! A click-through CPUI window independent of Explorer's taskbar material.
#[cfg(windows)]
mod activity;
mod digits;
mod light;
mod motion;
mod ping;
pub(crate) use ping::{DEFAULT_PING_HOST, normalize_ping_host};
mod sample;
mod scale;
pub(super) use scale::SessionPeaks;
mod shaping;
mod skin;

#[cfg(any(windows, target_os = "macos"))]
use super::capture;
use super::studio::win;
use crate::{layout::Rect, platform};
use cpui::{AppControl, Options, Ui};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
#[cfg(windows)]
use windows_sys::Win32::{Foundation::RECT, UI::WindowsAndMessaging::*};

const WINDOW: &str = "network-speed";
const PERIOD: Duration = Duration::from_secs(1);
// The fastest label refresh is one fresh sample. Each direction can
// independently hold its last measured value for up to two seconds.
const RATE_INTERVAL: Duration = Duration::from_millis(200);
const SLOW_INTERVAL: Duration = Duration::from_secs(2);

// HashMap::retain leaves the high-water allocation behind after a burst.
// Leave room for normal churn and avoid resizing on every one-second tick.
fn trim_flow_cache<T>(entries: &mut std::collections::HashMap<u64, T>) {
    if entries.capacity() > 512 && entries.capacity() > entries.len().saturating_mul(4) {
        entries.shrink_to(entries.len().saturating_mul(2).max(128));
    }
}

#[derive(Clone, Copy, Default)]
struct Reading {
    selected: Option<u64>,
    sampled_at: Option<Instant>,
    rates: Option<(u64, u64)>,
    activity: (u64, u64),
    scales: (scale::Scale, scale::Scale),
    bar_scale: scale::BarScale,
    connections: Option<u32>,
    ping_ms: Option<u32>,
    shaping: shaping::Status,
}

// DNS and ICMP run independently of the physical adapter sampler. Each edit
// gets a fresh identity, including when a user changes from A to B and back.
struct MeterState {
    host: Arc<str>,
    preferred: Option<u64>,
    single_link: bool,
    reading: Reading,
}

impl MeterState {
    fn new(host: &str) -> Self {
        Self {
            host: Arc::from(host),
            preferred: None,
            single_link: false,
            reading: Reading::default(),
        }
    }

    fn snapshot(&mut self, host: &str) -> Reading {
        if self.host.as_ref() != host {
            self.host = Arc::from(host);
            self.preferred = None;
            self.reading.ping_ms = None;
        }
        self.reading
    }

    fn publish_ping(&mut self, host: &Arc<str>, route: Option<u64>, ms: Option<u32>) {
        if Arc::ptr_eq(&self.host, host) {
            self.preferred = route;
            self.reading.ping_ms = ms;
        }
    }
}

impl Reading {
    // At rest, align repaints with sampling, even if a ping, connection or
    // unrelated window update caused an extra frame between two readings.
    fn idle_delay(&self, now: Instant) -> Duration {
        let Some(at) = self.sampled_at else {
            return RATE_INTERVAL;
        };
        let age = now.saturating_duration_since(at);
        if age >= RATE_INTERVAL * 2 {
            // A stalled sampler should never force continuous redraws.
            return RATE_INTERVAL;
        }
        // The worker can wake just after the UI timer. Give it a short
        // chance to publish the next reading without spinning.
        RATE_INTERVAL
            .saturating_sub(age)
            .max(Duration::from_millis(16))
    }
}

struct Meter {
    stop: Vec<mpsc::Sender<()>>,
    sampling: Option<thread::JoinHandle<()>>,
    latest: Arc<Mutex<MeterState>>,
    mounted: Option<Rect>,
    check_position: Instant,
}

impl Drop for Meter {
    fn drop(&mut self) {
        for stop in &self.stop {
            let _ = stop.send(());
        }
        // Release our system trace before reopening the window or exiting.
        // Leave any in-flight DNS or ping request to finish independently.
        if let Some(worker) = self.sampling.take() {
            let _ = worker.join();
        }
    }
}

fn worker(
    name: &'static str,
    interval: Duration,
    mut sample: impl FnMut(&mpsc::Receiver<()>) + Send + 'static,
) -> (mpsc::Sender<()>, Option<thread::JoinHandle<()>>) {
    let (lifetime, stop) = mpsc::channel();
    let worker = thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            while matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                let now = Instant::now();
                sample(&stop);
                if !matches!(
                    stop.recv_timeout(interval.saturating_sub(now.elapsed())),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        })
        .inspect_err(|error| eprintln!("{name} · {error}"))
        .ok();
    (lifetime, worker)
}

impl Meter {
    fn start(host: &str, peaks: SessionPeaks) -> Self {
        let latest = Arc::new(Mutex::new(MeterState::new(host)));
        let started = Instant::now();
        let data = latest.clone();
        let mut sampler = sample::Sampler::new(peaks);
        let mut next_count = started;
        // Only hold an ETW session while a physical link owns an address.
        let mut addresses = Vec::new();
        #[cfg(windows)]
        let mut activity = None;
        let mut connections = None;
        let (rates, sampling) = worker("Xoop network speed", RATE_INTERVAL, move |_| {
            let rates = sampler.read();
            let now = Instant::now();
            if now >= next_count || sampler.changed {
                #[cfg(unix)]
                {
                    sampler.addresses(&mut addresses);
                    connections = if addresses.is_empty() {
                        None
                    } else {
                        sampler.connections(&addresses)
                    };
                }
                #[cfg(windows)]
                {
                    let was_online = !addresses.is_empty();
                    sampler.addresses(&mut addresses);
                    if addresses.is_empty() {
                        activity = None;
                        connections = None;
                    } else {
                        if !was_online {
                            activity = activity::Activity::start();
                        }
                        connections = activity
                            .as_ref()
                            .and_then(|a| a.count(sampler.selected, &addresses))
                            .or_else(|| {
                                activity = None;
                                sampler.connections(&addresses)
                            });
                    }
                }
                next_count = if now >= next_count && now < next_count + PERIOD {
                    next_count + PERIOD
                } else {
                    now + PERIOD
                };
            }
            let mut state = data.lock().unwrap_or_else(|e| e.into_inner());
            sampler.preferred = state.preferred;
            state.set_link(sampler.selected, sampler.single_link());
            let reading = &mut state.reading;
            reading.sampled_at = Some(now);
            reading.rates = rates;
            reading.scales = sampler.scales();
            reading.bar_scale = sampler.bar_scale();
            reading.connections = connections;
            reading.activity = sampler.activity();
        });
        let data = latest.clone();
        let mut latency = ping::Ping::default();
        let (ping, _) = worker("Xoop ping", PERIOD, move |stop| {
            let host = data.lock().unwrap_or_else(|e| e.into_inner()).host.clone();
            let (route, ms) = latency.read(&host, || {
                matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty))
                    && Arc::ptr_eq(&host, &data.lock().unwrap_or_else(|e| e.into_inner()).host)
            });
            data.lock()
                .unwrap_or_else(|e| e.into_inner())
                .publish_ping(&host, route, ms);
        });
        #[cfg(windows)]
        let shaping = shaping::watch(latest.clone());
        Self {
            stop: vec![
                rates,
                ping,
                #[cfg(windows)]
                shaping,
            ],
            sampling,
            latest,
            mounted: None,
            check_position: started,
        }
    }

    fn check_mount(&mut self, handle: RawWindowHandle, window_scale: f32) {
        let now = Instant::now();
        if now < self.check_position {
            return;
        }
        self.check_position = now + PERIOD;
        let Some(area) = placement_area() else {
            // A display can disappear briefly during a mode switch. Keep the
            // last position until we can read the new primary display.
            return;
        };
        // RandR uses pixels. Use the actual CPUI scale once we have a window.
        // AppKit already reports points, and Windows needs the target DPI.
        let scale = if cfg!(target_os = "linux") {
            window_scale
        } else {
            platform::refresh::scale(area)
        };
        let bounds = corner(area, scale);
        if self.mounted == Some(bounds) || platform::overlay(handle, bounds).is_err() {
            return;
        }
        #[cfg(windows)]
        if self.mounted.is_none()
            && let RawWindowHandle::Win32(window) = handle
        {
            capture::exclude_overlay(window.hwnd.get() as _);
        }
        #[cfg(target_os = "macos")]
        if self.mounted.is_none()
            && let RawWindowHandle::AppKit(raw) = handle
        {
            // SAFETY: check_mount is called with the live CPUI view on the main thread.
            let view = unsafe { raw.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
            if let Some(window) = view.window() {
                capture::exclude_overlay((&*window as *const _) as usize);
            }
        }
        self.mounted = Some(bounds);
    }
}

fn corner(area: Rect, scale: f32) -> Rect {
    let w = (skin::WIDTH * scale).round().min(area.w);
    let h = (skin::HEIGHT * scale).round().min(area.h);
    Rect::new(area.x + area.w - w, area.y + area.h - h, w, h)
}

#[cfg(unix)]
fn placement_area() -> Option<Rect> {
    // Unlike normal windows, this overlay sits flush with the display edges,
    // including the space reserved for the Dock or desktop panels.
    platform::primary_display_bounds().ok()
}

#[cfg(windows)]
fn placement_area() -> Option<Rect> {
    // SPI_GETWORKAREA follows the primary monitor, including a taskbar
    // docked on the left or right and user changes to its height.
    let mut r = RECT::default();
    unsafe {
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut r).cast(), 0) == 0 {
            r.right = GetSystemMetrics(SM_CXSCREEN);
            r.bottom = GetSystemMetrics(SM_CYSCREEN);
        }
    }
    Some(Rect::new(
        r.left as f32,
        r.top as f32,
        (r.right - r.left) as f32,
        (r.bottom - r.top) as f32,
    ))
}

fn options(bounds: Rect, scale: f32) -> Options {
    Options::new("Xoop · Liquid Crystal")
        .size(bounds.w / scale, bounds.h / scale)
        .position(bounds.x / scale, bounds.y / scale)
        .min_size(1., 1.)
        .decorations(false)
        .resizable(false)
        .transparent(true)
        .click_through(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
}

pub(super) fn sync(app: &mut AppControl<'_>, enabled: bool) {
    let id = win(WINDOW);
    match (enabled, app.windows().contains(&id)) {
        (true, false) => {
            let area = placement_area().unwrap_or(Rect::new(0., 0., skin::WIDTH, skin::HEIGHT));
            let scale = platform::refresh::scale(area);
            app.open_window(id, options(corner(area, scale), scale));
        }
        (false, true) => app.close_window(id),
        _ => {}
    }
}

pub(super) fn ui(ui: &mut Ui<'_>, ping_host: &str, peaks: &SessionPeaks) -> bool {
    if ui.window() != win(WINDOW) {
        return false;
    }
    // Keep timed repaints local to this window. Waker::wake would redraw
    // every open CPUI view, including the capture editor and pinned images.
    let handle = ui.window_handle().ok().map(|h| h.as_raw());
    let scale = ui.scale_factor().max(0.1);
    let reading = ui.local_mut(
        WINDOW,
        || Meter::start(ping_host, peaks.clone()),
        |meter| {
            if let Some(handle) = handle {
                meter.check_mount(handle, scale);
            }
            meter
                .latest
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .snapshot(ping_host)
        },
    );
    let now = Instant::now();
    match skin::draw(ui, reading, now) {
        // CPUI schedules only this surface on the compositor frame clock.
        motion::Cadence::Animate => ui.request_repaint(),
        motion::Cadence::Idle => ui.request_repaint_after(reading.idle_delay(now)),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_survives_adapter_changes_but_never_leaks_across_host_edits() {
        let mut state = MeterState::new("qq.com");
        let first = state.host.clone();
        state.publish_ping(&first, None, Some(0));
        assert_eq!(state.snapshot("qq.com").ping_ms, Some(0));
        state.reading.selected = Some(8);
        state.reading.rates = Some((500, 300));
        state.publish_ping(&first, Some(9), Some(42));
        assert_eq!(state.snapshot("qq.com").ping_ms, Some(42));
        let changed = state.snapshot("example.org");
        assert_eq!(changed.ping_ms, None);
        assert_eq!(changed.rates, Some((500, 300)));
        assert_eq!(state.preferred, None);
        state.snapshot("qq.com");
        let current = state.host.clone();
        state.publish_ping(&current, Some(8), Some(21));
        state.publish_ping(&first, Some(9), Some(77));
        assert_eq!(state.preferred, Some(8));
        assert_eq!(state.reading.ping_ms, Some(21));
    }

    #[test]
    fn idle_repaints_follow_samples_without_drifting_or_spinning() {
        let start = Instant::now();
        let mut reading = Reading::default();
        assert_eq!(reading.idle_delay(start), RATE_INTERVAL);
        reading.sampled_at = Some(start);
        for ms in [0, 40, 100, 175] {
            let now = start + Duration::from_millis(ms);
            assert_eq!(now + reading.idle_delay(now), start + RATE_INTERVAL);
        }
        let retry = reading.idle_delay(start + RATE_INTERVAL);
        assert!(!retry.is_zero() && retry < RATE_INTERVAL / 2);
        assert_eq!(reading.idle_delay(start + PERIOD), RATE_INTERVAL);
    }

    #[test]
    fn flow_cache_releases_peak_capacity_but_keeps_live_entries() {
        let mut entries: std::collections::HashMap<u64, u64> =
            (0..4096).map(|id| (id, id)).collect();
        let peak = entries.capacity();
        trim_flow_cache(&mut entries);
        assert_eq!(entries.capacity(), peak);
        entries.retain(|id, _| *id < 40);
        trim_flow_cache(&mut entries);
        assert!(entries.capacity() < peak);
        assert_eq!(entries.len(), 40);
        assert_eq!(entries[&39], 39);
    }

    #[test]
    fn corner_meets_both_edges_at_different_scales_and_display_origins() {
        for area in [
            Rect::new(60., 0., 1860., 1080.),
            Rect::new(0., 0., 2560., 1380.),
            Rect::new(1920., 260., 2560., 1440.),
            Rect::new(-1440., -900., 1440., 900.),
        ] {
            for scale in [1., 1.25, 1.5, 2.] {
                let r = corner(area, scale);
                assert_eq!(r.x + r.w, area.x + area.w);
                assert_eq!(r.y + r.h, area.y + area.h);
                let opt = options(r, scale);
                assert!(opt.click_through && opt.always_on_top && opt.transparent);
                assert!(opt.skip_taskbar && !opt.focused && !opt.decorations && !opt.resizable);
            }
        }
    }
}
