//! Video receives raw RGBA frames. Optional audio devices are drained
//! independently so that video backpressure cannot stall the sound server.
#[path = "ffmpeg/audio.rs"]
pub(super) mod audio;
use super::{Capture, MAX_BYTES, MAX_DURATION, Quality, quality::Codec};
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

// A system FFmpeg can lack VideoToolbox even on macOS. -allow_sw only
// helps if the wrapper itself exists. Resolve the writer before audio starts.
fn encoder_for(
    quality: Quality,
    videotoolbox: bool,
    encoders: Option<&str>,
    mut linux_encoder: impl FnMut(Codec) -> Option<&'static str>,
) -> Result<(Codec, &'static str, bool)> {
    let supports = |name| {
        encoders.is_none_or(|list| {
            list.lines()
                .any(|line| line.split_whitespace().nth(1) == Some(name))
        })
    };
    quality.choose_codec(|codec| {
        let (native, software) = match codec {
            Codec::Avc => ("h264_videotoolbox", "libx264"),
            Codec::Hevc => ("hevc_videotoolbox", "libx265"),
        };
        if videotoolbox && quality.hardware && supports(native) {
            Ok((codec, native, true))
        } else if quality.hardware
            && let Some(native) = linux_encoder(codec)
        {
            Ok((codec, native, true))
        } else if supports(software) {
            Ok((codec, software, false))
        } else if codec == Codec::Hevc {
            anyhow::bail!("无法启动 H.265 编码，请改用 H.264")
        } else {
            anyhow::bail!("系统不支持 MP4 录制，请改用 GIF")
        }
    })
}

fn video_output(
    cmd: &mut Command,
    name: &str,
    hardware: bool,
    quality: Quality,
    w: usize,
    h: usize,
) {
    if name.ends_with("_vaapi") {
        cmd.args(["-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2,format=nv12,hwupload"]);
    } else {
        cmd.args([
            "-vf",
            "pad=ceil(iw/2)*2:ceil(ih/2)*2",
            "-pix_fmt",
            "yuv420p",
        ]);
    }
    cmd.args(["-c:v", name]);
    if hardware {
        if name.ends_with("_videotoolbox") {
            cmd.args(["-allow_sw", "1"]);
        }
        cmd.arg("-b:v")
            .arg(quality.bitrate(w as u32, h as u32).to_string());
    } else {
        cmd.args(["-preset", "veryfast", "-crf"])
            .arg(quality.quantizer().0.to_string());
        if quality.threads > 0 {
            cmd.arg("-threads:v").arg(quality.threads.to_string());
            if name == "libx265" {
                // x265 creates a separate pool for wavefront processing.
                // Reserve one worker for frame encoding and bound that pool too.
                let pool = match quality.threads {
                    1 => "none".to_owned(),
                    n => (n - 1).to_string(),
                };
                cmd.arg("-x265-params")
                    .arg(format!("pools={pool}:frame-threads=1"));
            }
        }
    }
}

// Listing an encoder says nothing about an available driver or the
// selected size. Exercise one synthetic frame before opening any device.
#[cfg(target_os = "linux")]
fn linux_encoder(
    cmd: &mut Command,
    encoders: &str,
    codec: Codec,
    quality: Quality,
    w: usize,
    h: usize,
) -> Option<&'static str> {
    let (nvenc, vaapi) = match codec {
        Codec::Avc => ("h264_nvenc", "h264_vaapi"),
        Codec::Hevc => ("hevc_nvenc", "hevc_vaapi"),
    };
    let render = std::fs::read_dir("/dev/dri")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("renderD"))
        .map(|e| (vaapi, Some(e.path())))
        .take(4);
    for (name, device) in std::iter::once((nvenc, None))
        .filter(|_| Path::new("/dev/nvidia0").exists())
        .chain(render)
    {
        if !encoders
            .lines()
            .any(|l| l.split_whitespace().nth(1) == Some(name))
        {
            continue;
        }
        let mut probe = Command::new(cmd.get_program());
        probe.args(["-nostdin", "-loglevel", "error"]);
        if let Some(path) = &device {
            probe.arg("-vaapi_device").arg(path);
        }
        probe
            .args(["-f", "lavfi", "-i"])
            .arg(format!(
                "color=black:s={w}x{h}:r={},format=rgba",
                quality.fps
            ))
            .args(["-frames:v", "1", "-an"]);
        video_output(&mut probe, name, true, quality, w, h);
        let Ok(mut child) = probe
            .args(["-f", "null", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        let start = Instant::now();
        let ok = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) if start.elapsed() < std::time::Duration::from_secs(2) => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
            }
        };
        if ok {
            if let Some(path) = device {
                cmd.arg("-vaapi_device").arg(path);
            }
            return Some(name);
        }
    }
    None
}

pub(in crate::desktop) struct Encoder {
    pub(in crate::desktop) hardware: bool,
    child: RefCell<Child>,
    audio: audio::Tracks,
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
        let probe = Command::new(cmd.get_program())
            .args(["-nostdin", "-hide_banner", "-encoders"])
            .output()
            .ok()
            .filter(|o| o.status.success());
        let available = probe
            .as_ref()
            .and_then(|o| std::str::from_utf8(&o.stdout).ok());
        #[cfg(target_os = "linux")]
        let native = |codec| linux_encoder(&mut cmd, available?, codec, quality, w, h);
        #[cfg(target_os = "macos")]
        let native = |_| None;
        let (codec, encoder, hw) =
            encoder_for(quality, cfg!(target_os = "macos"), available, native)?;
        cmd.args([
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-video_size",
        ])
        .arg(format!("{w}x{h}"))
        .arg("-framerate")
        .arg(quality.fps.to_string())
        .args(["-i", "pipe:0"]);
        let audio = audio::Tracks::open(path, system, mic, Path::new(cmd.get_program()))?;
        cmd.arg("-an");
        video_output(&mut cmd, encoder, hw, quality, w, h);
        if codec == Codec::Hevc {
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
            hardware: hw,
            child: RefCell::new(child),
            audio,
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
        self.audio.check()?;
        self.audio.pause(pause || self.samples.get() == 0);
        self.paused.set(pause);
        Ok(())
    }

    pub(in crate::desktop) fn write(&self, rgba: &[u8], timestamp: i64) -> Result<()> {
        ensure!(self.bytes == rgba.len(), "截图尺寸无效");
        if self.paused.get() {
            return Ok(());
        }
        self.audio.check()?;
        if self.samples.get() == 0 {
            self.audio.pause(false);
        }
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
            writer.write_all(rgba).context("MP4 编码失败")?;
        }
        self.samples.set(target.max(self.samples.get()));
        Ok(())
    }

    pub(in crate::desktop) fn finish(mut self) -> Result<()> {
        let audio = self.audio.stop()?;
        let process = self.child.get_mut();
        drop(process.stdin.take());
        ensure!(process.wait()?.success(), "MP4 编码失败");
        self.audio.mux(audio)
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
        let pixels = capture.frame()?;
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

    #[test]
    fn select_an_available_writer_without_overriding_explicit_choices() {
        let mut quality = Quality::video(2, 0);
        let all = Some(" V..... h264_videotoolbox\n V..... libx264\n V..... libx265");
        assert_eq!(
            encoder_for(quality, true, all, |_| None).unwrap().1,
            "h264_videotoolbox"
        );
        assert_eq!(
            encoder_for(quality, false, all, |_| None).unwrap().1,
            "libx264"
        );
        assert_eq!(
            encoder_for(quality, false, all, |_| Some("h264_vaapi"))
                .unwrap()
                .1,
            "h264_vaapi"
        );
        let software = Some(" V..... libx264");
        assert_eq!(
            encoder_for(quality, true, software, |_| None).unwrap().1,
            "libx264"
        );
        quality.hardware = false;
        assert_eq!(
            encoder_for(quality, true, all, |_| panic!("hardware disabled"))
                .unwrap()
                .1,
            "libx264"
        );
        assert_eq!(
            encoder_for(quality, false, Some(" V..... libx265"), |_| None)
                .unwrap()
                .0,
            Codec::Hevc
        );
        quality.codec = Some(Codec::Hevc);
        assert!(encoder_for(quality, true, software, |_| None).is_err());
        assert!(encoder_for(quality, true, Some(" V..... hevc_videotoolbox"), |_| None).is_err());
    }

    #[test]
    fn explicit_worker_limits_are_only_applied_to_software_video() {
        let mut quality = Quality::video(2, 0);
        for (threads, hardware, name, limited) in [
            (0, false, "libx264", false),
            (4, true, "h264_videotoolbox", false),
            (4, false, "libx264", true),
            (4, false, "libx265", true),
        ] {
            quality.threads = threads;
            let mut cmd = Command::new("ffmpeg");
            video_output(&mut cmd, name, hardware, quality, 1920, 1080);
            let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
            assert_eq!(args.windows(2).any(|a| a == ["-threads:v", "4"]), limited);
            assert_eq!(args.contains(&"pools=3:frame-threads=1"), name == "libx265");
        }
    }

    #[test]
    fn hardware_arguments_are_specific_to_the_selected_device() {
        let quality = Quality::video(2, 0);
        for name in ["h264_videotoolbox", "h264_nvenc", "h264_vaapi"] {
            let mut cmd = Command::new("ffmpeg");
            video_output(&mut cmd, name, true, quality, 1920, 1080);
            let args = cmd
                .get_args()
                .map(|arg| arg.to_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(args.contains(&"-allow_sw"), name.ends_with("_videotoolbox"));
            assert_eq!(
                args.iter().any(|a| a.contains("hwupload")),
                name.ends_with("_vaapi")
            );
            assert!(args.contains(&"7962000"));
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
