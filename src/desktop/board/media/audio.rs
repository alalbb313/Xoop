//! Audio stays on the MP4 encoder thread, in the same COM apartment as
//! Media Foundation. No devices are opened until the user enables them.
use super::*;
use std::collections::VecDeque;
use windows::Win32::{
    Media::Audio::*,
    System::Com::{CLSCTX_ALL, CoCreateInstance},
};

struct Input {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    queue: VecDeque<i16>,
}
impl Drop for Input {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}
impl Input {
    fn open(mic: bool) -> Result<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: 48000,
            nAvgBytesPerSec: 192000,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device =
                devices.GetDefaultAudioEndpoint(if mic { eCapture } else { eRender }, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
                | if mic { 0 } else { AUDCLNT_STREAMFLAGS_LOOPBACK };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok(Self {
                client,
                capture,
                queue: Default::default(),
            })
        }
    }
    fn pause(&mut self, pause: bool) -> Result<()> {
        self.queue.clear();
        unsafe {
            if pause {
                self.client.Stop()?;
                self.client.Reset()?;
            } else {
                self.client.Start()?;
            }
        }
        Ok(())
    }
    fn read(&mut self) -> Result<()> {
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let mut raw = std::ptr::null_mut();
                let (mut frames, mut flags) = (0, 0);
                self.capture
                    .GetBuffer(&mut raw, &mut frames, &mut flags, None, None)?;
                if frames == 0 {
                    self.capture.ReleaseBuffer(0)?;
                    break;
                }
                let n = frames as usize * 2;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || raw.is_null() {
                    self.queue.extend(std::iter::repeat_n(0, n));
                } else {
                    let bytes = std::slice::from_raw_parts(raw, n * 2);
                    self.queue.extend(
                        bytes
                            .chunks_exact(2)
                            .map(|p| i16::from_le_bytes([p[0], p[1]])),
                    );
                }
                self.capture.ReleaseBuffer(frames)?;
                let skip = self.queue.len().saturating_sub(48000);
                self.queue.drain(..skip);
            }
        }
        Ok(())
    }
}
#[derive(Default)]
pub(super) struct Mix {
    inputs: Vec<Input>,
    frame: u64,
}
impl Mix {
    pub fn new(system: bool, mic: bool) -> Result<Self> {
        let mut state = Self::default();
        for (enabled, input) in [(system, false), (mic, true)] {
            if enabled {
                state
                    .inputs
                    .push(Input::open(input).context("未找到音频设备")?);
            }
        }
        Ok(state)
    }
    pub fn pause(&mut self, pause: bool) -> Result<()> {
        for input in &mut self.inputs {
            input.pause(pause)?;
        }
        Ok(())
    }
    pub fn flush(&mut self, encoder: &capture::mp4::Encoder, elapsed: Duration) -> Result<()> {
        if self.inputs.is_empty() {
            return Ok(());
        }
        for input in &mut self.inputs {
            input.read()?;
        }
        let total = (elapsed.as_secs_f64() * 48000.) as u64;
        while self.frame < total {
            let count = (total - self.frame).min(4096);
            let mut pcm = vec![0i16; count as usize * 2];
            for input in &mut self.inputs {
                for sample in &mut pcm {
                    let Some(v) = input.queue.pop_front() else {
                        break;
                    };
                    *sample = sample.saturating_add(v)
                }
            }
            encoder.audio(&pcm, self.frame)?;
            self.frame += count;
        }
        Ok(())
    }
}
