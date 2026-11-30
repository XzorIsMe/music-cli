use crate::config::{app_data_dir, atomic_write};
use crate::core::stream::ffmpeg::install_ffmpeg;
use crate::core::stream::radio::search_radio_stations;
use crate::core::stream::soundcloud::{sc_download, sc_resolve, sc_search};
use crate::core::types::{RadioStation, TrackSource, YtTrackItem};
use crossbeam_channel::{Receiver, Sender, bounded};
use serde_json::{Value, json};
use std::io::Read;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
pub const YT_DLP_BIN_NAME: &str = "yt-dlp.exe";
#[cfg(not(windows))]
pub const YT_DLP_BIN_NAME: &str = "yt-dlp";

#[cfg(windows)]
const YT_DLP_RELEASE_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const YT_DLP_RELEASE_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux_aarch64";
#[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
const YT_DLP_RELEASE_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux";
#[cfg(all(not(windows), not(target_os = "linux")))]
const YT_DLP_RELEASE_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp";

#[derive(Debug, Clone)]
pub enum StreamRequest {
    YtSearch { query: String },
    YtResolveAndPlay { item: YtTrackItem },
    YtDownload { item: YtTrackItem, dest_dir: PathBuf },
    YtInstallHelper,
    FfmpegInstall,
    ScSearch { query: String },
    ScResolveAndPlay { item: YtTrackItem },
    ScDownload { item: YtTrackItem, dest_dir: PathBuf },
    RadioSearch { query: String },
}

#[derive(Debug, Clone)]
pub enum StreamResult {
    YtSearchDone(Vec<YtTrackItem>),
    YtResolved {
        item: YtTrackItem,
        source: TrackSource,
        duration_ms: Option<u64>,
    },
    YtDownloadDone {
        title: String,
        path: PathBuf,
    },
    YtHelperInstalled(PathBuf),
    FfmpegInstalled(PathBuf),
    ScSearchDone(Vec<YtTrackItem>),
    ScResolved {
        item: YtTrackItem,
        source: TrackSource,
        duration_ms: Option<u64>,
    },
    RadioSearchDone(Vec<RadioStation>),
    Error(String),
}

pub fn find_yt_dlp() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let local = dir.join(YT_DLP_BIN_NAME);
        if local.is_file() {
            return Some(local);
        }
    }
    let managed = app_data_dir().join("bin").join(YT_DLP_BIN_NAME);
    if managed.is_file() {
        return Some(managed);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(YT_DLP_BIN_NAME);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Looks for a Netscape `cookies.txt` next to the exe or in `%LOCALAPPDATA%\term-player\cookies.txt`.
/// Using `cookies.txt` works even while Vivaldi / Chrome / Edge is open!
pub fn find_cookies_file() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let local = dir.join("cookies.txt");
        if local.is_file() {
            return Some(local);
        }
    }
    let managed = app_data_dir().join("cookies.txt");
    if managed.is_file() {
        return Some(managed);
    }
    None
}

pub fn spawn_stream_worker() -> (Sender<StreamRequest>, Receiver<StreamResult>) {
    let (req_tx, req_rx) = bounded::<StreamRequest>(32);
    let (res_tx, res_rx) = bounded::<StreamResult>(32);

    std::thread::Builder::new()
        .name("stream-worker".into())
        .spawn(move || {
            while let Ok(req) = req_rx.recv() {
                let res = match req {
                    StreamRequest::YtSearch { query } => yt_search(&query),
                    StreamRequest::YtResolveAndPlay { item } => yt_resolve(&item),
                    StreamRequest::YtDownload { item, dest_dir } => yt_download(&item, &dest_dir),
                    StreamRequest::YtInstallHelper => install_yt_dlp_helper(),
                    StreamRequest::FfmpegInstall => match install_ffmpeg() {
                        Ok(p) => StreamResult::FfmpegInstalled(p),
                        Err(e) => StreamResult::Error(e),
                    },
                    StreamRequest::ScSearch { query } => sc_search(&query),
                    StreamRequest::ScResolveAndPlay { item } => sc_resolve(&item),
                    StreamRequest::ScDownload { item, dest_dir } => sc_download(&item, &dest_dir),
                    StreamRequest::RadioSearch { query } => match search_radio_stations(&query) {
                        Ok(list) => StreamResult::RadioSearchDone(list),
                        Err(e) => StreamResult::Error(e),
                    },
                };
                let _ = res_tx.send(res);
            }
        })
        .ok();

    (req_tx, res_rx)
}

pub(crate) fn hidden_cmd(bin: &PathBuf) -> Command {
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Primary search: YouTube Music ANDROID_MUSIC InnerTube API filtered strictly to Songs.
/// Fast (~0.3s), returns official songs with artist, duration, and square album art.
fn yt_music_songs_search(query: &str) -> Option<Vec<YtTrackItem>> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        .user_agent("com.google.android.apps.youtube.music/6.42.52 (Linux; U; Android 13)")
        .build()
        .new_agent();

    let payload = json!({
        "context": {
            "client": {
                "clientName": "ANDROID_MUSIC",
                "clientVersion": "6.42.52",
                "hl": "en",
                "gl": "US"
            }
        },
        "query": query,
        "params": "EgWKAQIIAWoMEAMQBBAJEAoQBRAV"
    });

    let mut resp = agent
        .post("https://music.youtube.com/youtubei/v1/search?prettyPrint=false")
        .header("Content-Type", "application/json")
        .send_json(payload)
        .ok()?;

    let root: Value = resp.body_mut().read_json().ok()?;
    let mut items = Vec::new();
    collect_ytm_items(&root, &mut items);
    if items.is_empty() {
        None
    } else {
        items.truncate(25);
        Some(items)
    }
}

fn collect_ytm_items(node: &Value, out: &mut Vec<YtTrackItem>) {
    match node {
        Value::Object(map) => {
            if let Some(renderer) = map.get("musicResponsiveListItemRenderer") {
                if let Some(item) = parse_ytm_renderer(renderer) {
                    if !out.iter().any(|existing| existing.id == item.id) {
                        out.push(item);
                    }
                }
                return;
            }
            for v in map.values() {
                collect_ytm_items(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_ytm_items(v, out);
            }
        }
        _ => {}
    }
}

fn find_first_video_id(node: &Value) -> Option<String> {
    match node {
        Value::Object(map) => {
            if let Some(id) = map.get("videoId").and_then(|v| v.as_str())
                && !id.is_empty()
            {
                return Some(id.to_string());
            }
            for v in map.values() {
                if let Some(found) = find_first_video_id(v) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for v in arr {
                if let Some(found) = find_first_video_id(v) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn parse_ytm_renderer(r: &Value) -> Option<YtTrackItem> {
    let video_id = r
        .pointer("/playlistItemData/videoId")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| find_first_video_id(r))?;

    let cols = r.get("flexColumns")?.as_array()?;
    let title = extract_runs_text(cols.first()?)?;

    let mut artist = String::new();
    let mut duration_ms = None;
    if let Some(col2) = cols.get(1)
        && let Some(runs) = col2
            .pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs")
            .and_then(|v| v.as_array())
    {
        let parts: Vec<&str> = runs
            .iter()
            .filter_map(|run| run.get("text").and_then(|t| t.as_str()))
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "•" && *s != "&" && *s != ",")
            .collect();

        if let Some(first) = parts.first() {
            if first.eq_ignore_ascii_case("song") || first.eq_ignore_ascii_case("video") {
                if let Some(second) = parts.get(1) {
                    artist = (*second).to_string();
                }
            } else {
                artist = (*first).to_string();
            }
        }
        for p in parts.iter().rev() {
            if let Some(ms) = parse_mmss_duration(p) {
                duration_ms = Some(ms);
                break;
            }
        }
    }

    if artist.is_empty() {
        artist = "YouTube Music".to_string();
    }

    let thumbnail = r
        .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(|u| u.as_str())
        .map(|u| {
            u.replace("w120-h120", "w544-h544")
                .replace("w60-h60", "w544-h544")
        });

    Some(YtTrackItem {
        webpage_url: format!("https://music.youtube.com/watch?v={video_id}"),
        id: video_id,
        title,
        artist,
        duration_ms,
        thumbnail,
    })
}

fn extract_runs_text(col: &Value) -> Option<String> {
    let runs = col
        .pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs")?
        .as_array()?;
    let joined: String = runs
        .iter()
        .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
        .collect();
    let trimmed = joined.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_mmss_duration(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.split(':').collect();
    match parts.as_slice() {
        [m, sec] => {
            let mins: u64 = m.parse().ok()?;
            let secs: u64 = sec.parse().ok()?;
            Some((mins * 60 + secs) * 1000)
        }
        [h, m, sec] => {
            let hrs: u64 = h.parse().ok()?;
            let mins: u64 = m.parse().ok()?;
            let secs: u64 = sec.parse().ok()?;
            Some((hrs * 3600 + mins * 60 + secs) * 1000)
        }
        _ => None,
    }
}

fn yt_search(query: &str) -> StreamResult {
    let q = query.trim();
    if q.is_empty() {
        return StreamResult::YtSearchDone(Vec::new());
    }

    // For text queries, search strictly YouTube Music Songs first!
    if !q.starts_with("http://") && !q.starts_with("https://") {
        if let Some(songs) = yt_music_songs_search(q) {
            return StreamResult::YtSearchDone(songs);
        }
    }

    // Fallback for direct URLs / playlists
    let Some(bin) = find_yt_dlp() else {
        return StreamResult::Error(format!(
            "{YT_DLP_BIN_NAME} не найден. Нажми I во вкладке YouTube, чтобы скачать автоматически."
        ));
    };
    let target = if q.starts_with("http://") || q.starts_with("https://") {
        q.to_string()
    } else {
        format!("ytsearch15:{q} official audio")
    };

    let out = hidden_cmd(&bin)
        .args([
            "--ignore-config",
            "--flat-playlist",
            "--no-warnings",
            "--dump-json",
            "--playlist-end",
            "25",
            &target,
        ])
        .output();

    let Ok(out) = out else {
        return StreamResult::Error(format!("Не удалось запустить {YT_DLP_BIN_NAME}"));
    };
    if !out.status.success() && out.stdout.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        let first_line = err.lines().next().unwrap_or("ошибка yt-dlp");
        return StreamResult::Error(format!("YouTube поиск: {first_line}"));
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut items = Vec::new();
    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let id = v
            .get("id")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let title = v
            .get("title")
            .and_then(|s| s.as_str())
            .unwrap_or("Без названия")
            .to_string();
        let artist = v
            .get("uploader")
            .or_else(|| v.get("channel"))
            .or_else(|| v.get("artist"))
            .and_then(|s| s.as_str())
            .unwrap_or("YouTube Music")
            .to_string();
        let webpage_url = v
            .get("webpage_url")
            .or_else(|| v.get("url"))
            .and_then(|s| s.as_str())
            .map(|u| {
                if u.starts_with("http") {
                    u.to_string()
                } else {
                    format!("https://music.youtube.com/watch?v={u}")
                }
            })
            .unwrap_or_else(|| format!("https://music.youtube.com/watch?v={id}"));
        let duration_ms = v
            .get("duration")
            .and_then(|d| d.as_f64())
            .map(|s| (s * 1000.0) as u64);
        let thumbnail = v
            .get("thumbnail")
            .and_then(|s| s.as_str())
            .map(|s| s.to_string());

        if !id.is_empty() || !title.is_empty() {
            items.push(YtTrackItem {
                id,
                title,
                artist,
                webpage_url,
                duration_ms,
                thumbnail,
            });
        }
    }

    StreamResult::YtSearchDone(items)
}

/// Runs yt-dlp with automatic cookie fallback:
/// 1) `cookies.txt` if present (always works even when browser is open)
/// 2) No cookies (works on residential IPs out-of-the-box)
/// 3) `--cookies-from-browser` (firefox -> vivaldi -> chrome -> edge) if YouTube asks for sign-in.
fn run_yt_dlp_with_auth(bin: &PathBuf, extra_args: &[&str]) -> Result<std::process::Output, String> {
    // 1. Explicit cookies.txt takes priority (never locked by open Chromium browser)
    if let Some(cookies_path) = find_cookies_file() {
        let mut cmd = hidden_cmd(bin);
        cmd.arg("--cookies").arg(&cookies_path).args(extra_args);
        let out = cmd
            .output()
            .map_err(|e| format!("Не удалось запустить {YT_DLP_BIN_NAME}: {e}"))?;
        if out.status.success() {
            return Ok(out);
        }
    }

    // 2. Direct attempt without cookies
    let out = hidden_cmd(bin)
        .args(extra_args)
        .output()
        .map_err(|e| format!("Не удалось запустить {YT_DLP_BIN_NAME}: {e}"))?;
    if out.status.success() {
        return Ok(out);
    }

    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let needs_cookies =
        stderr.contains("Sign in to confirm") || stderr.contains("cookies-from-browser");

    if !needs_cookies {
        let msg = stderr.lines().last().unwrap_or("ошибка yt-dlp");
        return Err(format!("YouTube: {msg}"));
    }

    // 3. Automatic browser cookie fallback (Firefox first because it never locks DB while open)
    let mut browser_locked = false;
    for browser in ["firefox", "vivaldi", "chrome", "chromium", "brave", "edge"] {
        let mut cmd = hidden_cmd(bin);
        cmd.args(["--cookies-from-browser", browser]).args(extra_args);
        if let Ok(attempt) = cmd.output() {
            if attempt.status.success() {
                return Ok(attempt);
            }
            let err_s = String::from_utf8_lossy(&attempt.stderr);
            if err_s.contains("Could not copy Chrome cookie database")
                || err_s.contains("Permission denied")
            {
                browser_locked = true;
            }
        }
    }

    let cookies_hint = app_data_dir().join("cookies.txt");
    if browser_locked {
        Err(format!(
            "YouTube просит cookies, а браузер открыт (блокирует базу). Положи cookies.txt в {} (или закрой браузер).",
            cookies_hint.display()
        ))
    } else {
        Err(format!(
            "YouTube просит авторизацию. Экспортируй cookies.txt в {} (или рядом с бинарником).",
            cookies_hint.display()
        ))
    }
}

fn yt_resolve(item: &YtTrackItem) -> StreamResult {
    let Some(bin) = find_yt_dlp() else {
        return StreamResult::Error(format!(
            "{YT_DLP_BIN_NAME} не найден. Нажми I во вкладке YouTube, чтобы скачать."
        ));
    };

    let args = [
        "--ignore-config",
        "--no-playlist",
        "--no-warnings",
        "-f",
        "bestaudio[ext=m4a]/bestaudio[ext=webm]/bestaudio",
        "-j",
        item.webpage_url.as_str(),
    ];

    let out = match run_yt_dlp_with_auth(&bin, &args) {
        Ok(o) => o,
        Err(msg) => return StreamResult::Error(msg),
    };

    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else {
        return StreamResult::Error("Некорректный JSON от yt-dlp".into());
    };

    let Some(stream_url) = v.get("url").and_then(|s| s.as_str()) else {
        return StreamResult::Error("YouTube не вернул прямую аудиоссылку".into());
    };

    let ext = v
        .get("ext")
        .and_then(|s| s.as_str())
        .unwrap_or("m4a")
        .to_ascii_lowercase();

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

    let cover_url = item
        .thumbnail
        .clone()
        .or_else(|| v.get("thumbnail").and_then(|s| s.as_str()).map(|s| s.to_string()));

    let mut updated = item.clone();
    if updated.artist == "YouTube" || updated.artist == "YouTube Music" {
        if let Some(a) = v
            .get("artist")
            .or_else(|| v.get("uploader"))
            .and_then(|s| s.as_str())
        {
            updated.artist = a.replace(" - Topic", "");
        }
    }
    updated.duration_ms = duration_ms;
    updated.thumbnail = cover_url.clone();

    StreamResult::YtResolved {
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

fn yt_download(item: &YtTrackItem, dest_dir: &PathBuf) -> StreamResult {
    let Some(bin) = find_yt_dlp() else {
        return StreamResult::Error(format!("{YT_DLP_BIN_NAME} не найден"));
    };
    let _ = std::fs::create_dir_all(dest_dir);
    let template = dest_dir.join("%(uploader)s - %(title)s.%(ext)s");
    let tpl_str = template.to_string_lossy().to_string();
    let args = [
        "--ignore-config",
        "--no-playlist",
        "--no-overwrites",
        "-f",
        "bestaudio[ext=m4a]/bestaudio[ext=webm]/bestaudio",
        "-o",
        tpl_str.as_str(),
        item.webpage_url.as_str(),
    ];

    match run_yt_dlp_with_auth(&bin, &args) {
        Ok(_) => StreamResult::YtDownloadDone {
            title: item.title.clone(),
            path: dest_dir.clone(),
        },
        Err(msg) => StreamResult::Error(msg),
    }
}

fn install_yt_dlp_helper() -> StreamResult {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(90)))
        .user_agent("term-player/0.1")
        .build()
        .new_agent();

    let mut resp = match agent.get(YT_DLP_RELEASE_URL).call() {
        Ok(r) => r,
        Err(e) => {
            return StreamResult::Error(format!("Не удалось скачать {YT_DLP_BIN_NAME}: {e}"));
        }
    };

    let mut bytes = Vec::with_capacity(16 * 1024 * 1024);
    if let Err(e) = resp.body_mut().as_reader().read_to_end(&mut bytes) {
        return StreamResult::Error(format!("Ошибка загрузки {YT_DLP_BIN_NAME}: {e}"));
    }

    let target = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(YT_DLP_BIN_NAME)))
        .filter(|p| atomic_write(p, &bytes).is_ok())
        .or_else(|| {
            let managed = app_data_dir().join("bin").join(YT_DLP_BIN_NAME);
            atomic_write(&managed, &bytes).ok().map(|_| managed)
        });

    match target {
        Some(path) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
            }
            StreamResult::YtHelperInstalled(path)
        }
        None => StreamResult::Error(format!("Не удалось сохранить {YT_DLP_BIN_NAME} на диск")),
    }
}
