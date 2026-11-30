use crate::core::types::{
    CoverMode, GlyphPalette, OutputMode, RadioStation, RepeatMode, SortDir, SortField,
    VisualizerMode, ZenLayout,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DEFAULT_USER_MUSIC_DIR: &str = r"Z:\69сиськи67";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub version: u32,
    pub library_roots: Vec<PathBuf>,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub sort_field: SortField,
    pub sort_dir: SortDir,
    pub cover_mode: CoverMode,
    pub glyph_palette: GlyphPalette,
    pub visualizer_mode: VisualizerMode,
    pub zen_layout: ZenLayout,
    pub transition_particles: bool,
    pub audio_device: Option<String>,
    pub output_mode: OutputMode,
    pub favorite_stations: Vec<RadioStation>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: 1,
            library_roots: Vec::new(),
            volume: 0.85,
            shuffle: false,
            repeat: RepeatMode::Off,
            sort_field: SortField::Artist,
            sort_dir: SortDir::Asc,
            cover_mode: CoverMode::Disc,
            glyph_palette: GlyphPalette::Ascii,
            visualizer_mode: VisualizerMode::Bars,
            zen_layout: ZenLayout::CoverLyrics,
            transition_particles: true,
            audio_device: None,
            output_mode: OutputMode::Shared,
            favorite_stations: Vec::new(),
        }
    }
}

pub fn app_data_dir() -> PathBuf {
    #[cfg(windows)]
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.is_empty()
    {
        let dir = PathBuf::from(local).join("term-player");
        if fs::create_dir_all(&dir).is_ok() {
            return dir;
        }
    }

    #[cfg(not(windows))]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            let dir = PathBuf::from(xdg).join("term-player");
            if fs::create_dir_all(&dir).is_ok() {
                return dir;
            }
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.is_empty()
        {
            let dir = PathBuf::from(home).join(".config").join("term-player");
            if fs::create_dir_all(&dir).is_ok() {
                return dir;
            }
        }
    }

    let fallback = std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".term-player");
    let _ = fs::create_dir_all(&fallback);
    fallback
}

pub fn config_path() -> PathBuf {
    app_data_dir().join("config.json")
}

pub fn library_cache_path() -> PathBuf {
    app_data_dir().join("library_cache.json")
}

pub fn load_config() -> AppConfig {
    let path = config_path();
    match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        Err(_) => AppConfig::default(),
    }
}

pub fn save_config(cfg: &AppConfig) {
    let path = config_path();
    if let Ok(data) = serde_json::to_vec_pretty(cfg) {
        let _ = atomic_write(&path, &data);
    }
}

/// Quick check whether a directory directly (or 1 level deep) contains supported audio files.
pub fn dir_contains_audio(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten().take(120) {
        let p = entry.path();
        if p.is_file() && crate::core::library::is_supported_audio(&p) {
            return true;
        } else if p.is_dir() && subdirs.len() < 8 {
            subdirs.push(p);
        }
    }
    for sub in subdirs {
        if let Ok(entries) = fs::read_dir(&sub) {
            for entry in entries.flatten().take(40) {
                let p = entry.path();
                if p.is_file() && crate::core::library::is_supported_audio(&p) {
                    return true;
                }
            }
        }
    }
    false
}

pub enum StartupLibrary {
    Ready(Vec<PathBuf>),
    NeedsPicker,
}

pub fn resolve_startup_library(cli_paths: &[PathBuf], cfg: &AppConfig) -> StartupLibrary {
    // 1. Explicit CLI arguments always win (e.g. `music .` or `music "D:\Music"`)
    if !cli_paths.is_empty() {
        return StartupLibrary::Ready(cli_paths.to_vec());
    }
    // 2. If launched inside a folder that actually contains music, open it immediately!
    if let Ok(cwd) = std::env::current_dir()
        && dir_contains_audio(&cwd)
    {
        return StartupLibrary::Ready(vec![cwd]);
    }
    // 3. Saved library roots in config
    if !cfg.library_roots.is_empty() {
        let existing: Vec<PathBuf> = cfg
            .library_roots
            .iter()
            .filter(|p| p.exists())
            .cloned()
            .collect();
        if !existing.is_empty() {
            return StartupLibrary::Ready(existing);
        }
    }
    // 4. First run (no saved folder yet) -> show clean CLI folder picker
    StartupLibrary::NeedsPicker
}

pub fn suggested_music_folders() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        out.push((format!("текущая папка ({})", cwd.display()), cwd));
    }
    #[cfg(windows)]
    {
        let preferred = PathBuf::from(DEFAULT_USER_MUSIC_DIR);
        if preferred.is_dir() {
            out.push((format!("{}", preferred.display()), preferred));
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let music = PathBuf::from(profile).join("Music");
            if music.is_dir() && !out.iter().any(|(_, p)| p == &music) {
                out.push((format!("Музыка ({})", music.display()), music));
            }
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(xdg_music) = std::env::var("XDG_MUSIC_DIR")
            && !xdg_music.is_empty()
        {
            let music = PathBuf::from(xdg_music);
            if music.is_dir() && !out.iter().any(|(_, p)| p == &music) {
                out.push((format!("Музыка ({})", music.display()), music));
            }
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.is_empty()
        {
            for sub in ["Music", "Музыка"] {
                let music = PathBuf::from(&home).join(sub);
                if music.is_dir() && !out.iter().any(|(_, p)| p == &music) {
                    out.push((format!("Музыка ({})", music.display()), music));
                }
            }
        }
    }
    out
}

pub fn expand_user_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    #[cfg(not(windows))]
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home).join(rest);
    } else if trimmed == "~"
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home);
    }
    PathBuf::from(trimmed)
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path)
}
