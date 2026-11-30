use crate::config::{
    AppConfig, StartupLibrary, load_config, resolve_startup_library, save_config,
    suggested_music_folders,
};
use crate::core::art::{ArtLoaded, ArtRequest, CoverRenderer, CoverTexture, spawn_art_worker};
use crate::core::audio::AudioEngine;
use crate::core::audio::shared::list_output_devices;
use crate::core::fft::AudioAnalyzer;
use crate::core::library::{LibraryEvent, sort_tracks, spawn_library_scan};
use crate::core::lyrics::{LyricsLoaded, LyricsRequest, LyricsState, spawn_lyrics_worker};
use crate::core::stream::youtube::{
    StreamRequest, StreamResult, find_yt_dlp, spawn_stream_worker,
};
use crate::core::types::{
    AudioCommand, AudioEvent, OutputMode, Playable, PlaybackSnapshot, RadioStation, RepeatMode,
    RequestId, SortDir, SortField, SourceTab, TrackId, TrackMeta, TrackSource, TransportState,
    ViewMode, YtTrackItem,
};
use crossbeam_channel::{Receiver, Sender, bounded};
use rand::seq::SliceRandom;
use ratatui::layout::Rect;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

#[derive(Debug, Clone)]
pub enum LocalRow {
    BackToRoot,
    Playlist {
        name: String,
        path: PathBuf,
        count: usize,
    },
    Track(TrackId),
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UiHitboxes {
    pub btn_back10: Rect,
    pub btn_prev: Rect,
    pub btn_play: Rect,
    pub btn_next: Rect,
    pub btn_fwd10: Rect,
    pub btn_shuffle: Rect,
    pub btn_repeat: Rect,
    pub btn_vol: Rect,
    pub btn_cover_mode: Rect,
    pub btn_glyph_mode: Rect,
    pub btn_viz_mode: Rect,
    pub btn_zen_layout: Rect,
    pub progress_bar: Rect,
    pub tab_local: Rect,
    pub tab_youtube: Rect,
    pub tab_soundcloud: Rect,
    pub tab_radio: Rect,
    pub search_box: Rect,
    pub sort_btn: Rect,
    pub track_list: Rect,
}

pub struct App {
    pub config: AppConfig,
    pub audio: AudioEngine,
    pub snapshot: PlaybackSnapshot,
    pub analyzer: AudioAnalyzer,
    pub cover: CoverRenderer,
    pub art_req_tx: Sender<ArtRequest>,
    pub art_res_rx: Receiver<ArtLoaded>,
    pub loaded_art_track: Option<TrackId>,

    pub lyrics: LyricsState,
    pub lyrics_req_tx: Sender<LyricsRequest>,
    pub lyrics_res_rx: Receiver<LyricsLoaded>,
    pub loaded_lyrics_track: Option<TrackId>,
    pub lyrics_scroll: usize,
    pub view_mode: ViewMode,

    pub library_rx: Receiver<LibraryEvent>,
    pub scan_cancel: Arc<AtomicBool>,
    pub scanning: bool,
    pub scanned_count: usize,
    #[allow(dead_code)]
    pub roots: Vec<PathBuf>,

    pub tracks_by_id: HashMap<TrackId, TrackMeta>,
    pub all_tracks: Vec<TrackMeta>,
    pub visible_ids: Vec<TrackId>,
    pub local_rows: Vec<LocalRow>,
    pub current_playlist: Option<PathBuf>,
    pub selected_idx: usize,
    pub list_scroll: usize,

    pub queue: Vec<TrackId>,
    pub queue_pos: Option<usize>,
    pub history: Vec<TrackId>,
    pub queue_revision: u64,

    pub active_tab: SourceTab,
    pub search_query: String,
    pub search_focused: bool,
    pub show_help: bool,
    pub show_settings: bool,
    pub show_folder_picker: bool,
    pub folder_input: String,
    pub folder_presets: Vec<(String, PathBuf)>,
    pub folder_preset_idx: usize,
    pub audio_devices: Vec<String>,
    pub settings_selected: usize,

    pub stream_req_tx: Sender<StreamRequest>,
    pub stream_res_rx: Receiver<StreamResult>,
    pub yt_dlp_available: bool,
    pub ffmpeg_available: bool,
    pub yt_items: Vec<YtTrackItem>,
    pub yt_selected: usize,
    pub yt_scroll: usize,
    pub yt_busy: bool,
    pub sc_items: Vec<YtTrackItem>,
    pub sc_selected: usize,
    pub sc_scroll: usize,
    pub sc_busy: bool,

    pub radio_stations: Vec<RadioStation>,
    pub radio_selected: usize,
    pub radio_scroll: usize,
    pub radio_busy: bool,
    pub radio_loaded_once: bool,
    pub stream_now_playing: Option<TrackMeta>,

    pub status_msg: Option<(String, Instant)>,
    pub hitboxes: UiHitboxes,
    pub should_quit: bool,

    next_req_id: RequestId,
    last_click: Option<(usize, Instant)>,
}

impl App {
    pub fn new(cli_paths: Vec<PathBuf>) -> Result<Self, String> {
        let config = load_config();
        let startup = resolve_startup_library(&cli_paths, &config);
        let (roots, show_folder_picker) = match startup {
            StartupLibrary::Ready(r) => (r, false),
            StartupLibrary::NeedsPicker => (Vec::new(), true),
        };
        let (audio, analysis_cons, out_rate) = AudioEngine::start(
            config.volume,
            config.audio_device.clone(),
            config.output_mode,
        )?;
        let snapshot = audio.snapshot();
        let analyzer = AudioAnalyzer::new(analysis_cons, out_rate);
        let cover = CoverRenderer::new();
        let (art_req_tx, art_res_rx) = spawn_art_worker();
        let (lyrics_req_tx, lyrics_res_rx) = spawn_lyrics_worker();
        let (stream_req_tx, stream_res_rx) = spawn_stream_worker();
        let yt_dlp_available = find_yt_dlp().is_some();
        let ffmpeg_available = crate::core::stream::ffmpeg::find_ffmpeg().is_some();
        let audio_devices = list_output_devices();
        let folder_presets = suggested_music_folders();

        let (lib_tx, library_rx) = bounded::<LibraryEvent>(128);
        let scan_cancel = Arc::new(AtomicBool::new(false));
        let scanning = !roots.is_empty();
        if scanning {
            spawn_library_scan(roots.clone(), lib_tx, scan_cancel.clone());
        }

        Ok(Self {
            config,
            audio,
            snapshot,
            analyzer,
            cover,
            art_req_tx,
            art_res_rx,
            loaded_art_track: None,
            lyrics: LyricsState::Idle,
            lyrics_req_tx,
            lyrics_res_rx,
            loaded_lyrics_track: None,
            lyrics_scroll: 0,
            view_mode: ViewMode::Split,
            library_rx,
            scan_cancel,
            scanning,
            scanned_count: 0,
            roots,
            tracks_by_id: HashMap::new(),
            all_tracks: Vec::new(),
            visible_ids: Vec::new(),
            local_rows: Vec::new(),
            current_playlist: None,
            selected_idx: 0,
            list_scroll: 0,
            queue: Vec::new(),
            queue_pos: None,
            history: Vec::new(),
            queue_revision: 1,
            active_tab: SourceTab::Local,
            search_query: String::new(),
            search_focused: false,
            show_help: false,
            show_settings: false,
            show_folder_picker,
            folder_input: String::new(),
            folder_presets,
            folder_preset_idx: 0,
            audio_devices,
            settings_selected: 0,
            stream_req_tx,
            stream_res_rx,
            yt_dlp_available,
            ffmpeg_available,
            yt_items: Vec::new(),
            yt_selected: 0,
            yt_scroll: 0,
            yt_busy: false,
            sc_items: Vec::new(),
            sc_selected: 0,
            sc_scroll: 0,
            sc_busy: false,
            radio_stations: Vec::new(),
            radio_selected: 0,
            radio_scroll: 0,
            radio_busy: false,
            radio_loaded_once: false,
            stream_now_playing: None,
            status_msg: None,
            hitboxes: UiHitboxes::default(),
            should_quit: false,
            next_req_id: 1,
            last_click: None,
        })
    }

    fn alloc_req(&mut self) -> RequestId {
        let id = self.next_req_id;
        self.next_req_id += 1;
        id
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status_msg = Some((msg.into(), Instant::now()));
    }

    pub fn current_track(&self) -> Option<&TrackMeta> {
        let tid = self.snapshot.track_id?;
        if let Some(local) = self.tracks_by_id.get(&tid) {
            return Some(local);
        }
        if let Some(ref stream) = self.stream_now_playing
            && stream.id == tid
        {
            return Some(stream);
        }
        None
    }

    pub fn tick(&mut self, dt_secs: f32) {
        self.snapshot = self.audio.snapshot();
        let is_playing = self.snapshot.state == TransportState::Playing;
        self.analyzer.update(dt_secs, is_playing);
        self.cover.update(dt_secs, is_playing, self.config.cover_mode);

        // Request artwork whenever active track changes
        if let Some(tid) = self.snapshot.track_id
            && self.loaded_art_track != Some(tid)
        {
            self.loaded_art_track = Some(tid);
            if let Some(meta) = self.current_track().cloned() {
                let _ = self.art_req_tx.try_send(ArtRequest {
                    track_id: tid,
                    source: meta.source,
                });
            } else {
                self.cover.set_texture(
                    Arc::new(CoverTexture::procedural(tid)),
                    self.config.transition_particles,
                );
            }
        }

        // Apply loaded artwork if it matches the currently playing track
        while let Ok(loaded) = self.art_res_rx.try_recv() {
            if self.snapshot.track_id == Some(loaded.track_id)
                || self.loaded_art_track == Some(loaded.track_id)
            {
                self.cover
                    .set_texture(loaded.texture, self.config.transition_particles);
            }
        }

        // Request lyrics whenever active track changes
        if let Some(tid) = self.snapshot.track_id
            && self.loaded_lyrics_track != Some(tid)
        {
            self.loaded_lyrics_track = Some(tid);
            self.lyrics_scroll = 0;
            if let Some(meta) = self.current_track().cloned() {
                self.lyrics = LyricsState::Loading { track_id: tid };
                let _ = self.lyrics_req_tx.try_send(LyricsRequest {
                    track_id: tid,
                    source: meta.source,
                    artist: meta.artist,
                    title: meta.title,
                    album: meta.album,
                    duration_ms: meta.duration_ms,
                });
            }
        }

        // Apply loaded lyrics only if they still match the current track
        while let Ok(loaded) = self.lyrics_res_rx.try_recv() {
            if self.loaded_lyrics_track == Some(loaded.track_id) {
                self.lyrics = loaded.state;
            }
        }

        // Drain streaming worker results (YouTube search/resolve/download & Radio)
        while let Ok(res) = self.stream_res_rx.try_recv() {
            match res {
                StreamResult::YtSearchDone(items) => {
                    self.yt_busy = false;
                    self.yt_items = items;
                    self.yt_selected = 0;
                    self.yt_scroll = 0;
                }
                StreamResult::YtResolved {
                    item,
                    source,
                    duration_ms,
                } => {
                    self.yt_busy = false;
                    self.open_stream_track("yt", "YouTube", "YT", item, source, duration_ms);
                }
                StreamResult::ScSearchDone(items) => {
                    self.sc_busy = false;
                    self.sc_items = items;
                    self.sc_selected = 0;
                    self.sc_scroll = 0;
                }
                StreamResult::ScResolved {
                    item,
                    source,
                    duration_ms,
                } => {
                    self.sc_busy = false;
                    self.open_stream_track("sc", "SoundCloud", "SC", item, source, duration_ms);
                }
                StreamResult::YtDownloadDone { title, path } => {
                    self.set_status(format!("Скачано: {title} → {}", path.display()));
                }
                StreamResult::YtHelperInstalled(path) => {
                    self.yt_busy = false;
                    self.sc_busy = false;
                    self.yt_dlp_available = true;
                    self.set_status(format!("yt-dlp установлен: {}", path.display()));
                }
                StreamResult::FfmpegInstalled(path) => {
                    self.sc_busy = false;
                    self.ffmpeg_available = true;
                    self.set_status(format!("ffmpeg установлен: {}", path.display()));
                }
                StreamResult::RadioSearchDone(stations) => {
                    self.radio_busy = false;
                    self.radio_loaded_once = true;
                    // Put user favorites first, then search results (deduped by uuid)
                    let mut combined = self.config.favorite_stations.clone();
                    let fav_ids: HashSet<String> =
                        combined.iter().map(|s| s.uuid.clone()).collect();
                    for s in stations {
                        if !fav_ids.contains(&s.uuid) {
                            combined.push(s);
                        }
                    }
                    self.radio_stations = combined;
                    self.radio_selected = 0;
                    self.radio_scroll = 0;
                }
                StreamResult::Error(msg) => {
                    self.yt_busy = false;
                    self.sc_busy = false;
                    self.radio_busy = false;
                    self.set_status(msg);
                }
            }
        }

        if let Some((_, ts)) = &self.status_msg
            && ts.elapsed().as_secs() >= 5
        {
            self.status_msg = None;
        }

        // Drain audio events
        while let Ok(evt) = self.audio.evt_rx.try_recv() {
            match evt {
                AudioEvent::Opened { .. } => {
                    self.prime_next_track();
                }
                AudioEvent::TrackChanged { track_id, .. } => {
                    if let Some(pos) = self.queue.iter().position(|&id| id == track_id) {
                        self.queue_pos = Some(pos);
                    }
                    self.select_track_in_list(track_id);
                    self.prime_next_track();
                }
                AudioEvent::Ended { .. } => {
                    self.handle_track_ended();
                }
                AudioEvent::StreamMetadata { title } => {
                    if let Some(ref mut meta) = self.stream_now_playing {
                        if let Some((a, t)) = title.split_once(" - ") {
                            meta.artist = a.trim().to_string();
                            meta.title = t.trim().to_string();
                        } else {
                            meta.title = title;
                        }
                    }
                }
                AudioEvent::Error { message, .. } => {
                    self.set_status(message);
                }
                AudioEvent::TransportChanged(_)
                | AudioEvent::SeekCompleted { .. }
                | AudioEvent::DeviceChanged(_) => {}
            }
        }

        // Drain library events
        let mut library_dirty = false;
        while let Ok(evt) = self.library_rx.try_recv() {
            match evt {
                LibraryEvent::CacheLoaded(tracks) => {
                    for t in tracks {
                        self.tracks_by_id.insert(t.id, t);
                    }
                    library_dirty = true;
                }
                LibraryEvent::BatchAdded(tracks) => {
                    for t in tracks {
                        self.tracks_by_id.insert(t.id, t);
                    }
                    library_dirty = true;
                }
                LibraryEvent::ScanProgress { scanned } => {
                    self.scanned_count = scanned;
                }
                LibraryEvent::ScanFinished { total, errors } => {
                    self.scanning = false;
                    self.scanned_count = total;
                    if errors > 0 {
                        self.set_status(format!(
                            "Сканирование завершено: {total} треков ({errors} пропущено)"
                        ));
                    }
                    library_dirty = true;
                }
            }
        }

        if library_dirty {
            self.rebuild_library_view();
        }
    }

    pub fn rebuild_library_view(&mut self) {
        let prev_selected_track = match self.local_rows.get(self.selected_idx) {
            Some(LocalRow::Track(id)) => Some(*id),
            _ => None,
        };

        self.all_tracks = self.tracks_by_id.values().cloned().collect();
        sort_tracks(
            &mut self.all_tracks,
            self.config.sort_field,
            self.config.sort_dir,
        );

        let query = self.search_query.trim().to_lowercase();
        let terms: Vec<&str> = query.split_whitespace().collect();

        self.local_rows.clear();
        self.visible_ids.clear();

        if !terms.is_empty() {
            // Global search across all tracks and subfolder playlists
            for t in &self.all_tracks {
                if terms.iter().all(|term| t.search_haystack.contains(term)) {
                    self.visible_ids.push(t.id);
                    self.local_rows.push(LocalRow::Track(t.id));
                }
            }
        } else if let Some(ref pl_dir) = self.current_playlist {
            // Inside a subfolder playlist
            self.local_rows.push(LocalRow::BackToRoot);
            for t in &self.all_tracks {
                if let TrackSource::Local(ref p) = t.source
                    && p.starts_with(pl_dir)
                {
                    self.visible_ids.push(t.id);
                    self.local_rows.push(LocalRow::Track(t.id));
                }
            }
        } else {
            // Root view: group direct subfolders of roots as playlists, plus root-level tracks
            let mut playlist_counts: HashMap<PathBuf, usize> = HashMap::new();
            let mut root_tracks: Vec<TrackId> = Vec::new();

            for t in &self.all_tracks {
                if let TrackSource::Local(ref p) = t.source {
                    if let Some(root) = self.roots.iter().find(|r| p.starts_with(r))
                        && let Ok(rel) = p.strip_prefix(root)
                    {
                        let mut comps = rel.components();
                        if let Some(first) = comps.next() {
                            if comps.next().is_some() {
                                // Track is inside a subfolder -> count towards top-level subfolder playlist
                                let pl_path = root.join(first.as_os_str());
                                *playlist_counts.entry(pl_path).or_insert(0) += 1;
                                continue;
                            }
                        }
                    }
                    root_tracks.push(t.id);
                }
            }

            let mut playlists: Vec<(String, PathBuf, usize)> = playlist_counts
                .into_iter()
                .map(|(path, count)| {
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Playlist")
                        .to_string();
                    (name, path, count)
                })
                .collect();
            playlists.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));

            for (name, path, count) in playlists {
                self.local_rows.push(LocalRow::Playlist { name, path, count });
            }
            for id in root_tracks {
                self.visible_ids.push(id);
                self.local_rows.push(LocalRow::Track(id));
            }
        }

        if let Some(prev_id) = prev_selected_track {
            if let Some(new_idx) = self
                .local_rows
                .iter()
                .position(|r| matches!(r, LocalRow::Track(id) if *id == prev_id))
            {
                self.selected_idx = new_idx;
            } else if !self.local_rows.is_empty() {
                self.selected_idx = self.selected_idx.min(self.local_rows.len() - 1);
            } else {
                self.selected_idx = 0;
            }
        } else if !self.local_rows.is_empty() {
            self.selected_idx = self.selected_idx.min(self.local_rows.len() - 1);
        } else {
            self.selected_idx = 0;
        }
    }

    pub fn play_selected(&mut self) {
        let Some(row) = self.local_rows.get(self.selected_idx).cloned() else {
            return;
        };
        match row {
            LocalRow::BackToRoot => {
                self.exit_playlist();
            }
            LocalRow::Playlist { path, .. } => {
                self.current_playlist = Some(path);
                self.selected_idx = 0;
                self.list_scroll = 0;
                self.rebuild_library_view();
                if self.local_rows.len() > 1 {
                    self.selected_idx = 1; // focus first track inside playlist
                }
            }
            LocalRow::Track(track_id) => {
                self.rebuild_queue_starting_at(track_id);
                self.open_track(track_id, true);
            }
        }
    }

    pub fn exit_playlist(&mut self) {
        if self.current_playlist.take().is_some() {
            self.selected_idx = 0;
            self.list_scroll = 0;
            self.rebuild_library_view();
        }
    }

    pub fn play_track_at_visible_index(&mut self, idx: usize) {
        if idx < self.local_rows.len() {
            self.selected_idx = idx;
            // Single click opens playlist / back; double click plays track
            if matches!(
                self.local_rows.get(idx),
                Some(LocalRow::Playlist { .. } | LocalRow::BackToRoot)
            ) {
                self.play_selected();
                return;
            }
            let now = Instant::now();
            let is_double = self
                .last_click
                .map(|(last_i, ts)| last_i == idx && ts.elapsed().as_millis() < 450)
                .unwrap_or(false);
            self.last_click = Some((idx, now));
            if is_double {
                self.play_selected();
            }
        }
    }

    fn rebuild_queue_starting_at(&mut self, start_id: TrackId) {
        self.queue_revision += 1;
        if self.config.shuffle {
            let mut rest: Vec<TrackId> = self
                .visible_ids
                .iter()
                .copied()
                .filter(|&id| id != start_id)
                .collect();
            let mut rng = rand::rng();
            rest.shuffle(&mut rng);
            self.queue.clear();
            self.queue.push(start_id);
            self.queue.extend(rest);
            self.queue_pos = Some(0);
        } else {
            self.queue = self.visible_ids.clone();
            self.queue_pos = self.queue.iter().position(|&id| id == start_id);
        }
    }

    pub fn select_track_in_list(&mut self, track_id: TrackId) {
        if let Some(idx) = self
            .local_rows
            .iter()
            .position(|r| matches!(r, LocalRow::Track(id) if *id == track_id))
        {
            self.selected_idx = idx;
        }
    }

    fn open_track(&mut self, track_id: TrackId, autoplay: bool) {
        self.select_track_in_list(track_id);
        if let Some(cur) = self.snapshot.track_id
            && cur != track_id
        {
            self.history.push(cur);
            if self.history.len() > 200 {
                self.history.remove(0);
            }
        }
        let Some(meta) = self.tracks_by_id.get(&track_id) else {
            return;
        };
        let playable = Playable::from(meta);
        let request_id = self.alloc_req();
        let _ = self.audio.cmd_tx.send(AudioCommand::Open {
            playable,
            autoplay,
            request_id,
        });
    }

    fn peek_next_track_id(&self) -> Option<TrackId> {
        if self.queue.is_empty() {
            return None;
        }
        match self.config.repeat {
            RepeatMode::One => self.snapshot.track_id,
            RepeatMode::All => {
                let pos = self.queue_pos.unwrap_or(0);
                Some(self.queue[(pos + 1) % self.queue.len()])
            }
            RepeatMode::Off => {
                let pos = self.queue_pos?;
                self.queue.get(pos + 1).copied()
            }
        }
    }

    fn prime_next_track(&self) {
        let next_playable = self
            .peek_next_track_id()
            .and_then(|id| self.tracks_by_id.get(&id))
            .map(Playable::from);
        let _ = self.audio.cmd_tx.send(AudioCommand::PrimeNext {
            playable: next_playable,
            queue_revision: self.queue_revision,
        });
    }

    fn handle_track_ended(&mut self) {
        if let Some(next_id) = self.peek_next_track_id() {
            if self.config.repeat != RepeatMode::One {
                if let Some(pos) = self.queue_pos {
                    self.queue_pos = Some((pos + 1) % self.queue.len());
                }
            }
            self.open_track(next_id, true);
        }
    }

    pub fn toggle_pause(&mut self) {
        match self.snapshot.state {
            TransportState::Playing => {
                let _ = self.audio.cmd_tx.send(AudioCommand::SetPaused(true));
            }
            TransportState::Paused => {
                let _ = self.audio.cmd_tx.send(AudioCommand::SetPaused(false));
            }
            TransportState::Stopped => {
                if !self.visible_ids.is_empty() {
                    self.play_selected();
                }
            }
            TransportState::Buffering => {}
        }
    }

    pub fn next_track(&mut self) {
        if self.queue.is_empty() {
            if !self.visible_ids.is_empty() {
                self.play_selected();
            }
            return;
        }
        let next_pos = match self.queue_pos {
            Some(p) if p + 1 < self.queue.len() => p + 1,
            _ => 0,
        };
        self.queue_pos = Some(next_pos);
        let id = self.queue[next_pos];
        self.open_track(id, true);
    }

    pub fn prev_track(&mut self) {
        // If >3 seconds into track, restart current track first
        if self.snapshot.position_ms > 3000 && self.snapshot.track_id.is_some() {
            self.seek_to_ms(0);
            return;
        }
        if let Some(prev_id) = self.history.pop() {
            if let Some(pos) = self.queue.iter().position(|&id| id == prev_id) {
                self.queue_pos = Some(pos);
            }
            self.select_track_in_list(prev_id);
            let Some(meta) = self.tracks_by_id.get(&prev_id) else {
                return;
            };
            let playable = Playable::from(meta);
            let request_id = self.alloc_req();
            let _ = self.audio.cmd_tx.send(AudioCommand::Open {
                playable,
                autoplay: true,
                request_id,
            });
            return;
        }
        if let Some(pos) = self.queue_pos
            && pos > 0
        {
            self.queue_pos = Some(pos - 1);
            let id = self.queue[pos - 1];
            self.open_track(id, true);
        }
    }

    pub fn seek_relative_ms(&mut self, delta_ms: i64) {
        if !self.snapshot.seekable {
            return;
        }
        let cur = self.snapshot.position_ms as i64;
        let max_ms = self.snapshot.duration_ms.unwrap_or(u64::MAX) as i64;
        let target = (cur + delta_ms).clamp(0, max_ms) as u64;
        self.seek_to_ms(target);
    }

    pub fn seek_to_ms(&mut self, target_ms: u64) {
        if !self.snapshot.seekable {
            return;
        }
        let request_id = self.alloc_req();
        let _ = self.audio.cmd_tx.send(AudioCommand::Seek {
            target_ms,
            request_id,
        });
    }

    pub fn adjust_volume(&mut self, delta: f32) {
        let next = (self.config.volume + delta).clamp(0.0, 1.0);
        self.config.volume = (next * 100.0).round() / 100.0;
        let _ = self.audio.cmd_tx.send(AudioCommand::SetVolume(self.config.volume));
        save_config(&self.config);
    }

    pub fn toggle_shuffle(&mut self) {
        self.config.shuffle = !self.config.shuffle;
        save_config(&self.config);

        if let Some(cur_id) = self.snapshot.track_id {
            if self.config.shuffle {
                // Fisher-Yates on remaining tracks, keep current at current index
                let seen: HashSet<TrackId> = self.history.iter().copied().collect();
                let mut tail: Vec<TrackId> = self
                    .visible_ids
                    .iter()
                    .copied()
                    .filter(|&id| id != cur_id && !seen.contains(&id))
                    .collect();
                let mut rng = rand::rng();
                tail.shuffle(&mut rng);
                self.queue.clear();
                self.queue.push(cur_id);
                self.queue.extend(tail);
                self.queue_pos = Some(0);
            } else {
                self.queue = self.visible_ids.clone();
                self.queue_pos = self.queue.iter().position(|&id| id == cur_id);
            }
            self.queue_revision += 1;
            self.prime_next_track();
        }
    }

    pub fn cycle_repeat(&mut self) {
        self.config.repeat = self.config.repeat.next();
        save_config(&self.config);
        self.prime_next_track();
    }

    pub fn cycle_cover_mode(&mut self) {
        self.config.cover_mode = self.config.cover_mode.next();
        save_config(&self.config);
    }

    pub fn cycle_glyph_palette(&mut self) {
        self.config.glyph_palette = self.config.glyph_palette.next();
        save_config(&self.config);
    }

    pub fn cycle_visualizer_mode(&mut self) {
        self.config.visualizer_mode = self.config.visualizer_mode.next();
        save_config(&self.config);
    }

    pub fn toggle_zen(&mut self) {
        self.view_mode = match self.view_mode {
            ViewMode::Split => ViewMode::Zen,
            ViewMode::Zen => ViewMode::Split,
        };
    }

    pub fn cycle_zen_layout(&mut self) {
        self.config.zen_layout = self.config.zen_layout.next();
        save_config(&self.config);
    }

    pub fn scroll_lyrics(&mut self, delta: isize) {
        if let LyricsState::Plain { lines, .. } = &self.lyrics {
            let max_s = lines.len().saturating_sub(1);
            self.lyrics_scroll = (self.lyrics_scroll as isize + delta).clamp(0, max_s as isize) as usize;
        }
    }

    pub fn cycle_sort(&mut self, reverse_dir_only: bool) {
        if reverse_dir_only {
            self.config.sort_dir = self.config.sort_dir.toggle();
        } else {
            self.config.sort_field = self.config.sort_field.next();
            self.config.sort_dir = match self.config.sort_field {
                SortField::DateAdded | SortField::Quality => SortDir::Desc,
                _ => SortDir::Asc,
            };
        }
        save_config(&self.config);
        self.rebuild_library_view();
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.local_rows.is_empty() {
            self.selected_idx = 0;
            return;
        }
        let max_idx = self.local_rows.len() - 1;
        let next = (self.selected_idx as isize + delta).clamp(0, max_idx as isize) as usize;
        self.selected_idx = next;
    }

    pub fn open_folder_picker(&mut self) {
        self.show_settings = false;
        self.folder_presets = suggested_music_folders();
        self.folder_input = self
            .roots
            .first()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.folder_preset_idx = 0;
        self.show_folder_picker = true;
    }

    pub fn set_library_folder(&mut self, path: PathBuf) {
        if !path.exists() {
            self.set_status(format!("Папка не найдена: {}", path.display()));
            return;
        }
        // Cancel old scan and start fresh scan on the chosen folder
        self.scan_cancel.store(true, Ordering::Relaxed);
        self.scan_cancel = Arc::new(AtomicBool::new(false));

        self.roots = vec![path.clone()];
        self.config.library_roots = vec![path.clone()];
        save_config(&self.config);

        self.tracks_by_id.clear();
        self.all_tracks.clear();
        self.visible_ids.clear();
        self.local_rows.clear();
        self.current_playlist = None;
        self.selected_idx = 0;
        self.list_scroll = 0;
        self.scanned_count = 0;
        self.scanning = true;
        self.show_folder_picker = false;

        let (lib_tx, lib_rx) = bounded::<LibraryEvent>(128);
        self.library_rx = lib_rx;
        spawn_library_scan(self.roots.clone(), lib_tx, self.scan_cancel.clone());
        self.set_status(format!("Папка библиотеки: {}", path.display()));
    }

    /// Общая часть для YouTube/SoundCloud: собирает TrackMeta и открывает поток в аудио-движке.
    fn open_stream_track(
        &mut self,
        id_prefix: &str,
        album: &str,
        codec: &str,
        item: YtTrackItem,
        source: TrackSource,
        duration_ms: Option<u64>,
    ) {
        let tid = hash_str(&format!("{id_prefix}:{}", item.webpage_url));
        let meta = TrackMeta {
            id: tid,
            source,
            file_name: item.title.clone(),
            title: item.title.clone(),
            artist: item.artist.clone(),
            album: album.to_string(),
            track_number: None,
            disc_number: None,
            duration_ms,
            container: "stream".to_string(),
            codec: codec.to_string(),
            sample_rate: None,
            channels: Some(2),
            bit_depth: None,
            bitrate_kbps: None,
            file_size: 0,
            mtime_secs: 0,
            first_seen_secs: 0,
            search_haystack: String::new(),
        };
        self.stream_now_playing = Some(meta.clone());
        let playable = Playable::from(&meta);
        let req = self.alloc_req();
        let _ = self.audio.cmd_tx.send(AudioCommand::Open {
            playable,
            autoplay: true,
            request_id: req,
        });
    }

    pub fn switch_tab(&mut self, tab: SourceTab) {
        self.active_tab = tab;
        if tab == SourceTab::Radio && !self.radio_loaded_once && !self.radio_busy {
            self.radio_busy = true;
            let _ = self
                .stream_req_tx
                .try_send(StreamRequest::RadioSearch { query: String::new() });
        }
    }

    pub fn submit_search(&mut self) {
        self.search_focused = false;
        match self.active_tab {
            SourceTab::Local => {
                if !self.visible_ids.is_empty() {
                    self.play_selected();
                }
            }
            SourceTab::YouTube => {
                let q = self.search_query.trim().to_string();
                if !q.is_empty() {
                    self.yt_busy = true;
                    let _ = self.stream_req_tx.try_send(StreamRequest::YtSearch { query: q });
                }
            }
            SourceTab::SoundCloud => {
                let q = self.search_query.trim().to_string();
                if !q.is_empty() {
                    self.sc_busy = true;
                    let _ = self.stream_req_tx.try_send(StreamRequest::ScSearch { query: q });
                }
            }
            SourceTab::Radio => {
                let q = self.search_query.trim().to_string();
                self.radio_busy = true;
                let _ = self
                    .stream_req_tx
                    .try_send(StreamRequest::RadioSearch { query: q });
            }
        }
    }

    pub fn play_current_tab_selection(&mut self) {
        match self.active_tab {
            SourceTab::Local => self.play_selected(),
            SourceTab::YouTube => {
                if let Some(item) = self.yt_items.get(self.yt_selected).cloned() {
                    self.yt_busy = true;
                    self.set_status(format!("Загрузка потока: {}...", item.title));
                    let _ = self
                        .stream_req_tx
                        .try_send(StreamRequest::YtResolveAndPlay { item });
                }
            }
            SourceTab::SoundCloud => {
                if let Some(item) = self.sc_items.get(self.sc_selected).cloned() {
                    self.sc_busy = true;
                    self.set_status(format!("Загрузка потока: {}...", item.title));
                    let _ = self
                        .stream_req_tx
                        .try_send(StreamRequest::ScResolveAndPlay { item });
                }
            }
            SourceTab::Radio => {
                if let Some(st) = self.radio_stations.get(self.radio_selected).cloned() {
                    let tid = hash_str(&format!("radio:{}", st.uuid));
                    let meta = TrackMeta {
                        id: tid,
                        source: TrackSource::LiveStream {
                            url: st.url_resolved.clone(),
                            station_name: st.name.clone(),
                            station_uuid: Some(st.uuid.clone()),
                        },
                        file_name: st.name.clone(),
                        title: st.name.clone(),
                        artist: format!("RADIO · {}", st.country),
                        album: "Radio".to_string(),
                        track_number: None,
                        disc_number: None,
                        duration_ms: None,
                        container: "live".to_string(),
                        codec: st.codec.clone(),
                        sample_rate: None,
                        channels: Some(2),
                        bit_depth: None,
                        bitrate_kbps: if st.bitrate > 0 { Some(st.bitrate) } else { None },
                        file_size: 0,
                        mtime_secs: 0,
                        first_seen_secs: 0,
                        search_haystack: String::new(),
                    };
                    self.stream_now_playing = Some(meta.clone());
                    self.set_status(format!("Подключение к радио: {}...", st.name));
                    let playable = Playable::from(&meta);
                    let req = self.alloc_req();
                    let _ = self.audio.cmd_tx.send(AudioCommand::Open {
                        playable,
                        autoplay: true,
                        request_id: req,
                    });
                }
            }
        }
    }

    pub fn download_selected_yt(&mut self) {
        let dest = self
            .roots
            .first()
            .cloned()
            .unwrap_or_else(|| PathBuf::from("."));
        match self.active_tab {
            SourceTab::YouTube => {
                let Some(item) = self.yt_items.get(self.yt_selected).cloned() else {
                    return;
                };
                self.set_status(format!("Скачиваю «{}» в {}...", item.title, dest.display()));
                let _ = self
                    .stream_req_tx
                    .try_send(StreamRequest::YtDownload { item, dest_dir: dest });
            }
            SourceTab::SoundCloud => {
                let Some(item) = self.sc_items.get(self.sc_selected).cloned() else {
                    return;
                };
                self.set_status(format!("Скачиваю «{}» в {}...", item.title, dest.display()));
                let _ = self
                    .stream_req_tx
                    .try_send(StreamRequest::ScDownload { item, dest_dir: dest });
            }
            _ => {}
        }
    }

    pub fn install_yt_dlp(&mut self) {
        self.yt_busy = true;
        self.sc_busy = true;
        self.set_status("Скачиваю официальный yt-dlp с GitHub...");
        let _ = self.stream_req_tx.try_send(StreamRequest::YtInstallHelper);
    }

    pub fn install_ffmpeg(&mut self) {
        self.sc_busy = true;
        self.set_status("Скачиваю ffmpeg с GitHub (десятки МБ)...");
        let _ = self.stream_req_tx.try_send(StreamRequest::FfmpegInstall);
    }

    pub fn toggle_favorite_radio(&mut self) {
        if self.active_tab != SourceTab::Radio {
            return;
        }
        let Some(st) = self.radio_stations.get(self.radio_selected).cloned() else {
            return;
        };
        if let Some(pos) = self
            .config
            .favorite_stations
            .iter()
            .position(|f| f.uuid == st.uuid)
        {
            self.config.favorite_stations.remove(pos);
            self.set_status(format!("Убрано из избранного: {}", st.name));
        } else {
            self.config.favorite_stations.push(st.clone());
            self.set_status(format!("Добавлено в избранное ★: {}", st.name));
        }
        save_config(&self.config);
    }

    pub fn open_settings(&mut self) {
        self.audio_devices = list_output_devices();
        if let Some(ref cur) = self.config.audio_device
            && let Some(idx) = self.audio_devices.iter().position(|d| d == cur)
        {
            self.settings_selected = idx;
        } else {
            self.settings_selected = 0;
        }
        self.show_settings = true;
    }

    pub fn apply_selected_device(&mut self) {
        let dev = self.audio_devices.get(self.settings_selected).cloned();
        self.config.audio_device = dev.clone();
        save_config(&self.config);
        let _ = self.audio.cmd_tx.send(AudioCommand::SetDevice {
            device_name: dev.clone(),
            mode: self.config.output_mode,
        });
        if let Some(name) = dev {
            self.set_status(format!("Вывод: {name} ({:?})", self.config.output_mode));
        }
    }

    pub fn toggle_output_mode(&mut self) {
        #[cfg(windows)]
        {
            self.config.output_mode = match self.config.output_mode {
                OutputMode::Shared => OutputMode::Exclusive,
                OutputMode::Exclusive => OutputMode::Shared,
            };
            save_config(&self.config);
            let _ = self.audio.cmd_tx.send(AudioCommand::SetDevice {
                device_name: self.config.audio_device.clone(),
                mode: self.config.output_mode,
            });
            self.set_status(format!("Режим вывода: WASAPI {:?}", self.config.output_mode));
        }
        #[cfg(not(windows))]
        {
            self.set_status("На Linux вывод идёт через ALSA / PipeWire — выбери устройство ниже");
        }
    }

    pub fn move_active_list(&mut self, delta: isize) {
        match self.active_tab {
            SourceTab::Local => self.move_selection(delta),
            SourceTab::YouTube => {
                if !self.yt_items.is_empty() {
                    let max_i = self.yt_items.len() - 1;
                    self.yt_selected =
                        (self.yt_selected as isize + delta).clamp(0, max_i as isize) as usize;
                }
            }
            SourceTab::SoundCloud => {
                if !self.sc_items.is_empty() {
                    let max_i = self.sc_items.len() - 1;
                    self.sc_selected =
                        (self.sc_selected as isize + delta).clamp(0, max_i as isize) as usize;
                }
            }
            SourceTab::Radio => {
                if !self.radio_stations.is_empty() {
                    let max_i = self.radio_stations.len() - 1;
                    self.radio_selected =
                        (self.radio_selected as isize + delta).clamp(0, max_i as isize) as usize;
                }
            }
        }
    }

    pub fn click_active_list_row(&mut self, row: usize) {
        match self.active_tab {
            SourceTab::Local => {
                let idx = self.list_scroll + row;
                self.play_track_at_visible_index(idx);
            }
            SourceTab::YouTube => {
                let idx = self.yt_scroll + row;
                if idx < self.yt_items.len() {
                    self.yt_selected = idx;
                    self.play_current_tab_selection();
                }
            }
            SourceTab::SoundCloud => {
                let idx = self.sc_scroll + row;
                if idx < self.sc_items.len() {
                    self.sc_selected = idx;
                    self.play_current_tab_selection();
                }
            }
            SourceTab::Radio => {
                let idx = self.radio_scroll + row;
                if idx < self.radio_stations.len() {
                    self.radio_selected = idx;
                    self.play_current_tab_selection();
                }
            }
        }
    }

    pub fn shutdown(&mut self) {
        self.scan_cancel.store(true, Ordering::Relaxed);
        save_config(&self.config);
        self.audio.shutdown();
    }
}

fn hash_str(s: &str) -> TrackId {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}
