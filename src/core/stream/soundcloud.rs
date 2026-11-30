//! SoundCloud через yt-dlp: поиск (`scsearch`), ссылки на треки / сеты / профили,
//! получение прямой прогрессивной (HTTP, не HLS) аудиоссылки и скачивание.

use crate::core::stream::ffmpeg::find_ffmpeg;
use crate::core::stream::youtube::{StreamResult, YT_DLP_BIN_NAME, find_yt_dlp, hidden_cmd};
use crate::core::types::{TrackSource, YtTrackItem};
use serde_json::Value;
use std::path::PathBuf;

/// Прогрессивный HTTP (mp3/opus) в приоритете: встроенный HTTP-источник не умеет HLS (m3u8).
const SC_FORMAT: &str = "bestaudio[protocol=https]/bestaudio[protocol=http]/bestaudio";

fn is_url(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

fn no_ytdlp() -> StreamResult {
    StreamResult::Error(format!(
        "{YT_DLP_BIN_NAME} не найден. Нажми I во вкладке SoundCloud, чтобы скачать автоматически."
    ))
}

/// Из `https://soundcloud.com/artist/track-name` достаёт (artist, "Track Name").
fn names_from_url(url: &str) -> (Option<String>, Option<String>) {
    let path = url
        .split("soundcloud.com/")
        .nth(1)
        .unwrap_or("")
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let artist = parts.next().map(|s| s.replace('-', " "));
    let title = parts.next().map(|s| s.replace('-', " "));
    (artist, title)
}

/// Обложка SoundCloud по умолчанию 100x100 (`-large`); просим 500x500.
fn hires_thumb(u: &str) -> String {
    u.replace("-large.", "-t500x500.")
}

fn parse_item(v: &Value) -> Option<YtTrackItem> {
    let webpage_url = v
        .get("webpage_url")
        .or_else(|| v.get("url"))
        .and_then(|s| s.as_str())
        .filter(|u| is_url(u))?
        .to_string();

    // Плоские записи иногда приходят без title/uploader — берём из slug'а ссылки.
    let (url_artist, url_title) = names_from_url(&webpage_url);

    let title = v
        .get("title")
        .and_then(|s| s.as_str())
        .map(str::to_string)
        .or(url_title)
        .unwrap_or_else(|| "Без названия".to_string());
    let artist = v
        .get("uploader")
        .or_else(|| v.get("artist"))
        .and_then(|s| s.as_str())
        .map(str::to_string)
        .or(url_artist)
        .unwrap_or_else(|| "SoundCloud".to_string());
    let id = v
        .get("id")
        .map(|i| {
            i.as_str()
                .map(str::to_string)
                .unwrap_or_else(|| i.to_string())
        })
        .unwrap_or_else(|| webpage_url.clone());
    let duration_ms = v
        .get("duration")
        .and_then(|d| d.as_f64())
        .map(|s| (s * 1000.0) as u64);
    let thumbnail = v.get("thumbnail").and_then(|s| s.as_str()).map(hires_thumb);

    Some(YtTrackItem {
        id,
        title,
        artist,
        webpage_url,
        duration_ms,
        thumbnail,
    })
}

pub fn sc_search(query: &str) -> StreamResult {
    let q = query.trim();
    if q.is_empty() {
        return StreamResult::YtSearchDone(Vec::new());
    }
    let Some(bin) = find_yt_dlp() else {
        return no_ytdlp();
    };

    let target = if is_url(q) {
        q.to_string()
    } else {
        format!("scsearch25:{q}")
    };

    let out = hidden_cmd(&bin)
        .args([
            "--ignore-config",
            "--no-warnings",
            "--dump-json",
            "--playlist-end",
            "50",
            &target,
        ])
        .output();

    let Ok(out) = out else {
        return StreamResult::Error(format!("Не удалось запустить {YT_DLP_BIN_NAME}"));
    };
    if !out.status.success() && out.stdout.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().last().unwrap_or("ошибка yt-dlp");
        return StreamResult::Error(format!("SoundCloud поиск: {line}"));
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut items: Vec<YtTrackItem> = Vec::new();
    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(it) = parse_item(&v)
            && !items.iter().any(|e| e.webpage_url == it.webpage_url)
        {
            items.push(it);
        }
    }
    StreamResult::ScSearchDone(items)
}

pub fn sc_resolve(item: &YtTrackItem) -> StreamResult {
    let Some(bin) = find_yt_dlp() else {
        return no_ytdlp();
    };

    let out = hidden_cmd(&bin)
        .args([
            "--ignore-config",
            "--no-playlist",
            "--no-warnings",
            "-f",
            SC_FORMAT,
            "-j",
            item.webpage_url.as_str(),
        ])
        .output();
    let out = match out {
        Ok(o) => o,
        Err(e) => {
            return StreamResult::Error(format!("Не удалось запустить {YT_DLP_BIN_NAME}: {e}"));
        }
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().last().unwrap_or("ошибка yt-dlp");
        return StreamResult::Error(format!("SoundCloud: {line}"));
    }

    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else {
        return StreamResult::Error("Некорректный JSON от yt-dlp".into());
    };
    let Some(stream_url) = v.get("url").and_then(|s| s.as_str()) else {
        return StreamResult::Error("SoundCloud не вернул прямую аудиоссылку".into());
    };

    // HLS играем через ffmpeg (см. FfmpegHlsSource); метка ext = "m3u8" включает этот путь.
    let protocol = v.get("protocol").and_then(|s| s.as_str()).unwrap_or("");
    let is_hls = protocol.contains("m3u8") || stream_url.contains(".m3u8");
    if is_hls && find_ffmpeg().is_none() {
        return StreamResult::Error(
            "Этот трек отдаётся как HLS — нужен ffmpeg. Нажми I, чтобы скачать".into(),
        );
    }

    let ext = if is_hls {
        "m3u8".to_string()
    } else {
        v.get("ext")
            .and_then(|s| s.as_str())
            .unwrap_or("mp3")
            .to_ascii_lowercase()
    };

    let mut headers = Vec::new();
    if let Some(obj) = v.get("http_headers").and_then(|h| h.as_object()) {
        for (k, val) in obj {
            if let Some(vs) = val.as_str() {
                headers.push((k.clone(), vs.to_string()));
            }
        }
    }

    let duration_ms = v
        .get("duration")
        .and_then(|d| d.as_f64())
        .map(|s| (s * 1000.0) as u64)
        .or(item.duration_ms);

    let cover_url = v
        .get("thumbnail")
        .and_then(|s| s.as_str())
        .map(hires_thumb)
        .or_else(|| item.thumbnail.clone());

    let mut updated = item.clone();
    if let Some(a) = v.get("uploader").and_then(|s| s.as_str()) {
        updated.artist = a.to_string();
    }
    if let Some(t) = v.get("title").and_then(|s| s.as_str()) {
        updated.title = t.to_string();
    }
    updated.duration_ms = duration_ms;
    updated.thumbnail = cover_url.clone();

    StreamResult::ScResolved {
        item: updated,
        source: TrackSource::HttpVod {
            url: stream_url.to_string(),
            ext,
            headers,
            cover_url,
        },
        duration_ms,
    }
}

pub fn sc_download(item: &YtTrackItem, dest_dir: &PathBuf) -> StreamResult {
    let Some(bin) = find_yt_dlp() else {
        return no_ytdlp();
    };
    let _ = std::fs::create_dir_all(dest_dir);
    let template = dest_dir.join("%(uploader)s - %(title)s.%(ext)s");
    let tpl = template.to_string_lossy().to_string();

    let mut cmd = hidden_cmd(&bin);
    cmd.args([
        "--ignore-config",
        "--no-playlist",
        "--no-overwrites",
        "-f",
        SC_FORMAT,
    ]);
    if let Some(ff) = find_ffmpeg() {
        // HLS-треки yt-dlp склеивает через ffmpeg.
        cmd.arg("--ffmpeg-location").arg(ff);
    }
    cmd.args(["-o", tpl.as_str(), item.webpage_url.as_str()]);
    let out = cmd.output();

    match out {
        Ok(o) if o.status.success() => StreamResult::YtDownloadDone {
            title: item.title.clone(),
            path: dest_dir.clone(),
        },
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            let line = err.lines().last().unwrap_or("ошибка yt-dlp");
            StreamResult::Error(format!("SoundCloud: {line}"))
        }
        Err(e) => StreamResult::Error(format!("Не удалось запустить {YT_DLP_BIN_NAME}: {e}")),
    }
}
