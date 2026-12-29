//! MP4 using the installed Windows H.264 or HEVC encoder. Keep COM, GDI,
//! the sink and its buffers on one worker. No frames are queued by Xoop.
use super::{Capture, MAX_BYTES, MAX_DURATION, Quality, quality::Codec};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::{CStr, c_void},
    path::Path,
    ptr::null_mut,
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    },
    core::{GUID, HRESULT, HSTRING, Interface},
};
use windows_sys::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    w,
};

const UNAVAILABLE: &str = "系统不支持 MP4 录制，请改用 GIF";
const FAILED: &str = "MP4 编码失败";

pub(super) fn run(
    capture: &mut Capture,
    path: &Path,
    quality: Quality,
    stop: Receiver<()>,
    started: SyncSender<()>,
) -> Result<()> {
    // Close our handle before the sink opens its own exclusive file.
    let temp = tempfile::Builder::new()
        .suffix(".mp4")
        .tempfile_in(path.parent().context("录屏目录无效")?)?
        .into_temp_path();
    let [w, h] = capture.output;
    let encoder =
        Encoder::with_audio(&temp, w as usize, h as usize, false, quality).context(UNAVAILABLE)?;
    encoder.write(capture.bgra()?, 0).context(UNAVAILABLE)?;
    let result = record(capture, &encoder, &temp, stop, started);
    encoder.finish().context(FAILED)?;
    temp.persist_noclobber(path)?;
    result
}

fn record(
    capture: &mut Capture,
    encoder: &Encoder,
    path: &Path,
    stop: Receiver<()>,
    started: SyncSender<()>,
) -> Result<()> {
    let start = Instant::now();
    started.send(())?;
    let mut last = start;
    let mut check = start;
    while let Err(RecvTimeoutError::Timeout) =
        stop.recv_timeout(encoder.quality.interval().saturating_sub(last.elapsed()))
    {
        last = Instant::now();
        let elapsed = last.duration_since(start);
        if check.elapsed() >= Duration::from_secs(1) {
            check = last;
            ensure!(
                elapsed < MAX_DURATION && path.metadata()?.len() < MAX_BYTES,
                "已达到录屏上限，已保存录制部分"
            );
        }
        // Keep real time on slow machines instead of playing late frames faster.
        encoder
            .write(capture.bgra()?, (elapsed.as_nanos() / 100) as i64)
            .context(FAILED)?;
    }
    Ok(())
}

// Media Foundation is optional on Windows N/Server. Resolve the required
// factories/lifecycle functions, using System32 exclusively, so missing
// components do not prevent the entire Xoop client from launching.
struct Module(HMODULE);
impl Module {
    fn load(name: *const u16) -> Result<Self> {
        let handle = unsafe { LoadLibraryExW(name, null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        ensure!(!handle.is_null(), UNAVAILABLE);
        Ok(Self(handle))
    }

    // SAFETY: T must be the exact Win32 ABI signature of this export.
    unsafe fn function<T: Copy>(&self, name: &CStr) -> Result<T> {
        let addr = unsafe { GetProcAddress(self.0, name.as_ptr().cast()) }.context(UNAVAILABLE)?;
        Ok(unsafe { std::mem::transmute_copy(&addr) })
    }
}
impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

type Out = *mut *mut c_void;
type Factory = unsafe extern "system" fn(Out) -> HRESULT;
type MakeAttributes = unsafe extern "system" fn(Out, u32) -> HRESULT;
type MakeBuffer = unsafe extern "system" fn(u32, Out) -> HRESULT;
type MakeWriter = unsafe extern "system" fn(*const u16, *mut c_void, *mut c_void, Out) -> HRESULT;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type EnumTransforms = unsafe extern "system" fn(
    GUID,
    u32,
    *const MFT_REGISTER_TYPE_INFO,
    *const MFT_REGISTER_TYPE_INFO,
    *mut *mut Option<IMFActivate>,
    *mut u32,
) -> HRESULT;

// Probe on the settings worker, never the UI thread. Keep MF optional so
// Windows N systems without the Media Feature Pack can still start Xoop.
pub(crate) fn hevc_warning() -> Option<&'static str> {
    let Ok(media) = Media::start() else {
        return Some("本机不可用");
    };
    // SAFETY: EnumTransforms is the ABI of MFTEnumEx. Each activation
    // object must be released before freeing the COM-allocated array.
    let enumerate: EnumTransforms = unsafe { media._platform.function(c"MFTEnumEx").ok()? };
    let hevc = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_HEVC,
    };
    let available = |category, input, output| unsafe {
        let mut entries: *mut Option<IMFActivate> = null_mut();
        let mut count = 0;
        if enumerate(
            category,
            MFT_ENUM_FLAG_ALL.0 as u32,
            input,
            output,
            &mut entries,
            &mut count,
        )
        .is_err()
            || entries.is_null()
        {
            return false;
        }
        let entries_slice = std::slice::from_raw_parts_mut(entries, count as usize);
        for entry in entries_slice {
            drop(entry.take());
        }
        windows::Win32::System::Com::CoTaskMemFree(Some(entries.cast()));
        count > 0
    };
    if !available(MFT_CATEGORY_VIDEO_ENCODER, std::ptr::null(), &hevc) {
        Some("本机不可用")
    } else if !available(MFT_CATEGORY_VIDEO_DECODER, &hevc, std::ptr::null()) {
        Some("本机无法播放")
    } else {
        None
    }
}

struct Media {
    make_type: Factory,
    make_attributes: MakeAttributes,
    make_buffer: MakeBuffer,
    make_sample: Factory,
    make_writer: MakeWriter,
    shutdown: Shutdown,
    _readwrite: Module,
    _platform: Module,
    _com: Apartment,
}

impl Media {
    fn start() -> Result<Self> {
        // Signatures above match the windows crate's generated MF bindings.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let com = Apartment;
            let platform = Module::load(w!("mfplat.dll"))?;
            let readwrite = Module::load(w!("mfreadwrite.dll"))?;
            let startup: Startup = platform.function(c"MFStartup")?;
            let shutdown: Shutdown = platform.function(c"MFShutdown")?;
            let make_type = platform.function(c"MFCreateMediaType")?;
            let make_attributes = platform.function(c"MFCreateAttributes")?;
            let make_sample = platform.function(c"MFCreateSample")?;
            let make_buffer = platform.function(c"MFCreateMemoryBuffer")?;
            let make_writer = readwrite.function(c"MFCreateSinkWriterFromURL")?;
            startup(MF_VERSION, MFSTARTUP_NOSOCKET).ok()?;
            Ok(Self {
                make_type,
                make_attributes,
                make_buffer,
                make_sample,
                make_writer,
                shutdown,
                _readwrite: readwrite,
                _platform: platform,
                _com: com,
            })
        }
    }

    fn video(&self, subtype: &GUID, w: u32, h: u32, fps: u32) -> Result<IMFMediaType> {
        let pair = |a: u32, b: u32| ((a as u64) << 32) | b as u64;
        unsafe {
            let media: IMFMediaType = create(|out| (self.make_type)(out))?;
            media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            media.SetGUID(&MF_MT_SUBTYPE, subtype)?;
            media.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            media.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
            media.SetUINT64(&MF_MT_FRAME_RATE, pair(fps, 1))?;
            media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
            Ok(media)
        }
    }
}
impl Drop for Media {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.shutdown)();
        }
    }
}

// SAFETY: the factory must transfer exactly one owned reference to T.
unsafe fn create<T: Interface>(factory: impl FnOnce(Out) -> HRESULT) -> Result<T> {
    let mut raw = null_mut();
    factory(&mut raw).ok()?;
    ensure!(!raw.is_null(), FAILED);
    Ok(unsafe { T::from_raw(raw) })
}

// The sink may silently fall back to software even with hardware enabled.
// Look at the transform it actually inserted, excluding colour converters.
fn hardware_encoder(writer: &IMFSinkWriter, stream: u32) -> bool {
    let Ok(chain) = writer.cast::<IMFSinkWriterEx>() else {
        return false;
    };
    // SAFETY: both out parameters live through each call. windows-rs owns
    // the returned references and releases them on every exit path.
    unsafe {
        for index in 0..u32::MAX {
            let mut kind = GUID::zeroed();
            let mut transform = None;
            if chain
                .GetTransformForStream(stream, index, Some(&mut kind), &mut transform)
                .is_err()
            {
                break;
            }
            if kind == MFT_CATEGORY_VIDEO_ENCODER {
                return transform
                    .and_then(|encoder| encoder.GetAttributes().ok())
                    .is_some_and(|attrs| {
                        attrs
                            .GetStringLength(&MFT_ENUM_HARDWARE_URL_Attribute)
                            .is_ok()
                    });
            }
        }
    }
    false
}

// The sink negotiates the encoder when the input type is assigned. Optional
// codec settings must be applied at that point, before BeginWriting.
fn tune_encoder(
    writer: &IMFSinkWriter,
    stream: u32,
    quality: Quality,
    hardware: bool,
    bitrate: u32,
) {
    use windows::Win32::System::Variant::VARIANT;
    let mut raw = null_mut();
    // SAFETY: ICodecAPI::IID requests one owned reference to that interface.
    let api = unsafe {
        if writer
            .GetServiceForStream(stream, &GUID::zeroed(), &ICodecAPI::IID, &mut raw)
            .is_err()
            || raw.is_null()
        {
            return; // The negotiated output type already specifies a bitrate.
        }
        ICodecAPI::from_raw(raw)
    };
    let set = |key: &GUID, value: u32| unsafe { api.SetValue(key, &VARIANT::from(value)).is_ok() };
    let (qp, score) = quality.quantizer();
    if !hardware && quality.threads > 0 {
        set(&CODECAPI_AVEncNumWorkerThreads, u32::from(quality.threads));
    }
    set(
        &CODECAPI_AVEncCommonQualityVsSpeed,
        if hardware { 100 } else { 0 },
    );
    set(
        &CODECAPI_AVEncCommonRateControlMode,
        eAVEncCommonRateControlMode_Quality.0 as u32,
    );
    set(&CODECAPI_AVEncCommonQuality, score);
    set(
        &CODECAPI_AVEncCommonMaxBitRate,
        bitrate.saturating_mul(8).min(120_000_000),
    );
    let min = set(&CODECAPI_AVEncVideoMinQP, qp);
    let max = set(&CODECAPI_AVEncVideoMaxQP, qp);
    if !(min && max) && !hardware {
        // Microsoft's software H.264 transform can reject the QP limits.
        // Leave headroom for abrupt changes when dragging a window.
        let rate = bitrate.saturating_mul(3).min(120_000_000);
        set(
            &CODECAPI_AVEncCommonRateControlMode,
            eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32,
        );
        set(&CODECAPI_AVEncCommonMeanBitRate, rate);
        set(&CODECAPI_AVEncCommonBufferSize, rate);
    }
}

pub(in crate::desktop) struct Encoder {
    pub(in crate::desktop) hardware: bool,
    audio: Option<u32>,
    quality: Quality,
    // Drop the writer before MFShutdown, even on early returns.
    writer: IMFSinkWriter,
    media: Media,
    stream: u32,
    width: usize,
    height: usize,
}

impl Encoder {
    pub(in crate::desktop) fn with_audio(
        path: &Path,
        width: usize,
        height: usize,
        audio: bool,
        quality: Quality,
    ) -> Result<Self> {
        // If a driver advertises an unusable hardware transform, retry in
        // software before any frames have been submitted. Respect an explicit
        // HEVC request on both attempts.
        let result = quality.choose_codec(|codec| {
            let mut selected = quality;
            selected.codec = Some(codec);
            let open = |hardware| Self::open(path, width, height, audio, selected, hardware);
            if selected.hardware {
                open(true).or_else(|_| open(false))
            } else {
                open(false)
            }
        });
        if quality.codec == Some(Codec::Hevc) {
            result.context("无法启动 H.265 编码，请改用 H.264")
        } else {
            result
        }
    }

    fn open(
        path: &Path,
        width: usize,
        height: usize,
        audio: bool,
        quality: Quality,
        hardware: bool,
    ) -> Result<Self> {
        let media = Media::start()?;
        let path = HSTRING::from(path.as_os_str());
        let (w, h) = padded(width, height);
        let (w, h) = (w as u32, h as u32);
        unsafe {
            let attrs: IMFAttributes = create(|out| (media.make_attributes)(out, 1))?;
            attrs.SetUINT32(
                &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
                u32::from(hardware),
            )?;
            let writer: IMFSinkWriter =
                create(|out| (media.make_writer)(path.as_ptr(), null_mut(), attrs.as_raw(), out))?;
            let codec = if quality.codec == Some(Codec::Hevc) {
                MFVideoFormat_HEVC
            } else {
                MFVideoFormat_H264
            };
            let output = media.video(&codec, w, h, quality.fps)?;
            let bitrate = quality.bitrate(w, h);
            output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            let stream = writer.AddStream(&output)?;
            let input = media.video(&MFVideoFormat_NV12, w, h, quality.fps)?;
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w)?;
            input.SetUINT32(&MF_MT_SAMPLE_SIZE, w * h * 3 / 2)?;
            writer.SetInputMediaType(stream, &input, None)?;
            let hardware = hardware && hardware_encoder(&writer, stream);
            tune_encoder(&writer, stream, quality, hardware, bitrate);
            let audio = if audio {
                let output: IMFMediaType = create(|out| (media.make_type)(out))?;
                let input: IMFMediaType = create(|out| (media.make_type)(out))?;
                for ty in [&output, &input] {
                    ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    ty.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                    ty.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48000)?;
                    ty.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                }
                output.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
                output.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 16000)?;
                output.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
                input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
                input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
                input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192000)?;
                let audio = writer.AddStream(&output)?;
                writer.SetInputMediaType(audio, &input, None)?;
                Some(audio)
            } else {
                None
            };
            writer.BeginWriting()?;
            Ok(Self {
                writer,
                hardware,
                quality,
                audio,
                media,
                stream,
                width,
                height,
            })
        }
    }

    pub(in crate::desktop) fn audio(&self, pcm: &[i16], frame: u64) -> Result<()> {
        let Some(stream) = self.audio else {
            return Ok(());
        };
        let size = u32::try_from(std::mem::size_of_val(pcm))?;
        ensure!(pcm.len().is_multiple_of(2) && size > 0, FAILED);
        unsafe {
            let buffer: IMFMediaBuffer = create(|out| (self.media.make_buffer)(size, out))?;
            let mut dest = null_mut();
            buffer.Lock(&mut dest, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr().cast::<u8>(), dest, size as usize);
            buffer.Unlock()?;
            buffer.SetCurrentLength(size)?;
            let sample: IMFSample = create(|out| (self.media.make_sample)(out))?;
            sample.AddBuffer(&buffer)?;
            let timestamp = |n: u64| (n * 10_000_000 / 48000) as i64;
            sample.SetSampleTime(timestamp(frame))?;
            sample.SetSampleDuration(timestamp(frame + pcm.len() as u64 / 2) - timestamp(frame))?;
            self.writer.WriteSample(stream, &sample)?;
        }
        Ok(())
    }

    pub(in crate::desktop) fn write(&self, bgra: &[u8], timestamp: i64) -> Result<()> {
        self.write_video::<false>(bgra, timestamp)
    }

    pub(in crate::desktop) fn write_rgba(&self, rgba: &[u8], timestamp: i64) -> Result<()> {
        self.write_video::<true>(rgba, timestamp)
    }

    fn write_video<const RGBA: bool>(&self, pixels: &[u8], timestamp: i64) -> Result<()> {
        ensure!(pixels.len() == self.width * self.height * 4, FAILED);
        let (w, h) = padded(self.width, self.height);
        let size = (w * h * 3 / 2) as u32;
        unsafe {
            let buffer: IMFMediaBuffer = create(|out| (self.media.make_buffer)(size, out))?;
            let mut ptr = null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            // MFCreateMemoryBuffer allocates at least size bytes. No COM call
            // can reuse or release it until Unlock. Initialize before slicing.
            ptr.write_bytes(0, size as usize);
            let dst = std::slice::from_raw_parts_mut(ptr, size as usize);
            nv12::<RGBA>(pixels, self.width, self.height, dst);
            buffer.Unlock()?;
            buffer.SetCurrentLength(size)?;
            let sample: IMFSample = create(|out| (self.media.make_sample)(out))?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(timestamp)?;
            sample.SetSampleDuration(10_000_000 / self.quality.fps as i64)?;
            self.writer.WriteSample(self.stream, &sample)?;
        }
        Ok(())
    }

    pub(in crate::desktop) fn finish(self) -> Result<()> {
        unsafe {
            self.writer.Finalize()?;
        }
        Ok(())
    }
}

fn padded(width: usize, height: usize) -> (usize, usize) {
    (
        width.max(32).next_multiple_of(2),
        height.max(32).next_multiple_of(2),
    )
}

// BT.601 limited-range Y with one interleaved U/V pair per 2×2 block.
// Read the recorder's RGBA or native capture's BGRA directly. Repeat the
// last pixel at odd edges, never sample outside the selection.
fn nv12<const RGBA: bool>(pixels: &[u8], width: usize, height: usize, out: &mut [u8]) {
    let (w, h) = padded(width, height);
    let (luma, chroma) = out.split_at_mut(w * h);
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            let (mut rs, mut gs, mut bs) = (0, 0, 0);
            for row in [y, y + 1] {
                for col in [x, x + 1] {
                    let i = (row.min(height - 1) * width + col.min(width - 1)) * 4;
                    let r = pixels[i + if RGBA { 0 } else { 2 }] as i32;
                    let g = pixels[i + 1] as i32;
                    let b = pixels[i + if RGBA { 2 } else { 0 }] as i32;
                    luma[row * w + col] = (16 + ((66 * r + 129 * g + 25 * b + 128) >> 8)) as u8;
                    rs += r;
                    gs += g;
                    bs += b;
                }
            }
            let i = y / 2 * w + x;
            chroma[i] = (128 + ((-38 * rs - 74 * gs + 112 * bs + 512) >> 10)) as u8;
            chroma[i + 1] = (128 + ((112 * rs - 94 * gs - 18 * bs + 512) >> 10)) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv12_preserves_top_down_rows_and_repeats_odd_edges() {
        let (w, h) = padded(33, 35);
        assert_eq!((w, h), (34, 36));
        let mut pixels = vec![0; 33 * 35 * 4];
        pixels[33 * 34 * 4..].fill(255);
        let mut data = vec![0; w * h * 3 / 2];
        nv12::<false>(&pixels, 33, 35, &mut data);
        let (luma, uv) = data.split_at(w * h);
        assert!(luma[..w * 34].iter().all(|&y| y == 16));
        assert!(luma[w * 34..].iter().all(|&y| y == 235));
        assert!(uv.iter().all(|&v| v == 128));
    }

    #[test]
    fn nv12_red_uses_bgra_and_interleaved_uv() {
        let (w, h) = padded(1, 1);
        let mut data = vec![0; w * h * 3 / 2];
        nv12::<false>(&[0, 0, 255, 0], 1, 1, &mut data);
        assert_eq!(data[0], 82);
        assert!(data[w * h..].chunks_exact(2).all(|pair| pair == [90, 240]));
    }

    #[test]
    fn direct_rgba_matches_bgra_for_padded_and_even_frames() {
        for (width, height) in [(1, 1), (33, 35), (64, 48)] {
            let (w, h) = padded(width, height);
            let rgba: Vec<_> = (0..width * height)
                .flat_map(|i| [i as u8, (i / 2) as u8, (i * 43) as u8, 255])
                .collect();
            let mut bgra = rgba.clone();
            for pixel in bgra.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            let mut old = vec![0; w * h * 3 / 2];
            let mut new = vec![0; old.len()];
            nv12::<false>(&bgra, width, height, &mut old);
            nv12::<true>(&rgba, width, height, &mut new);
            assert_eq!(new, old);
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires Windows Media Foundation and the local H.264 encoder"]
    fn mp4_synthetic_native_encoder() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tmp = tempfile::Builder::new()
            .suffix(".mp4")
            .tempfile_in(dir.path())?
            .into_temp_path();
        let path = dir.path().join("synthetic.mp4");
        let quality = Quality::video(4, 0);
        let encoder = Encoder::with_audio(&tmp, 320, 240, false, quality)?;
        for i in 0..6 {
            let frame = [0, (i * 40) as u8, 255, 0].repeat(320 * 240);
            encoder.write(&frame, i * 10_000_000 / quality.fps as i64)?;
        }
        encoder.finish()?;
        tmp.persist_noclobber(&path)?;
        let bytes = std::fs::read(path)?;
        for tag in [b"ftyp", b"avc1", b"mdat", b"moov"] {
            assert!(bytes.windows(4).any(|s| s == tag));
        }
        assert!(!bytes.windows(4).any(|s| s == b"soun"));
        Ok(())
    }
}
