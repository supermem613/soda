use std::io::{self, Stdout};
use std::sync::atomic::AtomicBool;

use crossterm::cursor::{Hide, Show};
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui_core::terminal::Terminal;
use ratatui_crossterm::CrosstermBackend;

use super::app::TdiffApp;
use super::ui::render_app;
use super::{sigterm_outcome, InteractiveRunOutcome};

struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    fn enter() -> Result<Self, String> {
        terminal::enable_raw_mode()
            .map_err(|error| format!("soda: cannot enable terminal raw mode: {error}"))?;
        let mut stdout = io::stdout();
        if let Err(error) = execute!(stdout, EnterAlternateScreen, EnableMouseCapture, Hide) {
            let _ = terminal::disable_raw_mode();
            return Err(format!(
                "soda: cannot initialize terminal review UI: {error}"
            ));
        }
        Ok(Self { active: true })
    }

    fn restore(&mut self) -> Result<(), String> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        let mut stdout = io::stdout();
        let screen_err = execute!(stdout, DisableMouseCapture, Show, LeaveAlternateScreen).err();
        let raw_err = terminal::disable_raw_mode().err();
        match (screen_err, raw_err) {
            (None, None) => Ok(()),
            (Some(err), None) => Err(format!("soda: cannot restore terminal screen: {err}")),
            (None, Some(err)) => Err(format!("soda: cannot disable terminal raw mode: {err}")),
            (Some(s_err), Some(r_err)) => Err(format!(
                "soda: cannot restore terminal screen ({s_err}) or raw mode ({r_err})"
            )),
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// Runs the event-driven, dirty-flag `ratatui` TUI loop on the active terminal.
pub(super) fn run_tui(
    app: &mut TdiffApp,
    sigterm: &AtomicBool,
) -> Result<InteractiveRunOutcome, String> {
    let mut guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)
        .map_err(|error| format!("soda: cannot create terminal renderer: {error}"))?;
    terminal
        .clear()
        .map_err(|error| format!("soda: cannot clear terminal buffer: {error}"))?;

    let loop_result = run_event_loop(&mut terminal, app, sigterm);
    let restore_result = guard.restore();
    match (loop_result, restore_result) {
        (Ok(outcome), Ok(())) => Ok(outcome),
        (Err(err), Ok(())) => Err(err),
        (Ok(_), Err(err)) => Err(err),
        (Err(err), Err(restore_err)) => Err(format!("{err}; {restore_err}")),
    }
}

fn run_event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut TdiffApp,
    sigterm: &AtomicBool,
) -> Result<InteractiveRunOutcome, String> {
    let poll_interval = TdiffApp::idle_poll_interval();
    loop {
        if let Some(outcome) = sigterm_outcome(sigterm) {
            return Ok(outcome);
        }
        if app.is_dirty() {
            terminal
                .draw(|frame| render_app(frame, app))
                .map_err(|error| format!("soda: cannot draw terminal review: {error}"))?;
            app.clear_dirty();
        }
        if app.should_exit {
            return Ok(InteractiveRunOutcome::Completed);
        }

        let has_event = event::poll(poll_interval)
            .map_err(|error| format!("soda: cannot poll terminal input: {error}"))?;
        if let Some(outcome) = sigterm_outcome(sigterm) {
            return Ok(outcome);
        }
        if !has_event {
            // WHY: Only trigger a redraw when a real workspace change occurred; idle ticks emit zero bytes.
            if app.poll_watcher_once() {
                app.mark_dirty();
            }
            continue;
        }

        match event::read().map_err(|error| format!("soda: cannot read terminal input: {error}"))? {
            Event::Key(key) if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
                if app.handle_key(key) {
                    app.mark_dirty();
                }
            }
            Event::Mouse(mouse) => {
                if app.handle_mouse(mouse) {
                    app.mark_dirty();
                }
            }
            Event::Resize(_, _) => {
                app.mark_dirty();
            }
            _ => {}
        }
    }
}
