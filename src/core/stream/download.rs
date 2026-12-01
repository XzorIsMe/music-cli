//! Отдельный поток для длинных загрузок (полные плейлисты SoundCloud), чтобы
//! скачивание не блокировало поиск и resolve треков в основном stream-worker.

use crate::core::library::is_supported_audio;
use crate::core::stream::ffmpeg::find_ffmpeg;
use crate::core::stream::soundcloud::SC_FORMAT;
use crate::core::stream::youtube::{YT_DLP_BIN_NAME, find_yt_dlp, hidden_cmd};
use crossbeam_channel::{Receiver, Sender, bounded};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;

#[derive(Debug, Clone)]
pub enum DownloadRequest {
    ScPlaylist {
        url: String,
        title: String,
        dest_dir: PathBuf,
        total: Option<usize>,
    },
}

#[derive(Debug, Clone)]
pub enum DownloadEvent {
    ScPlaylistProgress {
        title: String,
        done: usize,
        total: Option<usize>,
        current: String,
    },
    ScPlaylistDone {
        title: String,
        path: PathBuf,
        downloaded: usize,
        present: usize,
        success: bool,
    },
    Error {
        title: String,
        message: String,
    },
}

pub fn spawn_download_worker() -> (Sender<DownloadRequest>, Receiver<DownloadEvent>) {
    let (req_tx, req_rx) = bounded::<DownloadRequest>(8);
    let (res_tx, res_rx) = bounded::<DownloadEvent>(256);

    std::thread::Builder::new()
        .name("download-worker".into())
        .spawn(move || {
            while let Ok(req) = req_rx.recv() {
                match req {
                    DownloadRequest::ScPlaylist {
                        url,
                        title,
                        dest_dir,
                        total,
                    } => download_sc_playlist(&url, &title, &dest_dir, total, &res_tx),
                }
            }
        })
        .ok();

    (req_tx, res_rx)
}

fn download_sc_playlist(
    url: &str,
    title: &str,
    dest_dir: &Path,
    total: Option<usize>,
    tx: &Sender<DownloadEvent>,
) {
    let Some(bin) = find_yt_dlp() else {
        let _ = tx.send(DownloadEvent::Error {
            title: title.to_string(),
            message: format!("{YT_DLP_BIN_NAME} не найден — нажми I во вкладке SoundCloud"),
        });
        return;
    };

    if let Err(e) = std::fs::create_dir_all(dest_dir) {
        let _ = tx.send(DownloadEvent::Error {
            title: title.to_string(),
            message: format!("Не удалось создать {}: {e}", dest_dir.display()),
        });
        return;
    }

    let folder = dest_dir.join(playlist_folder_name(title));
    let _ = std::fs::create_dir_all(&folder);
    let before = count_audio_files(&folder);

    let mut cmd = hidden_cmd(&bin);
    cmd.args([
        "--ignore-config",
        "--no-warnings",
        "--ignore-errors",
        "--no-overwrites",
        "--yes-playlist",
        "-f",
        SC_FORMAT,
    ]);
    if let Some(ff) = find_ffmpeg() {
        // С ffmpeg можно аккуратно вписать теги, чтобы локальная библиотека
        // показывала нормальные исполнителя/название, а не имя файла.
        cmd.args(["--embed-metadata", "--ffmpeg-location"]).arg(ff);
    }
    let out_tpl = folder.join("%(playlist_index)03d - %(uploader)s - %(title)s.%(ext)s");
    let tpl = out_tpl.to_string_lossy().to_string();
    cmd.args([
        "-o",
        tpl.as_str(),
        "--print",
        "after_move:filepath",
        url,
    ]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(DownloadEvent::Error {
                title: title.to_string(),
                message: format!("Не удалось запустить {YT_DLP_BIN_NAME}: {e}"),
            });
            return;
        }
    };

    // stderr обязательно вычитываем параллельно, иначе пайп может заполниться
    // и yt-dlp зависнет, пока мы ждём строки из stdout.
    let stderr_thread = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut raw = Vec::new();
            let _ = stderr.read_to_end(&mut raw);
            String::from_utf8_lossy(&raw).to_string()
        })
    });

    let mut downloaded = 0usize;
    if let Some(stdout) = child.stdout.take() {
        // Читаем байтами: иначе одна строка с не-UTF8 именем файла остановила бы
        // чтение, пайп заполнился бы и yt-dlp завис на записи.
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf);
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    downloaded += 1;
                    let current = Path::new(line)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(line)
                        .to_string();
                    let _ = tx.try_send(DownloadEvent::ScPlaylistProgress {
                        title: title.to_string(),
                        done: downloaded,
                        total,
                        current,
                    });
                }
                Err(_) => break,
            }
        }
    }

    let status = child.wait();
    let stderr = stderr_thread
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let present = count_audio_files(&folder);

    match status {
        Ok(st) => {
            let got_anything = downloaded > 0 || present > before;
            if st.success() || got_anything {
                let _ = tx.send(DownloadEvent::ScPlaylistDone {
                    title: title.to_string(),
                    path: folder,
                    downloaded: downloaded.max(present.saturating_sub(before)),
                    present,
                    success: st.success(),
                });
            } else {
                let _ = tx.send(DownloadEvent::Error {
                    title: title.to_string(),
                    message: last_line(&stderr).unwrap_or_else(|| "ошибка yt-dlp".to_string()),
                });
            }
        }
        Err(e) => {
            let _ = tx.send(DownloadEvent::Error {
                title: title.to_string(),
                message: format!("Ожидание {YT_DLP_BIN_NAME}: {e}"),
            });
        }
    }
}

fn count_audio_files(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
                .filter(|e| is_supported_audio(&e.path()))
                .count()
        })
        .unwrap_or(0)
}

fn last_line(text: &str) -> Option<String> {
    text.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|l| {
            let trimmed = l.trim();
            if trimmed.chars().count() > 300 {
                let mut s: String = trimmed.chars().take(300).collect();
                s.push('…');
                s
            } else {
                trimmed.to_string()
            }
        })
}

/// Безопасное имя папки для набора: убирает символы, недопустимые в Windows,
/// `%` (ломает шаблон yt-dlp) и ограничивает длину.
pub fn playlist_folder_name(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    for ch in title.chars() {
        let c = match ch {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '%' => '_',
            c if c.is_control() => '_',
            c => c,
        };
        out.push(c);
    }

    let mut name = out.trim().trim_matches('.').trim().to_string();
    if name.is_empty() {
        name = "SoundCloud".to_string();
    }
    if name.chars().count() > 90 {
        name = name.chars().take(90).collect::<String>();
        name = name.trim_end().trim_end_matches('.').to_string();
    }

    // Зарезервированные имена Windows.
    let upper = name.to_ascii_uppercase();
    let reserved = matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "COM1" | "COM2" | "COM3" | "COM4"
            | "COM5" | "COM6" | "COM7" | "COM8" | "COM9" | "LPT1" | "LPT2"
            | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    );
    if reserved {
        name.insert(0, '_');
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_playlist_folder_names() {
        assert_eq!(playlist_folder_name("Lofi: Chill/Mix?"), "Lofi_ Chill_Mix_");
        assert_eq!(playlist_folder_name("   "), "SoundCloud");
        assert_eq!(playlist_folder_name("CON"), "_CON");
        assert!(!playlist_folder_name("100% Set").contains('%'));
    }
}
