//! Keep audio flowing independently of video stdin. Pausing discards PCM
//! instead of suspending an encoder with live audio in its input queues.
use super::*;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};
use tempfile::NamedTempFile;

const SAMPLES_PER_SECOND: u64 = 48_000;
const FRAME_BYTES: u64 = 4; // interleaved S16LE stereo

/// One gate per source. Open it on the first accepted video frame. If a
/// device suspends on silence, preserve that gap before the next samples.
pub(in crate::desktop::capture) struct Pcm {
    file: File,
    running: Option<Instant>,
    elapsed: Duration,
    frames: u64,
}

impl Pcm {
    pub(in crate::desktop::capture) fn new(file: File) -> Self {
        Self {
            file,
            running: None,
            elapsed: Duration::ZERO,
            frames: 0,
        }
    }
    pub(in crate::desktop::capture) fn pause(&mut self, pause: bool) {
        match (pause, self.running) {
            (true, Some(t)) => {
                self.elapsed += t.elapsed();
                self.running = None;
            }
            (false, None) => self.running = Some(Instant::now()),
            _ => {}
        }
    }
    #[cfg(target_os = "macos")]
    pub(in crate::desktop::capture) fn running(&self) -> bool {
        self.running.is_some()
    }
    pub(in crate::desktop::capture) fn push(&mut self, pcm: &[u8]) -> std::io::Result<()> {
        let Some(t) = self.running else { return Ok(()) };
        let expected =
            ((self.elapsed + t.elapsed()).as_micros() as u64 * SAMPLES_PER_SECOND) / 1_000_000;
        let count = pcm.len() as u64 / FRAME_BYTES;
        if expected > self.frames + count + SAMPLES_PER_SECOND / 4 {
            self.frames = expected - count;
            self.file.seek(SeekFrom::Start(self.frames * FRAME_BYTES))?;
        }
        self.file.write_all(pcm)?;
        self.frames += count;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn linux_input(backend: &Path, system: bool) -> Command {
    let mut cmd = Command::new(backend);
    match backend.file_name().and_then(|name| name.to_str()) {
        Some("parec") => {
            cmd.args([
                "--raw",
                "--format=s16le",
                "--channels=2",
                "--rate=48000",
                "--latency-msec=20",
            ]);
            if system {
                cmd.arg("--device=@DEFAULT_MONITOR@");
            }
        }
        Some("pw-record") => {
            cmd.args(["--format=s16", "--channels=2", "--rate=48000"]);
            if system {
                cmd.arg("--properties={ stream.capture.sink = true }");
            }
            cmd.arg("-");
        }
        _ => {
            cmd.args([
                "-nostdin",
                "-loglevel",
                "error",
                "-f",
                "pulse",
                "-i",
                if system {
                    "@DEFAULT_MONITOR@"
                } else {
                    "default"
                },
                "-ac",
                "2",
                "-ar",
                "48000",
                "-f",
                "s16le",
                "pipe:1",
            ]);
        }
    }
    cmd
}

fn input(system: bool, encoder: &Path) -> Command {
    #[cfg(target_os = "linux")]
    {
        // Portable FFmpeg distributions do not necessarily include libpulse.
        // Prefer the sound server's own client on a standard desktop.
        for name in ["parec", "pw-record"] {
            if let Some(path) = crate::desktop::unix::installed(name) {
                return linux_input(&path, system);
            }
        }
        linux_input(encoder, system)
    }
    #[cfg(target_os = "macos")]
    {
        debug_assert!(!system);
        let mut cmd = Command::new(encoder);
        cmd.args([
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "avfoundation",
            "-i",
            ":default",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-f",
            "s16le",
            "pipe:1",
        ]);
        cmd
    }
}

struct Device {
    child: Child,
    gate: Arc<Mutex<Pcm>>,
    reader: Option<JoinHandle<std::io::Result<()>>>,
    error: &'static str,
}

impl Device {
    fn open(file: File, system: bool, encoder: &Path) -> Result<Self> {
        let error = if system {
            "无法录制系统声音"
        } else {
            "无法录制麦克风"
        };
        let child = input(system, encoder)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context(error)?;
        let gate = Arc::new(Mutex::new(Pcm::new(file)));
        let mut device = Self {
            child,
            gate: gate.clone(),
            reader: None,
            error,
        };
        let mut output = device.child.stdout.take().context(error)?;
        device.reader = Some(thread::Builder::new().name("Xoop audio".into()).spawn(
            move || {
                // read_exact keeps frame boundaries even across short pipe reads.
                let mut chunk = [0; 480 * FRAME_BYTES as usize];
                loop {
                    match output.read_exact(&mut chunk) {
                        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                        result => result?,
                    }
                    gate.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(&chunk)?;
                }
                Ok(())
            },
        )?);
        Ok(device)
    }

    fn pause(&self, pause: bool) {
        self.gate
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pause(pause);
    }

    fn check(&self) -> Result<()> {
        ensure!(
            !self.reader.as_ref().is_some_and(|task| task.is_finished()),
            self.error
        );
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        let Some(reader) = self.reader.take() else {
            return Ok(());
        };
        self.pause(true);
        let active = self.child.try_wait()?.is_none();
        if active {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        reader.join().map_err(|_| anyhow::anyhow!(self.error))??;
        ensure!(active, self.error);
        Ok(())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // This also covers a failure to spawn the pipe reader.
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

enum Source {
    #[cfg(target_os = "macos")]
    Playback(crate::desktop::capture::unix::SystemAudio),
    Device(Device),
}

pub(super) struct Tracks {
    movie: std::path::PathBuf,
    encoder: std::path::PathBuf,
    tracks: Vec<(Source, NamedTempFile)>,
}

impl Tracks {
    pub(super) fn open(movie: &Path, system: bool, mic: bool, encoder: &Path) -> Result<Self> {
        let mut tracks = Vec::new();
        for (playback, enabled) in [(true, system), (false, mic)] {
            if !enabled {
                continue;
            }
            let file = NamedTempFile::new_in(movie.parent().context("录屏目录无效")?)?;
            let writer = file.reopen()?;
            #[cfg(target_os = "macos")]
            if playback {
                let output = crate::desktop::capture::unix::SystemAudio::start(writer)?;
                tracks.push((Source::Playback(output), file));
                continue;
            }
            tracks.push((
                Source::Device(Device::open(writer, playback, encoder)?),
                file,
            ));
        }
        Ok(Self {
            movie: movie.to_owned(),
            encoder: encoder.to_owned(),
            tracks,
        })
    }

    pub(super) fn pause(&self, pause: bool) {
        for (input, _) in &self.tracks {
            match input {
                #[cfg(target_os = "macos")]
                Source::Playback(out) => out.pause(pause),
                Source::Device(out) => out.pause(pause),
            }
        }
    }

    pub(super) fn check(&self) -> Result<()> {
        for (input, _) in &self.tracks {
            match input {
                #[cfg(target_os = "macos")]
                Source::Playback(out) => out.check()?,
                Source::Device(out) => out.check()?,
            }
        }
        Ok(())
    }

    pub(super) fn stop(&mut self) -> Result<Vec<NamedTempFile>> {
        self.pause(true);
        let mut audio = Vec::new();
        for (input, file) in self.tracks.drain(..) {
            match input {
                #[cfg(target_os = "macos")]
                Source::Playback(out) => out.check()?,
                Source::Device(mut out) => out.stop()?,
            }
            audio.push(file);
        }
        Ok(audio)
    }

    pub(super) fn mux(&self, audio: Vec<NamedTempFile>) -> Result<()> {
        if audio.is_empty() {
            return Ok(());
        }
        let temp = NamedTempFile::new_in(self.movie.parent().context("录屏目录无效")?)?;
        let mut cmd = Command::new(&self.encoder);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
            .arg(&self.movie);
        for file in &audio {
            // A sleeping playback source can legitimately produce no packet.
            // apad below extends one silent frame through the video duration.
            if file.as_file().metadata()?.len() == 0 {
                file.as_file().set_len(FRAME_BYTES)?;
            }
            cmd.args(["-f", "s16le", "-ar", "48000", "-ac", "2", "-i"])
                .arg(file.path());
        }
        cmd.args(["-map", "0:v:0"]);
        if audio.len() == 2 {
            cmd.args([
                "-filter_complex",
                "[1:a][2:a]amix=inputs=2:duration=longest:normalize=0,apad[out]",
                "-map",
                "[out]",
            ]);
        } else {
            cmd.args(["-map", "1:a:0", "-af", "apad"]);
        }
        let output = cmd
            .args([
                "-shortest",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                "-movflags",
                "+faststart",
                "-f",
                "mp4",
                "-y",
            ])
            .arg(temp.path())
            .stdin(Stdio::null())
            .output()?;
        ensure!(output.status.success(), "系统声音合成失败");
        temp.persist(&self.movie)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pcm_gate_discards_preroll_and_paused_samples() -> Result<()> {
        let file = NamedTempFile::new_in(env!("CARGO_MANIFEST_DIR"))?;
        let mut pcm = Pcm::new(file.reopen()?);
        pcm.push(&[1; 4])?;
        pcm.pause(false);
        pcm.push(&[2; 4])?;
        pcm.pause(true);
        pcm.push(&[3; 4])?;
        pcm.pause(false);
        pcm.push(&[4; 4])?;
        assert_eq!(std::fs::read(file.path())?, [2, 2, 2, 2, 4, 4, 4, 4]);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn playback_uses_sink_monitor_and_never_opens_default_microphone() {
        for (client, selector) in [
            ("parec", "--device=@DEFAULT_MONITOR@"),
            ("pw-record", "--properties={ stream.capture.sink = true }"),
            ("ffmpeg", "@DEFAULT_MONITOR@"),
        ] {
            for playback in [true, false] {
                let cmd = linux_input(Path::new(client), playback);
                assert_eq!(cmd.get_args().any(|arg| arg == selector), playback);
            }
        }
    }

    #[test]
    #[ignore = "Requires FFmpeg with lavfi and H.264 support"]
    fn muxes_synthetic_playback_with_and_without_a_second_audio_track() -> Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("xoop-audio")
            .tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        for mic in [false, true] {
            let movie = dir.path().join(format!("test-{mic}.mp4"));
            let mut input = ffmpeg::command()?;
            assert!(
                input
                    .args([
                        "-nostdin",
                        "-loglevel",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "color=s=160x90:r=24",
                        "-c:v",
                        "libx264",
                        "-t",
                        "1"
                    ])
                    .arg(&movie)
                    .status()?
                    .success()
            );
            let mut audio = vec![NamedTempFile::new_in(dir.path())?];
            if mic {
                let mut track = NamedTempFile::new_in(dir.path())?;
                track.write_all(&vec![0; 48_000 * 4])?;
                audio.push(track);
            }
            Tracks::open(&movie, false, false, Path::new(input.get_program()))?.mux(audio)?;
            let bytes = std::fs::read(movie)?;
            for entry in [b"avc1", b"mp4a", b"mdat", b"moov"] {
                assert!(bytes.windows(4).any(|s| s == entry));
            }
        }
        Ok(())
    }
}
