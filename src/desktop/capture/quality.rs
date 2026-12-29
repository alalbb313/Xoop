//! CapVideo's quality and FPS indices are stable settings, not rates.
//! Freeze them on start so UI edits cannot change a writer's media type.
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Codec {
    Avc,
    Hevc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop) struct Quality {
    max_height: i32,
    align: i32,
    pub(in crate::desktop) fps: u32,
    pub(super) codec: Option<Codec>,
    pub(super) hardware: bool,
    pub(super) threads: u8,
    bitrate_preset: u8,
}

impl Quality {
    pub(in crate::desktop) fn video(height: u8, rate: u8) -> Self {
        Self {
            max_height: [480, 720, 1080, 1440, 2160][height.min(4) as usize],
            align: 4,
            fps: [24, 30, 60, 15, 10, 5][rate.min(5) as usize],
            codec: None,
            hardware: true,
            threads: 0,
            bitrate_preset: 1,
        }
    }
    pub(in crate::desktop) fn configured(cfg: &crate::desktop::ToolsConfig) -> Self {
        Self {
            codec: match cfg.video_encoder {
                0 => None,
                1 => Some(Codec::Avc),
                _ => Some(Codec::Hevc),
            },
            hardware: cfg.video_hardware,
            threads: cfg.encoder_threads(),
            bitrate_preset: cfg.video_bitrate.min(2),
            ..Self::video(cfg.video_quality, cfg.video_fps)
        }
    }

    pub(in crate::desktop) fn animation(height: u8, rate: u8) -> Self {
        Self {
            max_height: [480, 720, 1080][height.min(2) as usize],
            align: 2,
            fps: [10, 15, 24][rate.min(2) as usize],
            codec: None,
            hardware: false,
            threads: 0,
            bitrate_preset: 1,
        }
    }
    pub(in crate::desktop) fn dimensions(self, [w, h]: [i32; 2]) -> [i32; 2] {
        if h <= self.max_height {
            return [w, h];
        }
        // Nearest pixel first, then align down. Horizontal and vertical
        // strips can be narrower than the alignment, so never enlarge one.
        let rounded =
            ((i64::from(w) * i64::from(self.max_height) + i64::from(h) / 2) / i64::from(h)) as i32;
        let width = (rounded & !(self.align - 1)).max(self.align).min(w);
        [width, self.max_height]
    }
    pub(in crate::desktop) fn interval(self) -> Duration {
        Duration::from_nanos(1_000_000_000 / u64::from(self.fps))
    }
    // Prefer broadly playable AVC in Auto mode. A forced choice must never
    // produce a file with a different video codec.
    pub(super) fn choose_codec<T, E>(
        self,
        mut open: impl FnMut(Codec) -> Result<T, E>,
    ) -> Result<T, E> {
        if let Some(codec) = self.codec {
            return open(codec);
        }
        open(Codec::Avc).or_else(|error| open(Codec::Hevc).map_err(|_| error))
    }
    // CapVideo chooses a fixed quantizer first and a quality score for
    // encoders that cannot pin the quantizer.
    pub(super) fn quantizer(self) -> (u32, u32) {
        [(28, 80), (25, 88), (22, 95)][self.bitrate_preset as usize]
    }
    pub(super) fn bitrate(self, w: u32, h: u32) -> u32 {
        // CapVideo uses 0.09, 0.16 and 0.26 bits per pixel when configuring
        // the Media Foundation output type.
        let bpp = [9, 16, 26][self.bitrate_preset as usize];
        let kbps =
            (u64::from(w) * u64::from(h) * u64::from(self.fps) * bpp / 100_000).clamp(400, 50_000);
        (kbps * 1000) as u32
    }
}

// Quantize presentation timestamps instead of independent delays. GIF only
// supports whole centiseconds, so 24 fps alternates four- and five-tick frames.
pub(in crate::desktop) fn animation_delay(start: Duration, end: Duration, gif: bool) -> u32 {
    let step = if gif { 10u128 } else { 1 };
    let tick = step * 1_000_000;
    let at = |d: Duration| (d.as_nanos() + tick / 2) / tick;
    (at(end).saturating_sub(at(start)) * step).clamp(10, 655_350) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_indices_and_height_limits() {
        for (i, p) in [480, 720, 1080, 1440, 2160].into_iter().enumerate() {
            let q = Quality::video(i as u8, 0);
            let [w, h] = q.dimensions([7680, 4320]);
            assert_eq!(h, p);
            assert_eq!(w % 4, 0);
            assert_eq!(q.dimensions([401, 277]), [401, 277]);
            assert_eq!(q.dimensions([1, 8192]), [1, p]);
        }
        assert_eq!(
            Quality::animation(1, 1).dimensions([1920, 1080]),
            [1280, 720]
        );
        assert_eq!(Quality::video(4, 0).dimensions([5120, 1440]), [5120, 1440]);
        assert_eq!(Quality::video(0, 0).dimensions([1922, 1080]), [852, 480]);
        assert_eq!(
            Quality::animation(0, 0).dimensions([1922, 1080]),
            [854, 480]
        );
        assert_eq!(Quality::video(0, 0).dimensions([1080, 1920]), [268, 480]);
        assert_eq!(
            Quality::animation(0, 0).dimensions([1080, 1920]),
            [270, 480]
        );
        assert_eq!(Quality::video(255, 255), Quality::video(4, 5));
        assert_eq!(Quality::animation(255, 255), Quality::animation(2, 2));
    }

    #[test]
    fn recording_codec_and_bitrate_defaults_survive_old_profiles() {
        let mut cfg: crate::desktop::ToolsConfig = serde_json::from_str("{}").unwrap();
        let defaults = Quality::configured(&cfg);
        assert!(defaults.hardware && defaults.codec.is_none() && cfg.video_exclude_toolbar);
        assert!(!cfg.video_through && !cfg.video_mic_disabled);
        assert_eq!(defaults.threads, 0);
        assert_eq!(defaults.bitrate(1920, 1080), 7_962_000);
        cfg.video_hardware = false;
        cfg.video_encoder = 2;
        for (index, expected) in [(0, 4_478_000), (1, 7_962_000), (2, 12_939_000)] {
            cfg.video_bitrate = index;
            let q = Quality::configured(&cfg);
            assert_eq!(q.codec, Some(Codec::Hevc));
            assert!(!q.hardware);
            assert_eq!(q.bitrate(1920, 1080), expected);
        }
    }

    #[test]
    fn software_workers_are_frozen_at_start_and_out_of_range_means_automatic() {
        let mut cfg = crate::desktop::ToolsConfig::default();
        for n in [0, 1, 2, 4, 6, 17, 64, 65, 255] {
            cfg.video_threads = n;
            let active = Quality::configured(&cfg);
            cfg.video_threads = 0;
            assert_eq!(active.threads, if n > 64 { 0 } else { n });
        }
    }

    #[test]
    fn only_automatic_mode_can_change_codecs() {
        for (setting, expected, available) in [
            (0, vec![Codec::Avc, Codec::Hevc], true),
            (1, vec![Codec::Avc], false),
            (2, vec![Codec::Hevc], true),
        ] {
            let q = Quality::configured(&crate::desktop::ToolsConfig {
                video_encoder: setting,
                ..Default::default()
            });
            let mut attempted = Vec::new();
            let chosen = q.choose_codec(|codec| {
                attempted.push(codec);
                (codec == Codec::Hevc).then_some(codec).ok_or(())
            });
            assert_eq!(attempted, expected);
            assert_eq!(chosen.is_ok(), available);
        }
    }

    #[test]
    fn quantizer_and_quality_score_track_the_same_preset() {
        for (index, expected) in [(0, (28, 80)), (1, (25, 88)), (2, (22, 95)), (255, (22, 95))] {
            let config = crate::desktop::ToolsConfig {
                video_bitrate: index,
                ..Default::default()
            };
            assert_eq!(Quality::configured(&config).quantizer(), expected);
        }
    }

    #[test]
    fn clocks_and_bitrate_match_requested_preset() {
        for (i, rate) in [24, 30, 60, 15, 10, 5].into_iter().enumerate() {
            let q = Quality::video(4, i as u8);
            assert_eq!(q.fps, rate);
            assert!((Duration::from_secs(1) - q.interval() * rate) < Duration::from_nanos(60));
            assert_eq!(q.bitrate(32, 32), 400_000);
        }
        assert_eq!(Quality::video(4, 2).bitrate(3840, 2160), 50_000_000);
        for (i, rate) in [10, 15, 24].into_iter().enumerate() {
            let q = Quality::animation(1, i as u8);
            assert_eq!(q.fps, rate);
            for gif in [false, true] {
                let ms: u32 = (0..rate)
                    .map(|t| animation_delay(q.interval() * t, q.interval() * (t + 1), gif))
                    .sum();
                assert_eq!(ms, 1000);
            }
        }
    }
}
