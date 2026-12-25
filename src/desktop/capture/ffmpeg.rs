//! Unix MP4 export uses one FFmpeg process per requested recording. Only
//! raw pixels cross stdin, and only the user-selected audio sources open.
use super::{Capture, MAX_BYTES, MAX_DURATION, Quality};
use crate::desktop::runtime::ffmpeg;
use anyhow::{Context, Result, ensure};
use std::{
    cell::{Cell, RefCell},
    io::Write,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender},
    time::Instant,
};

pub(crate) fn hevc_warning() -> Option<&'static str> {
    (!ffmpeg::supports_hevc()).then_some("本机不可用")
}

#[cfg(target_os = "linux")]
fn audio_inputs(cmd: &mut Command, system: bool, mic: bool) {
    if system {
        // PulseAudio and PipeWire-Pulse resolve the default sink monitor
        // themselves, including on desktops with no pactl executable.
        cmd.args([
            "-thread_queue_size",
            "64",
            "-f",
            "pulse",
            "-i",
            "@DEFAULT_MONITOR@",
        ]);
    }
    if mic {
        cmd.args(["-thread_queue_size", "64", "-f", "pulse", "-i", "default"]);
    }
}

#[cfg(target_os = "macos")]
fn audio_inputs(cmd: &mut Command, _system: bool, mic: bool) {
    if mic {
        cmd.args([
            "-thread_queue_size",
            "64",
            "-f",
            "avfoundation",
            "-i",
            ":default",
        ]);
    }
}

pub(in crate::desktop) struct Encoder {
    child: RefCell<Child>,
    #[cfg(target_os = "macos")]
    playback: Option<super::unix::SystemAudio>,
    paused: Cell<bool>,
    samples: Cell<u64>,
    bytes: usize,
    fps: u32,
}

impl Encoder {
    pub(in crate::desktop) fn with_sources(
        path: &Path,
        w: usize,
        h: usize,
        system: bool,
        mic: bool,
        quality: Quality,
    ) -> Result<Self> {
        ensure!(
            w > 0 && h > 0 && w.saturating_mul(h) <= 64_000_000,
            "截图区域大小无效"
        );
        let mut cmd = ffmpeg::command()?;
        cmd.args([
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "bgra",
            "-video_size",
        ])
        .arg(format!("{w}x{h}"))
        .arg("-framerate")
        .arg(quality.fps.to_string())
        .args(["-i", "pipe:0"]);
        #[cfg(target_os = "macos")]
        let playback = system
            .then(|| super::unix::SystemAudio::start(path, mic))
            .transpose()?;
        #[cfg(target_os = "macos")]
        let system = false;
        audio_inputs(&mut cmd, system, mic);
        if system && mic {
            cmd.args([
                "-filter_complex",
                "[1:a][2:a]amix=inputs=2:duration=shortest[mixed]",
                "-map",
                "0:v:0",
                "-map",
                "[mixed]",
            ]);
        }
        if system || mic {
            cmd.args(["-c:a", "aac", "-shortest"]);
        } else {
            cmd.arg("-an");
        }
        cmd.args([
            "-vf",
            "pad=ceil(iw/2)*2:ceil(ih/2)*2",
            "-pix_fmt",
            "yuv420p",
        ]);
        let hw = cfg!(target_os = "macos") && quality.hardware;
        if hw {
            cmd.args([
                "-c:v",
                if quality.hevc {
                    "hevc_videotoolbox"
                } else {
                    "h264_videotoolbox"
                },
                "-allow_sw",
                "1",
                "-b:v",
            ])
            .arg(quality.bitrate(w as u32, h as u32).to_string());
        } else {
            cmd.args([
                "-c:v",
                if quality.hevc { "libx265" } else { "libx264" },
                "-preset",
                "veryfast",
                "-crf",
            ])
            .arg(quality.quantizer().0.to_string());
        }
        if quality.hevc {
            cmd.args(["-tag:v", "hvc1"]);
        }
        // This is always a private, pre-created tempfile in the destination
        // directory or a new file under the recording's own temporary folder.
        let child = cmd
            .args(["-movflags", "+faststart", "-f", "mp4", "-y"])
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("录屏启动失败")?;
        Ok(Self {
            child: RefCell::new(child),
            #[cfg(target_os = "macos")]
            playback,
            paused: Cell::new(false),
            samples: Cell::new(0),
            bytes: w * h * 4,
            fps: quality.fps,
        })
    }

    pub(in crate::desktop) fn pause(&self, pause: bool) -> Result<()> {
        if self.paused.get() == pause {
            return Ok(());
        }
        let mut process = self.child.borrow_mut();
        ensure!(process.try_wait()?.is_none(), "MP4 编码失败");
        // SAFETY: this is our own unreaped child process.
        let status = unsafe {
            libc::kill(
                process.id() as i32,
                if pause { libc::SIGSTOP } else { libc::SIGCONT },
            )
        };
        ensure!(status == 0, "MP4 编码失败");
        #[cfg(target_os = "macos")]
        if let Some(output) = &self.playback {
            output.pause(pause);
        }
        self.paused.set(pause);
        Ok(())
    }

    pub(in crate::desktop) fn write(&self, bgra: &[u8], timestamp: i64) -> Result<()> {
        ensure!(self.bytes == bgra.len(), "截图尺寸无效");
        let mut child = self.child.borrow_mut();
        let writer = child.stdin.as_mut().context("MP4 编码失败")?;
        // Fractional frames round once against the start of the recording;
        // stalls and missed display ticks never speed up playback.
        let target = ((timestamp.max(0) as u64)
            .saturating_mul(self.fps.into())
            .saturating_add(5_000_000))
            / 10_000_000
            + 1;
        let count = target
            .saturating_sub(self.samples.get())
            .min(u64::from(self.fps) * 5);
        for _ in 0..count {
            writer.write_all(bgra).context("MP4 编码失败")?;
        }
        self.samples.set(target.max(self.samples.get()));
        Ok(())
    }

    pub(in crate::desktop) fn finish(mut self) -> Result<()> {
        self.pause(false)?;
        #[cfg(target_os = "macos")]
        if let Some(output) = &self.playback {
            output.pause(true);
        }
        let process = self.child.get_mut();
        drop(process.stdin.take());
        ensure!(process.wait()?.success(), "MP4 编码失败");
        #[cfg(target_os = "macos")]
        if let Some(output) = self.playback.take() {
            output.finish()?;
        }
        Ok(())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let child = self.child.get_mut();
        if child.try_wait().ok().flatten().is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(super) fn run(
    capture: &mut Capture,
    path: &Path,
    quality: Quality,
    stop: Receiver<()>,
    started: SyncSender<()>,
) -> Result<()> {
    let temp = tempfile::Builder::new()
        .suffix(".mp4")
        .tempfile_in(path.parent().context("录屏目录无效")?)?
        .into_temp_path();
    let [w, h] = capture.output;
    let encoder = Encoder::with_sources(&temp, w as usize, h as usize, false, false, quality)?;
    let start = Instant::now();
    let mut first = Some(started);
    let limited = loop {
        let now = Instant::now();
        let mut pixels = capture.frame()?;
        for px in pixels.as_mut().chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        encoder.write(
            pixels.as_raw(),
            (now.duration_since(start).as_nanos() / 100) as i64,
        )?;
        if let Some(ready) = first.take() {
            ready.send(())?;
        }
        if start.elapsed() >= MAX_DURATION || temp.metadata()?.len() >= MAX_BYTES {
            break true;
        }
        if !matches!(
            stop.recv_timeout(quality.interval().saturating_sub(now.elapsed())),
            Err(RecvTimeoutError::Timeout)
        ) {
            break false;
        }
    };
    encoder.finish()?;
    temp.persist_noclobber(path)?;
    ensure!(!limited, "已达到录屏上限，已保存录制部分");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[test]
    fn playback_uses_the_monitor_and_only_opens_the_microphone_when_selected() {
        for (system, mic, expected) in [
            (true, false, vec!["@DEFAULT_MONITOR@"]),
            (false, true, vec!["default"]),
            (true, true, vec!["@DEFAULT_MONITOR@", "default"]),
            (false, false, vec![]),
        ] {
            let mut cmd = Command::new("ffmpeg");
            audio_inputs(&mut cmd, system, mic);
            let args = cmd
                .get_args()
                .map(|arg| arg.to_str().unwrap())
                .collect::<Vec<_>>();
            let inputs = args
                .windows(2)
                .filter_map(|pair| (pair[0] == "-i").then_some(pair[1]))
                .collect::<Vec<_>>();
            assert_eq!(inputs, expected);
        }
    }

    #[test]
    #[ignore = "Requires FFmpeg with H.264 support"]
    fn native_mp4_encodes_synthetic_frames_without_capturing_the_screen() {
        let dir = tempfile::Builder::new()
            .prefix("xoop-mp4")
            .tempdir_in(env!("CARGO_MANIFEST_DIR"))
            .unwrap();
        let path = dir.path().join("frames.mp4");
        let encoder =
            Encoder::with_sources(&path, 161, 91, false, false, Quality::video(0, 0)).unwrap();
        for n in 0..12 {
            let rgba = [n * 5, 120, 190, 255].repeat(161 * 91);
            encoder
                .write(&rgba, i64::from(n) * 10_000_000 / 24)
                .unwrap();
        }
        encoder.finish().unwrap();
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|s| s == b"mdat"));
        assert!(bytes.windows(4).any(|s| s == b"moov"));
    }
}
