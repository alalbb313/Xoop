//! Read local adapter counters and transport tables. No sockets or traffic probes.
#[cfg_attr(unix, path = "sample/unix_connections.rs")]
mod connections;
#[cfg_attr(unix, path = "sample/unix_physical.rs")]
pub(super) mod physical;

use super::scale::{BarScale, Scale, SessionPeaks};
use std::{
    collections::HashMap,
    net::IpAddr,
    time::{Duration, Instant},
};

type Counters = HashMap<u64, (u64, u64)>;

// Keep about one second of counters, including the current sample.
const PREVIOUS: usize = (super::PERIOD.as_nanos() / super::RATE_INTERVAL.as_nanos()) as usize - 1;

#[derive(Clone, Copy, Default)]
struct Interval {
    nanos: u128,
    down: u128,
    up: u128,
}

impl Interval {
    fn rates(self) -> (u64, u64) {
        if self.nanos == 0 {
            return (0, 0);
        }
        // Even a full window of u64 deltas fits after scaling.
        let rate = |bytes: u128| (bytes * 1_000_000_000 / self.nanos).min(u64::MAX as u128) as u64;
        (rate(self.down), rate(self.up))
    }
}

// Online adapters calibrate independently, even while another is on screen.
#[derive(Default)]
struct Link {
    recent: [Interval; PREVIOUS],
    rates: (u64, u64),
    scales: (Scale, Scale),
    bar_scale: BarScale,
}

impl Link {
    fn observe(&mut self, delta: Interval) {
        let mut total = delta;
        if delta.nanos >= 1_000_000_000 {
            // A long gap stands alone. Don't replay it as a gust on resume.
            self.recent = Default::default();
        } else {
            for prior in &self.recent {
                if total.nanos >= super::PERIOD.as_nanos() || prior.nanos == 0 {
                    break;
                }
                total.nanos += prior.nanos;
                total.down += prior.down;
                total.up += prior.up;
            }
            self.recent.rotate_right(1);
            self.recent[0] = delta;
        }
        self.rates = total.rates();
        let elapsed = delta.nanos as f64 / 1e9;
        self.scales.0.observe(self.rates.0, elapsed);
        self.scales.1.observe(self.rates.1, elapsed);
    }

    fn traffic(&self) -> u128 {
        u128::from(self.rates.0) + u128::from(self.rates.1)
    }
}

#[derive(Default)]
pub(super) struct Sampler {
    peaks: SessionPeaks,
    connections: connections::Tracker,
    previous: Option<(Instant, Counters)>,
    spare: Counters,
    discover_at: Option<Instant>,
    links: HashMap<u64, Link>,
    pub(super) selected: Option<u64>,
    pub(super) changed: bool,
    pub(super) preferred: Option<u64>,
}

impl Sampler {
    pub(super) fn new(peaks: SessionPeaks) -> Self {
        Self {
            peaks,
            ..Self::default()
        }
    }

    /// Called once per second on the meter's sampling thread.
    pub(super) fn connections(&mut self, local: &[IpAddr]) -> Option<u32> {
        self.connections.read(local)
    }

    pub(super) fn addresses(&mut self, out: &mut Vec<IpAddr>) {
        out.clear();
        if let Some(id) = self.selected {
            physical::addresses(id, out);
        }
        if out.is_empty() {
            self.connections = Default::default();
        }
    }

    /// Download and upload in bytes per second, in that order.
    pub(super) fn read(&mut self) -> Option<(u64, u64)> {
        // Reuse two small maps. The full system table includes every
        // virtual adapter and is only needed to discover newly active links.
        let now = Instant::now();
        let mut current = std::mem::take(&mut self.spare);
        current.clear();
        if let Some((_, previous)) = &self.previous
            && self.discover_at.is_some_and(|at| now < at)
        {
            physical::refresh(previous, &mut current);
            if current.len() != previous.len() {
                self.discover_at = None;
            }
        } else {
            if !physical::discover(&mut current) {
                self.spare = current;
                return self.update(now, None);
            }
            self.discover_at = Some(now + Duration::from_secs(2));
        }
        self.update(Instant::now(), Some(current))
    }

    /// Drive the lights with the last interval only. A brief burst should
    /// not keep supplying energy for the entire rolling display window.
    pub(super) fn activity(&self) -> (u64, u64) {
        self.current().map_or((0, 0), |link| link.recent[0].rates())
    }

    pub(super) fn scales(&self) -> (Scale, Scale) {
        self.current().map(|link| link.scales).unwrap_or_default()
    }

    pub(super) fn bar_scale(&self) -> BarScale {
        self.current()
            .map(|link| link.bar_scale)
            .unwrap_or_default()
    }

    pub(super) fn single_link(&self) -> bool {
        self.links.len() == 1
    }

    fn current(&self) -> Option<&Link> {
        self.links.get(&self.selected?)
    }

    fn choose(&self) -> Option<u64> {
        // Rank by one second of actual traffic, not advertised link speed.
        // Ties must not depend on HashMap iteration order.
        let (&best, busy) = self.links.iter().max_by_key(|&(&id, link)| {
            (
                link.traffic(),
                Some(id) == self.selected,
                std::cmp::Reverse(id),
            )
        })?;
        let traffic = busy.traffic();
        // When idle, use the physical route to the existing latency target.
        // This keeps probes and small background packets from flipping links.
        if traffic <= 512
            && let Some(id) = self.preferred
            && self.links.contains_key(&id)
        {
            return Some(id);
        }
        if let Some(active) = self.current() {
            let previous = active.traffic();
            // Twenty percent hysteresis between two busy links.
            if traffic * 5 <= previous * 6 {
                return self.selected;
            }
        }
        Some(best)
    }

    fn update(&mut self, now: Instant, current: Option<Counters>) -> Option<(u64, u64)> {
        let last = std::mem::replace(&mut self.previous, current.map(|counts| (now, counts)));
        let elapsed = last.map(|(then, counts)| {
            self.spare = counts;
            now.saturating_duration_since(then).as_nanos()
        });
        if let Some((_, counters)) = &self.previous {
            self.links.retain(|id, _| counters.contains_key(id));
            for (&id, &(rx, tx)) in counters {
                let link = self.links.entry(id).or_default();
                if let Some(nanos) = elapsed
                    && nanos != 0
                    && let Some(&(last_rx, last_tx)) = self.spare.get(&id)
                {
                    link.observe(Interval {
                        nanos,
                        down: u128::from(rx.saturating_sub(last_rx)),
                        up: u128::from(tx.saturating_sub(last_tx)),
                    });
                } else {
                    // New hardware or no usable interval. Never treat lifetime
                    // byte counts as traffic in the current sampling period.
                    *link = Link::default();
                }
                // Use the same rolling rates as the displayed numbers. The
                // first sample after reconnect only restores the old scale.
                link.bar_scale = self.peaks.observe(id, link.rates);
            }
        } else {
            self.links.clear();
        }
        let next = self.choose();
        self.changed = self.selected != next;
        if self.changed {
            self.connections = Default::default();
            self.selected = next;
        }
        if elapsed? == 0 {
            return None;
        }
        Some(self.current()?.rates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnecting_or_reopening_restores_only_the_scale_not_old_traffic() {
        let session = SessionPeaks::default();
        let mut s = Sampler::new(session.clone());
        let start = Instant::now();
        let sample = |s: &mut Sampler, sec, bytes| {
            s.update(
                start + Duration::from_secs(sec),
                Some(Counters::from([(1, (bytes, 0))])),
            )
        };
        assert_eq!(sample(&mut s, 0, 0), None);
        assert_eq!(sample(&mut s, 1, 100_000_000), Some((100_000_000, 0)));
        s.update(start + Duration::from_secs(2), None);
        assert_eq!(sample(&mut s, 3, 5_000_000_000), None);
        assert_eq!(s.activity(), (0, 0));
        assert_eq!(s.bar_scale().fraction(20_000_000), 0.2);
        s.update(start + Duration::from_secs(4), Some(Counters::new()));
        assert_eq!(s.selected, None);
        assert_eq!(sample(&mut s, 5, 0), Some((0, 0)));
        assert_eq!(s.bar_scale().fraction(20_000_000), 0.2);
        drop(s);
        let mut reopened = Sampler::new(session);
        assert_eq!(sample(&mut reopened, 6, 0), None);
        assert_eq!(sample(&mut reopened, 7, 20_000_000), Some((20_000_000, 0)));
        assert_eq!(reopened.bar_scale().fraction(20_000_000), 0.2);
        let mut restarted = Sampler::default();
        sample(&mut restarted, 8, 0);
        sample(&mut restarted, 9, 20_000_000);
        assert_eq!(restarted.bar_scale().fraction(20_000_000), 1.);
    }

    #[test]
    fn swapping_between_two_online_adapters_restores_their_own_water_levels() {
        let mut s = Sampler::default();
        let t = Instant::now();
        let tick = |s: &mut Sampler, sec, a, b| {
            s.update(
                t + Duration::from_secs(sec),
                Some(Counters::from([(1, a), (2, b)])),
            )
        };
        assert_eq!(tick(&mut s, 0, (0, 0), (0, 0)), None);
        assert_eq!(
            tick(&mut s, 1, (800_000, 40_000), (0, 0)),
            Some((800_000, 40_000))
        );
        assert_eq!(s.selected, Some(1));
        // The second adapter becomes busy sending while both links remain up.
        assert_eq!(
            tick(&mut s, 2, (800_000, 40_000), (10_000, 60_000)),
            Some((10_000, 60_000))
        );
        assert!(s.changed);
        assert_eq!(s.selected, Some(2));
        assert_eq!(s.bar_scale().fraction(30_000), 0.5);
        assert_eq!(s.scales().0.fraction(10_000), 1.);
        assert_eq!(s.scales().1.fraction(60_000), 1.);
        assert_eq!(
            tick(&mut s, 3, (1_000_000, 60_000), (10_000, 60_000)),
            Some((200_000, 20_000))
        );
        assert_eq!(s.selected, Some(1));
        assert_eq!(s.bar_scale().fraction(200_000), 0.25);
        assert_eq!(s.scales().0.fraction(200_000), 0.25);
        assert_eq!(s.scales().1.fraction(20_000), 0.5);
    }

    #[test]
    fn idle_route_and_near_ties_do_not_override_a_busy_link_or_mix_lights() {
        let mut s = Sampler {
            preferred: Some(2),
            ..Default::default()
        };
        let t = Instant::now();
        let tick = |s: &mut Sampler, ms, a, b| {
            s.update(
                t + Duration::from_millis(ms),
                Some(Counters::from([(1, (a, 0)), (2, (0, b))])),
            )
        };
        tick(&mut s, 0, 0, 0);
        assert_eq!(s.selected, Some(2));
        assert_eq!(tick(&mut s, 250, 1100, 1000), Some((0, 4000)));
        assert!(!s.changed);
        assert_eq!(s.activity(), (0, 4000));
        assert_eq!(tick(&mut s, 500, 3000, 1200), Some((6000, 0)));
        assert_eq!(s.selected, Some(1));
        assert_eq!(s.activity(), (7600, 0));
        s.update(
            t + Duration::from_millis(750),
            Some(Counters::from([(2, (0, 1400))])),
        );
        assert_eq!(s.selected, Some(2));
        assert_eq!(s.activity(), (0, 800));
        assert_eq!(s.links.len(), 1);
    }

    #[test]
    fn removing_the_last_physical_link_clears_the_window_and_restarts_at_zero() {
        let mut s = Sampler::default();
        let mut t = Instant::now();
        let mut sample = |s: &mut Sampler, data| {
            t += Duration::from_millis(250);
            s.update(t, Some(data))
        };
        assert_eq!(sample(&mut s, Counters::from([(1, (0, 0))])), None);
        assert_eq!(
            sample(&mut s, Counters::from([(1, (500, 300))])),
            Some((2000, 1200))
        );
        assert_eq!(sample(&mut s, Counters::new()), None);
        assert!(s.changed);
        assert_eq!(s.activity(), (0, 0));
        assert_eq!(
            sample(&mut s, Counters::from([(2, (9_000_000, 50))])),
            Some((0, 0))
        );
        assert_eq!(s.activity(), (0, 0));
    }

    #[test]
    fn track_deltas_by_interface_across_switches_and_resets() {
        let mut sampler = Sampler::default();
        let start = Instant::now();
        let mut read = |ms, data| {
            sampler.update(
                start + Duration::from_millis(ms),
                Some(Counters::from(data)),
            )
        };
        assert_eq!(read(0, [(1, (300, 400)), (2, (500, 300))]), None);
        assert_eq!(
            read(500, [(2, (540, 310)), (1, (320, 420))]),
            Some((80, 20))
        );
        assert_eq!(
            read(2500, [(2, (5, 330)), (3, (20_000, 30_000))]),
            Some((0, 10))
        );
        assert_eq!(
            read(3500, [(2, (15, 350)), (3, (20_100, 30_300))]),
            Some((100, 300))
        );
    }

    #[test]
    fn one_second_of_traffic_is_preserved_at_the_fastest_label_rate() {
        let mut link = Link::default();
        for tick in 0..=5 {
            link.observe(Interval {
                nanos: super::super::RATE_INTERVAL.as_nanos(),
                down: if tick == 0 { 1_000_000 } else { 0 },
                up: 800,
            });
            if tick == 4 {
                assert_eq!(link.rates, (1_000_000, 4000));
            }
        }
        assert_eq!(link.rates, (0, 4000));
    }

    #[test]
    fn rolling_rates_weight_elapsed_time_and_retire_the_oldest_delta() {
        let mut sampler = Sampler::default();
        let start = Instant::now();
        let mut read = |ms, rx, tx| {
            sampler.update(
                start + Duration::from_millis(ms),
                Some(Counters::from([(1, (rx, tx))])),
            )
        };
        assert_eq!(read(0, 0, 0), None);
        assert_eq!(read(100, 100, 0), Some((1000, 0)));
        assert_eq!(read(500, 100, 50), Some((200, 100)));
        assert_eq!(read(750, 100, 50), Some((133, 66)));
        assert_eq!(read(1000, 100, 50), Some((100, 50)));
        assert_eq!(read(1100, 100, 100), Some((0, 100)));
        assert_eq!(read(2100, 200, 100), Some((100, 0)));
        assert_eq!(read(2350, 200, 100), Some((0, 0)));
    }

    #[test]
    fn lights_follow_individual_intervals_even_while_rates_are_smoothed() {
        let mut sampler = Sampler::default();
        let start = Instant::now();
        let data = |rx, tx| Some(Counters::from([(1, (rx, tx))]));
        sampler.update(start, data(0, 0));
        sampler.update(start + Duration::from_millis(250), data(1024, 0));
        assert_eq!(sampler.activity(), (4096, 0));
        assert_eq!(
            sampler.update(start + Duration::from_millis(500), data(1024, 20)),
            Some((2048, 40))
        );
        assert_eq!(sampler.activity(), (0, 80));
        sampler.update(start + Duration::from_secs(3), data(4096, 40));
        assert_eq!(sampler.activity(), (0, 0));
        sampler.update(start + Duration::from_millis(3250), data(4096, 60));
        assert_eq!(sampler.activity(), (0, 80));
        sampler.update(start + Duration::from_millis(3500), None);
        assert_eq!(sampler.activity(), (0, 0));
    }

    #[test]
    fn failed_reads_discard_traffic_before_the_new_baseline() {
        let mut sampler = Sampler::default();
        let start = Instant::now();
        let mut read = |ms, rx: Option<u64>| {
            sampler.update(
                start + Duration::from_millis(ms),
                rx.map(|rx| Counters::from([(1, (rx, 0))])),
            )
        };
        assert_eq!(read(0, Some(0)), None);
        assert_eq!(read(250, Some(100)), Some((400, 0)));
        assert_eq!(read(500, None), None);
        assert_eq!(read(750, Some(400)), None);
        assert_eq!(read(1000, Some(400)), Some((0, 0)));
    }

    #[test]
    fn failed_samples_and_extreme_rates_do_not_create_spikes_or_wrap() {
        let mut sampler = Sampler::default();
        let t = Instant::now();
        let sample = |n| Some(Counters::from([(1, (n, n)), (2, (n, n))]));
        assert_eq!(sampler.update(t, sample(0)), None);
        assert_eq!(sampler.update(t, sample(100)), None);
        assert_eq!(sampler.update(t, None), None);
        assert_eq!(sampler.update(t, sample(0)), None);
        assert_eq!(
            sampler.update(t + Duration::from_nanos(1), sample(u64::MAX)),
            Some((u64::MAX, u64::MAX))
        );
        assert_eq!(
            sampler.update(t + Duration::from_secs(2), Some(Counters::new())),
            None
        );
    }
}
