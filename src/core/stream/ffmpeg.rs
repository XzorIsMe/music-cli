//! ffmpeg как бэкенд для HLS (m3u8): ffmpeg сам тянет плейлист и сегменты, декодирует
//! и отдаёт по пайпу FLAC. Дальше поток читает symphonia, а вывод звука идёт через
//! существующий cpal / WASAPI. Т.е. ffmpeg звук не воспроизводит, только отдаёт данные.

use crate::config::{app_data_dir, atomic_write};
use crate::core::stream::youtube::hidden_cmd;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Stdio};
use std::thread::JoinHandle;
use std::time::Duration;
use symphonia::core::io::MediaSource;

#[cfg(windows)]
pub const FFMPEG_BIN_NAME: &str = "ffmpeg.exe";
#[cfg(not(windows))]
pub const FFMPEG_BIN_NAME: &str = "ffmpeg";

const FFMPEG_TAG: &str = "b6.0";

/// Готовые одиночные бинарники (gzip) из https://github.com/eugeneware/ffmpeg-static
#[cfg(all(windows, target_arch = "x86_64"))]
const FFMPEG_ASSET: Option<&str> = Some("ffmpeg-win32-x64.gz");
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const FFMPEG_ASSET: Option<&str> = Some("ffmpeg-linux-x64.gz");
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const FFMPEG_ASSET: Option<&str> = Some("ffmpeg-linux-arm64.gz");
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
const FFMPEG_ASSET: Option<&str> = Some("ffmpeg-darwin-x64.gz");
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const FFMPEG_ASSET: Option<&str> = Some("ffmpeg-darwin-arm64.gz");
#[cfg(not(any(
    all(windows, target_arch = "x86_64"),
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "linux", target_arch = "aarch64"),
    all(target_os = "macos", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64"),
)))]
const FFMPEG_ASSET: Option<&str> = None;

pub fn find_ffmpeg() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let local = dir.join(FFMPEG_BIN_NAME);
        if local.is_file() {
            return Some(local);
        }
    }
    let managed = app_data_dir().join("bin").join(FFMPEG_BIN_NAME);
    if managed.is_file() {
        return Some(managed);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(FFMPEG_BIN_NAME);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Скачивает ffmpeg рядом с exe (или в папку данных приложения). Возвращает путь.
pub fn install_ffmpeg() -> Result<PathBuf, String> {
    let Some(asset) = FFMPEG_ASSET else {
        return Err("Для этой платформы нет готового ffmpeg — установи его вручную".into());
    };
    let url = format!(
        "https://github.com/eugeneware/ffmpeg-static/releases/download/{FFMPEG_TAG}/{asset}"
    );

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(600)))
        .user_agent("term-player/0.1")
        .build()
        .new_agent();

    let mut resp = agent
        .get(&url)
        .call()
        .map_err(|e| format!("Не удалось скачать {FFMPEG_BIN_NAME}: {e}"))?;

    let mut bytes = Vec::with_capacity(96 * 1024 * 1024);
    flate2::read::GzDecoder::new(resp.body_mut().as_reader())
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Ошибка загрузки {FFMPEG_BIN_NAME}: {e}"))?;

    // Минимальная проверка, что скачали исполняемый файл, а не HTML-страницу ошибки.
    if bytes.len() < 1_000_000 {
        return Err(format!("{FFMPEG_BIN_NAME}: скачанный файл слишком мал"));
    }

    let target = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(FFMPEG_BIN_NAME)))
        .filter(|p| atomic_write(p, &bytes).is_ok())
        .or_else(|| {
            let managed = app_data_dir().join("bin").join(FFMPEG_BIN_NAME);
            atomic_write(&managed, &bytes).ok().map(|_| managed)
        })
        .ok_or_else(|| format!("Не удалось сохранить {FFMPEG_BIN_NAME} на диск"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755));
    }
    Ok(target)
}

/// Последовательный (не перематываемый) источник: stdout ffmpeg → FLAC → symphonia.
pub struct FfmpegHlsSource {
    child: Child,
    stdout: ChildStdout,
    stderr_thread: Option<JoinHandle<String>>,
    got_data: bool,
}

impl FfmpegHlsSource {
    pub fn open(url: &str, headers: &[(String, String)]) -> Result<Self, String> {
        let bin = find_ffmpeg().ok_or_else(|| {
            format!("{FFMPEG_BIN_NAME} не найден. Нажми I во вкладке SoundCloud, чтобы скачать")
        })?;

        let mut cmd = hidden_cmd(&bin);
        cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
        cmd.args(["-reconnect", "1", "-reconnect_streamed", "1", "-reconnect_delay_max", "5"]);
        if !headers.is_empty() {
            let h: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
            cmd.args(["-headers", h.as_str()]);
        }
        cmd.args([
            "-i",
            url,
            "-vn",
            "-map",
            "0:a:0",
            "-c:a",
            "flac",
            "-compression_level",
            "0",
            "-f",
            "flac",
            "pipe:1",
        ]);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Не удалось запустить {FFMPEG_BIN_NAME}: {e}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Нет stdout у ffmpeg".to_string())?;
        let stderr = child.stderr.take();

        // Читаем stderr отдельным потоком, чтобы пайп не заполнился и чтобы показать причину сбоя.
        let stderr_thread = stderr.map(|mut se| {
            std::thread::spawn(move || {
                let mut raw = Vec::new();
                let _ = se.read_to_end(&mut raw);
                String::from_utf8_lossy(&raw)
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("")
                    .to_string()
            })
        });

        Ok(Self {
            child,
            stdout,
            stderr_thread,
            got_data: false,
        })
    }
}

impl Drop for FfmpegHlsSource {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Read for FfmpegHlsSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.stdout.read(buf)?;
        if n > 0 {
            self.got_data = true;
        } else if !self.got_data {
            // ffmpeg завершился, не отдав ни байта: покажем его сообщение вместо «конец потока».
            let _ = self.child.wait();
            let msg = self
                .stderr_thread
                .take()
                .and_then(|h| h.join().ok())
                .unwrap_or_default();
            if !msg.is_empty() {
                return Err(io::Error::other(format!("ffmpeg: {msg}")));
            }
        }
        Ok(n)
    }
}

impl Seek for FfmpegHlsSource {
    fn seek(&mut self, _pos: SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "HLS через ffmpeg не поддерживает перемотку",
        ))
    }
}

impl MediaSource for FfmpegHlsSource {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}
