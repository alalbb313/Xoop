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
#[cfg(unix)]
pub(super) struct Preparing {
    install: crate::desktop::runtime::ffmpeg::Pending,
    crop: Option<[i32; 4]>,
    sources: (bool, bool),
}
pub(super) struct Recording {
    submit: Sender<Message>,
    ready: Receiver<Option<RgbaImage>>,
    worker: JoinHandle<Result<Movie>>,
    start: Option<Instant>,
    #[cfg(unix)]
    first_frame: bool,
    elapsed: Duration,
    awaiting: bool,
    last: Instant,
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
        #[cfg(unix)]
        if self.first_frame {
            return Duration::ZERO;
        }
        self.elapsed + self.start.map(|t| t.elapsed()).unwrap_or_default()
    }
    fn toggle(&mut self) {
        if let Some(t) = self.start.take() {
            self.elapsed += t.elapsed();
        } else {
            self.start = Some(Instant::now());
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
            #[cfg(unix)]
            first_frame: !gif,
            elapsed: Duration::ZERO,
            awaiting: false,
            last: now - Duration::from_secs(1),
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
    send: mpsc::SyncSender<Option<RgbaImage>>,
    wake: &cpui::Waker,
    limit_size: bool,
) -> Result<Movie> {
    let [_, _, w, h] = rect;
    let [w, h] = quality.dimensions([w, h]).map(|v| v as u32);
    let gif = movie.ext != "mp4";
    let mut capture = None;
    let file = if gif {
        Some(File::create(&movie.path)?)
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
                if send.send(bg).is_err() {
                    anyhow::bail!("操作失败");
                }
                wake.wake();
            }
            Message::Frame(image, elapsed) => {
                let at = if started { elapsed } else { Duration::ZERO };
                let mut frame = if image.dimensions() == (w, h) {
                    image
                } else {
                    image::imageops::resize(&image, w, h, image::imageops::FilterType::Nearest)
                };
                if let Some(encoder) = &mp4 {
                    for pixel in frame.as_mut().chunks_exact_mut(4) {
                        pixel.swap(0, 2);
                    }
                    encoder.write(frame.as_raw(), (at.as_nanos() / 100) as i64)?;
                    #[cfg(windows)]
                    mixer.flush(encoder, elapsed)?;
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
impl Board {
    fn begin_recording(&mut self, ui: &mut Ui<'_>) -> Result<()> {
        self.media.rec = Some(Recording::launch(self, ui.waker())?);
        if self.primary == Tool::Record {
            self.commit_text();
            self.focused.clear();
            self.tool = Tool::Move;
            // Keep the crop adjustable until the user actually starts.
            self.dock.through |= self.media.through_on_start;
        }
        Ok(())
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
        if self.media.closing.is_some() {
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
            let _ = rec.submit.send(Message::End(rec.elapsed()));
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
    pub(super) fn publish_recording(&mut self, movie: Movie, path: Option<PathBuf>) -> Result<()> {
        let Some(mut target) = path else {
            self.media.exit = self.primary == Tool::Record;
            return Ok(());
        };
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
        self.media.exit = self.primary == Tool::Record;
        self.media.published = Some(target);
        Ok(())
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
        if let Some(closing) = &self.media.closing {
            if !closing.worker.is_finished() {
                ui.request_repaint_after(Duration::from_millis(32));
                return;
            }
            let closing = self.media.closing.take().unwrap();
            if let Err(e) = self.finish_recording(ui, closing) {
                self.copy_error = Some(tr(&e.to_string()).to_owned());
            }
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
                Ok(bg) => {
                    rec.awaiting = false;
                    if !rec.paused()
                        && let Some(mut pixels) = self.recording_frame(bg)
                    {
                        #[cfg(unix)]
                        if rec.first_frame {
                            // Align both clocks with the first accepted frame.
                            // Installer checks, driver startup and permissions
                            // are preparation, never video presentation time.
                            rec.first_frame = false;
                            rec.elapsed = Duration::ZERO;
                            rec.start = Some(Instant::now());
                        }
                        let when = rec.elapsed();
                        if !cfg!(target_os = "linux")
                            && self.primary == Tool::Record
                            && self.media.include_toolbar
                        {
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
                        self.media.hud.composite(&mut pixels);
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
            let wait = rec.period.saturating_sub(rec.last.elapsed());
            if wait.is_zero() {
                rec.last = Instant::now();
                rec.awaiting = rec
                    .submit
                    .send(Message::Next(self.live || self.primary == Tool::Record))
                    .is_ok();
                ui.request_repaint_after(rec.period);
            } else {
                ui.request_repaint_after(wait);
            }
        }
        self.media.rec = Some(rec);
    }
}
