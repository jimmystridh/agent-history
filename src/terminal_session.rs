use anyhow::{Context, Result};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io;
use std::ops::{Deref, DerefMut};

pub(crate) type AppTerminal = Terminal<CrosstermBackend<io::Stdout>>;

pub(crate) struct TerminalSession {
    terminal: AppTerminal,
    active: bool,
}

impl TerminalSession {
    pub(crate) fn enter() -> Result<Self> {
        enable_raw_mode().context("failed to enable terminal raw mode")?;
        match Self::enter_after_raw_mode() {
            Ok(session) => Ok(session),
            Err(error) => {
                cleanup_without_terminal();
                Err(error)
            }
        }
    }

    fn enter_after_raw_mode() -> Result<Self> {
        let mut stdout = io::stdout();
        crossterm::execute!(
            stdout,
            crossterm::terminal::EnterAlternateScreen,
            crossterm::event::EnableMouseCapture
        )
        .context("failed to enter terminal screen")?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend).context("failed to initialize terminal")?;

        Ok(Self {
            terminal,
            active: true,
        })
    }

    pub(crate) fn suspend_for_shell(&mut self) -> Result<()> {
        if !self.active {
            return Ok(());
        }

        disable_raw_mode().context("failed to disable terminal raw mode")?;
        crossterm::execute!(
            self.terminal.backend_mut(),
            crossterm::cursor::Show,
            crossterm::event::DisableMouseCapture,
            crossterm::terminal::LeaveAlternateScreen
        )
        .context("failed to leave terminal screen")?;
        self.active = false;

        Ok(())
    }

    pub(crate) fn resume_after_shell(&mut self) -> Result<()> {
        if self.active {
            return Ok(());
        }

        enable_raw_mode().context("failed to enable terminal raw mode")?;
        match self.resume_after_raw_mode() {
            Ok(()) => Ok(()),
            Err(error) => {
                cleanup_terminal(&mut self.terminal);
                Err(error)
            }
        }
    }

    fn resume_after_raw_mode(&mut self) -> Result<()> {
        crossterm::execute!(
            self.terminal.backend_mut(),
            crossterm::terminal::EnterAlternateScreen,
            crossterm::event::EnableMouseCapture,
            crossterm::cursor::Hide,
            crossterm::terminal::Clear(crossterm::terminal::ClearType::All)
        )
        .context("failed to re-enter terminal screen")?;
        self.terminal.clear().context("failed to clear terminal")?;
        self.active = true;

        Ok(())
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        if self.active {
            cleanup_terminal(&mut self.terminal);
            self.active = false;
        }
        let _ = self.terminal.show_cursor();
    }
}

fn cleanup_terminal(terminal: &mut AppTerminal) {
    let _ = disable_raw_mode();
    let _ = crossterm::execute!(
        terminal.backend_mut(),
        crossterm::event::DisableMouseCapture,
        crossterm::terminal::LeaveAlternateScreen
    );
}

fn cleanup_without_terminal() {
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = crossterm::execute!(
        stdout,
        crossterm::event::DisableMouseCapture,
        crossterm::terminal::LeaveAlternateScreen
    );
}

impl Deref for TerminalSession {
    type Target = AppTerminal;

    fn deref(&self) -> &Self::Target {
        &self.terminal
    }
}

impl DerefMut for TerminalSession {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.terminal
    }
}
