use crate::app::App;
use crate::core::types::{SourceTab, ViewMode};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;

pub fn handle_event(app: &mut App, evt: Event) {
    match evt {
        Event::Key(key) if key.kind == KeyEventKind::Press => handle_key(app, key),
        Event::Mouse(mouse) => handle_mouse(app, mouse),
        Event::Paste(text) => {
            let clean = text.trim().trim_matches('"');
            if app.show_folder_picker {
                app.folder_input.push_str(clean);
            } else if app.search_focused {
                app.search_query.push_str(clean);
                if app.active_tab == SourceTab::Local {
                    app.rebuild_library_view();
                }
            }
        }
        _ => {}
    }
}

fn handle_key(app: &mut App, key: KeyEvent) {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        app.should_quit = true;
        return;
    }

    if app.show_folder_picker {
        match key.code {
            KeyCode::Esc => {
                app.show_folder_picker = false;
            }
            KeyCode::Up => {
                app.folder_preset_idx = app.folder_preset_idx.saturating_sub(1);
                if let Some((_, p)) = app.folder_presets.get(app.folder_preset_idx) {
                    app.folder_input = p.display().to_string();
                }
            }
            KeyCode::Down => {
                if !app.folder_presets.is_empty() {
                    app.folder_preset_idx =
                        (app.folder_preset_idx + 1).min(app.folder_presets.len() - 1);
                    if let Some((_, p)) = app.folder_presets.get(app.folder_preset_idx) {
                        app.folder_input = p.display().to_string();
                    }
                }
            }
            KeyCode::Backspace => {
                app.folder_input.pop();
            }
            KeyCode::Enter => {
                let raw = app.folder_input.trim().trim_matches(|c| c == '"' || c == '\'');
                let target = if !raw.is_empty() {
                    crate::config::expand_user_path(raw)
                } else if let Some((_, p)) = app.folder_presets.get(app.folder_preset_idx) {
                    p.clone()
                } else {
                    return;
                };
                app.set_library_folder(target);
            }
            KeyCode::Char(c) => {
                app.folder_input.push(c);
            }
            _ => {}
        }
        return;
    }

    if app.show_settings {
        match key.code {
            KeyCode::Esc | KeyCode::Char('o') | KeyCode::Char('O') | KeyCode::Char('q') => {
                app.show_settings = false;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !app.audio_devices.is_empty() {
                    app.settings_selected =
                        (app.settings_selected + 1).min(app.audio_devices.len() - 1);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                app.settings_selected = app.settings_selected.saturating_sub(1);
            }
            KeyCode::Enter => {
                app.apply_selected_device();
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                app.open_folder_picker();
            }
            KeyCode::Char('m') | KeyCode::Char('M') => {
                app.toggle_output_mode();
            }
            KeyCode::Char('i') | KeyCode::Char('I') => {
                app.install_yt_dlp();
            }
            _ => {}
        }
        return;
    }

    if app.show_help {
        if matches!(
            key.code,
            KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q') | KeyCode::Char('Q')
        ) {
            app.show_help = false;
        }
        return;
    }

    if app.search_focused {
        match key.code {
            KeyCode::Esc => {
                app.search_focused = false;
            }
            KeyCode::Enter => {
                app.submit_search();
            }
            KeyCode::Backspace => {
                app.search_query.pop();
                if app.active_tab == SourceTab::Local {
                    app.rebuild_library_view();
                }
            }
            KeyCode::Char(c) => {
                app.search_query.push(c);
                if app.active_tab == SourceTab::Local {
                    app.rebuild_library_view();
                }
            }
            _ => {}
        }
        return;
    }

    match key.code {
        KeyCode::Char('q') | KeyCode::Char('Q') => app.should_quit = true,
        KeyCode::Char('?') => app.show_help = !app.show_help,
        KeyCode::Char('o') | KeyCode::Char('O') => app.open_settings(),
        KeyCode::Char('/') => app.search_focused = true,
        KeyCode::Esc => {
            if app.view_mode == ViewMode::Zen {
                app.view_mode = ViewMode::Split;
            } else if app.active_tab == SourceTab::SoundCloud && app.sc_playlist.is_some() {
                app.exit_sc_playlist();
            } else if !app.search_query.is_empty() {
                app.search_query.clear();
                if app.active_tab == SourceTab::Local {
                    app.rebuild_library_view();
                }
            }
        }
        KeyCode::Tab | KeyCode::Char('f') | KeyCode::Char('F') => app.toggle_zen(),
        KeyCode::Char('l') | KeyCode::Char('L') => {
            if app.view_mode == ViewMode::Zen {
                app.cycle_zen_layout();
            } else {
                app.view_mode = ViewMode::Zen;
            }
        }
        KeyCode::Char(' ') => app.toggle_pause(),
        KeyCode::Enter => {
            if app.view_mode == ViewMode::Split {
                app.play_current_tab_selection();
            }
        }
        KeyCode::Backspace => {
            if app.view_mode == ViewMode::Split {
                match app.active_tab {
                    SourceTab::Local => app.exit_playlist(),
                    SourceTab::SoundCloud => app.exit_sc_playlist(),
                    _ => {}
                }
            }
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if app.view_mode == ViewMode::Zen {
                app.scroll_lyrics(1);
            } else {
                app.move_active_list(1);
            }
        }
        KeyCode::Up | KeyCode::Char('k') => {
            if app.view_mode == ViewMode::Zen {
                app.scroll_lyrics(-1);
            } else {
                app.move_active_list(-1);
            }
        }
        KeyCode::PageDown => app.move_active_list(15),
        KeyCode::PageUp => app.move_active_list(-15),
        KeyCode::Home => match app.active_tab {
            SourceTab::Local => app.selected_idx = 0,
            SourceTab::YouTube => app.yt_selected = 0,
            SourceTab::SoundCloud => {
                app.sc_selected = 0;
                app.sc_detail_wait_since = std::time::Instant::now();
            }
            SourceTab::Radio => app.radio_selected = 0,
        },
        KeyCode::End => match app.active_tab {
            SourceTab::Local if !app.local_rows.is_empty() => {
                app.selected_idx = app.local_rows.len() - 1;
            }
            SourceTab::YouTube if !app.yt_items.is_empty() => {
                app.yt_selected = app.yt_items.len() - 1;
            }
            SourceTab::SoundCloud if app.sc_display_len() > 0 => {
                app.sc_selected = app.sc_display_len() - 1;
                app.sc_detail_wait_since = std::time::Instant::now();
                app.maybe_load_more_sc();
            }
            SourceTab::Radio if !app.radio_stations.is_empty() => {
                app.radio_selected = app.radio_stations.len() - 1;
            }
            _ => {}
        },
        KeyCode::Right => {
            if key.modifiers.contains(KeyModifiers::SHIFT) {
                app.next_track();
            } else {
                app.seek_relative_ms(10_000);
            }
        }
        KeyCode::Left => {
            if key.modifiers.contains(KeyModifiers::SHIFT) {
                app.prev_track();
            } else {
                app.seek_relative_ms(-10_000);
            }
        }
        KeyCode::Char('n') | KeyCode::Char('N') => app.next_track(),
        KeyCode::Char('p') | KeyCode::Char('P') => app.prev_track(),
        KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Char(']') => app.adjust_volume(0.05),
        KeyCode::Char('-') | KeyCode::Char('[') => app.adjust_volume(-0.05),
        KeyCode::Char('z') | KeyCode::Char('Z') => app.toggle_shuffle(),
        KeyCode::Char('r') | KeyCode::Char('R') => app.cycle_repeat(),
        KeyCode::Char('v') | KeyCode::Char('V') => app.cycle_cover_mode(),
        KeyCode::Char('g') | KeyCode::Char('G') => app.cycle_glyph_palette(),
        KeyCode::Char('e') | KeyCode::Char('E') => app.cycle_visualizer_mode(),
        KeyCode::Char('d') => app.download_selected_yt(),
        KeyCode::Char('D') => app.download_current_context(),
        KeyCode::Char('i') | KeyCode::Char('I') => {
            if matches!(app.active_tab, SourceTab::YouTube | SourceTab::SoundCloud)
                && !app.yt_dlp_available
            {
                app.install_yt_dlp();
            } else if app.active_tab == SourceTab::SoundCloud && !app.ffmpeg_available {
                app.install_ffmpeg();
            }
        }
        KeyCode::Char('b') | KeyCode::Char('B') => app.toggle_favorite_radio(),
        KeyCode::Char('s') => app.cycle_sort(false),
        KeyCode::Char('S') => app.cycle_sort(true),
        KeyCode::Char('1') => app.switch_tab(SourceTab::Local),
        KeyCode::Char('2') => app.switch_tab(SourceTab::YouTube),
        KeyCode::Char('3') => app.switch_tab(SourceTab::SoundCloud),
        KeyCode::Char('4') => app.switch_tab(SourceTab::Radio),
        _ => {}
    }
}

fn in_rect(x: u16, y: u16, r: Rect) -> bool {
    x >= r.x && x < r.x.saturating_add(r.width) && y >= r.y && y < r.y.saturating_add(r.height)
}

fn handle_mouse(app: &mut App, mouse: MouseEvent) {
    let x = mouse.column;
    let y = mouse.row;
    let hb = app.hitboxes;

    match mouse.kind {
        MouseEventKind::ScrollUp => {
            if in_rect(x, y, hb.btn_vol) {
                app.adjust_volume(0.05);
            } else if in_rect(x, y, hb.track_list) {
                app.move_active_list(-3);
            }
        }
        MouseEventKind::ScrollDown => {
            if in_rect(x, y, hb.btn_vol) {
                app.adjust_volume(-0.05);
            } else if in_rect(x, y, hb.track_list) {
                app.move_active_list(3);
            }
        }
        MouseEventKind::Down(MouseButton::Left) => {
            app.search_focused = false;
            if in_rect(x, y, hb.btn_back10) {
                app.seek_relative_ms(-10_000);
            } else if in_rect(x, y, hb.btn_prev) {
                app.prev_track();
            } else if in_rect(x, y, hb.btn_play) {
                app.toggle_pause();
            } else if in_rect(x, y, hb.btn_next) {
                app.next_track();
            } else if in_rect(x, y, hb.btn_fwd10) {
                app.seek_relative_ms(10_000);
            } else if in_rect(x, y, hb.btn_shuffle) {
                app.toggle_shuffle();
            } else if in_rect(x, y, hb.btn_repeat) {
                app.cycle_repeat();
            } else if in_rect(x, y, hb.btn_zen_layout) && app.view_mode == ViewMode::Zen {
                app.cycle_zen_layout();
            } else if in_rect(x, y, hb.btn_cover_mode) {
                app.cycle_cover_mode();
            } else if in_rect(x, y, hb.btn_glyph_mode) {
                app.cycle_glyph_palette();
            } else if in_rect(x, y, hb.btn_viz_mode) {
                app.cycle_visualizer_mode();
            } else if in_rect(x, y, hb.progress_bar) {
                if let Some(dur) = app.snapshot.duration_ms
                    && hb.progress_bar.width > 0
                {
                    let rel = (x - hb.progress_bar.x) as f64 / hb.progress_bar.width as f64;
                    let target = (dur as f64 * rel.clamp(0.0, 1.0)) as u64;
                    app.seek_to_ms(target);
                }
            } else if in_rect(x, y, hb.tab_local) {
                app.switch_tab(SourceTab::Local);
            } else if in_rect(x, y, hb.tab_youtube) {
                app.switch_tab(SourceTab::YouTube);
            } else if in_rect(x, y, hb.tab_soundcloud) {
                app.switch_tab(SourceTab::SoundCloud);
            } else if in_rect(x, y, hb.tab_radio) {
                app.switch_tab(SourceTab::Radio);
            } else if in_rect(x, y, hb.search_box) {
                app.search_focused = true;
            } else if in_rect(x, y, hb.sort_btn) && app.active_tab == SourceTab::Local {
                app.cycle_sort(false);
            } else if in_rect(x, y, hb.track_list) && app.view_mode == ViewMode::Split {
                let row = (y - hb.track_list.y) as usize;
                app.click_active_list_row(row);
            }
        }
        _ => {}
    }
}
