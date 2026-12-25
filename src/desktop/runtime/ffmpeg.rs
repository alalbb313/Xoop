//! FFmpeg © the FFmpeg developers, https://ffmpeg.org/.
//! Prebuilt executables from the imageio-ffmpeg 0.8.2 release on PyPI:
//! https://pypi.org/project/imageio-ffmpeg/0.8.2/#files
//! The arm64 macOS binary is GPL-2.0-or-later. The Intel macOS and Linux
//! binaries are GPL-3.0-or-later. Only the named FFmpeg executable is used.
//! Both the PyPI archive hash and the extracted program hash are pinned.
use super::{Asset, Source, installed};
use crate::i18n::tr;
use anyhow::{Context, Result};
use std::{
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, TryRecvError},
    },
    thread,
};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const PACKAGE: Option<Asset> = Some(Asset {
    name: "ffmpeg",
    url: "https://files.pythonhosted.org/packages/dc/4d/6dd3d55215c69761ffcdd5042ac761cc8b70f2777f363e0e7850336523d0/imageio_ffmpeg-0.8.2-py3-none-macosx_12_0_arm64.whl",
    bytes: 22_625_837,
    sha256: "113f7c0b6ea4bbc67005ddb0d8b63ed27a35b01c13c79ea9c459442f627aa4f3",
    source: Source::Zip("imageio_ffmpeg/binaries/ffmpeg-macos-aarch64-v9.0"),
    output_bytes: 52_070_376,
    output_sha256: "591260c945d0eef150e3bf82b0ef988bd36a9cecc18ff05d6679617159f0a95e",
    executable: true,
});

#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
const PACKAGE: Option<Asset> = Some(Asset {
    name: "ffmpeg",
    url: "https://files.pythonhosted.org/packages/9a/ba/3fec33193ac1ac28eb1a096d753955fa1db6cb09affc9eb935f3f6abbb2f/imageio_ffmpeg-0.8.2-py3-none-macosx_10_13_x86_64.whl",
    bytes: 26_974_745,
    sha256: "f9cbd6416cf0238f0e94167d91b3326b22d4588eeae1fd788c2e7cac9fc0c7c5",
    source: Source::Zip("imageio_ffmpeg/binaries/ffmpeg-macos-x86_64-v9.0.2"),
    output_bytes: 80_827_688,
    output_sha256: "a45b462cf91ed89148ae218c4577e30896485d7a6792c3673bcf5f823fa01b63",
    executable: true,
});

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const PACKAGE: Option<Asset> = Some(Asset {
    name: "ffmpeg",
    url: "https://files.pythonhosted.org/packages/5d/14/3b70aad546d18016d41ab45f41046ea0ab857a9b353fdf12f3f07a7a6f15/imageio_ffmpeg-0.8.2-py3-none-manylinux_2_28_x86_64.whl",
    bytes: 67_998_765,
    sha256: "4749aa8d7c46c0c194373e97d0dba0b8cee66cd1c4fcea84a91ac37d46f79dc1",
    source: Source::Zip("imageio_ffmpeg/binaries/ffmpeg-linux-x86_64-v9.0.2"),
    output_bytes: 172_692_552,
    output_sha256: "0d709a0bed1a43f24cd2c420878c63afea4580671b6949ad19ed124572f3bc3d",
    executable: true,
});

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const PACKAGE: Option<Asset> = Some(Asset {
    name: "ffmpeg",
    url: "https://files.pythonhosted.org/packages/1f/bb/215ed2738b3bc7ecfd2021d6017fcecfdd596615ff2ee4316e04ddd34868/imageio_ffmpeg-0.8.2-py3-none-manylinux_2_28_aarch64.whl",
    bytes: 60_956_994,
    sha256: "adc2265a001ea60b92b11898c01e47a4d1f3ff8443d7d5992c8e907dbfe8da92",
    source: Source::Zip("imageio_ffmpeg/binaries/ffmpeg-linux-aarch64-v9.0.2"),
    output_bytes: 130_865_896,
    output_sha256: "0b0b5ac30495b4e07ce1321b8d58200f901f57782884a8b6b264c7528c2c9e77",
    executable: true,
});

#[cfg(not(all(
    any(target_os = "macos", target_os = "linux"),
    any(target_arch = "aarch64", target_arch = "x86_64")
)))]
const PACKAGE: Option<Asset> = None;

/// Local-only access for encoder workers, codec probes and final muxing.
/// Never download from a settings page or while recording audio / video.
pub(crate) fn command() -> Result<Command> {
    if let Some(path) = installed("ffmpeg") {
        return Ok(Command::new(path));
    }
    let package = PACKAGE.context("此平台暂无 FFmpeg 下载包")?;
    Ok(Command::new(package.obtain(false)?))
}

pub(crate) fn supports_hevc() -> bool {
    // All pinned builds include libx265. Avoid hashing an entire executable
    // just to draw the settings menu.
    let Some(path) = installed("ffmpeg") else {
        return PACKAGE.is_some();
    };
    Command::new(path)
        .args(["-hide_banner", "-encoders"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some_and(|o| {
            let codecs = String::from_utf8_lossy(&o.stdout);
            codecs.contains("libx265")
                || (cfg!(target_os = "macos") && codecs.contains("hevc_videotoolbox"))
                || hardware_hevc(&codecs)
        })
}

// The menu reports candidates only. The encoder worker probes the requested
// size, pixel format and device before starting an actual recording.
#[cfg(target_os = "linux")]
fn hardware_hevc(codecs: &str) -> bool {
    (codecs.contains("hevc_nvenc") && std::path::Path::new("/dev/nvidia0").exists())
        || (codecs.contains("hevc_vaapi")
            && std::fs::read_dir("/dev/dri").is_ok_and(|nodes| {
                nodes
                    .flatten()
                    .any(|e| e.file_name().to_string_lossy().starts_with("renderD"))
            }))
}

#[cfg(target_os = "macos")]
fn hardware_hevc(_: &str) -> bool {
    false
}

/// The requesting panel owns the receiver. Closing it cancels the recording
/// request, even if a pending download finishes successfully afterwards.
pub(crate) struct Pending {
    ready: mpsc::Receiver<Result<()>>,
    downloading: Arc<AtomicBool>,
}
impl Pending {
    /// Called only when the user explicitly starts an MP4 recording.
    pub(crate) fn begin(wake: cpui::Waker) -> Result<Option<Self>> {
        if installed("ffmpeg").is_some() {
            return Ok(None);
        }
        let package = PACKAGE.context("此平台暂无 FFmpeg 下载包")?;
        let (send, ready) = mpsc::channel();
        let downloading = Arc::new(AtomicBool::new(false));
        let progress = downloading.clone();
        thread::Builder::new()
            .name("Xoop FFmpeg".into())
            .spawn(move || {
                let result = if package.obtain(false).is_ok() {
                    Ok(())
                } else {
                    progress.store(true, Ordering::Relaxed);
                    wake.wake();
                    package.obtain(true).map(|_| ())
                };
                if send.send(result).is_ok() {
                    wake.wake();
                }
            })?;
        Ok(Some(Self { ready, downloading }))
    }

    pub(crate) fn downloading(&self) -> bool {
        self.downloading.load(Ordering::Relaxed)
    }

    pub(crate) fn label(&self) -> String {
        let status = if self.downloading() {
            tr("下载中…")
        } else {
            tr("正在验证并安装…")
        };
        format!("FFmpeg · {status}")
    }

    pub(crate) fn poll(&self) -> Option<Result<()>> {
        match self.ready.try_recv() {
            Ok(result) => {
                Some(result.with_context(|| format!("FFmpeg · {}", tr("下载失败，请稍后重试。"))))
            }
            Err(TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!("录屏线程意外退出"))),
            Err(TryRecvError::Empty) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_successful_install_can_start_recording() {
        let (send, ready) = mpsc::channel();
        let pending = Pending {
            ready,
            downloading: Default::default(),
        };
        assert!(pending.poll().is_none());
        send.send(Ok(())).unwrap();
        assert!(pending.poll().unwrap().is_ok());
        send.send(Err(anyhow::anyhow!("verification failed")))
            .unwrap();
        assert!(pending.poll().unwrap().is_err());
        drop(send);
        assert!(pending.poll().unwrap().is_err());
    }
}
