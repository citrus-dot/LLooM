//! LLooM TUI — Codex-style slash-command terminal interface powered by ratatui.

mod app;
mod client;
mod commands;
mod highlight;
mod state;
mod ui;
mod vim;

use crossterm::cursor::{self, SetCursorStyle};
use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, supports_keyboard_enhancement,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};
use std::io::{self, stdout};
use std::sync::atomic::{AtomicBool, Ordering};

static KB_ENHANCED: AtomicBool = AtomicBool::new(false);

use clap::Parser;

#[derive(Parser, Debug)]
#[command(
    name = "lloom-tui",
    version,
    about = "LLooM TUI — Codex-style slash-command terminal client for lloom-server"
)]
struct Args {
    /// LLooM server base URL (defaults to LLOOM_SERVER_URL or http://127.0.0.1:7861)
    #[arg(long)]
    server: Option<String>,

    /// Optional API key for authenticated /v1 or remote deployments
    #[arg(long)]
    api_key: Option<String>,

    /// Pin a specific model name at startup (default: auto routing)
    #[arg(short, long)]
    model: Option<String>,

    /// Resume an existing conversation by ID at startup
    #[arg(long)]
    session: Option<String>,

    /// Enable Vim modal editing in the input composer (also toggleable via /vim)
    #[arg(long)]
    vim: bool,
}

/// Compact inline viewport height for a given terminal height `term_height`:
/// minimal during normal chat/streaming so native scrollback owns almost the
/// entire terminal; expands only for popups.
pub fn inline_viewport_height_for(term_height: u16, expanded: bool) -> u16 {
    let avail = term_height.saturating_sub(2).max(4);
    if expanded {
        avail.min(13)
    } else {
        avail.min(6).max(4.min(term_height.max(1)))
    }
}

pub fn inline_viewport_height(expanded: bool) -> u16 {
    let term_height = crossterm::terminal::size().map(|(_, h)| h).unwrap_or(24);
    inline_viewport_height_for(term_height, expanded)
}
fn restore_terminal() {
    if KB_ENHANCED.swap(false, Ordering::SeqCst) {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(stdout(), SetCursorStyle::DefaultUserShape);
    let _ = disable_raw_mode();
    let _ = execute!(stdout(), DisableBracketedPaste);
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let api_client = match client::ApiClient::new(args.server, args.api_key) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };

    // Always restore terminal state on panic.
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    if let Err(e) = enable_raw_mode() {
        eprintln!("failed to enable raw mode: {e}");
        std::process::exit(1);
    }
    let mut out = stdout();
    if let Err(e) = execute!(out, EnableBracketedPaste) {
        restore_terminal();
        eprintln!("failed to initialize terminal: {e}");
        std::process::exit(1);
    }
    // Enable Kitty keyboard enhancement protocol when supported so Shift+Enter
    // is reported distinctly from Enter.
    if supports_keyboard_enhancement().unwrap_or(false)
        && execute!(
            out,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )
        .is_ok()
    {
        KB_ENHANCED.store(true, Ordering::SeqCst);
    }
    let (term_w, term_h) = crossterm::terminal::size().unwrap_or((80, 24));
    let inline_height = inline_viewport_height(false);
    // Read initial cursor row ONCE before EventStream starts reading stdin.
    let init_y = cursor::position().map(|(_, y)| y).unwrap_or(0);
    let top_y = if init_y + inline_height <= term_h {
        init_y
    } else {
        let extra = (init_y + inline_height).saturating_sub(term_h);
        let _ = execute!(out, crossterm::terminal::ScrollUp(extra));
        term_h.saturating_sub(inline_height)
    };
    let backend = CrosstermBackend::new(out);
    let mut terminal = match Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, top_y, term_w, inline_height)),
        },
    ) {
        Ok(t) => t,
        Err(e) => {
            restore_terminal();
            eprintln!("failed to create ratatui inline terminal: {e}");
            std::process::exit(1);
        }
    };

    let vim_enabled = args.vim
        || std::env::var("LLOOM_VIM")
            .map(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "on" | "yes"))
            .unwrap_or(false);
    let init_state = state::AppState::new(
        api_client.base_url().to_string(),
        args.model,
        vim_enabled,
    );
    let result = app::run(&mut terminal, api_client, init_state, args.session, top_y).await;

    let _ = terminal.clear();
    restore_terminal();
    let _ = terminal.show_cursor();
    println!();

    if let Err(e) = result {
        let _ = io::Write::write_all(&mut io::stderr(), format!("lloom-tui error: {e}\n").as_bytes());
        std::process::exit(1);
    }
}
