//! Keep capture, encoding and WASAPI on one worker. A frame crosses the
//! compositor at most once in each direction and the queue is bounded.
use super::*;
use crate::desktop::history;
use std::{
    fs::File,
    io::{BufWriter, Write},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread::{self, JoinHandle},
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) struct Movie {
    _temp: tempfile::TempDir,
    path: PathBuf,
    ext: &'static str,
}
fn folder() -> Result<PathBuf> {
    let path = crate::config::Config::path()?.with_file_name("captures");
    std::fs::create_dir_all(&path)?;
    Ok(path)
}
fn name(ext: &str) -> String {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("Xoop-{stamp}.{ext}")
}
enum Message {
    Next(bool),
    Pause(bool),
    Frame(RgbaImage, Duration),
    End(Duration),
}

struct Sample {
    background: Option<RgbaImage>,
    captured_at: Instant,
    hardware: bool,
}

fn show_save_progress(
    elapsed: Duration,
    hardware: bool,
    animation: Option<crate::desktop::AnimationFormat>,
) -> bool {
    let minutes = match animation {
        // GIF is streamed during recording. Only the last frame needs flushing.
        Some(crate::desktop::AnimationFormat::Gif) => return false,
        Some(_) => 3,
        None if hardware => 20,
        None => 5,
    };
    elapsed.as_secs() >= minutes * 60
}

#[test]
fn export_notice_depends_on_active_time_and_actual_encoder() {
    use crate::desktop::AnimationFormat::*;
    for (animation, hardware, seconds) in [
        (None, true, 1200),
        (None, false, 300),
        (Some(Webp), false, 180),
        (Some(Apng), false, 180),
    ] {
        assert!(!show_save_progress(
            Duration::from_secs(seconds - 1),
            hardware,
            animation
        ));
        assert!(show_save_progress(
            Duration::from_secs(seconds),
            hardware,
            animation
        ));
    }
    assert!(!show_save_progress(
        Duration::from_secs(600),
        false,
        Some(Gif)
    ));
}

// Keep the phase of the original sampling clock when CPUI wakes late.
// Missed slots are skipped rather than queued in a burst.
fn next_sample(scheduled: Instant, now: Instant, period: Duration) -> Instant {
    let late = now.saturating_duration_since(scheduled);
    let offset = late.as_nanos() % period.as_nanos();
    now + (period - Duration::from_nanos(offset as u64))
}

#[test]
fn late_repaints_do_not_shift_the_sampling_clock_or_queue_catch_up_frames() {
    let start = Instant::now();
    let period = Duration::from_nanos(1_000_000_000 / 60);
    let mut due = start;
    for i in 0..120 {
        let now = start + period * i + Duration::from_millis(3);
        due = next_sample(due, now, period);
        assert_eq!(due, start + period * (i + 1));
    }
    let now = start + period * 144 + Duration::from_millis(2);
    assert_eq!(next_sample(due, now, period), start + period * 145);
    assert_eq!(next_sample(due, due, period), due + period);
}

#[cfg(unix)]
pub(super) struct Preparing {
    install: crate::desktop::runtime::ffmpeg::Pending,
    crop: Option<[i32; 4]>,
    sources: (bool, bool),
}

#[test]
fn recording_and_pause_allow_the_ring_until_a_modal_or_edit_takes_input() {
    let mut board = Board::new(
        Shot {
            x: -800,
            y: 0,
            rgba: RgbaImage::new(800, 600),
        },
        Action::Video,
        false,
    )
    .unwrap();
    board.select(Region {
        x: 50,
        y: 60,
        w: 400,
        h: 300,
    });
    assert!(!board.allows_window_management());
    assert!(!board.video_desktop_open());
    let now = Instant::now();
    // No OS capture, output file or encoder is needed to exercise input.
    board.media.rec = Some(Recording {
        submit: mpsc::channel().0,
        ready: mpsc::channel().1,
        worker: thread::spawn(|| anyhow::bail!("no encoder in input test")),
        start: Some(now),
        hardware: false,
        #[cfg(unix)]
        first_frame: false,
        elapsed: Duration::ZERO,
        awaiting: false,
        next: now,
        period: Duration::from_millis(33),
    });
    for through in [false, true] {
        board.dock.through = through;
        for _ in 0..2 {
            assert!(board.video_desktop_open());
            assert!(board.allows_window_management());
            board.media.confirm = true;
            assert!(!board.video_desktop_open());
            assert!(!board.allows_window_management());
            board.media.confirm = false;
            board.drag = Some(Drag::Toolbar((0., 0.)));
            assert!(!board.allows_window_management());
            board.drag = None;
            board.media.rec.as_mut().unwrap().toggle();
        }
    }
    board.media.mic = true;
    let cfg = crate::desktop::ToolsConfig {
        mp4: false,
        gif_format: crate::desktop::AnimationFormat::Webp,
        video_mic_disabled: true,
        ..Default::default()
    };
    board.configure_capture(&cfg);
    assert!(!board.media.gif);
    assert!(board.media.mic);
    board.media.rec.as_mut().unwrap().toggle();
    board.configure_capture(&cfg);
    assert!(!board.media.gif);
    let _ = board.media.rec.take().unwrap().worker.join();
    board.media.apply_start_options();
    assert!(board.media.gif);
    assert_eq!(board.media.gif_format.extension(), "webp");
    assert!(!board.media.mic);
}
pub(super) struct Recording {
    submit: Sender<Message>,
    ready: Receiver<Sample>,
    worker: JoinHandle<Result<Movie>>,
    start: Option<Instant>,
    hardware: bool,
    #[cfg(unix)]
    first_frame: bool,
    elapsed: Duration,
    awaiting: bool,
    next: Instant,
    period: Duration,
}
pub(super) struct Closing {
    action: Button,
    worker: JoinHandle<Result<Movie>>,
}
impl Recording {
    pub fn paused(&self) -> bool {
        self.start.is_none()
    }
    pub fn elapsed(&self) -> Duration {
        self.elapsed_at(Instant::now())
    }
    fn elapsed_at(&self, at: Instant) -> Duration {
        #[cfg(unix)]
        if self.first_frame {
            return Duration::ZERO;
        }
        self.elapsed
            + self
                .start
                .map(|t| at.saturating_duration_since(t))
                .unwrap_or_default()
    }
    fn toggle(&mut self) {
        if let Some(t) = self.start.take() {
            self.elapsed += t.elapsed();
        } else {
            self.next = Instant::now();
            self.start = Some(self.next);
        }
        let _ = self.submit.send(Message::Pause(self.paused()));
    }
    fn launch(b: &Board, waker: cpui::Waker) -> Result<Self> {
        let (w, h) = b.source.size();
        let rect = if b.primary == Tool::Record {
            b.screen_rect().context("录屏启动失败")?
        } else {
            [b.origin.0, b.origin.1, w as i32, h as i32]
        };
        let gif = b.media.gif;
        let quality = b.media.quality();
        let ext = if gif {
            b.media.gif_format.extension()
        } else {
            "mp4"
        };
        let system = !gif && b.media.system;
        let mic = !gif && b.media.mic && !b.media.mic_disabled;
        let tmp = tempfile::Builder::new()
            .prefix("xoop-demo")
            .tempdir_in(folder()?)?;
        let path = tmp.path().join(name(ext));
        let movie = Movie {
            _temp: tmp,
            path,
            ext,
        };
        let (submit, messages) = mpsc::channel();
        let (send, ready) = mpsc::sync_channel(1);
        let limit_size = b.demo;
        let worker = thread::Builder::new()
            .name("Xoop demo recording".into())
            .spawn(move || {
                let result = encode(
                    movie, rect, quality, system, mic, messages, send, &waker, limit_size,
                );
                waker.wake();
                result
            })?;
        let now = Instant::now();
        Ok(Self {
            submit,
            ready,
            worker,
            start: Some(now),
            hardware: false,
            #[cfg(unix)]
            first_frame: !gif,
            elapsed: Duration::ZERO,
            awaiting: false,
            next: now,
            period: quality.interval(),
        })
    }
}
fn encode(
    movie: Movie,
    rect: [i32; 4],
    quality: capture::Quality,
    system: bool,
    mic: bool,
    messages: Receiver<Message>,
    send: mpsc::SyncSender<Sample>,
    wake: &cpui::Waker,
    limit_size: bool,
) -> Result<Movie> {
    let [_, _, w, h] = rect;
    let [w, h] = quality.dimensions([w, h]).map(|v| v as u32);
    let gif = movie.ext != "mp4";
    let mut capture = None;
    let file = if gif {
        // APNG validates its acTL header before patching the final frame
        // count. create_new opens the private recording for reading too.
        Some(File::create_new(&movie.path)?)
    } else {
        None
    };
    let mut writer = file.as_ref().map(BufWriter::new);
    let mut animation = if let Some(writer) = writer.as_mut() {
        Some(capture::animation::Encoder::new(
            writer,
            &movie.path,
            (w, h),
        )?)
    } else {
        None
    };
    #[cfg(unix)]
    let mp4 = if gif {
        None
    } else {
        Some(capture::mp4::Encoder::with_sources(
            &movie.path,
            w as usize,
            h as usize,
            system,
            mic,
            quality,
        )?)
    };
    #[cfg(windows)]
    let mp4 = if gif {
        None
    } else {
        Some(capture::mp4::Encoder::with_audio(
            &movie.path,
            w as usize,
            h as usize,
            system || mic,
            quality,
        )?)
    };
    #[cfg(windows)]
    let mut mixer = audio::Mix::new(system, mic)?;
    let mut pending: Option<(RgbaImage, Duration)> = None;
    let mut started = false;
    let mut check = Instant::now();
    for message in messages {
        match message {
            Message::Pause(value) => {
                #[cfg(windows)]
                mixer.pause(value)?;
                #[cfg(unix)]
                if let Some(encoder) = &mp4 {
                    encoder.pause(value)?;
                }
            }
            Message::Next(live) => {
                let bg = if live {
                    if capture.is_none() {
                        capture = Some(capture::Capture::new(rect, None)?);
                    }
                    Some(capture.as_mut().unwrap().frame()?)
                } else {
                    None
                };
                let sample = Sample {
                    background: bg,
                    captured_at: Instant::now(),
                    hardware: mp4.as_ref().is_some_and(|encoder| encoder.hardware),
                };
                if send.send(sample).is_err() {
                    anyhow::bail!("操作失败");
                }
                wake.wake();
            }
            Message::Frame(image, elapsed) => {
                let at = if started { elapsed } else { Duration::ZERO };
                let frame = if image.dimensions() == (w, h) {
                    image
                } else {
                    image::imageops::resize(&image, w, h, image::imageops::FilterType::Nearest)
                };
                if let Some(encoder) = &mp4 {
                    let timestamp = (at.as_nanos() / 100) as i64;
                    #[cfg(windows)]
                    {
                        encoder.write_rgba(frame.as_raw(), timestamp)?;
                        mixer.flush(encoder, elapsed)?;
                    }
                    #[cfg(unix)]
                    encoder.write(frame.as_raw(), timestamp)?;
                } else if let Some(encoder) = &mut animation
                    && pending.as_ref().is_none_or(|(last, _)| *last != frame)
                    && let Some((last, since)) = pending.replace((frame, at))
                {
                    encoder.frame(
                        last,
                        capture::animation_delay(since, at, movie.ext == "gif"),
                    )?;
                }
                started = true;
                if limit_size && check.elapsed() >= Duration::from_secs(1) {
                    check = Instant::now();
                    if movie.path.metadata().is_ok_and(|m| m.len() >= 256 << 20) {
                        break;
                    }
                }
            }
            Message::End(at) => {
                #[cfg(windows)]
                if let Some(encoder) = &mp4 {
                    mixer.flush(encoder, at)?;
                }
                if let Some(encoder) = &mut animation
                    && let Some((last, since)) = pending.take()
                {
                    encoder.frame(
                        last,
                        capture::animation_delay(since, at, movie.ext == "gif"),
                    )?;
                }
                break;
            }
        }
    }
    #[cfg(windows)]
    drop(mixer);
    ensure!(started, "录屏启动失败");
    if let Some(encoder) = mp4 {
        encoder.finish()?;
    }
    if let Some(mut encoder) = animation.take() {
        if let Some((frame, _)) = pending {
            encoder.frame(
                frame,
                capture::animation_delay(Duration::ZERO, quality.interval(), movie.ext == "gif"),
            )?;
        }
        encoder.finish(file.as_ref().unwrap())?;
    }
    drop(animation);
    if let Some(writer) = writer.as_mut() {
        writer.flush()?;
    }
    Ok(movie)
}

#[test]
fn region_and_demo_recorder_finalize_animated_png_frame_count() -> Result<()> {
    use image::{AnimationDecoder, codecs::png::PngDecoder};
    let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let movie = Movie {
        path: temp.path().join("two-frames.png"),
        _temp: temp,
        ext: "png",
    };
    let (submit, messages) = mpsc::channel();
    let frame = |value| RgbaImage::from_pixel(16, 8, Rgba([value, 30, 60, 255]));
    let tick = Duration::from_millis(100);
    for msg in [
        Message::Frame(frame(5), Duration::ZERO),
        Message::Frame(frame(20), tick),
        Message::End(tick * 2),
    ] {
        assert!(submit.send(msg).is_ok());
    }
    drop(submit);
    let movie = encode(
        movie,
        [0, 0, 16, 8],
        capture::Quality::animation(0, 0),
        false,
        false,
        messages,
        mpsc::sync_channel(1).0,
        &cpui::Waker::new(|| {}),
        false,
    )?;
    let decoder = PngDecoder::new(std::io::BufReader::new(File::open(&movie.path)?))?;
    assert!(decoder.is_apng()?);
    let decoded = decoder.apng()?.into_frames().collect_frames()?;
    assert_eq!(decoded.len(), 2);
    assert_eq!(decoded[0].buffer(), &frame(5));
    assert_eq!(decoded[1].buffer(), &frame(20));
    Ok(())
}

impl Board {
    fn begin_recording(&mut self, ui: &mut Ui<'_>) -> Result<()> {
        self.media.rec = Some(Recording::launch(self, ui.waker())?);
        self.apply_recording_input();
        Ok(())
    }

    fn apply_recording_input(&mut self) {
        if self.primary == Tool::Record {
            self.commit_text();
            self.focused.clear();
            self.tool = Tool::Move;
            // Keep the crop adjustable until the user actually starts.
            self.dock.through |= self.media.through_on_start;
        } else if self.demo
            && self.live
            && self.media.through_on_start
            && !self.dock.through
            && !self.whiteboard_active()
        {
            // Only a live desktop can safely receive input behind the
            // presentation. Never click through slides, snapshots or boards.
            self.demo_through();
            self.media.auto_through = self.dock.through;
        }
    }

    fn restore_recording_input(&mut self) {
        if std::mem::take(&mut self.media.auto_through) {
            self.media.resume_through = false;
            self.stop_through();
        }
    }

    #[cfg(unix)]
    pub(in crate::desktop::board) fn recording_preparation(&self) -> Option<String> {
        let job = self.media.preparing.as_ref()?;
        job.install
            .downloading()
            .then(|| format!("{} · Esc {}", job.install.label(), tr("取消")))
    }

    #[cfg(unix)]
    fn poll_preparation(&mut self, ui: &mut Ui<'_>) {
        let Some(job) = self.media.preparing.as_ref() else {
            return;
        };
        // Changing the crop or audio sources invalidates the original request.
        if self.media.gif
            || self.media.exit
            || self.media.confirm
            || self.media.dialog
            || ui.key_pressed(Key::Escape)
            || job.crop != self.screen_rect()
            || job.sources != (self.media.system, self.media.mic)
            || !(self.primary == Tool::Record || self.demo)
        {
            self.media.preparing = None;
            return;
        }
        let Some(ready) = job.install.poll() else {
            return;
        };
        self.media.preparing = None;
        if let Err(e) = ready.and_then(|_| self.begin_recording(ui)) {
            self.copy_error = Some(tr(&e.to_string()).to_owned());
        }
        ui.request_repaint();
    }

    pub(super) fn record_action(&mut self, ui: &mut Ui<'_>, action: Button) -> Result<()> {
        if self.media.finalizing() {
            return Ok(());
        }
        self.media.hud.dismiss(ui);
        if action == Button::Play {
            if let Some(rec) = self.media.rec.as_mut() {
                rec.toggle();
            } else {
                #[cfg(unix)]
                if !self.media.gif {
                    // A second press withdraws consent to start after the download.
                    if self.media.preparing.take().is_some() {
                        return Ok(());
                    }
                    if let Some(install) =
                        crate::desktop::runtime::ffmpeg::Pending::begin(ui.waker())?
                    {
                        self.media.preparing = Some(Preparing {
                            install,
                            crop: self.screen_rect(),
                            sources: (self.media.system, self.media.mic),
                        });
                        self.copy_error = None;
                        return Ok(());
                    }
                }
                self.begin_recording(ui)?;
            }
        } else if let Some(rec) = self.media.rec.take() {
            let elapsed = rec.elapsed();
            let _ = rec.submit.send(Message::End(elapsed));
            let animation = self.media.gif.then_some(self.media.gif_format);
            self.media.saving_since = (action != Button::Discard
                && show_save_progress(elapsed, rec.hardware, animation))
            .then(Instant::now);
            self.media.apply_start_options();
            self.restore_recording_input();
            self.media.closing = Some(Closing {
                action,
                worker: rec.worker,
            });
            if action != Button::SaveVideo {
                self.media.close_panel();
            }
        }
        Ok(())
    }
    pub(super) fn publish_recording(
        &mut self,
        movie: Movie,
        path: Option<PathBuf>,
        wake: cpui::Waker,
    ) -> Result<()> {
        let Some(target) = path else {
            self.media.saving_since = None;
            self.media.exit = self.primary == Tool::Record;
            return Ok(());
        };
        // A large movie can take seconds to copy across volumes. Keep the UI
        // and progress indicator live until the atomic publication succeeds.
        self.media.writing = Some(
            thread::Builder::new()
                .name("Xoop recording export".into())
                .spawn(move || {
                    let result = Self::write_recording(movie, target);
                    wake.wake();
                    result
                })?,
        );
        Ok(())
    }
    fn write_recording(movie: Movie, mut target: PathBuf) -> Result<PathBuf> {
        let exact = target
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(movie.ext));
        if !exact {
            let mut filename = target.into_os_string();
            filename.push(format!(".{}", movie.ext));
            target = PathBuf::from(filename);
        }
        let mut dest = tempfile::NamedTempFile::new_in(target.parent().context("未找到保存目录")?)?;
        std::io::copy(&mut File::open(movie.path)?, dest.as_file_mut())?;
        if exact {
            dest.persist(&target)?;
        } else {
            dest.persist_noclobber(&target)?;
        }
        Ok(target)
    }
    fn finish_recording(&mut self, ui: &mut Ui<'_>, closing: Closing) -> Result<()> {
        let result = closing
            .worker
            .join()
            .map_err(|_| anyhow::anyhow!("录屏线程意外退出"))?;
        if closing.action == Button::Discard {
            self.media.exit = self.primary == Tool::Record;
            return Ok(());
        }
        let movie = result?;
        if closing.action == Button::SaveVideo {
            let dialog = FileDialog::save_file()
                .file_name(name(movie.ext))
                .filter(movie.ext, &[movie.ext]);
            self.media.export = Some(movie);
            self.suspend_through();
            self.media.dialog = true;
            ui.show_file_dialog(DIALOG, dialog);
        } else {
            let dest = folder()?.join(name(movie.ext));
            std::fs::hard_link(&movie.path, &dest).or_else(|_| {
                let mut file = File::create_new(&dest)?;
                std::io::copy(&mut File::open(&movie.path)?, &mut file).map(|_| ())
            })?;
            self.media.published = Some(dest.clone());
            history::captured_file(self.mounted, &dest, false)?;
            self.media.exit = self.primary == Tool::Record;
        }
        Ok(())
    }
    pub(super) fn poll_recording(&mut self, ui: &mut Ui<'_>) {
        #[cfg(unix)]
        self.poll_preparation(ui);
        if self.media.hud.side.is_some()
            && self.dock.through
            && self.media.rec.as_ref().is_some_and(|rec| !rec.paused())
            && !self.media.confirm
            && !self.media.dialog
            && !self.media.snapshot_active()
        {
            let area = if self.demo {
                self.full()
            } else {
                self.selected.unwrap_or_else(|| self.full())
            };
            let size = ui.window_size();
            let view = View::new(size, self.full(), false, 0.);
            let dpi = (self.dock.screen(size, self.demo, view.rect(area)).scale
                / view.scale.0.max(0.01))
            .clamp(0.5, 5.);
            let origin = (self.origin.0 + area.x as i32, self.origin.1 + area.y as i32);
            self.media.hud.update(
                ui,
                &self.dock.shortcuts,
                origin,
                (area.w, area.h),
                dpi,
                self.demo,
            );
        } else {
            self.media.hud.dismiss(ui);
        }
        if let Some(writer) = &self.media.writing {
            if !writer.is_finished() {
                ui.request_repaint_after(Duration::from_millis(32));
                return;
            }
            match self.media.writing.take().unwrap().join() {
                Ok(Ok(path)) => {
                    self.media.published = Some(path);
                    self.media.exit = self.primary == Tool::Record;
                }
                _ => {
                    self.media.saving_since = None;
                    self.copy_error = Some(tr("操作失败").into());
                }
            }
            ui.waker().wake();
        }
        if let Some(closing) = &self.media.closing {
            if !closing.worker.is_finished() {
                ui.request_repaint_after(Duration::from_millis(32));
                return;
            }
            let closing = self.media.closing.take().unwrap();
            if let Err(e) = self.finish_recording(ui, closing) {
                self.media.saving_since = None;
                self.copy_error = Some(tr(&e.to_string()).to_owned());
            }
            ui.waker().wake();
        }
        let Some(mut rec) = self.media.rec.take() else {
            return;
        };
        // ToolVideo limits animation capture to ten minutes, not MP4.
        let limit = (self.primary != Tool::Record || self.media.gif)
            && rec.elapsed() >= Duration::from_secs(600);
        if rec.worker.is_finished() || limit {
            self.media.rec = Some(rec);
            let action = if limit && self.primary == Tool::Record {
                Button::SaveVideo
            } else {
                Button::Done
            };
            let _ = self.record_action(ui, action);
            ui.request_repaint();
            return;
        }
        if rec.awaiting {
            match rec.ready.try_recv() {
                Ok(Sample {
                    background,
                    captured_at,
                    hardware,
                }) => {
                    rec.awaiting = false;
                    rec.hardware = hardware;
                    // X11 samples the composited root, while snapshot and
                    // whiteboard recordings may have no desktop sample.
                    let includes_ui =
                        cfg!(target_os = "linux") && self.mounted != 0 && background.is_some();
                    // A frame waiting through pause/resume belongs to the old
                    // segment. Time accepted frames before UI composition.
                    if rec.start.is_some_and(|start| captured_at >= start)
                        && let Some(mut pixels) = self.recording_frame(background)
                    {
                        #[cfg(unix)]
                        if rec.first_frame {
                            // Align both clocks with the first accepted frame.
                            // Installer checks, driver startup and permissions
                            // are preparation, never video presentation time.
                            rec.first_frame = false;
                            rec.elapsed = Duration::ZERO;
                            rec.start = Some(captured_at);
                        }
                        let when = rec.elapsed_at(captured_at);
                        if !includes_ui && self.media.include_toolbar && !self.dock.hidden {
                            // Render the live clock, pause glyph and disabled controls.
                            self.media.rec = Some(rec);
                            self.overlay_video_toolbar(
                                ui.window_size(),
                                ui.theme().is_dark(),
                                &mut pixels,
                            );
                            rec = self
                                .media
                                .rec
                                .take()
                                .expect("toolbar rendering is read-only");
                        }
                        // X11 root images already contain the in-canvas HUD.
                        // Frozen slides and whiteboards still need it baked in.
                        if !includes_ui {
                            self.media.hud.composite(&mut pixels);
                        }
                        let _ = rec.submit.send(Message::Frame(pixels, when));
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    ui.request_repaint_after(Duration::from_millis(16))
                }
                Err(TryRecvError::Empty) => ui.request_repaint_after(rec.period),
            }
        }
        if !rec.paused() && !rec.awaiting {
            let now = Instant::now();
            if now >= rec.next {
                rec.next = next_sample(rec.next, now, rec.period);
                rec.awaiting = rec
                    .submit
                    .send(Message::Next(self.live || self.primary == Tool::Record))
                    .is_ok();
            }
            ui.request_repaint_after(rec.next.saturating_duration_since(now));
        }
        self.media.rec = Some(rec);
    }
}

#[test]
fn recording_can_pass_through_only_a_live_presentation_and_preserves_manual_choice() {
    let mut board = Board::new(
        Shot {
            x: 0,
            y: 0,
            rgba: RgbaImage::new(480, 320),
        },
        Action::Demo,
        false,
    )
    .unwrap();
    board.configure_demo(&crate::desktop::ToolsConfig {
        video_through: true,
        ..Default::default()
    });
    board.apply_recording_input();
    assert!(!board.dock.through);
    board.live = true;
    board.apply_recording_input();
    assert!(board.dock.through);
    board.restore_recording_input();
    assert!(!board.dock.through);
    board.demo_through();
    board.apply_recording_input();
    board.restore_recording_input();
    assert!(board.dock.through);
    board.stop_through();
    board.initial_whiteboard(true);
    board.apply_recording_input();
    assert!(!board.dock.through);
}
