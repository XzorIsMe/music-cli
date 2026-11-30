use crate::app::App;
use crate::core::types::{RepeatMode, TransportState, VisualizerMode, format_time_ms};
use crate::ui::art_widget::{AsciiFrameWidget, FullscreenTowersWidget};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

pub fn draw(frame: &mut Frame, app: &mut App, area: Rect) {
    let show_bars = app.config.visualizer_mode == VisualizerMode::Bars;
    let viz_h = if show_bars && area.height >= 20 {
        4
    } else if show_bars {
        2
    } else {
        0
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),     // Subtle mode bar: v:диск · g:ascii · e:eq
            Constraint::Min(8),        // ASCII cover art (+ optional orbit rays)
            Constraint::Length(viz_h), // EQ bars under cover when e:eq
            Constraint::Length(1),     // Spacer
            Constraint::Length(1),     // Artist
            Constraint::Length(1),     // Title + quality badge
            Constraint::Length(1),     // Spacer
            Constraint::Length(1),     // Transport controls: -10  |◀  ▶/||  ▶|  +10
            Constraint::Length(1),     // Spacer
            Constraint::Length(1),     // Aux icons: ⇄  ↻  ♪ 85%
            Constraint::Length(1),     // Spacer
            Constraint::Length(1),     // Progress bar: 0:00 ━━●━━ 1:50
            Constraint::Length(1),     // Bottom breathing space
        ])
        .split(area);

    draw_mode_bar(frame, app, chunks[0]);
    draw_cover(frame, app, chunks[1]);
    if viz_h > 0 {
        let (c1, c2) = app.cover.accent_rgb();
        frame.render_widget(
            FullscreenTowersWidget {
                analysis: app.analyzer.frame(),
                accent1: c1,
                accent2: c2,
            },
            chunks[2],
        );
    }
    draw_track_info(frame, app, chunks[4], chunks[5]);
    draw_controls(frame, app, chunks[7], chunks[9]);
    draw_progress(frame, app, chunks[11]);
}

fn draw_mode_bar(frame: &mut Frame, app: &mut App, area: Rect) {
    let cov_txt = format!("v:{}", app.config.cover_mode.label());
    let gly_txt = format!("g:{}", app.config.glyph_palette.label());
    let viz_txt = format!("e:{}", app.config.visualizer_mode.label());

    let w1 = cov_txt.chars().count() as u16 + 2;
    let w2 = gly_txt.chars().count() as u16 + 2;
    let w3 = viz_txt.chars().count() as u16 + 2;
    let total = w1 + 1 + w2 + 1 + w3;
    let pad = area.width.saturating_sub(total) / 2;

    let row = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(pad),
            Constraint::Length(w1),
            Constraint::Length(1),
            Constraint::Length(w2),
            Constraint::Length(1),
            Constraint::Length(w3),
            Constraint::Min(0),
        ])
        .split(area);

    app.hitboxes.btn_cover_mode = row[1];
    app.hitboxes.btn_glyph_mode = row[3];
    app.hitboxes.btn_viz_mode = row[5];

    let style = Style::default().fg(Color::Rgb(95, 104, 120));
    let sep = Style::default().fg(Color::Rgb(55, 62, 74));

    frame.render_widget(
        Paragraph::new(cov_txt).style(style).alignment(Alignment::Center),
        row[1],
    );
    frame.render_widget(Paragraph::new("·").style(sep), row[2]);
    frame.render_widget(
        Paragraph::new(gly_txt).style(style).alignment(Alignment::Center),
        row[3],
    );
    frame.render_widget(Paragraph::new("·").style(sep), row[4]);
    frame.render_widget(
        Paragraph::new(viz_txt).style(style).alignment(Alignment::Center),
        row[5],
    );
}

fn draw_cover(frame: &mut Frame, app: &mut App, area: Rect) {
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

fn draw_track_info(frame: &mut Frame, app: &App, artist_area: Rect, title_area: Rect) {
    let (artist, title, badge) = match app.current_track() {
        Some(t) => (t.artist.as_str(), t.title.as_str(), t.quality_badge()),
        None => ("ничего не играет", "выбери трек справа", String::new()),
    };

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            artist,
            Style::default().fg(Color::Rgb(135, 145, 165)),
        )))
        .alignment(Alignment::Center),
        artist_area,
    );

    let mut spans = vec![Span::styled(
        title,
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD),
    )];
    if !badge.is_empty() {
        spans.push(Span::raw("  "));
        spans.push(Span::styled(
            badge,
            Style::default().fg(Color::Rgb(110, 130, 155)),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).alignment(Alignment::Center),
        title_area,
    );
}

fn draw_controls(frame: &mut Frame, app: &mut App, btn_area: Rect, aux_area: Rect) {
    let is_playing = app.snapshot.state == TransportState::Playing;
    let play_glyph = if is_playing { "||" } else { "▶" };

    // Clean borderless CLI controls, evenly spaced and centered
    let w_seek: u16 = 5;
    let w_step: u16 = 4;
    let w_play: u16 = 4;
    let gap: u16 = 2;
    let total_w = w_seek + gap + w_step + gap + w_play + gap + w_step + gap + w_seek;
    let left_pad = btn_area.width.saturating_sub(total_w) / 2;

    let btns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(left_pad),
            Constraint::Length(w_seek), // -10
            Constraint::Length(gap),
            Constraint::Length(w_step), // |◀
            Constraint::Length(gap),
            Constraint::Length(w_play), // ▶ / ||
            Constraint::Length(gap),
            Constraint::Length(w_step), // ▶|
            Constraint::Length(gap),
            Constraint::Length(w_seek), // +10
            Constraint::Min(0),
        ])
        .split(btn_area);

    app.hitboxes.btn_back10 = btns[1];
    app.hitboxes.btn_prev = btns[3];
    app.hitboxes.btn_play = btns[5];
    app.hitboxes.btn_next = btns[7];
    app.hitboxes.btn_fwd10 = btns[9];

    let normal = Style::default().fg(Color::Rgb(185, 195, 210));
    let primary = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);

    frame.render_widget(
        Paragraph::new("-10").style(normal).alignment(Alignment::Center),
        btns[1],
    );
    frame.render_widget(
        Paragraph::new("|◀").style(normal).alignment(Alignment::Center),
        btns[3],
    );
    frame.render_widget(
        Paragraph::new(play_glyph)
            .style(primary)
            .alignment(Alignment::Center),
        btns[5],
    );
    frame.render_widget(
        Paragraph::new("▶|").style(normal).alignment(Alignment::Center),
        btns[7],
    );
    frame.render_widget(
        Paragraph::new("+10").style(normal).alignment(Alignment::Center),
        btns[9],
    );

    // Centered minimal icon row: ⇄   ↻   ♪ 85%
    let vol_pct = (app.config.volume * 100.0).round() as u32;
    let vol_txt = format!("♪ {vol_pct}%");
    let shuf_w: u16 = 3;
    let rep_w: u16 = 3;
    let vol_w: u16 = 7;
    let aux_gap: u16 = 3;
    let aux_total = shuf_w + aux_gap + rep_w + aux_gap + vol_w;
    let aux_pad = aux_area.width.saturating_sub(aux_total) / 2;

    let aux = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(aux_pad),
            Constraint::Length(shuf_w),
            Constraint::Length(aux_gap),
            Constraint::Length(rep_w),
            Constraint::Length(aux_gap),
            Constraint::Length(vol_w),
            Constraint::Min(0),
        ])
        .split(aux_area);

    app.hitboxes.btn_shuffle = aux[1];
    app.hitboxes.btn_repeat = aux[3];
    app.hitboxes.btn_vol = aux[5];

    let dim = Style::default().fg(Color::Rgb(85, 92, 108));
    let active = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);

    let shuf_style = if app.config.shuffle { active } else { dim };
    let (rep_icon, rep_style) = match app.config.repeat {
        RepeatMode::Off => ("↻", dim),
        RepeatMode::All => ("↻", active),
        RepeatMode::One => ("↻1", active),
    };

    frame.render_widget(
        Paragraph::new("⇄")
            .style(shuf_style)
            .alignment(Alignment::Center),
        aux[1],
    );
    frame.render_widget(
        Paragraph::new(rep_icon)
            .style(rep_style)
            .alignment(Alignment::Center),
        aux[3],
    );
    frame.render_widget(
        Paragraph::new(vol_txt)
            .style(Style::default().fg(Color::Rgb(150, 160, 178)))
            .alignment(Alignment::Center),
        aux[5],
    );
}

fn draw_progress(frame: &mut Frame, app: &mut App, area: Rect) {
    let pos_ms = app.snapshot.position_ms;
    let dur_ms = app.snapshot.duration_ms.unwrap_or(0);
    let left_txt = format!("{} ", format_time_ms(pos_ms));
    let right_txt = format!(" {}", format_time_ms(dur_ms));

    let lw = left_txt.len() as u16;
    let rw = right_txt.len() as u16;
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(lw),
            Constraint::Min(4),
            Constraint::Length(rw),
        ])
        .split(area);

    app.hitboxes.progress_bar = chunks[1];

    let time_style = Style::default().fg(Color::Rgb(125, 135, 152));
    frame.render_widget(Paragraph::new(left_txt).style(time_style), chunks[0]);
    frame.render_widget(Paragraph::new(right_txt).style(time_style), chunks[2]);

    let bar_w = chunks[1].width as usize;
    if bar_w == 0 {
        return;
    }
    let ratio = if dur_ms > 0 {
        (pos_ms as f64 / dur_ms as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let knob = ((bar_w.saturating_sub(1)) as f64 * ratio).round() as usize;
    let filled = "━".repeat(knob);
    let rest = "─".repeat(bar_w.saturating_sub(knob + 1));

    let line = Line::from(vec![
        Span::styled(filled, Style::default().fg(Color::White)),
        Span::styled(
            "●",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(rest, Style::default().fg(Color::Rgb(55, 62, 76))),
    ]);
    frame.render_widget(Paragraph::new(line), chunks[1]);
}
