//! LLooM TUI — fullscreen ratatui terminal client with iamb-style modalkit Vim & fzf-tab completion.

mod app;
mod client;
mod commands;
mod highlight;
mod state;
mod ui;
mod vim;

use clap::Parser;
use crossterm::cursor::SetCursorStyle;
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, supports_keyboard_enhancement, EnterAlternateScreen,
    LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io::{self, stdout};
use std::sync::atomic::{AtomicBool, Ordering};

static KB_ENHANCED: AtomicBool = AtomicBool::new(false);

#[derive(Parser, Debug)]
#[command(
    name = "lloom-tui",
    version,
    about = "LLooM TUI — fullscreen terminal client with slash/Ex commands and optional Vim mode"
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

fn restore_terminal() {
    if KB_ENHANCED.swap(false, Ordering::SeqCst) {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(
        stdout(),
        SetCursorStyle::DefaultUserShape,
        DisableMouseCapture,
        DisableBracketedPaste,
        LeaveAlternateScreen
    );
    let _ = disable_raw_mode();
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
    if let Err(e) = execute!(
        out,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableMouseCapture
    ) {
        restore_terminal();
        eprintln!("failed to initialize terminal: {e}");
        std::process::exit(1);
    }
    if supports_keyboard_enhancement().unwrap_or(false)
        && execute!(
            out,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )
        .is_ok()
    {
        KB_ENHANCED.store(true, Ordering::SeqCst);
    }

    let backend = CrosstermBackend::new(out);
    let mut terminal = match Terminal::new(backend) {
        Ok(t) => t,
        Err(e) => {
            restore_terminal();
            eprintln!("failed to create ratatui terminal: {e}");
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
    let result = app::run(&mut terminal, api_client, init_state, args.session).await;

    restore_terminal();
    let _ = terminal.show_cursor();

    if let Err(e) = result {
        let _ =
            io::Write::write_all(&mut io::stderr(), format!("lloom-tui error: {e}\n").as_bytes());
        std::process::exit(1);
    }
}
