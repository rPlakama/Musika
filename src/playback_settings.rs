// Musika — a keyboard-driven music player.
// Copyright (C) 2026 rPlakama <rPlakama@proton.me>
//
// This program is free software; you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation; either version 2 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program; if not, see <https://www.gnu.org/licenses/>.

//! PERSIST-1: playback settings that outlive the session.
//!
//! Volume, mute and the queue snapshot already live in `session_status`.
//! This module owns the behaviour that is not per-track: repeat/shuffle,
//! normalization, the selected EQ profile, the output device and the stream
//! quality/cache policy. One JSON document under one key keeps the schema
//! change-free when a later phase adds or retires a field.

use std::sync::{OnceLock, RwLock};

use anyhow::{Context, Result};
use sqlx::sqlite::SqlitePool;

const SETTINGS_KEY: &str = "playback";

/// Process-wide copy used by queue construction (stream URLs and playback-cache
/// eligibility). The daemon and the playback service install every loaded or
/// changed document here.
static CURRENT: OnceLock<RwLock<PlaybackSettings>> = OnceLock::new();

pub fn install(settings: &PlaybackSettings) {
    let slot = CURRENT.get_or_init(|| RwLock::new(PlaybackSettings::default()));
    *slot
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = settings.clone().sanitized();
}

pub fn current() -> PlaybackSettings {
    CURRENT
        .get()
        .and_then(|slot| slot.read().ok().map(|guard| guard.clone()))
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OutputBackend {
    #[default]
    Pipewire,
    Alsa,
}

/// Profile of the bytes stored by an offline download.
///
/// `Original` keeps the server's original file. The transcoded variants ask
/// the standard Subsonic `stream?format=…&maxBitRate=…` endpoint for a fresh
/// encode; the server may cap the bitrate, so the stored quality records the
/// requested profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum DownloadFormat {
    #[default]
    #[serde(rename = "original")]
    Original,
    #[serde(rename = "mp3-128")]
    Mp3128,
    #[serde(rename = "mp3-192")]
    Mp3192,
    #[serde(rename = "mp3-320")]
    Mp3320,
    #[serde(rename = "opus-128")]
    Opus128,
    #[serde(rename = "opus-256")]
    Opus256,
    #[serde(rename = "opus-320")]
    Opus320,
}

#[cfg_attr(
    not(any(test, feature = "gpuui")),
    expect(
        dead_code,
        reason = "cycling and labels are consumed by the GPUI settings overlay; the headless daemon only resolves stored profiles"
    )
)]
impl DownloadFormat {
    /// Every profile in settings-overlay cycle order.
    pub const ALL: [Self; 7] = [
        Self::Original,
        Self::Mp3128,
        Self::Mp3192,
        Self::Mp3320,
        Self::Opus128,
        Self::Opus256,
        Self::Opus320,
    ];

    /// Human-readable label for the settings overlay.
    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::Mp3128 => "MP3 128 kbps",
            Self::Mp3192 => "MP3 192 kbps",
            Self::Mp3320 => "MP3 320 kbps",
            Self::Opus128 => "Opus 128 kbps",
            Self::Opus256 => "Opus 256 kbps",
            Self::Opus320 => "Opus 320 kbps",
        }
    }

    /// Subsonic `format` value; `None` means the original file.
    pub fn codec(self) -> Option<&'static str> {
        match self {
            Self::Original => None,
            Self::Mp3128 | Self::Mp3192 | Self::Mp3320 => Some("mp3"),
            Self::Opus128 | Self::Opus256 | Self::Opus320 => Some("opus"),
        }
    }

    /// Requested `maxBitRate` in kbps; `None` for the original file.
    pub fn bitrate(self) -> Option<u32> {
        match self {
            Self::Original => None,
            Self::Mp3128 | Self::Opus128 => Some(128),
            Self::Mp3192 => Some(192),
            Self::Mp3320 | Self::Opus320 => Some(320),
            Self::Opus256 => Some(256),
        }
    }

    /// The stored blob's extension: the source suffix for Original, the codec
    /// name for a transcode.
    pub fn extension(self) -> Option<&'static str> {
        self.codec()
    }

    /// Identity of the requested download profile, recorded in
    /// `media.quality`. `"original"` is also the value written by releases
    /// before configurable downloads existed, so existing files stay valid.
    pub fn quality_key(self) -> String {
        match (self.codec(), self.bitrate()) {
            (Some(codec), Some(bitrate)) => format!("download:{codec}:{bitrate}"),
            _ => "original".to_string(),
        }
    }

    pub fn next(self) -> Self {
        match Self::ALL.iter().position(|format| *format == self) {
            Some(index) => Self::ALL[(index + 1) % Self::ALL.len()],
            None => Self::Original,
        }
    }

    pub fn prev(self) -> Self {
        match Self::ALL.iter().position(|format| *format == self) {
            Some(index) => Self::ALL[(index + Self::ALL.len() - 1) % Self::ALL.len()],
            None => Self::Original,
        }
    }
}

/// Values the settings overlay cycles through for parallel downloads.
#[cfg_attr(
    not(any(test, feature = "gpuui")),
    expect(
        dead_code,
        reason = "the ladder is consumed by the GPUI settings overlay; the headless daemon only reads the stored window"
    )
)]
pub const DOWNLOAD_CONCURRENCY_STEPS: [u32; 8] = [1, 2, 3, 4, 6, 8, 12, 16];

/// Hard cap for a hand-edited concurrency value.
pub const DOWNLOAD_CONCURRENCY_MAX: u32 = 16;

/// Clamps a configured/edited download concurrency into the supported range.
pub fn clamp_download_concurrency(value: u32) -> u32 {
    value.clamp(1, DOWNLOAD_CONCURRENCY_MAX)
}

/// Next value on the settings ladder (wrapping to the smallest).
#[cfg_attr(
    not(any(test, feature = "gpuui")),
    expect(
        dead_code,
        reason = "the ladder is consumed by the GPUI settings overlay; the headless daemon only reads the stored window"
    )
)]
pub fn next_download_concurrency(current: u32) -> u32 {
    let current = clamp_download_concurrency(current);
    DOWNLOAD_CONCURRENCY_STEPS
        .iter()
        .copied()
        .find(|value| *value > current)
        .unwrap_or(DOWNLOAD_CONCURRENCY_STEPS[0])
}

/// Previous value on the settings ladder (wrapping to the largest).
#[cfg_attr(
    not(any(test, feature = "gpuui")),
    expect(
        dead_code,
        reason = "the ladder is consumed by the GPUI settings overlay; the headless daemon only reads the stored window"
    )
)]
pub fn prev_download_concurrency(current: u32) -> u32 {
    let current = clamp_download_concurrency(current);
    DOWNLOAD_CONCURRENCY_STEPS
        .iter()
        .copied()
        .rev()
        .find(|value| *value < current)
        .unwrap_or(DOWNLOAD_CONCURRENCY_STEPS[DOWNLOAD_CONCURRENCY_STEPS.len() - 1])
}

/// Every persisted playback preference. Missing fields fall back to
/// [`Self::default`] through `#[serde(default)]`, so a settings row written by
/// an older release never fails to load.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PlaybackSettings {
    /// 0 off, 1 one, 2 all (`Repeat::code`).
    pub repeat: i64,
    pub shuffle: bool,
    /// 0 off, 1 track, 2 album (`Normalization::code`).
    pub normalization: u8,
    pub eq_profile: Option<String>,
    pub output_device: Option<String>,
    pub follow_default: bool,
    pub exclusive: bool,
    /// `pipewire` (default) or `alsa` (selected via MPV `--ao`).
    pub output_backend: OutputBackend,
    /// ALSA PCM device (`default`, `hw:0,0`, ...); ignored by PipeWire.
    pub alsa_device: String,
    /// 0 = original stream; otherwise the requested kbps.
    pub stream_max_bitrate: u32,
    /// `None`/`original` or a Subsonic format (`mp3`, `opus`, …).
    pub stream_format: Option<String>,
    /// Profile used for offline downloads (original or a transcoded encode).
    pub download_format: DownloadFormat,
    /// How many song downloads may run at once (1..=16).
    pub download_concurrency: u32,
    /// Custom directory for permanent/rule offline downloads (`None` = default
    /// `data_root()/media` inside the active account directory).
    pub download_path: Option<String>,
    pub stream_cache: bool,
    pub stream_cache_mib: u64,
    /// Resample every track to `fixed_pipeline_hz` instead of following native
    /// rates. Opt-in: forces MPV `--audio-samplerate`.
    pub fixed_pipeline_rate: bool,
    pub fixed_pipeline_hz: u32,
    /// Submit now-playing/completed plays to the server.
    pub scrobble: bool,
    /// Bypass EQ, ReplayGain and fixed-rate resampling (best-effort bit-perfect).
    pub bit_perfect: bool,
    /// Material palette contrast offset (-1..=1). 0 is the spec baseline;
    /// the default 0.4 asks for roughly 40% more separation.
    pub color_contrast: f64,
    /// HCT chroma offset (-1..=1): -1 greyscale, 0 unchanged, +1 double.
    pub color_saturation: f64,
}

impl Default for PlaybackSettings {
    fn default() -> Self {
        Self {
            repeat: 0,
            shuffle: false,
            normalization: 0,
            eq_profile: None,
            output_device: None,
            follow_default: true,
            exclusive: false,
            output_backend: OutputBackend::Pipewire,
            alsa_device: "default".to_string(),
            stream_max_bitrate: 0,
            stream_format: None,
            download_format: DownloadFormat::Original,
            download_concurrency: crate::consts::DEFAULT_DOWNLOAD_CONCURRENCY,
            download_path: None,
            stream_cache: true,
            stream_cache_mib: 2048,
            fixed_pipeline_rate: false,
            fixed_pipeline_hz: 48_000,
            scrobble: true,
            bit_perfect: false,
            color_contrast: crate::colors::engine::DEFAULT_CONTRAST,
            color_saturation: 0.0,
        }
    }
}

/// One live change to the stream-quality policy. The UI/command line sends a
/// single field, so changing quality does not reset format/cache/size.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum StreamChange {
    /// kbps cap; 0 restores the original stream.
    Quality(u32),
    /// `None`/`original` restores the original container.
    Format(Option<String>),
    Cache(bool),
    /// Playback-cache cap in MiB.
    CacheSize(u64),
    /// Force every decoder to one pipeline rate (`None` = native rates).
    FixedRate(Option<u32>),
}

impl StreamChange {
    pub fn apply(self, settings: &mut PlaybackSettings) {
        match self {
            Self::Quality(bitrate) => {
                settings.stream_max_bitrate = PlaybackSettings::clamp_stream_bitrate(bitrate);
            }
            Self::Format(format) => {
                settings.stream_format = PlaybackSettings::normalize_stream_format(format);
            }
            Self::Cache(enabled) => settings.stream_cache = enabled,
            Self::CacheSize(mib) => {
                settings.stream_cache_mib = PlaybackSettings::clamp_cache_mib(mib);
            }
            Self::FixedRate(rate) => {
                settings.fixed_pipeline_rate = rate.is_some();
                if let Some(rate) = rate {
                    settings.fixed_pipeline_hz = PlaybackSettings::clamp_fixed_rate(rate);
                }
            }
        }
    }
}

impl PlaybackSettings {
    fn clamp_stream_bitrate(bitrate: u32) -> u32 {
        bitrate.min(512)
    }

    fn normalize_stream_format(format: Option<String>) -> Option<String> {
        format.and_then(|format| {
            let format = format.trim().to_ascii_lowercase();
            (!format.is_empty() && format != "original").then_some(format)
        })
    }

    fn clamp_cache_mib(mib: u64) -> u64 {
        mib.clamp(64, 65_536)
    }

    fn clamp_fixed_rate(rate: u32) -> u32 {
        rate.clamp(44_100, 192_000)
    }

    /// Number of simultaneous download fetches (always at least one).
    pub fn download_window(&self) -> usize {
        clamp_download_concurrency(self.download_concurrency) as usize
    }

    /// True when no transcode/bitrate cap is requested.
    pub fn stream_is_original(&self) -> bool {
        self.stream_max_bitrate == 0
            && self
                .stream_format
                .as_deref()
                .is_none_or(|format| format.is_empty() || format == "original")
    }

    /// Identity of the requested stream bytes: the cache row and the media
    /// fingerprint both key on this so a quality change cannot reuse a blob.
    pub fn stream_quality_key(&self) -> String {
        if self.stream_is_original() {
            "original".to_string()
        } else {
            format!(
                "stream:{}:{}",
                self.stream_max_bitrate,
                self.stream_format.as_deref().unwrap_or("original")
            )
        }
    }

    /// Clamp values that come from a hand-edited settings row.
    pub fn sanitized(mut self) -> Self {
        self.repeat = self.repeat.clamp(0, 2);
        self.normalization = self.normalization.min(2);
        if self.alsa_device.trim().is_empty() {
            self.alsa_device = "default".to_string();
        }
        self.fixed_pipeline_hz = Self::clamp_fixed_rate(self.fixed_pipeline_hz);
        self.stream_format = Self::normalize_stream_format(self.stream_format);
        self.stream_max_bitrate = Self::clamp_stream_bitrate(self.stream_max_bitrate);
        if !self.color_contrast.is_finite() {
            self.color_contrast = crate::colors::engine::DEFAULT_CONTRAST;
        }
        self.color_contrast = self.color_contrast.clamp(-1.0, 1.0);
        if !self.color_saturation.is_finite() {
            self.color_saturation = 0.0;
        }
        self.color_saturation = self.color_saturation.clamp(-1.0, 1.0);
        self.stream_cache_mib = Self::clamp_cache_mib(self.stream_cache_mib);
        self.download_concurrency = clamp_download_concurrency(self.download_concurrency);
        self.download_path = self
            .download_path
            .take()
            .and_then(|path| {
                let trimmed = path.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            });
        self
    }
}

/// Reads the one settings document; a missing row or unreadable JSON is the
/// defaults, never a failed daemon start.
pub async fn load(pool: &SqlitePool) -> PlaybackSettings {
    let row: Option<String> =
        sqlx::query_scalar("SELECT value FROM playback_settings WHERE key = ?1")
            .bind(SETTINGS_KEY)
            .fetch_optional(pool)
            .await
            .unwrap_or_default();
    let Some(json) = row else {
        return PlaybackSettings::default();
    };
    match serde_json::from_str::<PlaybackSettings>(&json) {
        Ok(settings) => settings.sanitized(),
        Err(err) => {
            eprintln!("playback settings: ignoring corrupt row: {err:#}");
            PlaybackSettings::default()
        }
    }
}

pub async fn save(pool: &SqlitePool, settings: &PlaybackSettings) -> Result<()> {
    let value =
        serde_json::to_string(&settings.clone().sanitized()).context("encode playback settings")?;
    sqlx::query(
        "INSERT INTO playback_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(SETTINGS_KEY)
    .bind(value)
    .execute(pool)
    .await
    .context("write playback settings")?;
    Ok(())
}
