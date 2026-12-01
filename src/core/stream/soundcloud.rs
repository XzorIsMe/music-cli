//! SoundCloud через yt-dlp: поиск (`scsearch`), ссылки на треки / сеты / профили,
//! постраничная загрузка содержимого плейлистов, получение прямой прогрессивной
//! (HTTP, не HLS) аудиоссылки и скачивание.

use crate::core::stream::ffmpeg::find_ffmpeg;
use crate::core::stream::youtube::{StreamResult, YT_DLP_BIN_NAME, find_yt_dlp, hidden_cmd};
use crate::core::types::{ScPlaylistPage, TrackSource, YtTrackItem};
use crossbeam_channel::{Receiver, Sender, bounded};
use serde_json::Value;
use std::path::PathBuf;
use url::Url;

/// Прогрессивный HTTP (mp3/opus) в приоритете: встроенный HTTP-источник не умеет HLS (m3u8).
pub(crate) const SC_FORMAT: &str =
    "bestaudio[protocol=https]/bestaudio[protocol=http]/bestaudio";

/// Сколько записей плейлиста подтягивать за один запрос к yt-dlp.
pub const SC_PLAYLIST_PAGE: usize = 50;

fn is_url(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

fn no_ytdlp_msg() -> String {
    format!(
        "{YT_DLP_BIN_NAME} не найден. Нажми I во вкладке SoundCloud, чтобы скачать автоматически."
    )
}

fn no_ytdlp() -> StreamResult {
    StreamResult::Error(no_ytdlp_msg())
}

/// `true` для ссылок, которые yt-dlp раскрывает как коллекцию: сет,
/// профиль исполнителя, лайки, список сетов и т.п.
pub fn is_playlist_url(s: &str) -> bool {
    let Ok(u) = Url::parse(s.trim()) else {
        return false;
    };
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    if !(host == "soundcloud.com" || host.ends_with(".soundcloud.com")) {
        return false;
    }
    // api-v2.soundcloud.com/tracks/<id> — это отдельный трек, не плейлист.
    // on.soundcloud.com/<code> — короткая ссылка, её должен раскрыть yt-dlp.
    if host.starts_with("api-")
        || host.starts_with("api.")
        || host == "on.soundcloud.com"
        || host.ends_with(".on.soundcloud.com")
    {
        return false;
    }

    let segs: Vec<&str> = u
        .path_segments()
        .map(|parts| parts.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    let Some(first) = segs.first() else {
        return false;
    };

    if *first == "discover" {
        return true;
    }
    // /artist/sets/set-name
    if segs.len() >= 3 && segs[1] == "sets" {
        return true;
    }
    // /artist — профиль (все треки)
    if segs.len() == 1 {
        return true;
    }
    // /artist/tracks, /artist/likes, /artist/sets, /you/likes ...
    segs.len() == 2
        && matches!(
            segs[1],
            "tracks" | "likes" | "albums" | "reposts" | "playlists" | "sets"
        )
}

/// Из `https://soundcloud.com/artist/track-name` достаёт (artist, "Track Name").
fn names_from_url(url: &str) -> (Option<String>, Option<String>) {
    let Ok(u) = Url::parse(url) else {
        return (None, None);
    };
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    if !(host == "soundcloud.com" || host.ends_with(".soundcloud.com"))
        || host.starts_with("api-")
        || host.starts_with("api.")
        || host == "on.soundcloud.com"
        || host.ends_with(".on.soundcloud.com")
    {
        return (None, None);
    }

    let segs: Vec<&str> = u
        .path_segments()
        .map(|parts| parts.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    let artist = segs
        .first()
        .filter(|s| **s != "discover")
        .map(|s| s.replace('-', " "));
    let title_part = match segs.get(1).copied() {
        Some(seg)
            if !matches!(
                seg,
                "sets" | "tracks" | "likes" | "albums" | "reposts" | "playlists"
            ) =>
        {
            Some(seg)
        }
        _ => segs.get(2).copied(),
    };
    let title = title_part.map(|s| s.replace('-', " "));
    (artist, title)
}

/// Обложка SoundCloud по умолчанию 100x100 (`-large`); просим 500x500.
fn hires_thumb(u: &str) -> String {
    u.replace("-large.", "-t500x500.")
}

fn parse_duration_string(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.split(':').collect();
    let nums: Vec<u64> = parts
        .iter()
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    match nums.as_slice() {
        [m, sec] => Some((m * 60 + sec) * 1000),
        [h, m, sec] => Some((h * 3600 + m * 60 + sec) * 1000),
        _ => None,
    }
}

fn parse_item(v: &Value) -> Option<YtTrackItem> {
    let webpage_url = v
        .get("webpage_url")
        .or_else(|| v.get("url"))
        .and_then(|s| s.as_str())
        .filter(|u| is_url(u))?
        .to_string();

    // Плоские записи плейлиста иногда приходят без title/uploader — берём из slug'а ссылки.
    let (url_artist, url_title) = names_from_url(&webpage_url);

    let title = v
        .get("title")
        .or_else(|| v.get("track"))
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(url_title)
        .unwrap_or_else(|| "Без названия".to_string());
    let artist = v
        .get("uploader")
        .or_else(|| v.get("artist"))
        .or_else(|| v.get("album_artist"))
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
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
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| webpage_url.clone());
    let duration_ms = v
        .get("duration")
        .and_then(|d| d.as_f64())
        .map(|s| (s * 1000.0) as u64)
        .or_else(|| {
            v.get("duration_string")
                .and_then(|s| s.as_str())
                .and_then(parse_duration_string)
        });
    let thumbnail = v
        .get("thumbnail")
        .and_then(|s| s.as_str())
        .map(hires_thumb)
        .or_else(|| {
            v.get("thumbnails")
                .and_then(|t| t.as_array())
                .and_then(|arr| arr.last())
                .and_then(|t| t.get("url"))
                .and_then(|s| s.as_str())
                .map(hires_thumb)
        });

    Some(YtTrackItem {
        id,
        title,
        artist,
        webpage_url,
        duration_ms,
        thumbnail,
    })
}

fn push_unique(items: &mut Vec<YtTrackItem>, item: YtTrackItem) {
    if !items
        .iter()
        .any(|e| e.id == item.id || e.webpage_url == item.webpage_url)
    {
        items.push(item);
    }
}

/// Достаёт треки из ответа yt-dlp: либо `entries` плейлиста, либо одиночный трек.
fn extract_items(v: &Value) -> Vec<YtTrackItem> {
    let mut items = Vec::new();
    if let Some(arr) = v.get("entries").and_then(|e| e.as_array()) {
        for entry in arr {
            if entry.is_null() {
                continue;
            }
            if let Some(item) = parse_item(entry) {
                push_unique(&mut items, item);
            }
        }
    } else if let Some(item) = parse_item(v) {
        items.push(item);
    }
    items
}

/// Разбирает `--dump-single-json` ответ в страницу плейлиста.
fn parse_playlist_page(
    v: &Value,
    url: &str,
    offset: usize,
    limit: usize,
) -> ScPlaylistPage {
    let is_playlist = v.get("_type").and_then(|s| s.as_str()) == Some("playlist");
    let entries = extract_items(v);
    let total = v
        .get("playlist_count")
        .and_then(|n| n.as_u64())
        .map(|n| n as usize)
        .filter(|n| *n > 0);
    let requested = v
        .get("requested_entries")
        .and_then(|a| a.as_array())
        .map(|a| a.len())
        .unwrap_or(0);

    let title = v
        .get("title")
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(clean_collection_title)
        .or_else(|| names_from_url(url).1)
        .unwrap_or_else(|| "SoundCloud".to_string());

    let uploader = v
        .get("uploader")
        .or_else(|| v.get("album_artist"))
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            v.get("entries")
                .and_then(|e| e.as_array())
                .and_then(|a| a.first())
                .and_then(|e| e.get("album_artist").or_else(|| e.get("uploader")))
                .and_then(|s| s.as_str())
                .map(str::to_string)
        })
        .or_else(|| names_from_url(url).0);

    // requested_entries — реально запрошенный диапазон. Если yt-dlp запросил
    // меньше страницы, значит коллекция закончилась, даже когда часть записей
    // оказалась недоступной и не попала в entries.
    let page_is_full = if requested > 0 {
        requested >= limit
    } else {
        entries.len() >= limit
    };
    // Следующая страница считается по числу запрошенных позиций, а не по числу
    // пришедших записей: иначе недоступные треки сдвигали бы offset и могли
    // привести к повторной загрузке или пропуску.
    let consumed = if requested > 0 {
        requested
    } else {
        entries.len()
    };
    let next_offset = offset.saturating_add(consumed);
    let has_more = match total {
        // consumed > 0 гарантирует продвижение вперёд, поэтому пустая страница
        // (все записи недоступны) не превращается в бесконечный цикл.
        Some(t) => consumed > 0 && next_offset < t,
        None => is_playlist && page_is_full && consumed > 0,
    };

    ScPlaylistPage {
        url: url.to_string(),
        title: Some(title),
        uploader,
        total,
        offset,
        next_offset,
        entries,
        has_more,
    }
}

/// Убирает служебные суффиксы yt-dlp у названий профилей: "Olise (All)" → "Olise".
fn clean_collection_title(title: &str) -> String {
    let t = title.trim();
    for suffix in [" (All)", " (Tracks)", " (Sets)", " (Playlists)"] {
        if let Some(base) = t.strip_suffix(suffix) {
            return base.trim().to_string();
        }
    }
    t.to_string()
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
            "--flat-playlist",
            "--dump-single-json",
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
        let line = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("ошибка yt-dlp");
        return StreamResult::Error(format!("SoundCloud поиск: {line}"));
    }

    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else {
        return StreamResult::Error("Некорректный JSON от yt-dlp".into());
    };
    StreamResult::ScSearchDone(extract_items(&v))
}

/// Загружает одну страницу сета / профиля / лайков.
pub fn sc_playlist_page(
    url: &str,
    offset: usize,
    limit: usize,
) -> Result<ScPlaylistPage, String> {
    let Some(bin) = find_yt_dlp() else {
        return Err(no_ytdlp_msg());
    };

    let start = offset.saturating_add(1).to_string();
    let end = offset.saturating_add(limit.max(1)).to_string();
    let out = hidden_cmd(&bin)
        .args([
            "--ignore-config",
            "--no-warnings",
            "--flat-playlist",
            "--dump-single-json",
            "--playlist-start",
            &start,
            "--playlist-end",
            &end,
            url,
        ])
        .output()
        .map_err(|e| format!("Не удалось запустить {YT_DLP_BIN_NAME}: {e}"))?;

    if !out.status.success() && out.stdout.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("ошибка yt-dlp");
        return Err(format!("SoundCloud плейлист: {line}"));
    }

    let v: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("Некорректный JSON от yt-dlp: {e}"))?;
    Ok(parse_playlist_page(&v, url, offset, limit))
}

/// Догружает полные метаданные одного трека (плоские записи сетов приходят
/// почти пустыми). Ошибки не критичны: в меню останется то, что уже есть.
pub fn sc_track_details(item: &YtTrackItem) -> Option<YtTrackItem> {
    let bin = find_yt_dlp()?;
    let out = hidden_cmd(&bin)
        .args([
            "--ignore-config",
            "--no-playlist",
            "--no-warnings",
            "-j",
            item.webpage_url.as_str(),
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    let parsed = parse_item(&v)?;

    let mut updated = item.clone();
    updated.title = parsed.title;
    updated.artist = parsed.artist;
    updated.duration_ms = parsed.duration_ms.or(item.duration_ms);
    updated.thumbnail = parsed.thumbnail.or_else(|| item.thumbnail.clone());
    Some(updated)
}

/// Запросы меню SoundCloud. Идут через отдельный поток, чтобы долгая загрузка
/// страницы сета (несколько секунд) не задерживала запуск трека в stream-worker.
#[derive(Debug, Clone)]
pub enum ScMenuRequest {
    Playlist {
        url: String,
        offset: usize,
        limit: usize,
    },
    Details {
        item: YtTrackItem,
    },
}

#[derive(Debug, Clone)]
pub enum ScMenuEvent {
    PlaylistLoaded(ScPlaylistPage),
    PlaylistError {
        url: String,
        message: String,
    },
    Details {
        url: String,
        item: Option<YtTrackItem>,
    },
}

/// Отдельный worker для постраничной загрузки плейлистов и метаданных треков.
pub fn spawn_sc_menu_worker() -> (Sender<ScMenuRequest>, Receiver<ScMenuEvent>) {
    let (req_tx, req_rx) = bounded::<ScMenuRequest>(32);
    let (ev_tx, ev_rx) = bounded::<ScMenuEvent>(256);

    std::thread::Builder::new()
        .name("sc-menu-worker".into())
        .spawn(move || {
            while let Ok(req) = req_rx.recv() {
                match req {
                    ScMenuRequest::Playlist { url, offset, limit } => {
                        let ev = match sc_playlist_page(&url, offset, limit) {
                            Ok(page) => ScMenuEvent::PlaylistLoaded(page),
                            Err(message) => ScMenuEvent::PlaylistError { url, message },
                        };
                        let _ = ev_tx.send(ev);
                    }
                    ScMenuRequest::Details { item } => {
                        let url = item.webpage_url.clone();
                        let ev = ScMenuEvent::Details {
                            url,
                            item: sc_track_details(&item),
                        };
                        let _ = ev_tx.send(ev);
                    }
                }
            }
        })
        .ok();

    (req_tx, ev_rx)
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
        let line = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("ошибка yt-dlp");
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
            let line = err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("ошибка yt-dlp");
            StreamResult::Error(format!("SoundCloud: {line}"))
        }
        Err(e) => StreamResult::Error(format!("Не удалось запустить {YT_DLP_BIN_NAME}: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_playlist_urls() {
        assert!(is_playlist_url(
            "https://soundcloud.com/artist/sets/my-set"
        ));
        assert!(is_playlist_url("https://soundcloud.com/artist"));
        assert!(is_playlist_url("https://soundcloud.com/artist/likes"));
        assert!(is_playlist_url("https://soundcloud.com/artist/sets"));
        assert!(!is_playlist_url("https://soundcloud.com/artist/track-name"));
        assert!(!is_playlist_url(
            "https://api-v2.soundcloud.com/tracks/123"
        ));
        assert!(!is_playlist_url("https://example.com/artist"));
        // Короткие ссылки не считаем плейлистами — их раскрывает yt-dlp.
        assert!(!is_playlist_url("https://on.soundcloud.com/AbCdEf"));
    }

    #[test]
    fn parses_flat_set_page_with_api_track_urls() {
        let v = json!({
            "_type": "playlist",
            "title": "Lofi Chill Vietnam",
            "uploader": "Naw",
            "playlist_count": 20,
            "requested_entries": [1, 2],
            "entries": [
                {
                    "_type": "url_transparent",
                    "id": "857935513",
                    "url": "https://soundcloud.com/tr-n-ki-t-974620309/nhung-gi-anh-noi-lofi-version",
                    "album": "Lofi Chill Vietnam",
                    "album_artist": "Naw"
                },
                {
                    "_type": "url_transparent",
                    "id": "763757347",
                    "url": "https://api-v2.soundcloud.com/tracks/763757347",
                    "album": "Lofi Chill Vietnam",
                    "album_artist": "Naw"
                }
            ]
        });
        let page = parse_playlist_page(
            &v,
            "https://soundcloud.com/nam-nguy-n-257804509/sets/lofi-chill-vietnam",
            0,
            50,
        );
        assert_eq!(page.total, Some(20));
        assert_eq!(page.entries.len(), 2);
        assert_eq!(page.entries[0].artist, "Naw");
        assert_eq!(page.entries[1].id, "763757347");
        assert_eq!(page.next_offset, 2);
        assert!(page.has_more);
    }

    #[test]
    fn unavailable_entries_do_not_shift_next_page() {
        // Запросили 5 позиций, 2 трека недоступны — следующая страница всё равно
        // должна начинаться с 6-й позиции, иначе часть сета потеряется.
        let v = json!({
            "_type": "playlist",
            "title": "Set",
            "playlist_count": 12,
            "requested_entries": [1, 2, 3, 4, 5],
            "entries": [
                { "id": "1", "url": "https://soundcloud.com/a/one" },
                { "id": "3", "url": "https://soundcloud.com/a/three" },
                { "id": "5", "url": "https://soundcloud.com/a/five" }
            ]
        });
        let page = parse_playlist_page(&v, "https://soundcloud.com/a/sets/s", 0, 5);
        assert_eq!(page.entries.len(), 3);
        assert_eq!(page.next_offset, 5);
        assert!(page.has_more);
    }

    #[test]
    fn full_playlist_without_requested_entries_finishes() {
        // Когда сет целиком влезает в запрос, yt-dlp не отдаёт requested_entries.
        let v = json!({
            "_type": "playlist",
            "title": "Tiny",
            "playlist_count": 2,
            "entries": [
                { "id": "1", "url": "https://soundcloud.com/a/one" },
                { "id": "2", "url": "https://soundcloud.com/a/two" }
            ]
        });
        let page = parse_playlist_page(&v, "https://soundcloud.com/a/sets/tiny", 0, 50);
        assert_eq!(page.next_offset, 2);
        assert!(!page.has_more);
    }

    #[test]
    fn profile_without_total_stops_on_short_page() {
        let v = json!({
            "_type": "playlist",
            "title": "Olise (All)",
            "requested_entries": [1, 2],
            "entries": [
                { "id": "1", "url": "https://soundcloud.com/abcxyz16/one", "title": "One" },
                { "id": "2", "url": "https://soundcloud.com/abcxyz16/two", "title": "Two" }
            ]
        });
        let page = parse_playlist_page(&v, "https://soundcloud.com/abcxyz16", 0, 50);
        assert_eq!(page.title.as_deref(), Some("Olise"));
        assert_eq!(page.total, None);
        assert!(!page.has_more);
    }
}
