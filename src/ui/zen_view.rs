use crate::app::App;
use crate::core::lyrics::{LyricLine, LyricsState};
use crate::core::types::{TransportState, VisualizerMode, ZenLayout, format_time_ms};
use crate::ui::art_widget::{AsciiFrameWidget, FullscreenTowersWidget};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

pub fn draw(frame: &mut Frame, app: &mut App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Zen mode bar: l:обложка+текст · v:диск · g:ascii · e:выкл
            Constraint::Min(8),    // Main Zen body
            Constraint::Length(1), // Spacer
            Constraint::Length(1), // Compact now-playing + clickable progress bar
        ])
        .split(area);

    draw_zen_top_bar(frame, app, chunks[0]);

    match app.config.zen_layout {
        ZenLayout::CoverLyrics => draw_cover_and_lyrics(frame, app, chunks[1]),
        ZenLayout::Towers => draw_towers_with_cover_and_lyrics(frame, app, chunks[1]),
        ZenLayout::SideLyrics => draw_side_lyrics(frame, app, chunks[1]),
    }

    draw_zen_transport(frame, app, chunks[3]);
}

fn draw_zen_top_bar(frame: &mut Frame, app: &mut App, area: Rect) {
    let lay_txt = format!("l:{}", app.config.zen_layout.label());
    let cov_txt = format!("v:{}", app.config.cover_mode.label());
    let gly_txt = format!("g:{}", app.config.glyph_palette.label());
    let viz_txt = format!("e:{}", app.config.visualizer_mode.label());

    let w0 = lay_txt.chars().count() as u16 + 2;
    let w1 = cov_txt.chars().count() as u16 + 2;
    let w2 = gly_txt.chars().count() as u16 + 2;
    let w3 = viz_txt.chars().count() as u16 + 2;
    let total = w0 + 1 + w1 + 1 + w2 + 1 + w3;
    let pad = area.width.saturating_sub(total) / 2;

    let row = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(pad),
            Constraint::Length(w0),
            Constraint::Length(1),
            Constraint::Length(w1),
            Constraint::Length(1),
            Constraint::Length(w2),
            Constraint::Length(1),
            Constraint::Length(w3),
            Constraint::Min(0),
        ])
        .split(area);

    app.hitboxes.btn_zen_layout = row[1];
    app.hitboxes.btn_cover_mode = row[3];
    app.hitboxes.btn_glyph_mode = row[5];
    app.hitboxes.btn_viz_mode = row[7];

    let style = Style::default().fg(Color::Rgb(105, 114, 132));
    let sep = Style::default().fg(Color::Rgb(55, 62, 74));

    frame.render_widget(
        Paragraph::new(lay_txt)
            .style(style)
            .alignment(Alignment::Center),
        row[1],
    );
    frame.render_widget(Paragraph::new("·").style(sep), row[2]);
    frame.render_widget(
        Paragraph::new(cov_txt)
            .style(style)
            .alignment(Alignment::Center),
        row[3],
    );
    frame.render_widget(Paragraph::new("·").style(sep), row[4]);
    frame.render_widget(
        Paragraph::new(gly_txt)
            .style(style)
            .alignment(Alignment::Center),
        row[5],
    );
    frame.render_widget(Paragraph::new("·").style(sep), row[6]);
    frame.render_widget(
        Paragraph::new(viz_txt)
            .style(style)
            .alignment(Alignment::Center),
        row[7],
    );
}

fn draw_cover_and_lyrics(frame: &mut Frame, app: &mut App, area: Rect) {
    let lyric_h = if area.height >= 24 {
        5
    } else {
        3
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(6),
            Constraint::Length(1),
            Constraint::Length(lyric_h),
        ])
        .split(area);

    render_cover_into(frame, app, chunks[0]);
    draw_karaoke_block(frame, app, chunks[2], lyric_h as usize);
}

/// Towers mode: large cover at top-center, lyrics directly below it, and jumping EQ towers at the bottom.
fn draw_towers_with_cover_and_lyrics(frame: &mut Frame, app: &mut App, area: Rect) {
    let lyric_h: u16 = if area.height >= 26 { 3 } else { 1 };
    let towers_h: u16 = (area.height / 3).clamp(5, 14);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(6),          // Cover art centered above
            Constraint::Length(1),       // Spacer
            Constraint::Length(lyric_h), // Lyrics directly under cover
            Constraint::Length(1),       // Spacer
            Constraint::Length(towers_h), // Jumping EQ towers across full width
        ])
        .split(area);

    render_cover_into(frame, app, chunks[0]);
    draw_karaoke_block(frame, app, chunks[2], lyric_h as usize);

    let (c1, c2) = app.cover.accent_rgb();
    let padded = Rect {
        x: chunks[4].x + 2,
        y: chunks[4].y,
        width: chunks[4].width.saturating_sub(4),
        height: chunks[4].height,
    };
    frame.render_widget(
        FullscreenTowersWidget {
            analysis: app.analyzer.frame(),
            accent1: c1,
            accent2: c2,
        },
        padded,
    );
}

/// Side lyrics mode: cover on the left, vertically & horizontally centered prev/active/next lyrics on the right.
fn draw_side_lyrics(frame: &mut Frame, app: &mut App, area: Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(2),
            Constraint::Percentage(46),
            Constraint::Length(3),
            Constraint::Min(20),
            Constraint::Length(2),
        ])
        .split(area);

    render_cover_into(frame, app, cols[1]);

    let vlines: Vec<Line> = (0..cols[2].height)
        .map(|_| Line::from(Span::styled(" │ ", Style::default().fg(Color::Rgb(42, 46, 56)))))
        .collect();
    frame.render_widget(Paragraph::new(vlines), cols[2]);

    // Vertically center the prev / active / next lyrics block in the right pane
    let block_h: u16 = 5; // prev, blank, ACTIVE, blank, next
    let top_pad = cols[3].height.saturating_sub(block_h) / 2;
    let right_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(top_pad),
            Constraint::Length(block_h),
            Constraint::Min(0),
        ])
        .split(cols[3]);

    draw_side_focused_lyrics(frame, app, right_rows[1]);
}

fn render_cover_into(frame: &mut Frame, app: &mut App, area: Rect) {
    if area.width < 6 || area.height < 4 {
        return;
    }
    let analysis = app.analyzer.frame();
    let orbit_bands = if app.config.visualizer_mode == VisualizerMode::Orbit {
        Some(&analysis.bands)
    } else {
        None
    };
    app.cover.render(
        area.width as usize,
        area.height as usize,
        app.config.cover_mode,
        app.config.glyph_palette,
        analysis.bass,
        orbit_bands,
    );
    frame.render_widget(
        AsciiFrameWidget {
            frame: &app.cover.frame,
        },
        area,
    );
}

fn accent_color(app: &App) -> Color {
    let (c1, _) = app.cover.accent_rgb();
    Color::Rgb(c1.r.max(135), c1.g.max(135), c1.b.max(135))
}

/// Renders the active lyric line with per-word karaoke highlighting interpolated across the line's duration.
fn build_active_word_line(
    lines: &[LyricLine],
    active_idx: usize,
    pos_ms: u64,
    track_dur_ms: Option<u64>,
    accent: Color,
) -> Line<'static> {
    let line = &lines[active_idx];
    let text = line.text.trim();
    if text.is_empty() {
        return Line::from("");
    }

    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Line::from("");
    }

    let start_ms = line.time_ms;
    let end_ms = lines
        .get(active_idx + 1)
        .map(|next| next.time_ms)
        .or(track_dur_ms)
        .unwrap_or(start_ms + 3500)
        .max(start_ms + 400);
    // Cap overly long instrumental gaps so words don't stall at the start of a line
    let effective_dur = (end_ms - start_ms).min(7500).max(400);
    let progress = ((pos_ms.saturating_sub(start_ms)) as f64 / effective_dur as f64).clamp(0.0, 0.9999);

    // Weight each word by its character count (+1 pause weight) for natural pacing
    let weights: Vec<f64> = words
        .iter()
        .map(|w| (w.chars().count().max(1) as f64) + 1.2)
        .collect();
    let total_w: f64 = weights.iter().sum();
    let target_w = progress * total_w;

    let mut acc = 0.0f64;
    let mut active_word_idx = words.len() - 1;
    for (i, w) in weights.iter().enumerate() {
        acc += *w;
        if target_w < acc {
            active_word_idx = i;
            break;
        }
    }

    let sung_style = Style::default()
        .fg(Color::Rgb(215, 222, 236))
        .add_modifier(Modifier::BOLD);
    let cur_style = Style::default()
        .fg(accent)
        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    let upcoming_style = Style::default().fg(Color::Rgb(145, 155, 175));

    let mut spans: Vec<Span<'static>> = Vec::with_capacity(words.len() * 2 + 1);
    for (i, w) in words.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw(" "));
        }
        let st = if i < active_word_idx {
            sung_style
        } else if i == active_word_idx {
            cur_style
        } else {
            upcoming_style
        };
        spans.push(Span::styled((*w).to_string(), st));
    }

    Line::from(spans)
}

fn draw_karaoke_block(frame: &mut Frame, app: &App, area: Rect, max_lines: usize) {
    let pos_ms = app.snapshot.position_ms;
    let accent = accent_color(app);
    let dim_near = Style::default().fg(Color::Rgb(110, 118, 134));
    let dim_far = Style::default().fg(Color::Rgb(68, 74, 88));

    let out_lines: Vec<Line<'static>> = match &app.lyrics {
        LyricsState::Idle => vec![],
        LyricsState::Loading { .. } => vec![Line::from(Span::styled("поиск текста...", dim_near))],
        LyricsState::Instrumental => vec![Line::from(Span::styled(
            "♪ инструментальная композиция",
            dim_near,
        ))],
        LyricsState::Unavailable => vec![Line::from(Span::styled("текст не найден", dim_far))],
        LyricsState::Synced { lines, .. } => {
            let active = app.lyrics.active_synced_index(pos_ms);
            let center = active.unwrap_or(0) as isize;
            let half = (max_lines / 2) as isize;
            let mut rendered = Vec::with_capacity(max_lines);
            for offset in -half..=(max_lines as isize - half - 1) {
                let idx = center + offset;
                if idx < 0 || idx >= lines.len() as isize {
                    rendered.push(Line::from(""));
                } else if active == Some(idx as usize) {
                    rendered.push(build_active_word_line(
                        lines,
                        idx as usize,
                        pos_ms,
                        app.snapshot.duration_ms,
                        accent,
                    ));
                } else {
                    let st = if offset.abs() == 1 { dim_near } else { dim_far };
                    rendered.push(Line::from(Span::styled(lines[idx as usize].text.clone(), st)));
                }
            }
            rendered
        }
        LyricsState::Plain { lines, .. } => {
            let start = app.lyrics_scroll.min(lines.len().saturating_sub(1));
            lines
                .iter()
                .skip(start)
                .take(max_lines)
                .map(|l| Line::from(Span::styled(l.clone(), dim_near)))
                .collect()
        }
    };

    frame.render_widget(
        Paragraph::new(out_lines)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        area,
    );
}

/// Centered 3-line focus view (prev / ACTIVE with word highlight / next) with breathing space.
fn draw_side_focused_lyrics(frame: &mut Frame, app: &App, area: Rect) {
    let pos_ms = app.snapshot.position_ms;
    let accent = accent_color(app);
    let dim_prev_next = Style::default().fg(Color::Rgb(105, 114, 130));
    let far = Style::default().fg(Color::Rgb(70, 76, 90));

    let out_lines: Vec<Line<'static>> = match &app.lyrics {
        LyricsState::Idle => vec![Line::from(""), Line::from(""), Line::from(Span::styled("выбери трек", far))],
        LyricsState::Loading { .. } => vec![
            Line::from(""),
            Line::from(""),
            Line::from(Span::styled("поиск текста...", dim_prev_next)),
        ],
        LyricsState::Instrumental => vec![
            Line::from(""),
            Line::from(""),
            Line::from(Span::styled("♪ инструментальная композиция", dim_prev_next)),
        ],
        LyricsState::Unavailable => vec![
            Line::from(""),
            Line::from(""),
            Line::from(Span::styled("текст не найден", far)),
        ],
        LyricsState::Synced { lines, .. } => {
            let active = app.lyrics.active_synced_index(pos_ms);
            let cur = active.unwrap_or(0);
            let prev_line = if active.is_some() && cur > 0 {
                Line::from(Span::styled(lines[cur - 1].text.clone(), dim_prev_next))
            } else {
                Line::from("")
            };
            let active_line = if let Some(a) = active {
                build_active_word_line(lines, a, pos_ms, app.snapshot.duration_ms, accent)
            } else if !lines.is_empty() {
                Line::from(Span::styled(lines[0].text.clone(), dim_prev_next))
            } else {
                Line::from("")
            };
            let next_idx = if active.is_some() { cur + 1 } else { 1 };
            let next_line = if next_idx < lines.len() {
                Line::from(Span::styled(lines[next_idx].text.clone(), dim_prev_next))
            } else {
                Line::from("")
            };

            vec![
                prev_line,
                Line::from(""),
                active_line,
                Line::from(""),
                next_line,
            ]
        }
        LyricsState::Plain { lines, .. } => {
            let cur = app.lyrics_scroll.min(lines.len().saturating_sub(1));
            let prev = if cur > 0 {
                Line::from(Span::styled(lines[cur - 1].clone(), dim_prev_next))
            } else {
                Line::from("")
            };
            let active = lines
                .get(cur)
                .map(|s| {
                    Line::from(Span::styled(
                        s.clone(),
                        Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
                    ))
                })
                .unwrap_or_else(|| Line::from(""));
            let next = lines
                .get(cur + 1)
                .map(|s| Line::from(Span::styled(s.clone(), dim_prev_next)))
                .unwrap_or_else(|| Line::from(""));
            vec![prev, Line::from(""), active, Line::from(""), next]
        }
    };

    frame.render_widget(
        Paragraph::new(out_lines)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn draw_zen_transport(frame: &mut Frame, app: &mut App, area: Rect) {
    let icon = if app.snapshot.state == TransportState::Playing {
        "▶"
    } else {
        "||"
    };
    let track_label = match app.current_track() {
        Some(t) => format!("  {icon} {} — {}  ", t.artist, t.title),
        None => format!("  {icon} ничего не играет  "),
    };
    let pos_ms = app.snapshot.position_ms;
    let dur_ms = app.snapshot.duration_ms.unwrap_or(0);
    let time_str = format!(" {} / {}  ", format_time_ms(pos_ms), format_time_ms(dur_ms));

    let left_w = (track_label.chars().count() as u16).min(area.width / 2);
    let right_w = (time_str.chars().count() as u16).min(area.width / 3);

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(left_w),
            Constraint::Min(6),
            Constraint::Length(right_w),
        ])
        .split(area);

    app.hitboxes.progress_bar = cols[1];

    frame.render_widget(
        Paragraph::new(track_label)
            .style(Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
        cols[0],
    );

    let bar_w = cols[1].width as usize;
    if bar_w > 0 {
        let ratio = if dur_ms > 0 {
            (pos_ms as f64 / dur_ms as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let knob = ((bar_w.saturating_sub(1)) as f64 * ratio).round() as usize;
        let line = Line::from(vec![
            Span::styled("━".repeat(knob), Style::default().fg(Color::White)),
            Span::styled(
                "●",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "─".repeat(bar_w.saturating_sub(knob + 1)),
                Style::default().fg(Color::Rgb(55, 62, 76)),
            ),
        ]);
        frame.render_widget(Paragraph::new(line), cols[1]);
    }

    frame.render_widget(
        Paragraph::new(time_str).style(Style::default().fg(Color::Rgb(135, 145, 165))),
        cols[2],
    );
}
