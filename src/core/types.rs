#![allow(dead_code)]
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

pub type TrackId = u64;
pub type RequestId = u64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackSource {
    Local(PathBuf),
    HttpVod {
        url: String,
        ext: String,
        headers: Vec<(String, String)>,
        cover_url: Option<String>,
    },
    LiveStream {
        url: String,
        station_name: String,
        station_uuid: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YtTrackItem {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub webpage_url: String,
    pub duration_ms: Option<u64>,
    pub thumbnail: Option<String>,
}

/// One page of a SoundCloud set / profile / likes collection.
///
/// `entries` can be incomplete: yt-dlp's flat playlist output for SoundCloud
/// sets only contains ids and permalinks, so title/artist/duration are filled
/// later one-by-one as the user moves through the list.
#[derive(Debug, Clone)]
pub struct ScPlaylistPage {
    pub url: String,
    pub title: Option<String>,
    pub uploader: Option<String>,
    pub total: Option<usize>,
    pub offset: usize,
    /// Позиция следующей страницы (учитывает и недоступные записи).
    pub next_offset: usize,
    pub entries: Vec<YtTrackItem>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadioStation {
    pub uuid: String,
    pub name: String,
    pub url_resolved: String,
    pub country: String,
    pub codec: String,
    pub bitrate: u32,
    pub tags: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackMeta {
    pub id: TrackId,
    pub source: TrackSource,
    pub file_name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub duration_ms: Option<u64>,
    pub container: String,
    pub codec: String,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub bit_depth: Option<u8>,
    pub bitrate_kbps: Option<u32>,
    pub file_size: u64,
    pub mtime_secs: u64,
    pub first_seen_secs: u64,
    pub search_haystack: String,
}

impl TrackMeta {
    pub fn quality_badge(&self) -> String {
        let codec = if self.codec.is_empty() {
            self.container.to_uppercase()
        } else {
            self.codec.to_uppercase()
        };
        match (self.bit_depth, self.sample_rate, self.bitrate_kbps) {
            (Some(bits), Some(sr), _) if bits >= 16 => {
                let khz = sr as f32 / 1000.0;
                if (khz - khz.round()).abs() < 0.05 {
                    format!("{codec} {bits}/{:.0}", khz)
                } else {
                    format!("{codec} {bits}/{:.1}", khz)
                }
            }
            (_, _, Some(kbps)) if kbps > 0 => format!("{codec} {kbps}k"),
            (_, Some(sr), _) => format!("{codec} {:.1}k", sr as f32 / 1000.0),
            _ => codec,
        }
    }

    pub fn quality_score(&self) -> u64 {
        let lossless_bonus = match self.codec.to_ascii_lowercase().as_str() {
            "flac" | "alac" | "wav" | "pcm" => 1_000_000_000,
            _ => 0,
        };
        let bits = self.bit_depth.unwrap_or(0) as u64 * 1_000_000;
        let sr = self.sample_rate.unwrap_or(0) as u64;
        let kbps = self.bitrate_kbps.unwrap_or(0) as u64 * 100;
        lossless_bonus + bits + sr + kbps
    }

    pub fn duration(&self) -> Option<Duration> {
        self.duration_ms.map(Duration::from_millis)
    }
}

#[derive(Debug, Clone)]
pub struct Playable {
    pub track_id: TrackId,
    pub source: TrackSource,
    pub title: String,
    pub artist: String,
    pub duration_ms: Option<u64>,
}

impl From<&TrackMeta> for Playable {
    fn from(m: &TrackMeta) -> Self {
        Self {
            track_id: m.id,
            source: m.source.clone(),
            title: m.title.clone(),
            artist: m.artist.clone(),
            duration_ms: m.duration_ms,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SourceCapabilities {
    pub seekable: bool,
    pub is_live: bool,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransportState {
    #[default]
    Stopped,
    Buffering,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OutputMode {
    #[default]
    Shared,
    Exclusive,
}

#[derive(Debug, Clone)]
pub struct OutputFormatInfo {
    pub device_name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub mode: OutputMode,
}

#[derive(Debug, Clone)]
pub struct SourceFormatInfo {
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub bit_depth: Option<u8>,
}

#[derive(Debug, Clone)]
pub enum AudioCommand {
    Open {
        playable: Playable,
        autoplay: bool,
        request_id: RequestId,
    },
    PrimeNext {
        playable: Option<Playable>,
        queue_revision: u64,
    },
    SetPaused(bool),
    Seek {
        target_ms: u64,
        request_id: RequestId,
    },
    SetVolume(f32), // 0.0..=1.0
    SetDevice {
        device_name: Option<String>,
        mode: OutputMode,
    },
    Stop,
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum AudioEvent {
    Opened {
        track_id: TrackId,
        capabilities: SourceCapabilities,
        source_format: SourceFormatInfo,
        generation: u64,
        request_id: RequestId,
    },
    TransportChanged(TransportState),
    SeekCompleted {
        request_id: RequestId,
        actual_ms: u64,
    },
    TrackChanged {
        track_id: TrackId,
        source_format: SourceFormatInfo,
        capabilities: SourceCapabilities,
        generation: u64,
    },
    StreamMetadata {
        title: String,
    },
    Ended {
        track_id: TrackId,
        generation: u64,
    },
    DeviceChanged(OutputFormatInfo),
    Error {
        message: String,
        recoverable: bool,
    },
}

#[derive(Debug, Clone, Default)]
pub struct PlaybackSnapshot {
    pub track_id: Option<TrackId>,
    pub generation: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub state: TransportState,
    pub volume: f32,
    pub underruns: u64,
    pub output_format: Option<OutputFormatInfo>,
    pub source_format: Option<SourceFormatInfo>,
    pub seekable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SortField {
    #[default]
    Artist,
    Title,
    Album,
    DateAdded,
    Duration,
    Quality,
}

impl SortField {
    pub fn next(self) -> Self {
        match self {
            Self::Artist => Self::Title,
            Self::Title => Self::Album,
            Self::Album => Self::DateAdded,
            Self::DateAdded => Self::Duration,
            Self::Duration => Self::Quality,
            Self::Quality => Self::Artist,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Artist => "Артист",
            Self::Title => "Название",
            Self::Album => "Альбом",
            Self::DateAdded => "Дата",
            Self::Duration => "Длит.",
            Self::Quality => "Качество",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SortDir {
    #[default]
    Asc,
    Desc,
}

impl SortDir {
    pub fn toggle(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }

    pub fn arrow(self) -> &'static str {
        match self {
            Self::Asc => "↑",
            Self::Desc => "↓",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::All => "All",
            Self::One => "One",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SourceTab {
    #[default]
    Local,
    YouTube,
    SoundCloud,
    Radio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CoverMode {
    #[default]
    Disc,
    Spin3D,
    StaticGlow,
}

impl CoverMode {
    pub fn next(self) -> Self {
        match self {
            Self::Disc => Self::Spin3D,
            Self::Spin3D => Self::StaticGlow,
            Self::StaticGlow => Self::Disc,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Disc => "диск",
            Self::Spin3D => "3d ось",
            Self::StaticGlow => "статика",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GlyphPalette {
    #[default]
    Ascii,
    HalfBlock,
}

impl GlyphPalette {
    pub fn next(self) -> Self {
        match self {
            Self::Ascii => Self::HalfBlock,
            Self::HalfBlock => Self::Ascii,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ascii => "ascii",
            Self::HalfBlock => "hd",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum VisualizerMode {
    #[default]
    Bars,
    Orbit,
    Off,
}

impl VisualizerMode {
    pub fn next(self) -> Self {
        match self {
            Self::Bars => Self::Orbit,
            Self::Orbit => Self::Off,
            Self::Off => Self::Bars,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Bars => "eq",
            Self::Orbit => "орбита",
            Self::Off => "выкл",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ViewMode {
    #[default]
    Split,
    Zen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ZenLayout {
    #[default]
    CoverLyrics,
    Towers,
    SideLyrics,
}

impl ZenLayout {
    pub fn next(self) -> Self {
        match self {
            Self::CoverLyrics => Self::Towers,
            Self::Towers => Self::SideLyrics,
            Self::SideLyrics => Self::CoverLyrics,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CoverLyrics => "обложка+текст",
            Self::Towers => "башни",
            Self::SideLyrics => "обложка|текст",
        }
    }
}

pub fn format_time_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}
