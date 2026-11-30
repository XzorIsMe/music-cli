mod app;
mod config;
mod core;
mod ui;

use app::App;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn restore_terminal() {
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = execute!(
        stdout,
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableBracketedPaste
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    let mut app = App::new(cli_paths).map_err(|e| io::Error::other(e))?;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let frame_budget = Duration::from_millis(33); // ~30 fps
    let mut last_tick = Instant::now();

    let res = (|| -> io::Result<()> {
        while !app.should_quit {
            let now = Instant::now();
            let dt = now.duration_since(last_tick).as_secs_f32().min(0.1);
            last_tick = now;

            app.tick(dt);
            terminal.draw(|f| ui::draw(f, &mut app))?;

            let elapsed = now.elapsed();
            let timeout = frame_budget.saturating_sub(elapsed);
            if event::poll(timeout)? {
                let evt = event::read()?;
                ui::input::handle_event(&mut app, evt);
                // Drain any queued input events in the same frame
                while event::poll(Duration::ZERO)? {
                    let next = event::read()?;
                    ui::input::handle_event(&mut app, next);
                    if app.should_quit {
                        break;
                    }
                }
            }
        }
        Ok(())
    })();

    app.shutdown();
    restore_terminal();
    terminal.show_cursor()?;
    res?;
    Ok(())
}
