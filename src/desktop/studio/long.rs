//! Page movement runs independently of capture and stitching until the user
//! takes over. Selection offset pauses the page driver and adds known rows.
#[cfg(windows)]
mod drive;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix::{Target, over};
mod pulse;
use pulse::Pulse;
#[cfg(windows)]
mod windows;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(windows)]
pub(super) use windows::outside;
#[cfg(windows)]
use windows::{Target, over};

use super::capture;
use anyhow::Result;
use image::RgbaImage;
use std::{
    sync::{
        Arc,
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

const CHANGED: &str = "滚动目标已改变，已暂停";
const PAUSED: &str = "长截图已暂停";
const FOLLOW: &str = "手动滚动会自动拼接";

const BOTTOM: &str = "已滚动到底部";
const IDLE: Duration = Duration::from_millis(900);
const STALL: Duration = Duration::from_millis(1500);
const CHANGING: Duration = Duration::from_secs(3);

struct Progress {
    start: Instant,
    motion: Instant,
    frame: Instant,
    change: Instant,
    stable: bool,
}
impl Progress {
    fn new(now: Instant) -> Self {
        Self {
            start: now,
            motion: now,
            frame: now,
            change: now,
            stable: false,
        }
    }
    fn observe(&mut self, now: Instant, changed: bool, moved: bool) {
        self.frame = now;
        self.stable = !changed;
        if changed {
            self.change = now;
        }
        if moved {
            self.motion = now;
        }
    }
    fn stop(&self, now: Instant) -> Option<&'static str> {
        if now.duration_since(self.start) < Duration::from_millis(450) {
            return None;
        }
        if now.duration_since(self.frame) >= STALL {
            return Some(PAUSED);
        }
        let idle = now.duration_since(self.motion);
        if idle >= IDLE && self.stable && self.frame.duration_since(self.change) >= IDLE {
            return Some(BOTTOM);
        }
        (idle >= IDLE + CHANGING).then_some(PAUSED)
    }
}

// A frame whose content changed without a trustworthy displacement is
// different from a capture failure. It must never authorize another pulse.
#[derive(Debug)]
struct Unmatched(anyhow::Error);
impl std::fmt::Display for Unmatched {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}
impl std::error::Error for Unmatched {}

enum Job {
    Settle,
    Sample,
    Scroll(i16),
}
type Work = (Target, Arc<capture::Page>, Job);
// Timestamp the read, not the end of matching or CPUI's next redraw.
// Otherwise an expensive join gives the driver a fresh motion budget on
// the strength of a viewport that may already be out of date.
type Sample = (Instant, Result<Option<capture::Patch>>);
struct Worker {
    stop: Arc<AtomicBool>,
    tx: SyncSender<Work>,
    rx: Receiver<Sample>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl Worker {
    fn new(region: [i32; 4]) -> Option<Self> {
        let (tx, frames) = mpsc::sync_channel::<Work>(1);
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let (results, rx) = mpsc::channel();
        thread::Builder::new()
            .name("Xoop long capture".into())
            .spawn(move || {
                // Reuse the DIB, desktop DC and display routes for this selection.
                let mut capture = match capture::Capture::new(region, None) {
                    Ok(capture) => capture,
                    Err(error) => {
                        let _ = results.send((Instant::now(), Err(error)));
                        return;
                    }
                };
                while let Ok((target, page, job)) = frames.recv() {
                    if cancelled.load(Ordering::Acquire) {
                        break;
                    }
                    let mut captured = None;
                    let mut read = || {
                        let frame = capture.frame();
                        captured = Some(Instant::now());
                        frame
                    };
                    let frame = match job {
                        Job::Settle => {
                            #[cfg(windows)]
                            unsafe {
                                windows_sys::Win32::Graphics::Dwm::DwmFlush();
                                capture::discard_pending_frames();
                            }
                            settle(&page, || {
                                anyhow::ensure!(
                                    !cancelled.load(Ordering::Acquire)
                                        && Target::at(region) == Some(target),
                                    CHANGED
                                );
                                let img = read()?;
                                anyhow::ensure!(Target::at(region) == Some(target), CHANGED);
                                Ok(img)
                            })
                            .map(|page| page.map(Into::into))
                        }
                        Job::Sample => sample(region, target, &page, read),
                        Job::Scroll(delta) => {
                            if !cancelled.load(Ordering::Acquire)
                                && target.manual_step(region, delta)
                            {
                                Ok(None)
                            } else {
                                Err(anyhow::anyhow!(CHANGED))
                            }
                        }
                    };
                    drop(page);
                    if results
                        .send((captured.unwrap_or_else(Instant::now), frame))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { tx, rx, stop })
    }
}

// The frozen selection can predate the first scroll by several seconds.
// Let DWM present the aperture before advancing the target. A transient
// black capture should never overwrite a usable selection.
fn looks_blank(frame: &RgbaImage) -> bool {
    let count = frame.as_raw().len() / 4;
    let mut total = 0u32;
    let mut n = 0;
    for rgb in frame
        .as_raw()
        .chunks_exact(4)
        .step_by((count / 4096).max(1))
    {
        let y = (77 * rgb[0] as u32 + 150 * rgb[1] as u32 + 29 * rgb[2] as u32) >> 8;
        if y >= 16 {
            return false;
        }
        n += 1;
        total += y;
    }
    total < 8 * n
}
fn settle(
    page: &capture::Page,
    mut capture: impl FnMut() -> Result<RgbaImage>,
) -> Result<Option<capture::Page>> {
    let dark = looks_blank(&page.image);
    let mut latest = None;
    for i in 0..6 {
        if i > 0 {
            thread::sleep(Duration::from_millis(6));
        }
        let image = match capture() {
            Ok(image) => image,
            Err(e) if e.to_string() == CHANGED => return Err(e),
            Err(_) => continue,
        };
        if image.dimensions() != page.image.dimensions() || !dark && looks_blank(&image) {
            continue;
        }
        if latest.as_ref() == Some(&image) {
            break;
        }
        // Native input passes through as soon as the aperture opens. Keep
        // the first trustworthy overlap before a fast swipe takes it away.
        if image != page.image
            && let Ok(Some(joined)) = page.append(&image)
        {
            return Ok(Some(joined));
        }
        latest = Some(image);
    }
    let frame = latest.ok_or_else(|| anyhow::anyhow!(PAUSED))?;
    Ok((frame != page.image).then(|| capture::Page::new(frame)))
}

fn sample(
    region: [i32; 4],
    target: Target,
    page: &capture::Page,
    read: impl FnOnce() -> Result<RgbaImage>,
) -> Result<Option<capture::Patch>> {
    anyhow::ensure!(Target::at(region) == Some(target), CHANGED);
    let next = read()?;
    anyhow::ensure!(Target::at(region) == Some(target), CHANGED);
    page.patch(&next)
        .map_err(|error| anyhow::Error::new(Unmatched(error)))
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum Mode {
    Follow,
    Auto,
    Paused,
}

pub(in crate::desktop) struct Long {
    region: [i32; 4],
    page: Arc<capture::Page>,
    target: Option<Target>,
    worker: Option<Worker>,
    pulse: Option<Pulse>,
    visible_area: bool,
    queued_wheel: Option<i16>,
    held: bool,
    interrupted: bool,
    probe: bool,
    progress: Progress,
    pub(in crate::desktop) generation: u64,
    // Traversing already-stitched rows changes the viewport only.
    pub(in crate::desktop) content_generation: u64,
    pub(in crate::desktop) prepended: u32,
    mode: Mode,
    pending: bool,
    settling: bool,
    stepping: bool,
    // A dispatched step remains outstanding across explicit pause/resume.
    awaiting_seam: bool,
    next: Instant,
    status: String,
}

impl Long {
    pub(in crate::desktop) fn new(region: [i32; 4], pixels: RgbaImage) -> Self {
        Self {
            region,
            page: Arc::new(capture::Page::new(pixels)),
            target: None,
            worker: None,
            pulse: None,
            visible_area: false,
            queued_wheel: None,
            held: false,
            interrupted: false,
            probe: false,
            progress: Progress::new(Instant::now()),
            generation: 0,
            content_generation: 0,
            prepended: 0,
            mode: Mode::Follow,
            pending: false,
            settling: false,
            stepping: false,
            awaiting_seam: false,
            next: Instant::now() + Duration::from_millis(72),
            status: FOLLOW.into(),
        }
    }

    pub(in crate::desktop) fn suspend(&mut self) {
        self.pulse = None;
        self.mode = Mode::Paused;
        self.pending = false;
        self.stepping = false;
        self.worker = None;
        self.interrupted = false;
        self.held = false;
        self.queued_wheel = None;
    }

    fn set_page(&mut self, patch: capture::Patch, replace: bool) {
        self.awaiting_seam = false;
        self.prepended = self.prepended.saturating_add(patch.added_top);
        // The worker drops its Arc before publishing the patch. During a
        // pause a cancelled worker may still be reading the old snapshot.
        let old_size = self.page.image.dimensions();
        patch.apply(Arc::make_mut(&mut self.page));
        self.generation = self.generation.wrapping_add(1);
        // Initial settling may replace the first image at the same size.
        // Subsequent patches add rows at either end or simply move the view.
        if replace || self.page.image.dimensions() != old_size {
            self.content_generation = self.generation;
        }

        self.status = if self.auto() {
            "运行中"
        } else if self.visible_area {
            FOLLOW
        } else {
            "请向下滚动后再追加"
        }
        .into();
    }

    // Keep an outstanding step or seam alive while the user inspects
    // the preview. Require a fresh sample after reopening the aperture.
    fn inspect(&mut self, hold: bool) {
        if hold == self.held {
            return;
        }
        self.held = hold;
        if hold {
            self.pulse = None;
            self.interrupted = self.pending;
        } else {
            let now = Instant::now();
            self.progress = Progress::new(now);
            self.probe = true;
            self.next = now + Duration::from_millis(90);
        }
    }

    fn receive(&mut self, frame: Result<Option<capture::Patch>>, now: Instant) {
        self.pending = false;
        // A preview hold can leave a completed sample in the channel for
        // seconds. It may still complete a seam, but must not rewind the
        // stall timer established when capture resumed.
        let now = if self.interrupted {
            now.max(self.progress.start)
        } else {
            now
        };
        if self.settling {
            self.interrupted = false;
            if self.held {
                return;
            }
            match frame {
                Ok(fresh) => {
                    self.settling = false;
                    self.progress = Progress::new(now);
                    if let Some(p) = fresh {
                        let height = self.page.image.height();
                        self.set_page(p, true);
                        self.probe |= !self.auto() && self.page.image.height() > height;
                    }
                    self.next = now;
                }
                Err(_) if std::mem::take(&mut self.probe) => {
                    self.next = now + Duration::from_millis(90);
                }
                Err(e) => {
                    self.suspend();
                    self.status = e.to_string();
                }
            }
            return;
        }
        let step = std::mem::take(&mut self.stepping);
        let interrupted = std::mem::take(&mut self.interrupted);
        match frame {
            Ok(_) if step => {
                self.progress = Progress::new(now);
                self.next = now + Duration::from_millis(8);
            }
            Ok(Some(page)) => {
                self.progress.observe(now, true, true);
                let top = self.page.viewport();
                if self.auto() && (page.viewport < top || page.added_top > 0) {
                    self.follow();
                } else if let Some(pulse) = &self.pulse {
                    pulse.observe(now, Some(page.viewport.saturating_sub(top)));
                }
                self.set_page(page, false);
                if !interrupted {
                    self.probe = false;
                    if self.queued_wheel.is_some() {
                        self.next = now;
                    }
                }
            }
            Ok(None) => {
                self.progress.observe(now, false, false);
                if let Some(pulse) = &self.pulse {
                    pulse.observe(now, Some(0));
                }
                if !interrupted {
                    // A fractional notch can be consumed without visible
                    // motion. Keep polling long enough for delayed paints.
                    if now.duration_since(self.progress.start) >= Duration::from_millis(24) {
                        self.awaiting_seam = false;
                    }
                    if self.auto() && self.probe {
                        self.status = "运行中".into();
                    }
                    self.probe = false;
                }
            }
            Err(error) => {
                self.probe = true;
                if let Some(pulse) = &self.pulse {
                    pulse.observe(now, None);
                }
                let message = error.to_string();
                if message == CHANGED {
                    if step {
                        self.awaiting_seam = false;
                    }
                    if interrupted {
                        // Closing the aperture can invalidate an unissued step.
                        // Re-check the original target before any retry.
                        return;
                    }
                    self.suspend();
                } else if error.is::<Unmatched>() {
                    self.progress.observe(now, true, false);
                    if !self.auto() {
                        // Do not drain input into a broken seam. A new
                        // deliberate wheel action can move back into overlap.
                        self.queued_wheel = None;
                        self.awaiting_seam = false;
                        self.probe = interrupted;
                    }
                    if message.starts_with("长截图过大") || message == "长截图选区不一致或过小"
                    {
                        self.suspend();
                    }
                }
                self.status = message;
            }
        }
    }

    fn poll(&mut self) {
        if self.held {
            return;
        }
        if self.pulse.as_ref().is_some_and(Pulse::taken_over) {
            // The application already received this wheel event.
            self.follow();
            self.status = FOLLOW.into();
        } else if self.pulse.as_ref().is_some_and(Pulse::stopped) {
            self.suspend();
            self.status = CHANGED.into();
            return;
        }
        if self.pending {
            match self.worker.as_ref().map(|w| w.rx.try_recv()) {
                // X11 samples the composited root. A read racing with the
                // inspection overlay may contain the preview or controls.
                // Keep scroll acknowledgements, but re-read the pixels once
                // the transparent aperture has reopened.
                #[cfg(target_os = "linux")]
                Some(Ok((_, Ok(Some(_))))) if self.interrupted && !self.stepping => {
                    self.pending = false;
                    self.interrupted = false;
                    self.probe = true;
                }
                Some(Ok((at, frame))) => self.receive(frame, at),
                Some(Err(TryRecvError::Empty)) => {}
                _ => {
                    self.suspend();
                    self.status = PAUSED.into();
                    return;
                }
            }
        }
        let now = Instant::now();
        if self.auto()
            && let Some(reason) = self.progress.stop(now)
        {
            if reason == BOTTOM {
                self.awaiting_seam = false;
            }
            self.suspend();
            self.status = reason.into();
            return;
        }
        if self.pending {
            return;
        }
        if now < self.next || !self.visible_area || self.mode == Mode::Paused {
            return;
        }
        self.next = now
            + Duration::from_millis(
                if self.auto() || self.awaiting_seam || self.queued_wheel.is_some() {
                    8
                } else {
                    16
                },
            );
        if self.target.is_none() {
            self.target = Target::original(self.region);
        }
        let Some(target) = self.target else {
            self.suspend();
            self.status = CHANGED.into();
            return;
        };
        let wheel = self.take_wheel();
        if !self.settling
            && self.queued_wheel.is_none()
            && wheel.is_none()
            && self.mode != Mode::Auto
            && !self.probe
            && !self.awaiting_seam
            && now.duration_since(self.progress.motion) > Duration::from_millis(300)
            && !over(self.region)
        {
            self.next = now + Duration::from_millis(60);
            return;
        }
        if Target::at(self.region) != Some(target) {
            self.suspend();
            self.status = CHANGED.into();
            return;
        }
        if self.worker.is_none() {
            self.worker = Worker::new(self.region);
        }
        if self.ready_to_drive() && self.pulse.is_none() {
            let Some(driver) = Pulse::start(target, self.region) else {
                self.suspend();
                self.status = PAUSED.into();
                return;
            };
            self.pulse = Some(driver);
            self.progress = Progress::new(now);
        }
        let job = if self.settling {
            Job::Settle
        } else if let Some(delta) = wheel {
            Job::Scroll(delta)
        } else {
            Job::Sample
        };
        if let Some(worker) = &self.worker
            && worker
                .tx
                .try_send((target, Arc::clone(&self.page), job))
                .is_ok()
        {
            self.stepping = wheel.is_some();
            self.awaiting_seam |= self.stepping;
            self.pending = true;
        } else {
            self.suspend();
            self.status = PAUSED.into();
        }
    }

    fn ready_to_drive(&self) -> bool {
        self.auto() && !self.held && !self.settling && !self.probe && !self.awaiting_seam
    }

    fn follow(&mut self) {
        self.pulse = None;
        self.mode = Mode::Follow;
        self.queued_wheel = None;
    }

    fn take_wheel(&mut self) -> Option<i16> {
        if self.auto() || self.settling || self.probe || self.awaiting_seam {
            return None;
        }
        let queued = self.queued_wheel.take()?;
        let step = queued.clamp(-120, 120);
        self.queued_wheel = (queued != step).then_some(queued - step);
        Some(step)
    }

    fn enqueue(&mut self, delta: i16) {
        // A reversal supersedes unsent momentum. Bound the backlog so a
        // burst cannot keep scrolling for seconds after the user stops.
        let prior = self
            .queued_wheel
            .filter(|n| n.signum() == delta.signum())
            .unwrap_or(0);
        self.queued_wheel = Some(prior.saturating_add(delta).clamp(-960, 960));
    }

    pub(in crate::desktop) fn run(&mut self, manual: Option<i16>) {
        if manual == Some(0) {
            return;
        }
        if let Some(delta) = manual
            && self.active()
            && self.visible_area
        {
            // Never cancel the stitch in progress or restart the initial
            // settle timer on each wheel event delivered to the overlay.
            if self.auto() {
                self.follow();
            }
            self.enqueue(delta);
            self.status = FOLLOW.into();
            if !self.pending && !self.settling && !self.awaiting_seam {
                self.next = Instant::now();
            }
            return;
        }
        self.suspend();
        let now = Instant::now();
        self.progress = Progress::new(now);
        // A manual scroll may already be in flight when the native aperture
        // opens. Match the first sample against the frozen selection. Never
        // replace that selection with a later, already-scrolled frame.
        self.probe = self.visible_area || manual.is_some();
        self.settling =
            manual.is_none() && (self.settling || self.target.is_none() && !self.visible_area);
        self.visible_area = true;
        if let Some(delta) = manual {
            self.mode = Mode::Follow;
            self.enqueue(delta);
            self.status = FOLLOW.into();
        } else {
            self.mode = Mode::Auto;
            self.status = "运行中".into();
        }
        self.next = now + Duration::from_millis(if manual.is_some() { 16 } else { 45 });
    }

    pub(in crate::desktop) fn offset(
        &mut self,
        from: u32,
        to: u32,
        read: impl FnOnce(u32, u32) -> Result<RgbaImage>,
    ) -> Result<()> {
        debug_assert!(!self.active());
        if from == to {
            return Ok(());
        }
        let page = Arc::make_mut(&mut self.page);
        let height = page.image.height();
        page.offset(from, to, read)?;
        self.prepended = self.prepended.saturating_add(page.added_top);
        self.generation = self.generation.wrapping_add(1);
        if height != page.image.height() {
            self.content_generation = self.generation;
        }
        // Resuming in the original rectangle should probe for a new seam,
        // even when offset was used before any ordinary page scrolling.
        self.visible_area = true;
        self.settling = false;
        self.awaiting_seam = false;
        Ok(())
    }

    pub(in crate::desktop) fn resume(&mut self, auto: bool) {
        self.run(None);
        if !auto {
            self.follow();
            self.status = FOLLOW.into();
        }
    }
    pub(in crate::desktop) fn auto(&self) -> bool {
        self.mode == Mode::Auto
    }
    pub(in crate::desktop) fn active(&self) -> bool {
        self.mode != Mode::Paused
    }
    pub(in crate::desktop) fn status(&self) -> &str {
        &self.status
    }
    pub(in crate::desktop) fn page(&self) -> &capture::Page {
        &self.page
    }
    pub(in crate::desktop) fn pause(&mut self) {
        if self.active() {
            self.pulse = None;
            if let Some(worker) = &self.worker {
                worker.stop.store(true, Ordering::Release);
                if self.pending
                    && let Ok((at, result)) = worker.rx.try_recv()
                {
                    self.receive(result, at);
                }
            }
            if self.active()
                && !self.held
                && !self.settling
                && self.visible_area
                && let Some(target) = self.target
                && let Ok(Some(page)) = sample(self.region, target, &self.page, || {
                    capture::region(self.region)
                })
            {
                self.set_page(page, false);
            }
            self.suspend();
            self.status = PAUSED.into();
        }
    }
    pub(in crate::desktop) fn tick(&mut self, ui: &mut cpui::Ui<'_>, hold: bool) {
        if self.active() {
            self.inspect(hold);
            if hold {
                return;
            }
            self.poll();
            if self.active() {
                ui.request_repaint_after(if self.pending {
                    Duration::from_millis(if self.auto() { 8 } else { 12 })
                } else {
                    self.next.saturating_duration_since(Instant::now())
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scene() -> Long {
        Long::new([2, 4, 36, 64], RgbaImage::new(36, 64))
    }
    fn inject(capture: &mut Long, result: Result<Option<capture::Page>>) {
        let (tx, _) = mpsc::sync_channel(1);
        let (frames, rx) = mpsc::channel();
        capture.worker = Some(Worker {
            tx,
            rx,
            stop: Default::default(),
        });
        capture.pending = true;
        capture.next = Instant::now() + Duration::from_secs(5);
        frames
            .send((Instant::now(), result.map(|page| page.map(Into::into))))
            .ok()
            .unwrap();
        capture.poll();
    }
    #[test]
    #[cfg(target_os = "linux")]
    fn preview_opened_during_x11_read_discards_only_the_old_pixels() {
        let mut c = scene();
        c.interrupted = true;
        inject(&mut c, Ok(Some(capture::Page::new(RgbaImage::new(36, 80)))));
        assert_eq!(c.page().image.height(), 64);
        assert!(!c.pending && !c.interrupted && c.probe);
    }

    #[test]
    fn delayed_ui_poll_uses_worker_timestamp_but_a_preview_hold_does_not_time_out() {
        let mut c = scene();
        let (tx, _) = mpsc::sync_channel(1);
        let (frames, rx) = mpsc::channel();
        c.worker = Some(Worker {
            tx,
            rx,
            stop: Default::default(),
        });
        let at = Instant::now() - Duration::from_millis(220);
        c.pending = true;
        c.next = Instant::now() + Duration::from_secs(5);
        frames.send((at, Ok(None))).ok().unwrap();
        c.poll();
        assert_eq!(c.progress.frame, at);
        c.pending = true;
        c.inspect(true);
        c.inspect(false);
        let resumed = c.progress.start;
        frames.send((at - STALL, Ok(None))).ok().unwrap();
        c.poll();
        assert_eq!(c.progress.frame, resumed);
        assert!(c.probe);
    }

    #[test]
    fn retracing_only_updates_viewport_but_settle_and_new_rows_invalidate_pixels() {
        let image = RgbaImage::from_fn(160, 360, |x, y| {
            image::Rgba([x as u8, y as u8, (y >> 8) as u8, 255])
        });
        let page = |y| image::imageops::crop_imm(&image, 0, y, 160, 180).to_image();
        let mut c = Long::new([2, 4, 160, 180], page(0));
        c.run(None);
        let now = Instant::now();
        c.receive(Ok(Some(capture::Page::new(page(2)).into())), now);
        assert_eq!((c.generation, c.content_generation), (1, 1));
        c.receive(c.page.patch(&page(52)), now);
        assert_eq!((c.generation, c.content_generation), (2, 2));
        c.receive(c.page.patch(&page(32)), now);
        assert_eq!(c.page.viewport(), 30);
        assert_eq!((c.generation, c.content_generation), (3, 2));
        c.receive(c.page.patch(&page(0)), now);
        assert_eq!(c.prepended, 2);
        assert_eq!((c.generation, c.content_generation), (4, 4));
    }

    #[test]
    fn only_automatic_capture_can_replace_the_initial_frame() {
        let frame = |value| RgbaImage::from_pixel(36, 64, image::Rgba([value, value, value, 255]));
        let initial = capture::Page::new(frame(80));
        let mut frames = [0, 68, 124, 124].into_iter();
        let fresh = settle(&initial, || Ok(frame(frames.next().unwrap())))
            .unwrap()
            .unwrap();
        assert_eq!(fresh.image, frame(124));
        assert!(settle(&initial, || Ok(frame(0))).is_err());
        assert!(settle(&initial, || Ok(frame(80))).unwrap().is_none());
        let mut s = scene();
        s.run(None);
        assert!(s.settling);
        s.receive(
            Ok(Some(capture::Page::new(frame(86)).into())),
            Instant::now(),
        );
        assert!(!s.settling);
        assert_eq!(s.page.image, frame(86));

        let mut manual = Long::new([2, 4, 36, 64], frame(80));
        manual.run(Some(-120));
        assert!(!manual.settling && manual.probe);
        let unmatched = manual
            .page
            .patch(&frame(124))
            .map_err(|e| anyhow::Error::new(Unmatched(e)));
        assert!(unmatched.is_err());
        manual.receive(unmatched, Instant::now());
        assert_eq!(manual.page.image, frame(80));
        assert_eq!(manual.take_wheel(), None);
    }

    #[test]
    fn native_scroll_during_aperture_opening_preserves_the_first_screen() {
        let doc = RgbaImage::from_fn(160, 300, |x, y| {
            image::Rgba([x as u8, y as u8, (y >> 8) as u8, 255])
        });
        let crop = |y, h| image::imageops::crop_imm(&doc, 0, y, 160, h).to_image();
        let mut c = Long::new([2, 4, 160, 180], crop(0, 180));
        c.run(Some(-120));
        assert!(!c.settling);
        assert_eq!(c.take_wheel(), None);
        c.receive(c.page.patch(&crop(42, 180)), Instant::now());
        assert_eq!(c.page.image, crop(0, 222));
        assert_eq!(c.page.viewport(), 42);
        assert_eq!(c.take_wheel(), Some(-120));
        assert_eq!(c.take_wheel(), None);
    }

    #[test]
    fn burst_preserves_initial_probe_and_samples_between_notches() {
        let mut c = scene();
        c.run(Some(-120));
        let deadline = c.next;
        c.pending = true;
        c.run(Some(-180));
        assert!(c.pending && c.probe && !c.settling);
        assert_eq!(c.next, deadline);
        assert_eq!(c.take_wheel(), None);
        let now = Instant::now();
        c.receive(Ok(None), now);
        assert_eq!(c.take_wheel(), Some(-120));
        c.awaiting_seam = true;
        c.stepping = true;
        c.pending = true;
        c.run(Some(-30));
        assert!(c.stepping && c.pending);
        c.receive(Ok(None), now);
        assert_eq!(c.take_wheel(), None);
        c.receive(Ok(None), now + Duration::from_millis(50));
        assert_eq!(c.take_wheel(), Some(-120));
        assert_eq!(c.take_wheel(), Some(-90));
        assert_eq!(c.take_wheel(), None);
    }

    #[test]
    fn reversing_scroll_cancels_only_unsent_motion() {
        let mut c = scene();
        c.run(Some(-480));
        let now = Instant::now();
        c.receive(Ok(None), now);
        assert_eq!(c.take_wheel(), Some(-120));
        c.pending = true;
        c.run(Some(60));
        assert!(c.pending);
        c.receive(
            Ok(Some(capture::Page::new(RgbaImage::new(36, 80)).into())),
            now,
        );
        assert_eq!(c.page().image.height(), 80);
        assert_eq!(c.take_wheel(), Some(60));
        assert_eq!(c.take_wheel(), None);
    }

    #[test]
    fn lost_overlap_clears_the_backlog_but_allows_manual_recovery() {
        let mut c = scene();
        c.run(Some(-360));
        let now = Instant::now();
        c.receive(Ok(None), now);
        assert_eq!(c.take_wheel(), Some(-120));
        c.awaiting_seam = true;
        c.receive(
            Err(anyhow::Error::new(Unmatched(anyhow::anyhow!("gap")))),
            now,
        );
        assert_eq!(c.take_wheel(), None);
        c.run(Some(60));
        assert_eq!(c.take_wheel(), Some(60));
    }

    #[test]
    fn smooth_motion_needs_no_stationary_frame_and_stops_on_a_gap() {
        let doc = RgbaImage::from_fn(160, 620, |x, y| {
            image::Rgba([x as u8, y as u8, (y >> 8) as u8, 255])
        });
        let crop = |y, h| image::imageops::crop_imm(&doc, 0, y, 160, h).to_image();
        let mut c = Long::new([2, 4, 160, 180], crop(0, 180));
        c.run(None);
        assert!(!c.ready_to_drive());
        let now = Instant::now();
        c.receive(Ok(None), now);
        for y in (4..=360).step_by(4) {
            assert!(c.ready_to_drive());
            assert_eq!(c.take_wheel(), None);
            c.receive(c.page.patch(&crop(y, 180)), now);
        }
        assert_eq!(c.region, [2, 4, 160, 180]);
        assert_eq!(c.page.image, crop(0, 540));
        c.receive(
            Err(anyhow::Error::new(Unmatched(anyhow::anyhow!("gap")))),
            now,
        );
        assert!(!c.ready_to_drive());
        c.receive(c.page.patch(&crop(377, 180)), now);
        assert!(c.ready_to_drive());
        c.receive(c.page.patch(&crop(358, 180)), now);
        assert!(!c.auto());
        assert_eq!(c.page.image, crop(0, 557));
    }

    #[test]
    fn manual_input_cancels_automatic_drive_without_an_extra_notch() {
        let mut c = scene();
        c.run(None);
        c.receive(Ok(None), Instant::now());
        assert!(c.ready_to_drive());
        c.run(Some(-30));
        assert!(!c.auto());
        assert_eq!(c.take_wheel(), Some(-30));
        assert_eq!(c.take_wheel(), None);
    }

    #[test]
    fn unchanged_frames_halt_auto_and_preserve_the_last_result() {
        let mut capture = scene();
        capture.mode = Mode::Auto;
        capture.visible_area = true;
        for _ in 0..3 {
            inject(&mut capture, Ok(None));
        }
        assert!(capture.auto());
        capture.progress = Progress::new(Instant::now() - Duration::from_millis(950));
        inject(&mut capture, Ok(None));
        assert_eq!(capture.status, BOTTOM);
        assert_eq!(capture.mode, Mode::Paused);
        assert!(capture.worker.is_none());
        assert_eq!(capture.page().image.dimensions(), (36, 64));
    }
    #[test]
    fn manual_scroll_updates_preview_and_target_change_stops_capture() {
        let mut capture = scene();
        inject(
            &mut capture,
            Ok(Some(capture::Page::new(RgbaImage::new(36, 256)))),
        );
        assert_eq!(capture.page().image.dimensions(), (36, 256));
        assert_eq!(capture.mode, Mode::Follow);
        inject(&mut capture, Err(anyhow::anyhow!(CHANGED)));
        assert_eq!(capture.mode, Mode::Paused);
        assert_eq!(capture.status, CHANGED);
        assert_eq!(capture.page().image.dimensions(), (36, 256));
    }

    #[test]
    fn stall_and_changing_content_are_not_bottom() {
        let start = Instant::now();
        let mut clock = Progress::new(start);
        assert_eq!(clock.stop(start + STALL), Some(PAUSED));
        for n in 1..=4 {
            let time = start + Duration::from_secs(n);
            clock.observe(time, true, false);
            assert_eq!(clock.stop(time), (n == 4).then_some(PAUSED));
        }
    }
    #[test]
    fn inspection_does_not_skip_an_in_flight_seam() {
        let mut c = scene();
        c.mode = Mode::Auto;
        c.pending = true;
        c.awaiting_seam = true;
        c.stepping = true;
        c.inspect(true);
        assert!(c.pending);
        c.inspect(false);
        c.receive(Ok(None), Instant::now());
        assert_eq!(c.queued_wheel, None);
        c.receive(Ok(None), Instant::now());
        assert_eq!(c.queued_wheel, None);
        c.pending = true;
        c.inspect(true);
        c.inspect(false);
        c.receive(
            Ok(Some(capture::Page::new(RgbaImage::new(36, 80)).into())),
            Instant::now(),
        );
        assert_eq!(c.page().image.height(), 80);
        assert!(c.probe);
        c.receive(Ok(None), Instant::now());
        assert!(!c.probe);
        assert!(c.ready_to_drive());
        assert_eq!(c.queued_wheel, None);
    }

    #[test]
    fn explicit_resume_never_repeats_an_outstanding_pulse() {
        let mut c = scene();
        c.run(Some(-120));
        c.receive(Ok(None), Instant::now());
        assert_eq!(c.take_wheel(), Some(-120));
        c.awaiting_seam = true;
        c.stepping = true;
        c.pause();
        c.run(None);
        assert_eq!(c.queued_wheel, None);
        c.receive(
            Err(anyhow::Error::new(Unmatched(anyhow::anyhow!("no match")))),
            Instant::now(),
        );
        assert_eq!(c.queued_wheel, None);
        assert!(c.probe);
        c.receive(
            Ok(Some(capture::Page::new(RgbaImage::new(36, 80)).into())),
            Instant::now(),
        );
        assert!(!c.awaiting_seam);
        assert!(c.ready_to_drive());
        assert_eq!(c.queued_wheel, None);
    }
    #[test]
    fn paused_session_keeps_completed_seam() {
        let mut c = scene();
        let (tx, _) = mpsc::sync_channel(1);
        let (results, rx) = mpsc::channel();
        c.worker = Some(Worker {
            tx,
            rx,
            stop: Default::default(),
        });
        c.pending = true;
        results
            .send((
                Instant::now(),
                Ok(Some(capture::Page::new(RgbaImage::new(36, 96)).into())),
            ))
            .ok()
            .unwrap();
        c.pause();
        assert_eq!(c.page().image.height(), 96);
        assert!(!c.active());
    }
}
