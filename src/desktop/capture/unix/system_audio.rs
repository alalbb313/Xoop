//! System playback is independent of the microphone. ScreenCaptureKit
//! supplies stereo PCM without requiring a virtual loopback device.
//! Spool to a private, unlinked file in the recording directory so a slow
//! video encoder cannot block the system's real-time audio callback.
use super::*;
use objc2::{
    AnyThread, DefinedClass, define_class, extern_protocol,
    runtime::{NSObject, NSObjectProtocol},
};
use std::{
    fs::File,
    io::{Seek, Write},
    path::{Path, PathBuf},
    process::Stdio,
};

#[repr(C)]
struct Format {
    rate: f64,
    format: u32,
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}
#[repr(C)]
struct Buffer {
    channels: u32,
    bytes: u32,
    data: *mut f32,
}
#[repr(C)]
struct Stereo {
    count: u32,
    planes: [Buffer; 2],
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMSampleBufferGetNumSamples(buf: *const c_void) -> isize;
    fn CMSampleBufferGetFormatDescription(buf: *const c_void) -> *const c_void;
    fn CMAudioFormatDescriptionGetStreamBasicDescription(desc: *const c_void) -> *const Format;
    fn CMSampleBufferCopyPCMDataIntoAudioBufferList(
        buf: *const c_void,
        offset: i32,
        frames: i32,
        out: *mut Stereo,
    ) -> i32;
}

struct Samples {
    file: File,
    paused: bool,
    failed: bool,
}
impl Samples {
    unsafe fn push(&mut self, buf: *const c_void) -> Option<()> {
        // SAFETY: this is a borrowed audio CMSampleBuffer from the stream.
        // Confirm sample type, size and plane count before copying.
        let count = unsafe { CMSampleBufferGetNumSamples(buf) };
        if count == 0 {
            return Some(());
        }
        if !(1..=48000).contains(&count) {
            return None;
        }
        let desc = unsafe { CMSampleBufferGetFormatDescription(buf) };
        if desc.is_null() {
            return None;
        }
        let fmt = unsafe { CMAudioFormatDescriptionGetStreamBasicDescription(desc).as_ref() }?;
        if fmt.rate != 48000.
            || fmt.format != u32::from_be_bytes(*b"lpcm")
            || fmt.flags & 1 == 0
            || fmt.bits != 32
            || fmt.channels != 2
        {
            return None;
        }
        let planar = fmt.flags & (1 << 5) != 0;
        let size = count as usize;
        let mut samples = vec![0f32; size * 2];
        let data = samples.as_mut_ptr();
        let mut buffers = Stereo {
            count: if planar { 2 } else { 1 },
            planes: [
                Buffer {
                    channels: if planar { 1 } else { 2 },
                    bytes: (size * if planar { 4 } else { 8 }) as u32,
                    data,
                },
                Buffer {
                    channels: 1,
                    bytes: (size * 4) as u32,
                    data: data.wrapping_add(size),
                },
            ],
        };
        if unsafe {
            CMSampleBufferCopyPCMDataIntoAudioBufferList(buf, 0, count as i32, &mut buffers)
        } != 0
        {
            return None;
        }
        let mut pcm = Vec::with_capacity(size * 4);
        for i in 0..size {
            let frame = if planar {
                [samples[i], samples[size + i]]
            } else {
                [samples[2 * i], samples[2 * i + 1]]
            };
            for sample in frame {
                pcm.extend_from_slice(&((sample * 32767.) as i16).to_le_bytes());
            }
        }
        self.file.write_all(&pcm).ok()
    }
}

extern_protocol!(
    unsafe trait SCStreamOutput: NSObjectProtocol {}
);
define_class!(
    #[unsafe(super=NSObject)]
    #[ivars=Mutex<Samples>]
    struct XoopAudioOutput;
    unsafe impl NSObjectProtocol for XoopAudioOutput {}
    unsafe impl SCStreamOutput for XoopAudioOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn output(&self,_stream:&AnyObject,buf:*const c_void,kind:isize) {
            if kind!=1 || buf.is_null(){return}
            let mut s=self.ivars().lock().unwrap_or_else(|e|e.into_inner());
            if !s.paused && !s.failed {
                s.failed=unsafe{s.push(buf)}.is_none();
            }
        }
    }
);

pub(in crate::desktop::capture) struct SystemAudio {
    stream: Retained<AnyObject>,
    sink: Retained<XoopAudioOutput>,
    movie: PathBuf,
    mic: bool,
}
impl SystemAudio {
    pub(in crate::desktop::capture) fn start(movie: &Path, mic: bool) -> Result<Self> {
        ensure!(
            CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess(),
            "请在系统设置中允许 Xoop 录制屏幕"
        );
        let file = tempfile::tempfile_in(movie.parent().context("录屏目录无效")?)?;
        autoreleasepool(|_| unsafe {
            let display = monitors().into_iter().next().context("未找到显示器")?;
            let part = parts(display)?.remove(0);
            let config = &*part.config;
            // Do not register any video output on this stream.
            let _: () = msg_send![config,setWidth:2usize];
            let _: () = msg_send![config,setHeight:2usize];
            let _: () = msg_send![config,setCapturesAudio:true];
            let _: () = msg_send![config,setChannelCount:2isize];
            let _: () = msg_send![config,setSampleRate:48000isize];
            let alloc: objc2::rc::Allocated<AnyObject> = msg_send![class!(SCStream), alloc];
            let stream: Retained<AnyObject> = msg_send![alloc,initWithFilter:&*part.filter,configuration:config,delegate:ptr::null::<AnyObject>()];
            let alloc = XoopAudioOutput::alloc().set_ivars(Mutex::new(Samples {
                file,
                paused: false,
                failed: false,
            }));
            let sink: Retained<XoopAudioOutput> = msg_send![super(alloc), init];
            let ok: bool = msg_send![&*stream,addStreamOutput:&*sink,type:1isize,sampleHandlerQueue:ptr::null::<AnyObject>(),error:ptr::null_mut::<*mut AnyObject>()];
            ensure!(ok, "无法录制系统声音");
            let audio = Self {
                stream,
                sink,
                movie: movie.into(),
                mic,
            };
            let (send, recv) = std::sync::mpsc::sync_channel(1);
            let started = block2::RcBlock::new(move |error: *mut AnyObject| {
                let _ = send.send(error.is_null());
            });
            let _: () = msg_send![&*audio.stream,startCaptureWithCompletionHandler:&*started];
            ensure!(
                recv.recv_timeout(std::time::Duration::from_secs(5))?,
                "无法录制系统声音"
            );
            Ok(audio)
        })
    }

    pub(in crate::desktop::capture) fn pause(&self, pause: bool) {
        self.sink
            .ivars()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .paused = pause;
    }

    pub(in crate::desktop::capture) fn finish(self) -> Result<()> {
        let (movie, mic) = (self.movie.clone(), self.mic);
        let file = {
            let mut s = self.sink.ivars().lock().unwrap_or_else(|e| e.into_inner());
            s.paused = true;
            ensure!(
                !s.failed && s.file.metadata()?.len() > 0,
                "系统声音录制失败"
            );
            s.file.try_clone()?
        };
        drop(self);
        Self::mux(movie, mic, file)
    }

    fn mux(movie: PathBuf, mic: bool, mut file: File) -> Result<()> {
        file.rewind()?;
        let temp = tempfile::NamedTempFile::new_in(movie.parent().context("录屏目录无效")?)?;
        let mut cmd = crate::desktop::runtime::ffmpeg::command()?;
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
            .arg(&movie)
            .args([
                "-f", "s16le", "-ar", "48000", "-ac", "2", "-i", "pipe:0", "-map", "0:v:0",
            ]);
        if mic {
            cmd.args([
                "-filter_complex",
                "[0:a][1:a]amix=inputs=2:duration=longest,apad[out]",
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
            .stdin(Stdio::from(file))
            .output()?;
        ensure!(output.status.success(), "系统声音合成失败");
        temp.persist(movie)?;
        Ok(())
    }
}
impl Drop for SystemAudio {
    fn drop(&mut self) {
        unsafe {
            let done = block2::RcBlock::new(|_error: *mut AnyObject| {});
            let _: () = msg_send![&*self.stream,stopCaptureWithCompletionHandler:&*done];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Requires FFmpeg with lavfi and H.264 support"]
    fn muxes_synthetic_playback_with_and_without_a_second_audio_track() -> Result<()> {
        // Never start ScreenCaptureKit, query a microphone or read user data.
        // The second audio track simulates a microphone using empty samples.
        let dir = tempfile::Builder::new()
            .prefix("xoop-audio")
            .tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        for mic in [false, true] {
            let movie = dir.path().join(format!("test-{mic}.mp4"));
            let mut input = crate::desktop::runtime::ffmpeg::command()?;
            input.args([
                "-nostdin",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=s=160x90:r=24",
            ]);
            if mic {
                input.args([
                    "-f",
                    "lavfi",
                    "-i",
                    "anullsrc=r=48000:cl=stereo",
                    "-c:a",
                    "aac",
                ]);
            }
            assert!(
                input
                    .args(["-c:v", "libx264", "-t", "1"])
                    .arg(&movie)
                    .status()?
                    .success()
            );
            let mut pcm = tempfile::tempfile_in(dir.path())?;
            pcm.write_all(&vec![0; 48000 * 4])?;
            SystemAudio::mux(movie.clone(), mic, pcm)?;
            let bytes = std::fs::read(movie)?;
            for entry in [b"avc1", b"mp4a", b"mdat", b"moov"] {
                assert!(bytes.windows(4).any(|s| s == entry));
            }
        }
        Ok(())
    }
}
