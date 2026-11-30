use crate::config::{app_data_dir, atomic_write};
use crate::core::types::{TrackId, TrackSource};
use crossbeam_channel::{Receiver, Sender, bounded};
use lofty::file::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::ItemKey;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub enum LyricsState {
    #[default]
    Idle,
    Loading {
        #[allow(dead_code)]
        track_id: TrackId,
    },
    Synced {
        lines: Vec<LyricLine>,
        source: String,
    },
    Plain {
        lines: Vec<String>,
        source: String,
    },
    Instrumental,
    Unavailable,
}

impl LyricsState {
    /// Binary search for the active synced line at `pos_ms`.
    pub fn active_synced_index(&self, pos_ms: u64) -> Option<usize> {
        let Self::Synced { lines, .. } = self else {
            return None;
        };
        if lines.is_empty() {
            return None;
        }
        let idx = lines.partition_point(|l| l.time_ms <= pos_ms);
        if idx == 0 { None } else { Some(idx - 1) }
    }
}

#[derive(Debug, Clone)]
pub struct LyricsRequest {
    pub track_id: TrackId,
    pub source: TrackSource,
    pub artist: String,
    pub title: String,
    pub album: String,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct LyricsLoaded {
    pub track_id: TrackId,
    pub state: LyricsState,
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedLyrics {
    kind: String, // "synced" | "plain" | "instrumental" | "miss"
    source: String,
    synced: Vec<LyricLine>,
    plain: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrclibResponse {
    instrumental: Option<bool>,
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
    duration: Option<f64>,
}

pub fn spawn_lyrics_worker() -> (Sender<LyricsRequest>, Receiver<LyricsLoaded>) {
    let (req_tx, req_rx) = bounded::<LyricsRequest>(16);
    let (res_tx, res_rx) = bounded::<LyricsLoaded>(16);

    std::thread::Builder::new()
        .name("lyrics-worker".into())
        .spawn(move || {
            let agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(7)))
                .user_agent("term-player/0.1 (https://github.com/local/term-player)")
                .build()
                .new_agent();

            while let Ok(mut req) = req_rx.recv() {
                // Always prioritize the most recent track if user skipped rapidly
                while let Ok(newer) = req_rx.try_recv() {
                    req = newer;
                }
                let state = resolve_lyrics(&agent, &req);
                let _ = res_tx.send(LyricsLoaded {
                    track_id: req.track_id,
                    state,
                });
            }
        })
        .ok();

    (req_tx, res_rx)
}

fn resolve_lyrics(agent: &ureq::Agent, req: &LyricsRequest) -> LyricsState {
    if let TrackSource::Local(ref path) = req.source {
        // 1. Local .lrc next to audio file
        if let Some(state) = load_sidecar_lrc(path) {
            return state;
        }
        // 2. Embedded lyrics tags (USLT / LYRICS / Vorbis / MP4)
        if let Some(state) = load_embedded_lyrics(path) {
            return state;
        }
    }

    if matches!(req.source, TrackSource::LiveStream { .. }) {
        return LyricsState::Unavailable;
    }

    // 3. Local LRCLIB disk cache
    if let Some(state) = load_cached_lyrics(req.track_id) {
        return state;
    }

    // 4. Online LRCLIB lookup (free, no API key)
    if let Some(state) = fetch_lrclib(agent, req) {
        save_cached_lyrics(req.track_id, &state);
        return state;
    }

    LyricsState::Unavailable
}

fn load_sidecar_lrc(audio_path: &Path) -> Option<LyricsState> {
    let lrc_path = audio_path.with_extension("lrc");
    let raw = fs::read_to_string(&lrc_path).ok()?;
    let lines = parse_lrc(&raw);
    if !lines.is_empty() {
        return Some(LyricsState::Synced {
            lines,
            source: ".lrc".to_string(),
        });
    }
    let plain = split_plain_lines(&raw);
    if !plain.is_empty() {
        return Some(LyricsState::Plain {
            lines: plain,
            source: ".lrc".to_string(),
        });
    }
    None
}

fn load_embedded_lyrics(audio_path: &Path) -> Option<LyricsState> {
    let tagged = Probe::open(audio_path).ok()?.read().ok()?;
    for tag in tagged.tags() {
        if let Some(text) = tag.get_string(ItemKey::Lyrics) {
            let parsed = parse_lrc(text);
            if !parsed.is_empty() {
                return Some(LyricsState::Synced {
                    lines: parsed,
                    source: "теги".to_string(),
                });
            }
            let plain = split_plain_lines(text);
            if !plain.is_empty() {
                return Some(LyricsState::Plain {
                    lines: plain,
                    source: "теги".to_string(),
                });
            }
        }
    }
    None
}

fn cache_file_for(track_id: TrackId) -> PathBuf {
    app_data_dir()
        .join("lyrics_cache")
        .join(format!("{track_id:016x}.json"))
}

fn load_cached_lyrics(track_id: TrackId) -> Option<LyricsState> {
    let raw = fs::read_to_string(cache_file_for(track_id)).ok()?;
    let cached: CachedLyrics = serde_json::from_str(&raw).ok()?;
    match cached.kind.as_str() {
        "synced" if !cached.synced.is_empty() => Some(LyricsState::Synced {
            lines: cached.synced,
            source: cached.source,
        }),
        "plain" if !cached.plain.is_empty() => Some(LyricsState::Plain {
            lines: cached.plain,
            source: cached.source,
        }),
        "instrumental" => Some(LyricsState::Instrumental),
        "miss" => Some(LyricsState::Unavailable),
        _ => None,
    }
}

fn save_cached_lyrics(track_id: TrackId, state: &LyricsState) {
    let cached = match state {
        LyricsState::Synced { lines, source } => CachedLyrics {
            kind: "synced".to_string(),
            source: source.clone(),
            synced: lines.clone(),
            plain: Vec::new(),
        },
        LyricsState::Plain { lines, source } => CachedLyrics {
            kind: "plain".to_string(),
            source: source.clone(),
            synced: Vec::new(),
            plain: lines.clone(),
        },
        LyricsState::Instrumental => CachedLyrics {
            kind: "instrumental".to_string(),
            source: "lrclib".to_string(),
            synced: Vec::new(),
            plain: Vec::new(),
        },
        LyricsState::Unavailable => CachedLyrics {
            kind: "miss".to_string(),
            source: "lrclib".to_string(),
            synced: Vec::new(),
            plain: Vec::new(),
        },
        _ => return,
    };
    if let Ok(bytes) = serde_json::to_vec(&cached) {
        let _ = atomic_write(&cache_file_for(track_id), &bytes);
    }
}

fn fetch_lrclib(agent: &ureq::Agent, req: &LyricsRequest) -> Option<LyricsState> {
    if req.title.trim().is_empty() {
        return None;
    }

    // 1. Exact /api/get lookup
    let mut url = Url::parse("https://lrclib.net/api/get").ok()?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("track_name", req.title.trim());
        if !req.artist.trim().is_empty() && req.artist != "Неизвестный артист" {
            q.append_pair("artist_name", req.artist.trim());
        }
        if !req.album.trim().is_empty() {
            q.append_pair("album_name", req.album.trim());
        }
        if let Some(dur_ms) = req.duration_ms {
            q.append_pair("duration", &(dur_ms / 1000).to_string());
        }
    }

    if let Ok(mut resp) = agent.get(url.as_str()).call() {
        if let Ok(item) = resp.body_mut().read_json::<LrclibResponse>() {
            if let Some(state) = convert_lrclib_item(item) {
                return Some(state);
            }
        }
    }

    // 2. Fallback /api/search if exact match missed (e.g. album tag differed)
    let mut search_url = Url::parse("https://lrclib.net/api/search").ok()?;
    {
        let mut q = search_url.query_pairs_mut();
        let query = if req.artist == "Неизвестный артист" || req.artist.trim().is_empty() {
            req.title.trim().to_string()
        } else {
            format!("{} {}", req.artist.trim(), req.title.trim())
        };
        q.append_pair("q", &query);
    }

    let mut resp = agent.get(search_url.as_str()).call().ok()?;
    let items: Vec<LrclibResponse> = resp.body_mut().read_json().ok()?;
    let target_secs = req.duration_ms.map(|ms| ms as f64 / 1000.0);

    // Prefer synced result matching duration within +-5 seconds
    let best = items
        .into_iter()
        .filter(|it| match (target_secs, it.duration) {
            (Some(t), Some(d)) => (t - d).abs() <= 5.0,
            _ => true,
        })
        .max_by_key(|it| {
            let has_synced = it.synced_lyrics.as_ref().is_some_and(|s| !s.trim().is_empty()) as u8;
            let has_plain = it.plain_lyrics.as_ref().is_some_and(|s| !s.trim().is_empty()) as u8;
            has_synced * 2 + has_plain
        });

    match best {
        Some(item) => convert_lrclib_item(item),
        None => Some(LyricsState::Unavailable),
    }
}

fn convert_lrclib_item(item: LrclibResponse) -> Option<LyricsState> {
    if item.instrumental == Some(true) {
        return Some(LyricsState::Instrumental);
    }
    if let Some(ref synced) = item.synced_lyrics {
        let lines = parse_lrc(synced);
        if !lines.is_empty() {
            return Some(LyricsState::Synced {
                lines,
                source: "lrclib".to_string(),
            });
        }
    }
    if let Some(ref plain) = item.plain_lyrics {
        let lines = split_plain_lines(plain);
        if !lines.is_empty() {
            return Some(LyricsState::Plain {
                lines,
                source: "lrclib".to_string(),
            });
        }
    }
    None
}

/// Parses standard & extended LRC (supports UTF-8 BOM, [offset:±ms], multi-tag lines, unsorted tags).
pub fn parse_lrc(raw: &str) -> Vec<LyricLine> {
    let content = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    let mut offset_ms: i64 = 0;
    let mut out: Vec<LyricLine> = Vec::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("[offset:")
            .and_then(|s| s.strip_suffix(']'))
        {
            if let Ok(val) = rest.trim().parse::<i64>() {
                offset_ms = val;
            }
            continue;
        }

        let mut timestamps = Vec::new();
        let mut cursor = trimmed;
        while cursor.starts_with('[') {
            let Some(close) = cursor.find(']') else {
                break;
            };
            let tag = &cursor[1..close];
            if let Some(ms) = parse_timestamp(tag) {
                timestamps.push(ms);
                cursor = &cursor[(close + 1)..];
            } else {
                break;
            }
        }

        if timestamps.is_empty() {
            continue;
        }

        let text = cursor.trim().to_string();
        for ts in timestamps {
            let adjusted = (ts as i64 - offset_ms).max(0) as u64;
            out.push(LyricLine {
                time_ms: adjusted,
                text: text.clone(),
            });
        }
    }

    out.sort_by_key(|l| l.time_ms);
    out
}

fn parse_timestamp(tag: &str) -> Option<u64> {
    let (min_str, sec_part) = tag.split_once(':')?;
    let mins: u64 = min_str.trim().parse().ok()?;
    let (sec_str, frac_str) = match sec_part.split_once('.').or_else(|| sec_part.split_once(':')) {
        Some((s, f)) => (s, Some(f)),
        None => (sec_part, None),
    };
    let secs: u64 = sec_str.trim().parse().ok()?;
    let millis: u64 = match frac_str {
        Some(f) => {
            let digits: String = f.chars().take(3).collect();
            let v: u64 = digits.parse().ok()?;
            match digits.len() {
                1 => v * 100,
                2 => v * 10,
                3 => v,
                _ => 0,
            }
        }
        None => 0,
    };
    Some(mins * 60_000 + secs * 1000 + millis)
}

fn split_plain_lines(raw: &str) -> Vec<String> {
    raw.strip_prefix('\u{FEFF}')
        .unwrap_or(raw)
        .lines()
        .map(|l| l.trim().to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_with_bom_offset_and_multi_timestamps() {
        let lrc = "\u{FEFF}[offset:500]\n[00:10.00][00:25.50]Припев\n[00:05.250]Первая строка\n";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].time_ms, 4_750);
        assert_eq!(lines[0].text, "Первая строка");
        assert_eq!(lines[1].time_ms, 9_500);
        assert_eq!(lines[1].text, "Припев");
        assert_eq!(lines[2].time_ms, 25_000);

        let state = LyricsState::Synced {
            lines,
            source: "test".into(),
        };
        assert_eq!(state.active_synced_index(4_000), None);
        assert_eq!(state.active_synced_index(5_000), Some(0));
        assert_eq!(state.active_synced_index(12_000), Some(1));
        assert_eq!(state.active_synced_index(30_000), Some(2));
    }
}
