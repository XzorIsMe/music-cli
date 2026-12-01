pub mod art_widget;
pub mod input;
pub mod list_pane;
pub mod player_pane;
pub mod zen_view;

use crate::app::App;
use crate::core::types::ViewMode;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Wrap};

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let root_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Top padding
            Constraint::Min(10),   // Main content
            Constraint::Length(1), // Thin divider
            Constraint::Length(1), // Status / key hints
        ])
        .split(area);

    let main_area = root_chunks[1];
    let sep_area = root_chunks[2];
    let footer_area = root_chunks[3];

    if app.view_mode == ViewMode::Zen {
        zen_view::draw(frame, app, main_area);
    } else {
        // Clean CLI split: left player (~42%), 3-col divider with subtle vertical line, right list (~58%)
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(2),      // Left margin
                Constraint::Percentage(40), // Player column
                Constraint::Length(3),      // Subtle vertical separator
                Constraint::Min(20),        // Library column
                Constraint::Length(2),      // Right margin
            ])
            .split(main_area);

        player_pane::draw(frame, app, cols[1]);

        let vlines: Vec<Line> = (0..cols[2].height)
            .map(|_| Line::from(Span::styled(" │ ", Style::default().fg(Color::Rgb(42, 46, 56)))))
            .collect();
        frame.render_widget(Paragraph::new(vlines), cols[2]);

        list_pane::draw(frame, app, cols[3]);
    }

    // Subtle horizontal separator above footer
    let hline = "─".repeat(sep_area.width as usize);
    frame.render_widget(
        Paragraph::new(hline).style(Style::default().fg(Color::Rgb(42, 46, 56))),
        sep_area,
    );

    draw_footer(frame, app, footer_area);

    if app.show_folder_picker {
        draw_folder_picker(frame, app, area);
    } else if app.show_settings {
        draw_settings_overlay(frame, app, area);
    } else if app.show_help {
        draw_help_overlay(frame, area);
    }
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    let text = if let Some((ref msg, _)) = app.status_msg {
        Line::from(vec![
            Span::styled("  ! ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
            Span::styled(msg.as_str(), Style::default().fg(Color::Yellow)),
        ])
    } else {
        let out_info = app
            .snapshot
            .output_format
            .as_ref()
            .map(|o| {
                format!(
                    "{} · {:.1}kHz",
                    o.device_name,
                    o.sample_rate as f32 / 1000.0
                )
            })
            .unwrap_or_else(|| {
                #[cfg(windows)]
                {
                    "WASAPI".to_string()
                }
                #[cfg(not(windows))]
                {
                    "ALSA".to_string()
                }
            });
        let key = Style::default().fg(Color::Rgb(190, 198, 212));
        let dim = Style::default().fg(Color::Rgb(100, 108, 122));
        Line::from(vec![
            Span::styled("  space", key),
            Span::styled(" пауза  ", dim),
            Span::styled("←/→", key),
            Span::styled(" ±10с  ", dim),
            Span::styled("n/p", key),
            Span::styled(" трек  ", dim),
            Span::styled("tab", key),
            Span::styled(" zen  ", dim),
            Span::styled("l", key),
            Span::styled(" вид zen  ", dim),
            Span::styled("v/g/e", key),
            Span::styled(" арт  ", dim),
            Span::styled("/", key),
            Span::styled(" поиск  ", dim),
            Span::styled("o", key),
            Span::styled(" цап/настр  ", dim),
            Span::styled("?", key),
            Span::styled(" справка  ", dim),
            Span::styled("q", key),
            Span::styled(" выход   ", dim),
            Span::styled(out_info, dim),
        ])
    };
    frame.render_widget(Paragraph::new(text), area);
}

fn draw_help_overlay(frame: &mut Frame, area: Rect) {
    let popup = centered_rect(66, 78, area);
    frame.render_widget(Clear, popup);
    let rule = "─".repeat(popup.width as usize);
    let dim = Style::default().fg(Color::Rgb(110, 118, 132));
    let key = Style::default().fg(Color::White).add_modifier(Modifier::BOLD);

    let lines = vec![
        Line::from(Span::styled(&rule, dim)),
        Line::from(Span::styled("  term-player — управление", key)),
        Line::from(Span::styled(&rule, dim)),
        Line::from(""),
        Line::from("  enter / 2×клик    воспроизвести выбранный трек"),
        Line::from("  space             пауза / продолжить"),
        Line::from("  ← / →             перемотка −10с / +10с (или клик по полосе)"),
        Line::from("  n / p             следующий / предыдущий трек"),
        Line::from("  + / -  ([ / ])    громкость +5% / −5%"),
        Line::from("  ↑ / ↓  (j / k)    навигация по списку (и колесо мыши)"),
        Line::from("  /                 поиск по библиотеке (esc — выход)"),
        Line::from("  s / shift+s       сменить сортировку / направление"),
        Line::from("  z / r             перемешивание ⇄ / повтор ↻"),
        Line::from("  tab / f           режим zen (обложка + субтитры / башни)"),
        Line::from("  l                 раскладка zen (обложка+текст / башни / обложка|текст)"),
        Line::from("  v / g / e         обложка (диск/3d/статика) · ascii/hd · eq/орбита"),
        Line::from("  1 / 2 / 3 / 4     локальные / youtube / soundcloud / радио"),
        Line::from("  d / D             скачать трек / весь плейлист SoundCloud"),
        Line::from("  b / i             ★ радио / установить yt-dlp"),
        Line::from("  esc / backspace   выйти из плейлиста SoundCloud к результатам"),
        #[cfg(windows)]
        Line::from("  o                 настройки (выбор ЦАП / WASAPI Shared & Exclusive)"),
        #[cfg(not(windows))]
        Line::from("  o                 настройки (выбор ЦАП / ALSA & PipeWire)"),
        Line::from("  ? / esc           закрыть справку"),
        Line::from("  q                 выход"),
        Line::from(""),
        Line::from(Span::styled(&rule, dim)),
    ];
    let p = Paragraph::new(lines).wrap(Wrap { trim: false });
    frame.render_widget(p, popup);
}

fn draw_settings_overlay(frame: &mut Frame, app: &App, area: Rect) {
    let popup = centered_rect(68, 72, area);
    frame.render_widget(Clear, popup);
    let rule = "─".repeat(popup.width as usize);
    let dim = Style::default().fg(Color::Rgb(110, 118, 132));
    let key = Style::default().fg(Color::White).add_modifier(Modifier::BOLD);

    #[cfg(windows)]
    let mode_txt = match app.config.output_mode {
        crate::core::types::OutputMode::Shared => "WASAPI Shared (универсальный)",
        crate::core::types::OutputMode::Exclusive => "WASAPI Exclusive (прямой вывод на ЦАП)",
    };
    #[cfg(not(windows))]
    let mode_txt = "ALSA / PipeWire (системный вывод)";
    let yt_txt = if app.yt_dlp_available {
        "yt-dlp: найден"
    } else {
        "yt-dlp: не найден (нажми I для автоустановки)"
    };
    let ff_txt = if app.ffmpeg_available {
        "ffmpeg: найден (HLS для SoundCloud)"
    } else {
        "ffmpeg: не найден (вкладка SoundCloud → I, нужен для HLS-треков)"
    };
    let cookies_txt = match crate::core::stream::youtube::find_cookies_file() {
        Some(p) => format!("cookies.txt: найден ({})", p.display()),
        None => format!(
            "cookies.txt: нет (положи в {} если YouTube просит вход при открытом браузере)",
            crate::config::app_data_dir().join("cookies.txt").display()
        ),
    };

    let folder_txt = app
        .roots
        .first()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "не выбрана".to_string());

    let mut lines = vec![
        Line::from(Span::styled(&rule, dim)),
        Line::from(Span::styled("  настройки аудио, папки и стриминга", key)),
        Line::from(Span::styled(&rule, dim)),
        Line::from(""),
        Line::from(vec![
            Span::styled("  папка музыки [c]: ", dim),
            Span::styled(folder_txt, Style::default().fg(Color::White)),
        ]),
        Line::from(vec![
            Span::styled("  режим вывода [m]: ", dim),
            Span::styled(mode_txt, Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        ]),
        Line::from(Span::styled(format!("  {yt_txt}"), dim)),
        Line::from(Span::styled(format!("  {ff_txt}"), dim)),
        Line::from(Span::styled(format!("  {cookies_txt}"), dim)),
        Line::from(""),
        Line::from(Span::styled("  аудиоустройство вывода (↑/↓ и enter):", key)),
    ];

    for (i, dev) in app.audio_devices.iter().enumerate() {
        let is_sel = i == app.settings_selected;
        let is_cur = app
            .snapshot
            .output_format
            .as_ref()
            .is_some_and(|f| f.device_name == *dev);
        let mark = if is_cur { "▶ " } else if is_sel { "> " } else { "  " };
        let st = if is_sel {
            Style::default()
                .bg(Color::Rgb(28, 34, 46))
                .fg(Color::White)
                .add_modifier(Modifier::BOLD)
        } else if is_cur {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().fg(Color::Rgb(180, 190, 205))
        };
        lines.push(Line::from(Span::styled(format!("  {mark}{dev}"), st)));
    }

    lines.push(Line::from(""));
    #[cfg(windows)]
    let settings_hint =
        "  enter: устройство · c: сменить папку · m: shared/exclusive · i: yt-dlp · esc: закрыть";
    #[cfg(not(windows))]
    let settings_hint = "  enter: устройство · c: сменить папку · i: yt-dlp · esc: закрыть";
    lines.push(Line::from(Span::styled(settings_hint, dim)));
    lines.push(Line::from(Span::styled(&rule, dim)));

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), popup);
}

fn draw_folder_picker(frame: &mut Frame, app: &App, area: Rect) {
    let popup = centered_rect(72, 62, area);
    frame.render_widget(Clear, popup);
    let rule = "─".repeat(popup.width as usize);
    let dim = Style::default().fg(Color::Rgb(110, 118, 132));
    let key = Style::default().fg(Color::White).add_modifier(Modifier::BOLD);

    let mut lines = vec![
        Line::from(Span::styled(&rule, dim)),
        Line::from(Span::styled("  выбор папки с музыкой", key)),
        Line::from(Span::styled(&rule, dim)),
        Line::from(""),
        Line::from(Span::styled(
            "  введи или вставь путь (ctrl+v) и нажми enter — или выбери ниже (↑/↓):",
            dim,
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("  > ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
            Span::styled(&app.folder_input, Style::default().fg(Color::White)),
            Span::styled("▌", Style::default().fg(Color::Cyan)),
        ]),
        Line::from(""),
    ];

    if !app.folder_presets.is_empty() {
        lines.push(Line::from(Span::styled("  быстрый выбор:", dim)));
        for (i, (label, _)) in app.folder_presets.iter().enumerate() {
            let is_sel = i == app.folder_preset_idx;
            let prefix = if is_sel { "  ▸ " } else { "    " };
            let st = if is_sel {
                Style::default()
                    .bg(Color::Rgb(28, 34, 46))
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Rgb(175, 185, 200))
            };
            lines.push(Line::from(Span::styled(format!("{prefix}{label}"), st)));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  enter: открыть папку · ↑/↓: выбрать из списка · esc: закрыть (можно слушать youtube/радио)",
        dim,
    )));
    lines.push(Line::from(Span::styled(&rule, dim)));

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), popup);
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vert[1])[1]
}
