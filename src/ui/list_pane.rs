use crate::app::{App, LocalRow};
use crate::core::types::{SourceTab, format_time_ms};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};
use unicode_width::UnicodeWidthStr;

pub fn draw(frame: &mut Frame, app: &mut App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Source tabs + count
            Constraint::Length(1), // Search + Sort
            Constraint::Length(1), // Thin divider
            Constraint::Min(3),    // Track / YouTube / Radio list
        ])
        .split(area);

    draw_tabs(frame, app, chunks[0]);
    draw_search_and_sort(frame, app, chunks[1]);

    let divider = "─".repeat(chunks[2].width as usize);
    frame.render_widget(
        Paragraph::new(divider).style(Style::default().fg(Color::Rgb(42, 46, 56))),
        chunks[2],
    );

    match app.active_tab {
        SourceTab::Local => draw_local_list(frame, app, chunks[3]),
        SourceTab::YouTube => draw_stream_list(frame, app, chunks[3], false),
        SourceTab::SoundCloud => {
            if app.sc_playlist.is_some() {
                draw_sc_playlist(frame, app, chunks[3]);
            } else {
                draw_stream_list(frame, app, chunks[3], true);
            }
        }
        SourceTab::Radio => draw_radio_list(frame, app, chunks[3]),
    }
}

fn draw_tabs(frame: &mut Frame, app: &mut App, area: Rect) {
    let count_str = match app.active_tab {
        SourceTab::Local => {
            if app.scanning {
                format!("скан: {}...", app.scanned_count)
            } else {
                format!("{}", app.visible_ids.len())
            }
        }
        SourceTab::YouTube => {
            if app.yt_busy {
                "поиск...".to_string()
            } else {
                format!("{}", app.yt_items.len())
            }
        }
        SourceTab::SoundCloud => {
            if app.sc_busy {
                "поиск...".to_string()
            } else if let Some(pl) = &app.sc_playlist {
                if pl.loading && pl.entries.is_empty() {
                    "плейлист...".to_string()
                } else if let Some(total) = pl.total {
                    format!("{}/{}", pl.entries.len(), total)
                } else {
                    format!("{}", pl.entries.len())
                }
            } else {
                format!("{}", app.sc_items.len())
            }
        }
        SourceTab::Radio => {
            if app.radio_busy {
                "загрузка...".to_string()
            } else {
                format!("{}", app.radio_stations.len())
            }
        }
    };
    let count_w = count_str.width() as u16 + 1;

    let tabs = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(12), // 1 локальные
            Constraint::Length(2),
            Constraint::Length(10), // 2 youtube
            Constraint::Length(2),
            Constraint::Length(12), // 3 soundcloud
            Constraint::Length(2),
            Constraint::Length(8),  // 4 радио
            Constraint::Min(0),
            Constraint::Length(count_w),
        ])
        .split(area);

    app.hitboxes.tab_local = tabs[0];
    app.hitboxes.tab_youtube = tabs[2];
    app.hitboxes.tab_soundcloud = tabs[4];
    app.hitboxes.tab_radio = tabs[6];

    let style_for = |tab: SourceTab| {
        if app.active_tab == tab {
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::default().fg(Color::Rgb(105, 114, 130))
        }
    };

    frame.render_widget(Paragraph::new("1 локальные").style(style_for(SourceTab::Local)), tabs[0]);
    frame.render_widget(Paragraph::new("2 youtube").style(style_for(SourceTab::YouTube)), tabs[2]);
    frame.render_widget(
        Paragraph::new("3 soundcloud").style(style_for(SourceTab::SoundCloud)),
        tabs[4],
    );
    frame.render_widget(Paragraph::new("4 радио").style(style_for(SourceTab::Radio)), tabs[6]);
    frame.render_widget(
        Paragraph::new(count_str).style(Style::default().fg(Color::Rgb(95, 102, 118))),
        tabs[8],
    );
}

fn draw_search_and_sort(frame: &mut Frame, app: &mut App, area: Rect) {
    let right_hint = match app.active_tab {
        SourceTab::Local => format!(
            "сорт: {} {}",
            app.config.sort_field.label().to_lowercase(),
            app.config.sort_dir.arrow()
        ),
        SourceTab::YouTube => {
            if app.yt_dlp_available {
                "enter: играть · d: скачать".to_string()
            } else {
                "i: скачать yt-dlp".to_string()
            }
        }
        SourceTab::SoundCloud => {
            if !app.yt_dlp_available {
                "i: скачать yt-dlp".to_string()
            } else if let Some(dl) = &app.sc_playlist_download {
                let total = dl
                    .total
                    .map(|t| format!("/{t}"))
                    .unwrap_or_default();
                format!("↓ «{}»: {}{total}", dl.title, dl.done)
            } else if app.sc_playlist.is_some() {
                if !app.ffmpeg_available {
                    "enter: играть · D: плейлист · esc: назад · i: ffmpeg".to_string()
                } else {
                    "enter: играть · D: скачать плейлист · esc: назад".to_string()
                }
            } else if !app.ffmpeg_available {
                "enter: играть · d: скачать · i: ffmpeg (для HLS)".to_string()
            } else {
                "enter: играть · d: скачать".to_string()
            }
        }
        SourceTab::Radio => "enter: играть · b: ★".to_string(),
    };
    let right_w = right_hint.width() as u16 + 1;

    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(10), Constraint::Length(right_w)])
        .split(area);

    app.hitboxes.search_box = chunks[0];
    app.hitboxes.sort_btn = chunks[1];

    let placeholder = match app.active_tab {
        SourceTab::Local => "/ поиск треков...",
        SourceTab::YouTube => "/ поиск youtube или ссылка + enter...",
        SourceTab::SoundCloud => "/ поиск soundcloud или ссылка + enter...",
        SourceTab::Radio => "/ поиск радио (жанр / url) + enter...",
    };

    let search_line = if app.search_focused {
        Line::from(vec![
            Span::styled("/ ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
            Span::styled(&app.search_query, Style::default().fg(Color::White)),
            Span::styled("▌", Style::default().fg(Color::Cyan)),
        ])
    } else if app.search_query.is_empty() {
        Line::from(Span::styled(
            placeholder,
            Style::default().fg(Color::Rgb(85, 92, 108)),
        ))
    } else {
        Line::from(vec![
            Span::styled("/ ", Style::default().fg(Color::Cyan)),
            Span::styled(&app.search_query, Style::default().fg(Color::White)),
        ])
    };

    frame.render_widget(Paragraph::new(search_line), chunks[0]);
    frame.render_widget(
        Paragraph::new(right_hint).style(Style::default().fg(Color::Rgb(130, 142, 162))),
        chunks[1],
    );
}

fn draw_local_list(frame: &mut Frame, app: &mut App, area: Rect) {
    app.hitboxes.track_list = area;

    if app.local_rows.is_empty() {
        let msg = if app.scanning {
            "сканируем папку с музыкой..."
        } else if !app.search_query.is_empty() {
            "ничего не найдено"
        } else {
            "треков не найдено · нажми o → c чтобы выбрать папку"
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(msg, Style::default().fg(Color::Rgb(100, 108, 122)))),
            ]),
            area,
        );
        return;
    }

    let visible_h = area.height as usize;
    if visible_h > 0 {
        if app.selected_idx < app.list_scroll {
            app.list_scroll = app.selected_idx;
        } else if app.selected_idx >= app.list_scroll + visible_h {
            app.list_scroll = app.selected_idx + 1 - visible_h;
        }
    }

    let playing_id = app.snapshot.track_id;
    let total_w = area.width as usize;

    let items: Vec<ListItem> = app
        .local_rows
        .iter()
        .skip(app.list_scroll)
        .take(visible_h.max(1))
        .enumerate()
        .map(|(offset, row)| {
            let abs_idx = app.list_scroll + offset;
            let is_selected = abs_idx == app.selected_idx;

            match row {
                LocalRow::BackToRoot => {
                    let pl_name = app
                        .current_playlist
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|n| n.to_str())
                        .unwrap_or("плейлист");
                    let label = format!("← ..   /{pl_name}");
                    let st = if is_selected {
                        Style::default()
                            .bg(Color::Rgb(28, 34, 46))
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::Rgb(130, 145, 170))
                    };
                    ListItem::new(Line::from(Span::styled(label, st)))
                }
                LocalRow::Playlist { name, count, .. } => {
                    let prefix = if is_selected { "> " } else { "  " };
                    let right = format!("  {count} тр.");
                    let left_budget = total_w.saturating_sub(right.width() + 4);
                    let label = format!("/{name}");
                    let truncated = truncate_width(&label, left_budget);
                    let pad = left_budget.saturating_sub(truncated.width());

                    let row_style = if is_selected {
                        Style::default()
                            .bg(Color::Rgb(28, 34, 46))
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                            .fg(Color::Rgb(140, 185, 225))
                            .add_modifier(Modifier::BOLD)
                    };
                    let cnt_style = if is_selected {
                        Style::default()
                            .bg(Color::Rgb(28, 34, 46))
                            .fg(Color::Rgb(135, 150, 175))
                    } else {
                        Style::default().fg(Color::Rgb(95, 105, 122))
                    };

                    ListItem::new(Line::from(vec![
                        Span::styled(prefix, row_style),
                        Span::styled("▸ ", row_style),
                        Span::styled(truncated, row_style),
                        Span::styled(" ".repeat(pad), row_style),
                        Span::styled(right, cnt_style),
                    ]))
                }
                LocalRow::Track(id) => {
                    let is_playing = playing_id == Some(*id);
                    let Some(t) = app.tracks_by_id.get(id) else {
                        return ListItem::new("");
                    };

                    let prefix = if is_playing {
                        "▶ "
                    } else if is_selected {
                        "> "
                    } else {
                        "  "
                    };
                    let dur = t
                        .duration_ms
                        .map(format_time_ms)
                        .unwrap_or_else(|| "--:--".to_string());
                    let badge = t.quality_badge();
                    let right = format!("  {badge}  {dur}");
                    let right_w = right.width();
                    let left_budget = total_w.saturating_sub(right_w + 2);
                    let label = format!("{} — {}", t.artist, t.title);
                    let truncated = truncate_width(&label, left_budget);
                    let pad = left_budget.saturating_sub(truncated.width());

                    let row_style = if is_selected {
                        Style::default()
                            .bg(Color::Rgb(28, 34, 46))
                            .fg(if is_playing { Color::Cyan } else { Color::White })
                            .add_modifier(Modifier::BOLD)
                    } else if is_playing {
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::Rgb(190, 198, 212))
                    };

                    let badge_style = if is_selected {
                        Style::default()
                            .bg(Color::Rgb(28, 34, 46))
                            .fg(Color::Rgb(125, 140, 165))
                    } else {
                        Style::default().fg(Color::Rgb(90, 98, 114))
                    };

                    ListItem::new(Line::from(vec![
                        Span::styled(prefix, row_style),
                        Span::styled(truncated, row_style),
                        Span::styled(" ".repeat(pad), row_style),
                        Span::styled(right, badge_style),
                    ]))
                }
            }
        })
        .collect();

    let mut state = ListState::default();
    frame.render_stateful_widget(List::new(items), area, &mut state);
}

fn draw_stream_list(frame: &mut Frame, app: &mut App, area: Rect, soundcloud: bool) {
    app.hitboxes.track_list = area;

    if !app.yt_dlp_available {
        let lines = vec![
            Line::from(""),
            Line::from(Span::styled(
                "yt-dlp не найден на этом ПК.",
                Style::default().fg(Color::Yellow),
            )),
            Line::from(Span::styled(
                "Нажми I — плеер сам скачает официальный yt-dlp с GitHub.",
                Style::default().fg(Color::Rgb(150, 160, 178)),
            )),
        ];
        frame.render_widget(Paragraph::new(lines), area);
        return;
    }

    let (items_ref, selected, scroll_ref, busy, tag, busy_msg, idle_msg) = if soundcloud {
        (
            &app.sc_items,
            app.sc_selected,
            &mut app.sc_scroll,
            app.sc_busy,
            "SC",
            "ищу на soundcloud...",
            "нажми / — введи запрос или вставь ссылку soundcloud (трек / сет / профиль) и нажми enter",
        )
    } else {
        (
            &app.yt_items,
            app.yt_selected,
            &mut app.yt_scroll,
            app.yt_busy,
            "YT",
            "ищу на youtube...",
            "нажми / — введи запрос или вставь ссылку youtube и нажми enter",
        )
    };

    if items_ref.is_empty() {
        let msg = if busy { busy_msg } else { idle_msg };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(msg, Style::default().fg(Color::Rgb(110, 118, 134)))),
            ]),
            area,
        );
        return;
    }

    let visible_h = area.height as usize;
    if visible_h > 0 {
        if selected < *scroll_ref {
            *scroll_ref = selected;
        } else if selected >= *scroll_ref + visible_h {
            *scroll_ref = selected + 1 - visible_h;
        }
    }
    let scroll = *scroll_ref;

    let total_w = area.width as usize;
    let items: Vec<ListItem> = items_ref
        .iter()
        .skip(scroll)
        .take(visible_h.max(1))
        .enumerate()
        .map(|(off, it)| {
            let abs = scroll + off;
            let is_sel = abs == selected;
            let prefix = if is_sel { "> " } else { "  " };
            let dur = it
                .duration_ms
                .map(format_time_ms)
                .unwrap_or_else(|| "live".to_string());
            let right = format!("  {tag}  {dur}");
            let left_budget = total_w.saturating_sub(right.width() + 2);
            let label = format!("{} — {}", it.artist, it.title);
            let truncated = truncate_width(&label, left_budget);
            let pad = left_budget.saturating_sub(truncated.width());

            let row_style = if is_sel {
                Style::default()
                    .bg(Color::Rgb(28, 34, 46))
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Rgb(190, 198, 212))
            };
            let right_style = if is_sel {
                Style::default().bg(Color::Rgb(28, 34, 46)).fg(Color::Cyan)
            } else {
                Style::default().fg(Color::Rgb(90, 98, 114))
            };
            ListItem::new(Line::from(vec![
                Span::styled(prefix, row_style),
                Span::styled(truncated, row_style),
                Span::styled(" ".repeat(pad), row_style),
                Span::styled(right, right_style),
            ]))
        })
        .collect();

    let mut state = ListState::default();
    frame.render_stateful_widget(List::new(items), area, &mut state);
}

fn draw_sc_playlist(frame: &mut Frame, app: &mut App, area: Rect) {
    app.hitboxes.track_list = area;

    if !app.yt_dlp_available {
        let lines = vec![
            Line::from(""),
            Line::from(Span::styled(
                "yt-dlp не найден на этом ПК.",
                Style::default().fg(Color::Yellow),
            )),
            Line::from(Span::styled(
                "Нажми I — плеер сам скачает официальный yt-dlp с GitHub.",
                Style::default().fg(Color::Rgb(150, 160, 178)),
            )),
        ];
        frame.render_widget(Paragraph::new(lines), area);
        return;
    }

    let Some(pl) = &app.sc_playlist else {
        return;
    };

    if pl.entries.is_empty() {
        let msg = if pl.loading {
            "загружаю плейлист soundcloud..."
        } else {
            "плейлист пуст · esc — назад к результатам"
        };
        let lines = vec![
            Line::from(""),
            Line::from(Span::styled(
                format!("  {}", pl.title),
                Style::default()
                    .fg(Color::Rgb(140, 185, 225))
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(Span::styled(msg, Style::default().fg(Color::Rgb(110, 118, 134)))),
        ];
        frame.render_widget(Paragraph::new(lines), area);
        return;
    }

    let visible_h = area.height as usize;
    if visible_h > 0 {
        if app.sc_selected < app.sc_scroll {
            app.sc_scroll = app.sc_selected;
        } else if app.sc_selected >= app.sc_scroll + visible_h {
            app.sc_scroll = app.sc_selected + 1 - visible_h;
        }
    }
    let scroll = app.sc_scroll;
    let display_len = pl.entries.len() + 1;
    let total_w = area.width as usize;

    let items: Vec<ListItem> = (scroll..display_len.min(scroll + visible_h.max(1)))
        .map(|abs| {
            let is_sel = abs == app.sc_selected;
            if abs == 0 {
                // Строка «назад»: счётчик загруженного / всего + прогресс скачивания.
                let right = if let Some(dl) = &app.sc_playlist_download {
                    let total = dl
                        .total
                        .map(|t| format!("/{t}"))
                        .unwrap_or_default();
                    format!("  ↓ {}{total}", dl.done)
                } else if let Some(total) = pl.total {
                    format!("  {}/{total} тр.", pl.entries.len())
                } else {
                    format!("  {} тр.", pl.entries.len())
                };
                let left_budget = total_w.saturating_sub(right.width() + 2);
                let label = format!("← ..   ♫ {}", pl.title);
                let truncated = truncate_width(&label, left_budget);
                let pad = left_budget.saturating_sub(truncated.width());
                let row_style = if is_sel {
                    Style::default()
                        .bg(Color::Rgb(28, 34, 46))
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(Color::Rgb(140, 185, 225))
                        .add_modifier(Modifier::BOLD)
                };
                let right_style = if is_sel {
                    Style::default()
                        .bg(Color::Rgb(28, 34, 46))
                        .fg(Color::Rgb(135, 150, 175))
                } else {
                    Style::default().fg(Color::Rgb(95, 105, 122))
                };
                return ListItem::new(Line::from(vec![
                    Span::styled(truncated, row_style),
                    Span::styled(" ".repeat(pad), row_style),
                    Span::styled(right, right_style),
                ]));
            }

            let it = &pl.entries[abs - 1];
            let is_playing = app.is_sc_track_playing(it);
            let is_nested = crate::core::stream::soundcloud::is_playlist_url(&it.webpage_url);
            let prefix = if is_playing {
                "▶ "
            } else if is_sel {
                "> "
            } else {
                "  "
            };
            let right = if is_nested {
                "  плейлист".to_string()
            } else if let Some(d) = it.duration_ms {
                format!("  SC  {}", format_time_ms(d))
            } else {
                "  SC  …".to_string()
            };
            let left_budget = total_w.saturating_sub(right.width() + 2);
            let label = if it.title == "Без названия" {
                format!("{} · загрузка метаданных…", it.artist)
            } else {
                format!("{} — {}", it.artist, it.title)
            };
            let truncated = truncate_width(&label, left_budget);
            let pad = left_budget.saturating_sub(truncated.width());

            let row_style = if is_sel {
                Style::default()
                    .bg(Color::Rgb(28, 34, 46))
                    .fg(if is_playing { Color::Cyan } else { Color::White })
                    .add_modifier(Modifier::BOLD)
            } else if is_playing {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else if is_nested {
                Style::default().fg(Color::Rgb(140, 185, 225))
            } else {
                Style::default().fg(Color::Rgb(190, 198, 212))
            };
            let right_style = if is_sel {
                Style::default()
                    .bg(Color::Rgb(28, 34, 46))
                    .fg(Color::Rgb(130, 145, 170))
            } else {
                Style::default().fg(Color::Rgb(90, 98, 114))
            };

            ListItem::new(Line::from(vec![
                Span::styled(prefix, row_style),
                Span::styled(truncated, row_style),
                Span::styled(" ".repeat(pad), row_style),
                Span::styled(right, right_style),
            ]))
        })
        .collect();

    let mut state = ListState::default();
    frame.render_stateful_widget(List::new(items), area, &mut state);
}

fn draw_radio_list(frame: &mut Frame, app: &mut App, area: Rect) {
    app.hitboxes.track_list = area;

    if app.radio_stations.is_empty() {
        let msg = if app.radio_busy {
            "загружаю станции с radio-browser.info..."
        } else {
            "нажми / чтобы найти радио (lofi, rock, synthwave) или вставить прямой url"
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(msg, Style::default().fg(Color::Rgb(110, 118, 134)))),
            ]),
            area,
        );
        return;
    }

    let visible_h = area.height as usize;
    if visible_h > 0 {
        if app.radio_selected < app.radio_scroll {
            app.radio_scroll = app.radio_selected;
        } else if app.radio_selected >= app.radio_scroll + visible_h {
            app.radio_scroll = app.radio_selected + 1 - visible_h;
        }
    }

    let total_w = area.width as usize;
    let items: Vec<ListItem> = app
        .radio_stations
        .iter()
        .skip(app.radio_scroll)
        .take(visible_h.max(1))
        .enumerate()
        .map(|(off, st)| {
            let abs = app.radio_scroll + off;
            let is_sel = abs == app.radio_selected;
            let is_fav = app.config.favorite_stations.iter().any(|f| f.uuid == st.uuid);
            let prefix = if is_fav {
                "★ "
            } else if is_sel {
                "> "
            } else {
                "  "
            };
            let right = if st.bitrate > 0 {
                format!("  {} {}k  {}", st.codec, st.bitrate, st.country)
            } else {
                format!("  {}  {}", st.codec, st.country)
            };
            let left_budget = total_w.saturating_sub(right.width() + 2);
            let truncated = truncate_width(&st.name, left_budget);
            let pad = left_budget.saturating_sub(truncated.width());

            let row_style = if is_sel {
                Style::default()
                    .bg(Color::Rgb(28, 34, 46))
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
            } else if is_fav {
                Style::default().fg(Color::Cyan)
            } else {
                Style::default().fg(Color::Rgb(190, 198, 212))
            };
            let right_style = if is_sel {
                Style::default()
                    .bg(Color::Rgb(28, 34, 46))
                    .fg(Color::Rgb(130, 145, 170))
            } else {
                Style::default().fg(Color::Rgb(90, 98, 114))
            };

            ListItem::new(Line::from(vec![
                Span::styled(prefix, row_style),
                Span::styled(truncated, row_style),
                Span::styled(" ".repeat(pad), row_style),
                Span::styled(right, right_style),
            ]))
        })
        .collect();

    let mut state = ListState::default();
    frame.render_stateful_widget(List::new(items), area, &mut state);
}

fn truncate_width(s: &str, max_w: usize) -> String {
    if max_w == 0 {
        return String::new();
    }
    if s.width() <= max_w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0usize;
    let limit = max_w.saturating_sub(1);
    for ch in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + cw > limit {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push('…');
    out
}
