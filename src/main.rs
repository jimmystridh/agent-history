mod app;
mod app_state;
mod background;
mod commands;
mod config;
mod demo_data;
mod first_message;
mod first_message_preview;
mod fs_watch;
mod html_export;
mod list_keys;
mod message_format;
mod modal_render;
mod navigation;
mod path_format;
mod resume_flow;
mod rows;
mod runtime_updates;
mod screen_render;
mod session_actions;
mod session_resume;
mod session_source;
mod shell_integration;
mod startup;
mod terminal_session;
mod text_search;
mod theme;
mod ui_format;
mod ui_layout;
mod view_keys;

use anyhow::Result;
use crossterm::event::{self, Event, KeyEvent};
use std::path::PathBuf;
use std::time::Duration;

use app::App;
use app_state::Mode;
use first_message_preview::ensure_first_msgs;
use list_keys::{handle_list_key, ListKeyOutcome};
use modal_render::{
    render_help_modal, render_info_modal, render_picker_modal, render_settings_modal,
};
use navigation::{handle_list_mouse_event, handle_view_mouse_event};
use resume_flow::{handle_resume_request, ResumeFlow};
use runtime_updates::process_background_updates;
use screen_render::{render_list, render_view};
use startup::prepare_startup;
use terminal_session::TerminalSession;
use view_keys::handle_view_key;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let startup = match prepare_startup(&args)? {
        Some(startup) => startup,
        None => return Ok(()),
    };
    let _demo_temp_dir = startup.demo_temp_dir;
    let projects_override = startup.projects_override;

    // Build app before entering alt screen to avoid blank wait
    let projects_dir = projects_override.unwrap_or_else(|| {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from(""))
            .join(".claude")
            .join("projects")
    });
    let mut app = App::new_with_projects(projects_dir)?;

    let mut terminal = TerminalSession::enter()?;

    let tick_rate = Duration::from_millis(200);
    let mut needs_redraw = true;

    loop {
        needs_redraw |= process_background_updates(&mut app);

        match handle_resume_request(&mut app, &mut terminal)? {
            ResumeFlow::Continue => {}
            ResumeFlow::Redraw => needs_redraw = true,
            ResumeFlow::Quit => break,
        }

        if needs_redraw {
            // Precompute size for lazy loading of first message previews
            if let Ok(sz) = terminal.size() {
                if let Mode::List = app.mode {
                    ensure_first_msgs(&mut app, sz);
                }
            }
            terminal.draw(|f| {
                let size = f.size();
                match app.mode {
                    Mode::List => render_list(f, size, &app),
                    Mode::View => render_view(f, size, &app),
                }
                if app.modals.show_info {
                    render_info_modal(f, size, &app);
                }
                if app.modals.show_settings {
                    render_settings_modal(f, size, &app);
                }
                if app.modals.picker_kind.is_some() {
                    render_picker_modal(f, size, &app);
                }
                if app.modals.show_help {
                    render_help_modal(f, size, &app);
                }
            })?;
            needs_redraw = false;
        }

        if crossterm::event::poll(tick_rate)? {
            match event::read()? {
                Event::Key(KeyEvent {
                    code, modifiers, ..
                }) => {
                    needs_redraw = true;
                    match app.mode {
                        Mode::List => {
                            match handle_list_key(&mut app, code, modifiers, &mut terminal)? {
                                ListKeyOutcome::Continue => {}
                                ListKeyOutcome::Quit => break,
                            }
                        }
                        Mode::View => {
                            handle_view_key(&mut app, code, modifiers, &mut terminal)?;
                        }
                    }
                }
                Event::Mouse(mouse_event) => {
                    if let Ok(size) = terminal.size() {
                        let handled = match app.mode {
                            Mode::List => handle_list_mouse_event(&mut app, &mouse_event, size),
                            Mode::View => handle_view_mouse_event(&mut app, &mouse_event, size),
                        };
                        if handled {
                            needs_redraw = true;
                        }
                    }
                }
                Event::Resize(_, _) => {
                    needs_redraw = true;
                }
                _ => {}
            }
        }
    }

    Ok(())
}
