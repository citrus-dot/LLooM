//! Main async event loop for inline Codex-style TUI.

use crate::client::{ApiClient, SseEvent, StreamMessage};
use crate::commands::{
    apply_picker_selection, execute_slash_command, match_commands, submit_model_wizard,
    CommandEffect,
};
use crate::state::{
    ActiveStream, AppState, CommandBar, MessageStatus, PickerKind, PlanView, ResponseMeta,
    SubTaskView, TranscriptEntry,
};
use crate::ui;
use crate::vim::{VimCursorShape, VimOutcome};
use crossterm::cursor::{MoveTo, SetCursorStyle};
use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::style::{
    Attribute, Color as CtColor, Print, ResetColor, SetAttribute, SetForegroundColor,
};
use crossterm::terminal::{Clear as TermClear, ClearType, ScrollUp};
use futures_util::StreamExt;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::style::{Color as RtColor, Modifier};
use ratatui::text::Line;
use ratatui::{Terminal, TerminalOptions, Viewport};
use serde_json::{json, Value};
use std::io::{stdout, Stdout, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Notify};
use unicode_width::UnicodeWidthChar;

pub async fn run(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    client: ApiClient,
    mut state: AppState,
    initial_session: Option<String>,
    mut viewport_y: u16,
) -> Result<(), String> {
    let mut last_term_size = crossterm::terminal::size().unwrap_or((80, 24));
    let mut current_viewport_h = crate::inline_viewport_height_for(last_term_size.1, false);
    refresh_status(&client, &mut state).await;
    flush_lines_to_scrollback(
        terminal,
        &mut viewport_y,
        current_viewport_h,
        ui::welcome_lines(&state),
    )?;

    if let Some(cid) = initial_session {
        let opt = crate::state::PickerOption {
            id: cid,
            label: String::new(),
            detail: String::new(),
            badge: String::new(),
        };
        apply_picker_selection(PickerKind::ResumeSession, opt, &mut state, &client).await;
    }

    let mut term_events = EventStream::new();
    let mut tick_interval = tokio::time::interval(Duration::from_millis(100));
    let mut health_interval = tokio::time::interval(Duration::from_secs(30));
    health_interval.tick().await;
    let mut stream_rx: Option<mpsc::UnboundedReceiver<StreamMessage>> = None;

    let mut last_cursor_shape: Option<Option<VimCursorShape>> = None;

    loop {
        let desired_cursor = if state.composer.vim_enabled
            && state.picker.is_none()
            && state.wizard.is_none()
        {
            if state.cmd_bar.is_some() {
                Some(VimCursorShape::Bar)
            } else {
                Some(state.composer.vim.cursor_shape())
            }
        } else {
            None
        };
        if last_cursor_shape != Some(desired_cursor) {
            let style = match desired_cursor {
                Some(VimCursorShape::Block) => SetCursorStyle::SteadyBlock,
                Some(VimCursorShape::Bar) => SetCursorStyle::SteadyBar,
                Some(VimCursorShape::Underline) => SetCursorStyle::SteadyUnderScore,
                None => SetCursorStyle::DefaultUserShape,
            };
            let _ = execute!(stdout(), style);
            last_cursor_shape = Some(desired_cursor);
        }

        let want_expanded = state.picker.is_some()
            || state.wizard.is_some()
            || state
                .cmd_bar
                .as_ref()
                .is_some_and(|b| !b.input.contains(' ') && !match_commands(&b.input).is_empty())
            || state
                .composer
                .slash_prefix()
                .is_some_and(|p| !match_commands(p).is_empty());
        let desired_h = crate::inline_viewport_height(want_expanded);
        if desired_h != current_viewport_h {
            resize_inline_viewport(terminal, &mut viewport_y, desired_h)?;
            current_viewport_h = desired_h;
        }

        if !state.pending_entries.is_empty() || !state.pending_raw_lines.is_empty() {
            let mut out_lines: Vec<Line<'static>> = std::mem::take(&mut state.pending_raw_lines);
            let drained: Vec<TranscriptEntry> = std::mem::take(&mut state.pending_entries);
            for entry in &drained {
                out_lines.extend(ui::format_entry_lines(entry, state.show_reasoning, state.tick));
            }
            flush_lines_to_scrollback(terminal, &mut viewport_y, current_viewport_h, out_lines)?;
        }

        terminal
            .draw(|f| ui::render(f, &mut state))
            .map_err(|e| format!("终端渲染失败: {e}"))?;

        if state.should_quit {
            if let Some(active) = state.active_stream.take() {
                active.cancel.notify_waiters();
            }
            break;
        }

        tokio::select! {
            maybe_ev = term_events.next() => {
                match maybe_ev {
                    Some(Ok(Event::Key(key))) if key.kind != KeyEventKind::Release => {
                        match handle_key(key, &mut state, &client).await {
                            KeyAction::None => {}
                            KeyAction::StartStream(rx) => stream_rx = Some(rx),
                            KeyAction::ClearTerminal => {
                                let mut out = stdout();
                                let _ = execute!(out, MoveTo(0, 0), TermClear(ClearType::All));
                                viewport_y = 0;
                                reanchor_viewport(terminal, viewport_y, current_viewport_h)?;
                            }
                        }
                    }
                    Some(Ok(Event::Paste(text))) => {
                        handle_paste(&text, &mut state);
                    }
                    Some(Ok(Event::Resize(w, h))) => {
                        last_term_size = (w, h);
                        handle_resize(
                            terminal,
                            &mut viewport_y,
                            &mut current_viewport_h,
                            w,
                            h,
                            want_expanded,
                        )?;
                    }
                    Some(Err(_)) | None => break,
                    _ => {}
                }
            }
            msg = async {
                match stream_rx.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                match msg {
                    Some(m) => {
                        let done = handle_stream_message(m, &mut state, &client).await;
                        if done {
                            stream_rx = None;
                            refresh_status(&client, &mut state).await;
                        }
                    }
                    None => {
                        stream_rx = None;
                        state.active_stream = None;
                        if let Some(live) = state.live_assistant.take() {
                            state.push_entry(live);
                        }
                    }
                }
            }
            _ = tick_interval.tick() => {
                if state.is_streaming() {
                    state.tick = state.tick.wrapping_add(1);
                }
                if let Ok(sz) = crossterm::terminal::size() {
                    if sz != last_term_size {
                        last_term_size = sz;
                        handle_resize(
                            terminal,
                            &mut viewport_y,
                            &mut current_viewport_h,
                            sz.0,
                            sz.1,
                            want_expanded,
                        )?;
                    }
                }
            }
            _ = health_interval.tick() => {
                if !state.is_streaming() {
                    refresh_status(&client, &mut state).await;
                }
            }
        }
    }
    Ok(())
}

fn map_color(c: RtColor) -> Option<CtColor> {
    match c {
        RtColor::Rgb(r, g, b) => Some(CtColor::Rgb { r, g, b }),
        RtColor::DarkGray => Some(CtColor::DarkGrey),
        RtColor::Reset => Some(CtColor::Reset),
        _ => None,
    }
}

fn line_visual_rows(line: &Line<'_>, width: usize) -> usize {
    if width == 0 {
        return 1;
    }
    let mut rows = 1usize;
    let mut col = 0usize;
    for span in &line.spans {
        for ch in span.content.chars() {
            let w = ch.width().unwrap_or(0);
            if col + w > width && col > 0 {
                rows += 1;
                col = w;
            } else {
                col += w;
            }
        }
    }
    rows
}

fn handle_resize(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    viewport_y: &mut u16,
    current_viewport_h: &mut u16,
    w: u16,
    h: u16,
    expanded: bool,
) -> Result<(), String> {
    let w = w.max(1);
    let h = h.max(1);
    let inline_h = crate::inline_viewport_height_for(h, expanded).min(h);
    let new_y = (*viewport_y).min(h.saturating_sub(inline_h));
    let clear_from = (*viewport_y).min(new_y).min(h.saturating_sub(1));
    let mut out = stdout();
    let _ = execute!(
        out,
        MoveTo(0, clear_from),
        TermClear(ClearType::FromCursorDown)
    );
    let _ = out.flush();
    *current_viewport_h = inline_h;
    *viewport_y = new_y;
    *terminal = Terminal::with_options(
        CrosstermBackend::new(stdout()),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, *viewport_y, w, inline_h)),
        },
    )
    .map_err(|e| format!("调整视口失败: {e}"))?;
    let _ = terminal.clear();
    Ok(())
}

fn reanchor_viewport(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    top_y: u16,
    height: u16,
) -> Result<(), String> {
    let (term_w, term_h) = crossterm::terminal::size().unwrap_or((80, 24));
    let clamped_h = height.min(term_h.max(1));
    let clamped_y = top_y.min(term_h.saturating_sub(clamped_h));
    *terminal = Terminal::with_options(
        CrosstermBackend::new(stdout()),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, clamped_y, term_w, clamped_h)),
        },
    )
    .map_err(|e| format!("重建内联视口失败: {e}"))?;
    Ok(())
}

fn resize_inline_viewport(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    viewport_y: &mut u16,
    new_height: u16,
) -> Result<(), String> {
    let (_, term_h) = crossterm::terminal::size().unwrap_or((80, 24));
    let mut out = stdout();
    let _ = execute!(
        out,
        MoveTo(0, *viewport_y),
        TermClear(ClearType::FromCursorDown)
    );
    if *viewport_y + new_height > term_h {
        let extra = (*viewport_y + new_height).saturating_sub(term_h);
        let _ = execute!(out, ScrollUp(extra));
        *viewport_y = term_h.saturating_sub(new_height);
    }
    let _ = out.flush();
    reanchor_viewport(terminal, *viewport_y, new_height)
}

/// Write styled lines directly to stdout as native UTF-8 + ANSI text, using
/// `ScrollUp` whenever the viewport would overflow so scrollback always moves up
/// cleanly and newly printed user/AI lines are never overwritten.
fn flush_lines_to_scrollback(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    viewport_y: &mut u16,
    height: u16,
    lines: Vec<Line<'static>>,
) -> Result<(), String> {
    if lines.is_empty() {
        return Ok(());
    }
    let (term_w, term_h) = crossterm::terminal::size().unwrap_or((80, 24));
    let width = term_w.max(1) as usize;

    let mut out = stdout();
    execute!(
        out,
        MoveTo(0, *viewport_y),
        TermClear(ClearType::FromCursorDown)
    )
    .map_err(|e| format!("清理视口失败: {e}"))?;

    let mut cur_y = *viewport_y as usize;
    let last_row = term_h.saturating_sub(1) as usize;
    for line in &lines {
        let rows = line_visual_rows(line, width);
        for span in &line.spans {
            if let Some(fg) = span.style.fg.and_then(map_color) {
                let _ = execute!(out, SetForegroundColor(fg));
            }
            if span.style.add_modifier.contains(Modifier::BOLD) {
                let _ = execute!(out, SetAttribute(Attribute::Bold));
            }
            if span.style.add_modifier.contains(Modifier::ITALIC) {
                let _ = execute!(out, SetAttribute(Attribute::Italic));
            }
            let _ = execute!(out, Print(&span.content), ResetColor);
        }
        let _ = out.write_all(b"\r\n");
        // Printing a line of `rows` visual rows + `\r\n` advances cur_y by `rows`,
        // automatically scrolling the terminal if it passes `last_row`.
        cur_y = (cur_y + rows).min(last_row);
    }

    let after_y = cur_y as u16;
    if after_y + height <= term_h {
        *viewport_y = after_y;
    } else {
        // Scroll the entire screen upward so the newly printed lines stay visible
        // above the inline viewport instead of being overwritten.
        let extra = (after_y + height).saturating_sub(term_h);
        let _ = execute!(out, ScrollUp(extra));
        *viewport_y = term_h.saturating_sub(height);
    }
    let _ = out.flush();

    reanchor_viewport(terminal, *viewport_y, height)
}

enum KeyAction {
    None,
    StartStream(mpsc::UnboundedReceiver<StreamMessage>),
    ClearTerminal,
}

async fn refresh_status(client: &ApiClient, state: &mut AppState) {
    state.connected = client.health().await.is_ok();
    if state.connected {
        if let Ok(stats) = client.stats().await {
            state.model_count = stats.model_count;
            state.total_spend = stats.total_spend;
        }
    }
}

fn handle_paste(text: &str, state: &mut AppState) {
    if let Some(ref mut bar) = state.cmd_bar {
        bar.input.push_str(&text.replace(['\r', '\n'], ""));
        bar.selected = 0;
    } else if let Some(ref mut wizard) = state.wizard {
        wizard.input.push_str(&text.replace(['\r', '\n'], ""));
    } else if let Some(ref mut picker) = state.picker {
        picker.filter.push_str(&text.replace(['\r', '\n'], ""));
        picker.selected = 0;
    } else {
        state.composer.insert_str(text);
    }
}

async fn handle_key(key: KeyEvent, state: &mut AppState, client: &ApiClient) -> KeyAction {
    state.status_hint.clear();

    // Global Ctrl+C: cancel active stream first; double Ctrl+C when idle quits.
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        if let Some(ref active) = state.active_stream {
            active.cancel.notify_waiters();
            state.status_hint = "正在停止生成…".into();
            return KeyAction::None;
        }
        if state.picker.is_some() || state.wizard.is_some() || state.cmd_bar.is_some() {
            state.picker = None;
            state.wizard = None;
            state.cmd_bar = None;
            return KeyAction::None;
        }
        let now = Instant::now();
        if state
            .last_ctrl_c
            .is_some_and(|prev| now.duration_since(prev) < Duration::from_secs(2))
        {
            state.should_quit = true;
        } else {
            state.last_ctrl_c = Some(now);
            state.status_hint = "再按一次 Ctrl+C 退出（或输入 /exit）".into();
        }
        return KeyAction::None;
    }

    if state.wizard.is_some() {
        handle_wizard_key(key, state, client).await;
        return KeyAction::None;
    }

    if state.picker.is_some() {
        handle_picker_key(key, state, client).await;
        return KeyAction::None;
    }

    if state.cmd_bar.is_some() {
        return handle_cmd_bar_key(key, state, client).await;
    }

    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('o') {
        state.show_reasoning = !state.show_reasoning;
        state.status_hint = if state.show_reasoning {
            "思考过程: 默认展开".into()
        } else {
            "思考过程: 默认折叠".into()
        };
        return KeyAction::None;
    }

    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('l') {
        return KeyAction::ClearTerminal;
    }

    // Vim mode (powered by `modalkit`): composer is pure chat, `:` opens bottom Ex command bar.
    if state.composer.vim_enabled {
        if key.code == KeyCode::Esc {
            if let Some(ref active) = state.active_stream {
                active.cancel.notify_waiters();
                state.status_hint = "正在停止生成…".into();
                return KeyAction::None;
            }
            state.composer.vim.force_normal();
            return KeyAction::None;
        }
        // Multiline newline shortcuts (Shift+Enter / Alt+Enter / Ctrl+Enter / Ctrl+J / LF)
        if (key.code == KeyCode::Enter
            && key.modifiers.intersects(
                KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL,
            ))
            || key.code == KeyCode::Char('\n')
            || (key.code == KeyCode::Char('j') && key.modifiers.contains(KeyModifiers::CONTROL))
        {
            state.composer.vim.insert_newline();
            return KeyAction::None;
        }
        // Plain Enter submits chat message directly (composer is purely for chat in Vim mode).
        if key.code == KeyCode::Enter {
            let current = state.composer.display_text();
            if state.composer.vim.is_insert_mode() && current.ends_with('\\') {
                // Trailing `\` + Enter fallback newline
                let _ = state
                    .composer
                    .vim
                    .handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
                state.composer.vim.insert_newline();
                return KeyAction::None;
            }
            if state.is_streaming() {
                state.status_hint = "当前正在生成，按 Esc 可停止".into();
                return KeyAction::None;
            }
            let raw = state.composer.clear();
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return KeyAction::None;
            }
            state.composer.push_history(trimmed.to_string());
            return start_chat_turn(trimmed.to_string(), state, client)
                .await
                .map(KeyAction::StartStream)
                .unwrap_or(KeyAction::None);
        }

        // Delegate all Vim motions, operators, visual selections, undo/redo, registers to modalkit.
        if state.composer.vim.handle_key(key) == VimOutcome::OpenCommandBar {
            state.cmd_bar = Some(CommandBar::default());
        }
        return KeyAction::None;
    }

    if key.code == KeyCode::Esc {
        if let Some(ref active) = state.active_stream {
            active.cancel.notify_waiters();
            state.status_hint = "正在停止生成…".into();
        } else if !state.composer.is_empty() {
            state.composer.clear();
        }
        return KeyAction::None;
    }

    // fzf-tab style slash completion when composer starts with `/` (standard mode)
    if let Some(prefix) = state.composer.slash_prefix().map(str::to_string) {
        let matches = match_commands(&prefix);
        if !matches.is_empty() {
            match key.code {
                KeyCode::Up | KeyCode::BackTab => {
                    state.slash_selected = if state.slash_selected == 0 {
                        matches.len() - 1
                    } else {
                        state.slash_selected - 1
                    };
                    return KeyAction::None;
                }
                KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    state.slash_selected = if state.slash_selected == 0 {
                        matches.len() - 1
                    } else {
                        state.slash_selected - 1
                    };
                    return KeyAction::None;
                }
                KeyCode::Down | KeyCode::Tab => {
                    state.slash_selected = (state.slash_selected + 1) % matches.len();
                    return KeyAction::None;
                }
                KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    state.slash_selected = (state.slash_selected + 1) % matches.len();
                    return KeyAction::None;
                }
                KeyCode::Char(' ') | KeyCode::Right => {
                    let chosen = matches[state.slash_selected.min(matches.len() - 1)];
                    state.composer.set_text(format!("{} ", chosen.name));
                    state.slash_selected = 0;
                    return KeyAction::None;
                }
                KeyCode::Enter if !key.modifiers.contains(KeyModifiers::SHIFT) => {
                    let chosen = matches[state.slash_selected.min(matches.len() - 1)];
                    let _ = state.composer.clear();
                    let raw = chosen.name.to_string();
                    state.slash_selected = 0;
                    state.composer.push_history(raw.clone());
                    return match execute_slash_command(&raw, state, client).await {
                        CommandEffect::None => KeyAction::None,
                        CommandEffect::ClearTerminal => KeyAction::ClearTerminal,
                        CommandEffect::SendQuery(q) => start_chat_turn(q, state, client)
                            .await
                            .map(KeyAction::StartStream)
                            .unwrap_or(KeyAction::None),
                    };
                }
                _ => {}
            }
        }
    }

    match key.code {
        KeyCode::Enter
            if key.modifiers.intersects(
                KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL,
            ) =>
        {
            state.composer.insert_char('\n');
        }
        KeyCode::Char('\n') => {
            state.composer.insert_char('\n');
        }
        KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            state.composer.insert_char('\n');
        }
        KeyCode::Enter => {
            // Trailing `\` + Enter inserts a newline (universal fallback for terminals
            // that do not support Kitty keyboard enhancement / Shift+Enter).
            if state.composer.text[..state.composer.cursor].ends_with('\\') {
                state.composer.backspace();
                state.composer.insert_char('\n');
                return KeyAction::None;
            }
            if state.is_streaming() {
                state.status_hint = "当前正在生成，按 Esc 可停止".into();
                return KeyAction::None;
            }
            let raw = state.composer.clear();
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return KeyAction::None;
            }
            state.composer.push_history(trimmed.to_string());
            if trimmed.starts_with('/') {
                return match execute_slash_command(trimmed, state, client).await {
                    CommandEffect::None => KeyAction::None,
                    CommandEffect::ClearTerminal => KeyAction::ClearTerminal,
                    CommandEffect::SendQuery(q) => start_chat_turn(q, state, client)
                        .await
                        .map(KeyAction::StartStream)
                        .unwrap_or(KeyAction::None),
                };
            }
            return start_chat_turn(trimmed.to_string(), state, client)
                .await
                .map(KeyAction::StartStream)
                .unwrap_or(KeyAction::None);
        }
        KeyCode::Backspace => {
            state.composer.backspace();
            state.slash_selected = 0;
        }
        KeyCode::Delete => {
            state.composer.delete();
            state.slash_selected = 0;
        }
        KeyCode::Left => state.composer.move_left(),
        KeyCode::Right => state.composer.move_right(),
        KeyCode::Home => state.composer.move_home(),
        KeyCode::End => state.composer.move_end(),
        KeyCode::Up => state.composer.history_prev(),
        KeyCode::Down => state.composer.history_next(),
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            state.composer.insert_char(c);
            state.slash_selected = 0;
        }
        _ => {}
    }
    KeyAction::None
}

/// Handle input while the bottom Ex command bar (`:...`) is active.
async fn handle_cmd_bar_key(
    key: KeyEvent,
    state: &mut AppState,
    client: &ApiClient,
) -> KeyAction {
    let Some(mut bar) = state.cmd_bar.take() else {
        return KeyAction::None;
    };
    let matches = if !bar.input.contains(' ') {
        match_commands(&bar.input)
    } else {
        Vec::new()
    };

    match key.code {
        KeyCode::Esc => {
            // Cancel command bar and return to Normal mode.
            return KeyAction::None;
        }
        KeyCode::Backspace => {
            if bar.input.is_empty() {
                // Native Vim behavior: Backspace on empty `:` closes command bar.
                return KeyAction::None;
            }
            bar.input.pop();
            bar.selected = 0;
            state.cmd_bar = Some(bar);
            return KeyAction::None;
        }
        KeyCode::Up | KeyCode::BackTab if !matches.is_empty() => {
            bar.selected = if bar.selected == 0 {
                matches.len() - 1
            } else {
                bar.selected - 1
            };
            state.cmd_bar = Some(bar);
            return KeyAction::None;
        }
        KeyCode::Char('p')
            if key.modifiers.contains(KeyModifiers::CONTROL) && !matches.is_empty() =>
        {
            bar.selected = if bar.selected == 0 {
                matches.len() - 1
            } else {
                bar.selected - 1
            };
            state.cmd_bar = Some(bar);
            return KeyAction::None;
        }
        KeyCode::Down | KeyCode::Tab if !matches.is_empty() => {
            bar.selected = (bar.selected + 1) % matches.len();
            state.cmd_bar = Some(bar);
            return KeyAction::None;
        }
        KeyCode::Char('n')
            if key.modifiers.contains(KeyModifiers::CONTROL) && !matches.is_empty() =>
        {
            bar.selected = (bar.selected + 1) % matches.len();
            state.cmd_bar = Some(bar);
            return KeyAction::None;
        }
        KeyCode::Char(' ') | KeyCode::Right
            if !bar.input.contains(' ') && !matches.is_empty() =>
        {
            let chosen = matches[bar.selected.min(matches.len() - 1)];
            bar.input = format!("{} ", chosen.name.trim_start_matches('/'));
            bar.selected = 0;
            state.cmd_bar = Some(bar);
            return KeyAction::None;
        }
        KeyCode::Enter => {
            let trimmed = bar.input.trim().to_string();
            if trimmed.is_empty() {
                return KeyAction::None;
            }
            let to_run = if !trimmed.contains(' ') && !matches.is_empty() {
                let chosen = matches[bar.selected.min(matches.len() - 1)];
                format!(":{}", chosen.name.trim_start_matches('/'))
            } else {
                format!(":{trimmed}")
            };
            return match execute_slash_command(&to_run, state, client).await {
                CommandEffect::None => KeyAction::None,
                CommandEffect::ClearTerminal => KeyAction::ClearTerminal,
                CommandEffect::SendQuery(q) => start_chat_turn(q, state, client)
                    .await
                    .map(KeyAction::StartStream)
                    .unwrap_or(KeyAction::None),
            };
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            bar.input.push(c);
            bar.selected = 0;
            state.cmd_bar = Some(bar);
            return KeyAction::None;
        }
        _ => {
            state.cmd_bar = Some(bar);
        }
    }
    KeyAction::None
}

async fn handle_picker_key(key: KeyEvent, state: &mut AppState, client: &ApiClient) {
    let Some(mut picker) = state.picker.take() else {
        return;
    };
    match key.code {
        KeyCode::Esc => {}
        KeyCode::Up => {
            picker.move_up();
            state.picker = Some(picker);
        }
        KeyCode::Down => {
            picker.move_down();
            state.picker = Some(picker);
        }
        KeyCode::Char('d')
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && picker.kind == PickerKind::ResumeSession =>
        {
            if let Some(opt) = picker.current_option().cloned() {
                if client.delete_conversation(&opt.id).await.is_ok() {
                    if state.conversation_id.as_deref() == Some(opt.id.as_str()) {
                        state.conversation_id = None;
                        state.conversation_title = None;
                    }
                    picker.options.retain(|o| o.id != opt.id);
                    picker.selected = picker.selected.min(picker.filtered().len().saturating_sub(1));
                    state.status_hint = format!("已删除会话「{}」", opt.label);
                }
            }
            state.picker = Some(picker);
        }
        KeyCode::Enter => {
            if let Some(opt) = picker.current_option().cloned() {
                apply_picker_selection(picker.kind, opt, state, client).await;
            }
        }
        KeyCode::Backspace => {
            picker.filter.pop();
            picker.selected = 0;
            state.picker = Some(picker);
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            picker.filter.push(c);
            picker.selected = 0;
            state.picker = Some(picker);
        }
        _ => {
            state.picker = Some(picker);
        }
    }
}

async fn handle_wizard_key(key: KeyEvent, state: &mut AppState, client: &ApiClient) {
    let Some(mut wizard) = state.wizard.take() else {
        return;
    };
    match key.code {
        KeyCode::Esc => {
            state.status_hint = "已取消模型添加".into();
        }
        KeyCode::Enter => {
            if let Some(step) = wizard.current_step().cloned() {
                let val = wizard.input.trim().to_string();
                if step.required && val.is_empty() {
                    state.status_hint = format!("{} 为必填项", step.key);
                    state.wizard = Some(wizard);
                    return;
                }
                wizard.answers.insert(step.key.to_string(), val);
                wizard.step_idx += 1;
                if let Some(next) = wizard.current_step() {
                    wizard.input = next.default.clone();
                    state.wizard = Some(wizard);
                } else {
                    submit_model_wizard(&wizard.answers, state, client).await;
                }
            }
        }
        KeyCode::Backspace => {
            wizard.input.pop();
            state.wizard = Some(wizard);
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            wizard.input.push(c);
            state.wizard = Some(wizard);
        }
        _ => {
            state.wizard = Some(wizard);
        }
    }
}

async fn start_chat_turn(
    query: String,
    state: &mut AppState,
    client: &ApiClient,
) -> Option<mpsc::UnboundedReceiver<StreamMessage>> {
    state.last_user_query = Some(query.clone());

    let conv_id = match state.conversation_id.clone() {
        Some(id) => Some(id),
        None => {
            let title = state
                .conversation_title
                .clone()
                .unwrap_or_else(|| query.chars().take(30).collect());
            match client.create_conversation(&title).await {
                Ok(id) => {
                    state.conversation_id = Some(id.clone());
                    state.conversation_title = Some(title);
                    Some(id)
                }
                Err(_) => None,
            }
        }
    };

    let mut asst_seq = None;
    if let Some(ref cid) = conv_id {
        let _ = client.append_message(cid, "user", &query, json!({})).await;
        asst_seq = client
            .append_message(cid, "assistant", "", json!({ "status": "generating" }))
            .await
            .ok();
    }

    // Immediately commit user prompt to native scrollback.
    state.push_entry(TranscriptEntry::User {
        content: query.clone(),
    });
    state.live_assistant = Some(TranscriptEntry::Assistant {
        content: String::new(),
        reasoning: String::new(),
        plan: None,
        meta: ResponseMeta::default(),
        status: MessageStatus::Streaming,
    });

    let cancel = Arc::new(Notify::new());
    let rx = client.spawn_orchestrate_stream(
        query,
        conv_id.clone(),
        state.pinned_model.clone(),
        Arc::clone(&cancel),
    );
    state.active_stream = Some(ActiveStream {
        cancel,
        conv_id,
        asst_seq,
        started_at: Instant::now(),
        partial_line: String::new(),
        code_hl: None,
        started_output: false,
    });
    Some(rx)
}

fn flush_final_stream_lines(
    active: Option<&mut ActiveStream>,
    state: &mut AppState,
    content: &str,
    reasoning: &str,
    meta: &ResponseMeta,
    status: &MessageStatus,
) {
    let mut started = false;
    if let Some(a) = active {
        started = a.started_output;
        if !a.partial_line.is_empty() {
            let tail = std::mem::take(&mut a.partial_line);
            if let Some(line) = ui::format_markdown_line(&tail, &mut a.code_hl) {
                state.pending_raw_lines.push(line);
            }
            started = true;
        }
    }
    // If the response arrived as a single `result` event without `token` deltas (e.g. cache hit),
    // emit the full Markdown content now.
    if !started && !content.is_empty() {
        state.pending_raw_lines.push(Line::default());
        let mut code_hl: Option<crate::highlight::CodeHighlighter> = None;
        for l in content.lines() {
            if let Some(line) = ui::format_markdown_line(l, &mut code_hl) {
                state.pending_raw_lines.push(line);
            }
        }
    }
    state.pending_raw_lines.extend(ui::format_assistant_footer(
        reasoning,
        meta,
        status,
        state.show_reasoning,
    ));
}

async fn handle_stream_message(
    msg: StreamMessage,
    state: &mut AppState,
    client: &ApiClient,
) -> bool {
    match msg {
        StreamMessage::Event(ev) => {
            apply_sse_event(ev, state);
            false
        }
        StreamMessage::Error(err) => {
            let mut active = state.active_stream.take();
            if let Some(TranscriptEntry::Assistant {
                mut content,
                reasoning,
                meta,
                ..
            }) = state.live_assistant.take()
            {
                if content.is_empty() {
                    content = format!("请求失败: {err}");
                } else {
                    content.push_str(&format!("\n\n> 错误: {err}"));
                }
                flush_final_stream_lines(
                    active.as_mut(),
                    state,
                    &content,
                    &reasoning,
                    &meta,
                    &MessageStatus::Error,
                );
                if let Some(a) = active {
                    if let (Some(cid), Some(seq)) = (a.conv_id, a.asst_seq) {
                        let _ = client
                            .update_message(
                                &cid,
                                seq,
                                &content,
                                json!({ "status": "done", "error": true }),
                            )
                            .await;
                    }
                }
            }
            true
        }
        StreamMessage::Aborted => {
            let mut active = state.active_stream.take();
            if let Some(TranscriptEntry::Assistant {
                content,
                reasoning,
                meta,
                ..
            }) = state.live_assistant.take()
            {
                flush_final_stream_lines(
                    active.as_mut(),
                    state,
                    &content,
                    &reasoning,
                    &meta,
                    &MessageStatus::Interrupted,
                );
                if let Some(a) = active {
                    if let (Some(cid), Some(seq)) = (a.conv_id, a.asst_seq) {
                        let saved = if content.is_empty() {
                            "> [已停止生成]".to_string()
                        } else {
                            format!("{content}\n\n> [已停止生成]")
                        };
                        let _ = client
                            .update_message(&cid, seq, &saved, json!({ "status": "interrupted" }))
                            .await;
                    }
                }
            }
            state.status_hint = "已停止生成".into();
            true
        }
        StreamMessage::Finished => {
            let mut active = state.active_stream.take();
            let elapsed = active
                .as_ref()
                .map(|a| a.started_at.elapsed().as_secs_f64())
                .unwrap_or(0.0);
            if let Some(TranscriptEntry::Assistant {
                content,
                reasoning,
                mut meta,
                mut status,
                ..
            }) = state.live_assistant.take()
            {
                if status == MessageStatus::Streaming {
                    status = MessageStatus::Done;
                }
                if meta.duration <= 0.0 {
                    meta.duration = elapsed;
                }
                flush_final_stream_lines(
                    active.as_mut(),
                    state,
                    &content,
                    &reasoning,
                    &meta,
                    &status,
                );
                if let Some(a) = active {
                    if let (Some(cid), Some(seq)) = (a.conv_id, a.asst_seq) {
                        let persist_meta = json!({
                            "status": "done",
                            "model": meta.model,
                            "input_tokens": meta.input_tokens,
                            "output_tokens": meta.output_tokens,
                            "cost": meta.cost,
                            "saved_cost": meta.saved_cost,
                            "duration": meta.duration,
                            "cache_hit": meta.cache_hit,
                            "cache_sim": meta.cache_sim,
                            "reasoning": if reasoning.is_empty() { Value::Null } else { Value::String(reasoning.clone()) },
                        });
                        let final_text = if content.is_empty() { "(无返回)" } else { content.as_str() };
                        let _ = client
                            .update_message(&cid, seq, final_text, persist_meta)
                            .await;
                    }
                }
            }
            true
        }
    }
}

fn apply_sse_event(ev: SseEvent, state: &mut AppState) {
    let Some(TranscriptEntry::Assistant {
        content,
        reasoning,
        plan,
        meta,
        status,
    }) = state.live_assistant.as_mut()
    else {
        return;
    };
    let d = &ev.data;
    match ev.event.as_str() {
        "decompose" => {
            if let Some(tasks) = d.get("sub_tasks").and_then(Value::as_array) {
                if tasks.len() > 1 {
                    let sub_tasks = tasks
                        .iter()
                        .map(|t| SubTaskView {
                            id: t.get("id").and_then(Value::as_u64).unwrap_or(0) as usize,
                            description: t
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            model: t
                                .get("selected_model")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            status: "pending".into(),
                            duration: None,
                            error: None,
                        })
                        .collect();
                    *plan = Some(PlanView { sub_tasks });
                }
            }
        }
        "task_start" => {
            let id = d.get("id").and_then(Value::as_u64).unwrap_or(0) as usize;
            let model = d
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if !model.is_empty() {
                meta.model = model.clone();
            }
            if let Some(p) = plan.as_mut() {
                if let Some(t) = p.sub_tasks.iter_mut().find(|t| t.id == id) {
                    if !model.is_empty() {
                        t.model = model;
                    }
                    t.status = "running".into();
                }
            }
        }
        "task_done" => {
            let id = d.get("id").and_then(Value::as_u64).unwrap_or(0) as usize;
            let model = d.get("model").and_then(Value::as_str).unwrap_or("");
            let duration = d.get("duration").and_then(Value::as_f64);
            let error = d.get("error").and_then(Value::as_str).map(String::from);
            if let Some(p) = plan.as_mut() {
                if let Some(t) = p.sub_tasks.iter_mut().find(|t| t.id == id) {
                    if !model.is_empty() {
                        t.model = model.to_string();
                    }
                    t.duration = duration;
                    t.status = if error.is_some() {
                        "error".into()
                    } else {
                        "done".into()
                    };
                    t.error = error;
                }
            }
        }
        "token" => {
            if let Some(delta) = d.get("delta").and_then(Value::as_str) {
                content.push_str(delta);
                if let Some(ref mut active) = state.active_stream {
                    if !active.started_output {
                        active.started_output = true;
                        state.pending_raw_lines.push(Line::default());
                    }
                    active.partial_line.push_str(delta);
                    while let Some(nl) = active.partial_line.find('\n') {
                        let completed = active.partial_line[..nl].trim_end_matches('\r').to_string();
                        active.partial_line.drain(..=nl);
                        if let Some(line) =
                            ui::format_markdown_line(&completed, &mut active.code_hl)
                        {
                            state.pending_raw_lines.push(line);
                        }
                    }
                }
            }
            if let Some(model) = d.get("model").and_then(Value::as_str) {
                if !model.is_empty() {
                    meta.model = model.to_string();
                }
            }
        }
        "result" => {
            if let Some(resp) = d.get("response").and_then(Value::as_str) {
                if !resp.is_empty() {
                    *content = resp.to_string();
                }
            }
            if let Some(r) = d.get("reasoning").and_then(Value::as_str) {
                *reasoning = r.to_string();
            }
            if let Some(m) = d.get("model").and_then(Value::as_str) {
                meta.model = m.to_string();
            }
            if let Some(v) = d.get("input_tokens").and_then(Value::as_i64) {
                meta.input_tokens = v;
            }
            if let Some(v) = d.get("output_tokens").and_then(Value::as_i64) {
                meta.output_tokens = v;
            }
            if let Some(v) = d.get("cost").and_then(Value::as_f64) {
                meta.cost = v;
            }
            if let Some(v) = d.get("saved_cost").and_then(Value::as_f64) {
                meta.saved_cost = v;
            }
            if let Some(v) = d.get("total_duration").and_then(Value::as_f64) {
                meta.duration = v;
            }
            if let Some(v) = d.get("cache_hit").and_then(Value::as_bool) {
                meta.cache_hit = v;
            }
            if let Some(v) = d.get("cache_sim").and_then(Value::as_f64) {
                meta.cache_sim = Some(v);
            }
            *status = MessageStatus::Done;
        }
        "error" | "message" if d.get("error").is_some() || ev.event == "error" => {
            let msg = d
                .get("message")
                .or_else(|| d.get("detail"))
                .and_then(Value::as_str)
                .unwrap_or("上游处理失败");
            if content.is_empty() {
                *content = format!("错误: {msg}");
            } else {
                content.push_str(&format!("\n\n> 错误: {msg}"));
            }
            *status = MessageStatus::Error;
        }
        _ => {}
    }
}
