//! Main async event loop for fullscreen ratatui TUI (iamb-aligned).

use crate::client::{ApiClient, SseEvent, StreamMessage};
use crate::commands::{
    apply_picker_selection, execute_slash_command, match_commands, submit_model_wizard,
    CommandEffect,
};
use crate::state::{
    ActiveStream, AppState, CommandBar, Focus, MessageStatus, PickerKind, PlanView, ResponseMeta,
    SearchBar, SubTaskView, TranscriptEntry,
};
use crate::ui;
use crate::vim::{ScrollDelta, VimCursorShape, VimEffect, WindowFocusDir};
use crossterm::cursor::SetCursorStyle;
use crossterm::event::{
    Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind,
};
use crossterm::execute;
use futures_util::StreamExt;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use serde_json::{json, Value};
use std::io::{stdout, Stdout};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Notify};

pub async fn run(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    client: ApiClient,
    mut state: AppState,
    initial_session: Option<String>,
) -> Result<(), String> {
    refresh_status(&client, &mut state).await;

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
    let mut needs_redraw = true;

    loop {
        if needs_redraw {
            let desired_cursor = if state.composer.vim_enabled
                && state.picker.is_none()
                && state.wizard.is_none()
            {
                if state.cmd_bar.is_some() || state.search_bar.is_some() {
                    Some(VimCursorShape::Bar)
                } else if state.focus == Focus::Transcript {
                    Some(VimCursorShape::Block)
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

            terminal
                .draw(|f| ui::render(f, &mut state))
                .map_err(|e| format!("终端渲染失败: {e}"))?;
            needs_redraw = false;
        }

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
                        if let Some(rx) = handle_key(key, &mut state, &client).await {
                            stream_rx = Some(rx);
                        }
                        needs_redraw = true;
                    }
                    Some(Ok(Event::Mouse(mouse))) => {
                        match mouse.kind {
                            MouseEventKind::ScrollUp => {
                                if let Some(ref mut picker) = state.picker {
                                    picker.move_up();
                                } else {
                                    state.scroll_from_bottom = state
                                        .scroll_from_bottom
                                        .saturating_add(3)
                                        .min(state.last_transcript_max_scroll);
                                }
                                needs_redraw = true;
                            }
                            MouseEventKind::ScrollDown => {
                                if let Some(ref mut picker) = state.picker {
                                    picker.move_down();
                                } else {
                                    state.scroll_from_bottom =
                                        state.scroll_from_bottom.saturating_sub(3);
                                }
                                needs_redraw = true;
                            }
                            // Ignore high-frequency MouseMoved / drag events so Kitty/Wayland never stalls.
                            _ => {}
                        }
                    }
                    Some(Ok(Event::Paste(text))) => {
                        handle_paste(&text, &mut state);
                        needs_redraw = true;
                    }
                    Some(Ok(Event::Resize(_, _))) => {
                        let _ = terminal.clear();
                        needs_redraw = true;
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
                        needs_redraw = true;
                    }
                    None => {
                        stream_rx = None;
                        state.active_stream = None;
                        needs_redraw = true;
                    }
                }
            }
            _ = tick_interval.tick() => {
                if state.is_streaming() {
                    state.tick = state.tick.wrapping_add(1);
                    needs_redraw = true;
                }
            }
            _ = health_interval.tick() => {
                if !state.is_streaming() {
                    refresh_status(&client, &mut state).await;
                    needs_redraw = true;
                }
            }
        }
    }
    Ok(())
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
    } else if let Some(ref mut sbar) = state.search_bar {
        sbar.query.push_str(&text.replace(['\r', '\n'], ""));
    } else if let Some(ref mut wizard) = state.wizard {
        wizard.input.push_str(&text.replace(['\r', '\n'], ""));
    } else if let Some(ref mut picker) = state.picker {
        picker.filter.push_str(&text.replace(['\r', '\n'], ""));
        picker.selected = 0;
    } else {
        state.focus = Focus::Composer;
        state.composer.insert_str(text);
    }
}

async fn handle_key(
    key: KeyEvent,
    state: &mut AppState,
    client: &ApiClient,
) -> Option<mpsc::UnboundedReceiver<StreamMessage>> {
    state.status_hint.clear();

    // Global Ctrl+C: cancel active stream first; double Ctrl+C when idle quits.
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        if let Some(ref active) = state.active_stream {
            active.cancel.notify_waiters();
            state.status_hint = "正在停止生成…".into();
            return None;
        }
        if state.picker.is_some()
            || state.wizard.is_some()
            || state.cmd_bar.is_some()
            || state.search_bar.is_some()
        {
            state.picker = None;
            state.wizard = None;
            state.cmd_bar = None;
            state.search_bar = None;
            return None;
        }
        let now = Instant::now();
        if state
            .last_ctrl_c
            .is_some_and(|prev| now.duration_since(prev) < Duration::from_secs(2))
        {
            state.should_quit = true;
        } else {
            state.last_ctrl_c = Some(now);
            state.status_hint = "再按一次 Ctrl+C 退出".into();
        }
        return None;
    }

    if state.wizard.is_some() {
        handle_wizard_key(key, state, client).await;
        return None;
    }

    if state.picker.is_some() {
        handle_picker_key(key, state, client).await;
        return None;
    }

    if state.cmd_bar.is_some() {
        return handle_cmd_bar_key(key, state, client).await;
    }

    if state.search_bar.is_some() {
        handle_search_bar_key(key, state);
        return None;
    }

    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('o') {
        state.show_reasoning = !state.show_reasoning;
        state.status_hint = if state.show_reasoning {
            "思考过程: 展开".into()
        } else {
            "思考过程: 折叠".into()
        };
        return None;
    }

    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('l') {
        state.transcript.clear();
        state.selected_entry = None;
        state.entry_line_ranges.clear();
        state.scroll_from_bottom = 0;
        state.focus_composer();
        return None;
    }

    // Transcript scrolling via PgUp/PgDn everywhere
    match key.code {
        KeyCode::PageUp => {
            apply_scroll_delta(ScrollDelta::HalfPageUp(1), state);
            return None;
        }
        KeyCode::PageDown => {
            apply_scroll_delta(ScrollDelta::HalfPageDown(1), state);
            return None;
        }
        KeyCode::Up
            if key
                .modifiers
                .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT)
                && state.focus == Focus::Composer =>
        {
            state.focus_transcript();
            return None;
        }
        _ => {}
    }

    // Message-level selection & navigation when Transcript pane is focused (works in both Vim and standard modes).
    if state.focus == Focus::Transcript {
        handle_transcript_key(key, state);
        return None;
    }

    // Vim mode (powered by `modalkit`, aligned with `iamb`):
    // - Focus::Transcript: message-level selection + full Vim navigation (j/k/h/l/gg/G/y/r/za/search/:/<C-w>j)
    // - Focus::Composer: full modalkit Vim editing + <C-w>k/j/w focus switching + : Ex bar + / search
    if state.composer.vim_enabled {

        if key.code == KeyCode::Esc {
            if let Some(ref active) = state.active_stream {
                active.cancel.notify_waiters();
                state.status_hint = "正在停止生成…".into();
                return None;
            }
            if state.composer.vim.is_normal_mode() && state.active_search.is_some() {
                state.active_search = None;
                state.search_match_lines.clear();
                return None;
            }
            state.composer.vim.force_normal();
            return None;
        }
        if (key.code == KeyCode::Enter
            && key.modifiers.intersects(
                KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL,
            ))
            || key.code == KeyCode::Char('\n')
            || (key.code == KeyCode::Char('j') && key.modifiers.contains(KeyModifiers::CONTROL))
        {
            state.composer.vim.insert_newline();
            return None;
        }
        if key.code == KeyCode::Enter {
            let current = state.composer.display_text();
            if state.composer.vim.is_insert_mode() && current.ends_with('\\') {
                let _ = state
                    .composer
                    .vim
                    .handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
                state.composer.vim.insert_newline();
                return None;
            }
            if state.is_streaming() {
                state.status_hint = "当前正在生成，按 Esc 可停止".into();
                return None;
            }
            let raw = state.composer.clear();
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return None;
            }
            state.composer.push_history(trimmed.to_string());
            return start_chat_turn(trimmed.to_string(), state, client).await;
        }

        let effects = state.composer.vim.handle_key(key);
        for effect in effects {
            apply_vim_effect(effect, state);
        }
        return None;
    }

    // Standard mode (Vim disabled)
    if key.code == KeyCode::Esc {
        if let Some(ref active) = state.active_stream {
            active.cancel.notify_waiters();
            state.status_hint = "正在停止生成…".into();
        } else if !state.composer.is_empty() {
            state.composer.clear();
        }
        return None;
    }

    // fzf-tab style slash completion when composer starts with `/`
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
                    return None;
                }
                KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    state.slash_selected = if state.slash_selected == 0 {
                        matches.len() - 1
                    } else {
                        state.slash_selected - 1
                    };
                    return None;
                }
                KeyCode::Down | KeyCode::Tab => {
                    state.slash_selected = (state.slash_selected + 1) % matches.len();
                    return None;
                }
                KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    state.slash_selected = (state.slash_selected + 1) % matches.len();
                    return None;
                }
                KeyCode::Char(' ') | KeyCode::Right => {
                    let chosen = matches[state.slash_selected.min(matches.len() - 1)];
                    state.composer.set_text(format!("{} ", chosen.name));
                    state.slash_selected = 0;
                    return None;
                }
                KeyCode::Enter if !key.modifiers.contains(KeyModifiers::SHIFT) => {
                    let chosen = matches[state.slash_selected.min(matches.len() - 1)];
                    let _ = state.composer.clear();
                    let raw = chosen.name.to_string();
                    state.slash_selected = 0;
                    state.composer.push_history(raw.clone());
                    if let CommandEffect::SendQuery(q) =
                        execute_slash_command(&raw, state, client).await
                    {
                        return start_chat_turn(q, state, client).await;
                    }
                    return None;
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
            if state.composer.text[..state.composer.cursor].ends_with('\\') {
                state.composer.backspace();
                state.composer.insert_char('\n');
                return None;
            }
            if state.is_streaming() {
                state.status_hint = "当前正在生成，按 Esc 可停止".into();
                return None;
            }
            let raw = state.composer.clear();
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return None;
            }
            state.composer.push_history(trimmed.to_string());
            if trimmed.starts_with('/') {
                if let CommandEffect::SendQuery(q) =
                    execute_slash_command(trimmed, state, client).await
                {
                    return start_chat_turn(q, state, client).await;
                }
                return None;
            }
            return start_chat_turn(trimmed.to_string(), state, client).await;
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
    None
}

async fn handle_cmd_bar_key(
    key: KeyEvent,
    state: &mut AppState,
    client: &ApiClient,
) -> Option<mpsc::UnboundedReceiver<StreamMessage>> {
    let mut bar = state.cmd_bar.take()?;
    let matches = if !bar.input.contains(' ') {
        match_commands(&bar.input)
    } else {
        Vec::new()
    };

    match key.code {
        KeyCode::Esc => None,
        KeyCode::Backspace => {
            if bar.input.is_empty() {
                return None;
            }
            bar.input.pop();
            bar.selected = 0;
            state.cmd_bar = Some(bar);
            None
        }
        KeyCode::Up | KeyCode::BackTab if !matches.is_empty() => {
            bar.selected = if bar.selected == 0 {
                matches.len() - 1
            } else {
                bar.selected - 1
            };
            state.cmd_bar = Some(bar);
            None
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
            None
        }
        KeyCode::Down | KeyCode::Tab if !matches.is_empty() => {
            bar.selected = (bar.selected + 1) % matches.len();
            state.cmd_bar = Some(bar);
            None
        }
        KeyCode::Char('n')
            if key.modifiers.contains(KeyModifiers::CONTROL) && !matches.is_empty() =>
        {
            bar.selected = (bar.selected + 1) % matches.len();
            state.cmd_bar = Some(bar);
            None
        }
        KeyCode::Char(' ') | KeyCode::Right
            if !bar.input.contains(' ') && !matches.is_empty() =>
        {
            let chosen = matches[bar.selected.min(matches.len() - 1)];
            bar.input = format!("{} ", chosen.name.trim_start_matches('/'));
            bar.selected = 0;
            state.cmd_bar = Some(bar);
            None
        }
        KeyCode::Enter => {
            let trimmed = bar.input.trim().to_string();
            if trimmed.is_empty() {
                return None;
            }
            let to_run = if !trimmed.contains(' ') && !matches.is_empty() {
                let chosen = matches[bar.selected.min(matches.len() - 1)];
                format!(":{}", chosen.name.trim_start_matches('/'))
            } else {
                format!(":{trimmed}")
            };
            if let CommandEffect::SendQuery(q) =
                execute_slash_command(&to_run, state, client).await
            {
                return start_chat_turn(q, state, client).await;
            }
            None
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            bar.input.push(c);
            bar.selected = 0;
            state.cmd_bar = Some(bar);
            None
        }
        _ => {
            state.cmd_bar = Some(bar);
            None
        }
    }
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
        KeyCode::Char('k' | 'p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            picker.move_up();
            state.picker = Some(picker);
        }
        KeyCode::Down => {
            picker.move_down();
            state.picker = Some(picker);
        }
        KeyCode::Char('j' | 'n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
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
                        state.transcript.clear();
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
    state.scroll_from_bottom = 0;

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

    state.push_entry(TranscriptEntry::User {
        content: query.clone(),
    });
    let entry_idx = state.transcript.len();
    state.push_entry(TranscriptEntry::Assistant {
        content: String::new(),
        reasoning: String::new(),
        reasoning_expanded: None,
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
        entry_idx,
        started_at: Instant::now(),
    });
    Some(rx)
}

async fn handle_stream_message(
    msg: StreamMessage,
    state: &mut AppState,
    client: &ApiClient,
) -> bool {
    let Some(entry_idx) = state.active_stream.as_ref().map(|a| a.entry_idx) else {
        return true;
    };
    match msg {
        StreamMessage::Event(ev) => {
            apply_sse_event(ev, state, entry_idx);
            false
        }
        StreamMessage::Error(err) => {
            let active = state.active_stream.take();
            if let Some(TranscriptEntry::Assistant {
                content, status, ..
            }) = state.transcript.get_mut(entry_idx)
            {
                if content.is_empty() {
                    *content = format!("请求失败: {err}");
                } else {
                    content.push_str(&format!("\n\n> 错误: {err}"));
                }
                *status = MessageStatus::Error;
                if let Some(a) = active {
                    if let (Some(cid), Some(seq)) = (a.conv_id, a.asst_seq) {
                        let _ = client
                            .update_message(
                                &cid,
                                seq,
                                content,
                                json!({ "status": "done", "error": true }),
                            )
                            .await;
                    }
                }
            }
            true
        }
        StreamMessage::Aborted => {
            let active = state.active_stream.take();
            if let Some(TranscriptEntry::Assistant {
                content, status, ..
            }) = state.transcript.get_mut(entry_idx)
            {
                *status = MessageStatus::Interrupted;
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
            let active = state.active_stream.take();
            let elapsed = active
                .as_ref()
                .map(|a| a.started_at.elapsed().as_secs_f64())
                .unwrap_or(0.0);
            if let Some(TranscriptEntry::Assistant {
                content,
                reasoning,
                meta,
                status,
                ..
            }) = state.transcript.get_mut(entry_idx)
            {
                if *status == MessageStatus::Streaming {
                    *status = MessageStatus::Done;
                }
                if meta.duration <= 0.0 {
                    meta.duration = elapsed;
                }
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
                        let final_text = if content.is_empty() {
                            "(无返回)"
                        } else {
                            content.as_str()
                        };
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

fn apply_sse_event(ev: SseEvent, state: &mut AppState, entry_idx: usize) {
    let Some(TranscriptEntry::Assistant {
        content,
        reasoning,
        plan,
        meta,
        status,
        ..
    }) = state.transcript.get_mut(entry_idx)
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

fn apply_vim_effect(effect: VimEffect, state: &mut AppState) {
    match effect {
        VimEffect::OpenCommandBar => {
            state.cmd_bar = Some(CommandBar::default());
        }
        VimEffect::OpenSearchBar { reverse } => {
            state.search_bar = Some(SearchBar {
                query: String::new(),
                reverse,
            });
        }
        VimEffect::SearchNext { reverse, count } => {
            jump_to_search_match(state, reverse, count);
        }
        VimEffect::Scroll(delta) => {
            apply_scroll_delta(delta, state);
        }
        VimEffect::FocusWindow(dir) => match dir {
            WindowFocusDir::Up => {
                state.focus_transcript();
            }
            WindowFocusDir::Down => {
                state.focus_composer();
            }
            WindowFocusDir::Toggle => match state.focus {
                Focus::Composer => state.focus_transcript(),
                Focus::Transcript => state.focus_composer(),
            },
        },
        VimEffect::Redraw => {}
    }
}

fn apply_scroll_delta(delta: ScrollDelta, state: &mut AppState) {
    let page = state.last_transcript_height.max(4) as usize;
    let half = (page / 2).max(2);
    let max_s = state.last_transcript_max_scroll;
    match delta {
        ScrollDelta::Up(n) => {
            state.scroll_from_bottom = state
                .scroll_from_bottom
                .saturating_add(n.min(u16::MAX as usize) as u16)
                .min(max_s);
        }
        ScrollDelta::Down(n) => {
            state.scroll_from_bottom = state
                .scroll_from_bottom
                .saturating_sub(n.min(u16::MAX as usize) as u16);
        }
        ScrollDelta::HalfPageUp(n) => {
            let step = (half * n).min(u16::MAX as usize) as u16;
            state.scroll_from_bottom = state.scroll_from_bottom.saturating_add(step).min(max_s);
        }
        ScrollDelta::HalfPageDown(n) => {
            let step = (half * n).min(u16::MAX as usize) as u16;
            state.scroll_from_bottom = state.scroll_from_bottom.saturating_sub(step);
        }
        ScrollDelta::PageUp(n) => {
            let step = (page * n).min(u16::MAX as usize) as u16;
            state.scroll_from_bottom = state.scroll_from_bottom.saturating_add(step).min(max_s);
        }
        ScrollDelta::PageDown(n) => {
            let step = (page * n).min(u16::MAX as usize) as u16;
            state.scroll_from_bottom = state.scroll_from_bottom.saturating_sub(step);
        }
        ScrollDelta::Top => {
            state.scroll_from_bottom = max_s;
        }
        ScrollDelta::Bottom => {
            state.scroll_from_bottom = 0;
        }
    }
}

fn handle_search_bar_key(key: KeyEvent, state: &mut AppState) {
    let Some(mut sbar) = state.search_bar.take() else {
        return;
    };
    match key.code {
        KeyCode::Esc => {}
        KeyCode::Backspace => {
            if sbar.query.is_empty() {
                return;
            }
            sbar.query.pop();
            state.search_bar = Some(sbar);
        }
        KeyCode::Enter => {
            let q = sbar.query.trim().to_string();
            if q.is_empty() {
                state.active_search = None;
                state.search_match_lines.clear();
            } else {
                state.active_search = Some(q);
                state.search_match_idx = if sbar.reverse {
                    state.search_match_lines.len().saturating_sub(1)
                } else {
                    0
                };
                scroll_to_current_match(state);
            }
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            sbar.query.push(c);
            state.search_bar = Some(sbar);
        }
        _ => {
            state.search_bar = Some(sbar);
        }
    }
}

fn jump_to_search_match(state: &mut AppState, reverse: bool, count: usize) {
    let len = state.search_match_lines.len();
    if len == 0 {
        if state.active_search.is_some() {
            state.status_hint = "无匹配项".into();
        }
        return;
    }
    let step = count % len;
    if reverse {
        state.search_match_idx = (state.search_match_idx + len - step) % len;
    } else {
        state.search_match_idx = (state.search_match_idx + step) % len;
    }
    scroll_to_current_match(state);
}

fn scroll_to_current_match(state: &mut AppState) {
    let Some(&line_y) = state.search_match_lines.get(state.search_match_idx) else {
        return;
    };
    let max_s = state.last_transcript_max_scroll as usize;
    let half = (state.last_transcript_height as usize) / 2;
    let target_top = line_y.saturating_sub(half).min(max_s);
    state.scroll_from_bottom = max_s.saturating_sub(target_top) as u16;
}

/// Message-level selection & Vim navigation while focused on the Transcript pane (aligned with `iamb`).
fn handle_transcript_key(key: KeyEvent, state: &mut AppState) {
    // Ctrl-based scroll & window-switch keys
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        state.transcript_pending = None;
        let count = state.transcript_count.max(1);
        state.transcript_count = 0;
        match key.code {
            KeyCode::Char('u') => apply_scroll_delta(ScrollDelta::HalfPageUp(count), state),
            KeyCode::Char('d') => apply_scroll_delta(ScrollDelta::HalfPageDown(count), state),
            KeyCode::Char('b') => apply_scroll_delta(ScrollDelta::PageUp(count), state),
            KeyCode::Char('f') => apply_scroll_delta(ScrollDelta::PageDown(count), state),
            KeyCode::Char('y') => apply_scroll_delta(ScrollDelta::Up(count), state),
            KeyCode::Char('e') => apply_scroll_delta(ScrollDelta::Down(count), state),
            KeyCode::Char('w') => state.transcript_pending = Some('w'),
            _ => {}
        }
        return;
    }

    if key.code == KeyCode::Esc {
        state.transcript_count = 0;
        state.transcript_pending = None;
        if let Some(ref active) = state.active_stream {
            active.cancel.notify_waiters();
            state.status_hint = "正在停止生成…".into();
        } else if state.active_search.is_some() {
            state.active_search = None;
            state.search_match_lines.clear();
        } else {
            state.focus_composer();
        }
        return;
    }

    // Handle pending multi-key sequences (`gg`, `za`/`zo`/`zc`, `<C-w>j/w/p`)
    if let Some(p) = state.transcript_pending.take() {
        state.transcript_count = 0;
        match (p, key.code) {
            ('g', KeyCode::Char('g')) => select_entry_first(state),
            ('z', KeyCode::Char('a')) => set_selected_reasoning(state, None),
            ('z', KeyCode::Char('o')) => set_selected_reasoning(state, Some(true)),
            ('z', KeyCode::Char('c')) => set_selected_reasoning(state, Some(false)),
            ('w', KeyCode::Char('j' | 'w' | 'p')) | ('w', KeyCode::Down) => {
                state.focus_composer();
            }
            _ => {}
        }
        return;
    }

    // Accumulate numeric count prefix (e.g. `3j`, `5k`)
    if let KeyCode::Char(d @ '0'..='9') = key.code {
        if d != '0' || state.transcript_count > 0 {
            let digit = (d as u8 - b'0') as usize;
            state.transcript_count = state
                .transcript_count
                .saturating_mul(10)
                .saturating_add(digit)
                .min(9999);
            return;
        }
    }

    let count = state.transcript_count.max(1);
    state.transcript_count = 0;

    match key.code {
        KeyCode::Char('j') | KeyCode::Down => select_entry_down(state, count),
        KeyCode::Char('k') | KeyCode::Up => select_entry_up(state, count),
        KeyCode::Char('h') | KeyCode::Left => {
            if !set_selected_reasoning_if_present(state, false) {
                apply_scroll_delta(ScrollDelta::Up(count), state);
            }
        }
        KeyCode::Char('l') | KeyCode::Right => {
            if !set_selected_reasoning_if_present(state, true) {
                apply_scroll_delta(ScrollDelta::Down(count), state);
            }
        }
        KeyCode::Home => select_entry_first(state),
        KeyCode::End | KeyCode::Char('G') => select_entry_last(state),
        KeyCode::Char('g') => state.transcript_pending = Some('g'),
        KeyCode::Char('z') => state.transcript_pending = Some('z'),
        KeyCode::Char('y') => yank_selected_entry(state),
        KeyCode::Char('r') => quote_selected_entry_to_composer(state),
        KeyCode::Char(':') => state.cmd_bar = Some(CommandBar::default()),
        KeyCode::Char('/') => {
            state.search_bar = Some(SearchBar {
                query: String::new(),
                reverse: false,
            });
        }
        KeyCode::Char('?') => {
            state.search_bar = Some(SearchBar {
                query: String::new(),
                reverse: true,
            });
        }
        KeyCode::Char('n') => jump_to_search_match(state, false, count),
        KeyCode::Char('N') => jump_to_search_match(state, true, count),
        // iamb signature ergonomics: pressing i/a/o/I/A in message list jumps straight into Composer Insert!
        KeyCode::Char('i' | 'a' | 'o' | 'I' | 'A') => {
            state.focus_composer();
            if state.composer.vim_enabled {
                let _ = state.composer.vim.handle_key(key);
            }
        }
        KeyCode::Enter => {
            state.focus_composer();
        }
        _ => {}
    }
}

fn select_entry_up(state: &mut AppState, count: usize) {
    if state.transcript.is_empty() {
        apply_scroll_delta(ScrollDelta::Up(count), state);
        return;
    }
    let last = state.transcript.len() - 1;
    let cur = state.selected_entry.unwrap_or(last).min(last);
    let next = cur.saturating_sub(count);
    state.selected_entry = Some(next);
    state.scroll_to_selected = true;
}

fn select_entry_down(state: &mut AppState, count: usize) {
    if state.transcript.is_empty() {
        apply_scroll_delta(ScrollDelta::Down(count), state);
        return;
    }
    let last = state.transcript.len() - 1;
    let cur = state.selected_entry.unwrap_or(last).min(last);
    if cur == last && state.scroll_from_bottom > 0 {
        // Already on the last message: allow scrolling down to read the bottom of a long message.
        apply_scroll_delta(ScrollDelta::Down(count), state);
        return;
    }
    let next = (cur + count).min(last);
    state.selected_entry = Some(next);
    state.scroll_to_selected = true;
}

fn select_entry_first(state: &mut AppState) {
    if !state.transcript.is_empty() {
        state.selected_entry = Some(0);
        state.scroll_to_selected = true;
    }
    apply_scroll_delta(ScrollDelta::Top, state);
}

fn select_entry_last(state: &mut AppState) {
    if !state.transcript.is_empty() {
        state.selected_entry = Some(state.transcript.len() - 1);
        state.scroll_to_selected = true;
    }
    apply_scroll_delta(ScrollDelta::Bottom, state);
}

/// Sets or toggles reasoning fold on the selected Assistant message (`None` = toggle).
/// Falls back to global `show_reasoning` if the selected entry has no reasoning.
fn set_selected_reasoning(state: &mut AppState, open: Option<bool>) {
    let global = state.show_reasoning;
    if let Some(idx) = state.selected_entry {
        if let Some(TranscriptEntry::Assistant {
            reasoning,
            reasoning_expanded,
            ..
        }) = state.transcript.get_mut(idx)
        {
            if !reasoning.is_empty() {
                let next = open.unwrap_or(!reasoning_expanded.unwrap_or(global));
                *reasoning_expanded = Some(next);
                state.status_hint = if next {
                    format!("第 {} 条思考过程: 展开", idx + 1)
                } else {
                    format!("第 {} 条思考过程: 折叠", idx + 1)
                };
                return;
            }
        }
    }
    state.show_reasoning = open.unwrap_or(!state.show_reasoning);
    state.status_hint = if state.show_reasoning {
        "思考过程: 展开".into()
    } else {
        "思考过程: 折叠".into()
    };
}

/// Only acts if the selected entry is an Assistant message with reasoning; returns true if handled.
fn set_selected_reasoning_if_present(state: &mut AppState, open: bool) -> bool {
    let Some(idx) = state.selected_entry else {
        return false;
    };
    let Some(TranscriptEntry::Assistant {
        reasoning,
        reasoning_expanded,
        ..
    }) = state.transcript.get_mut(idx)
    else {
        return false;
    };
    if reasoning.is_empty() {
        return false;
    }
    *reasoning_expanded = Some(open);
    state.status_hint = if open {
        format!("第 {} 条思考过程: 展开", idx + 1)
    } else {
        format!("第 {} 条思考过程: 折叠", idx + 1)
    };
    true
}

fn yank_selected_entry(state: &mut AppState) {
    let Some(idx) = state.selected_entry else {
        return;
    };
    let Some(entry) = state.transcript.get(idx) else {
        return;
    };
    let text = entry.copyable_text();
    if text.is_empty() {
        state.status_hint = "选中消息为空".into();
        return;
    }
    if copy_to_clipboard_osc52(&text).is_ok() {
        state.status_hint = format!("已复制第 {} 条消息 ({} 字)", idx + 1, text.chars().count());
    } else {
        state.status_hint = "复制失败".into();
    }
}

fn quote_selected_entry_to_composer(state: &mut AppState) {
    let Some(idx) = state.selected_entry else {
        return;
    };
    let Some(entry) = state.transcript.get(idx) else {
        return;
    };
    let quoted = entry.quote_for_composer();
    state.composer.set_text(quoted);
    state.focus_composer();
    if state.composer.vim_enabled {
        state.composer.vim.enter_insert();
    }
}

/// Copies `text` to the terminal clipboard via OSC 52 (works locally, in tmux, and over SSH).
fn copy_to_clipboard_osc52(text: &str) -> std::io::Result<()> {
    use base64::Engine;
    use std::io::Write;
    let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    let mut out = std::io::stdout();
    write!(out, "\x1b]52;c;{encoded}\x07")?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ResponseMeta;

    #[test]
    fn transcript_message_level_selection_and_actions() {
        let mut state = AppState::new("http://127.0.0.1:8080".into(), None, true);
        state.push_entry(TranscriptEntry::User {
            content: "hello".into(),
        });
        state.push_entry(TranscriptEntry::Assistant {
            content: "world".into(),
            reasoning: "thinking...".into(),
            reasoning_expanded: None,
            plan: None,
            meta: ResponseMeta::default(),
            status: MessageStatus::Done,
        });
        state.push_entry(TranscriptEntry::User {
            content: "second".into(),
        });

        state.focus_transcript();
        assert_eq!(state.focus, Focus::Transcript);
        assert_eq!(state.selected_entry, Some(2));

        // Up / k moves to message 1 (Assistant)
        handle_transcript_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &mut state);
        assert_eq!(state.selected_entry, Some(1));

        // Right / l expands reasoning on selected Assistant message only
        handle_transcript_key(
            KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
            &mut state,
        );
        if let TranscriptEntry::Assistant {
            reasoning_expanded, ..
        } = &state.transcript[1]
        {
            assert_eq!(*reasoning_expanded, Some(true));
        } else {
            panic!("expected assistant entry");
        }

        // Left / h collapses reasoning on selected Assistant message
        handle_transcript_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE), &mut state);
        if let TranscriptEntry::Assistant {
            reasoning_expanded, ..
        } = &state.transcript[1]
        {
            assert_eq!(*reasoning_expanded, Some(false));
        }

        // gg jumps to first message, G jumps to last
        handle_transcript_key(
            KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
            &mut state,
        );
        handle_transcript_key(
            KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
            &mut state,
        );
        assert_eq!(state.selected_entry, Some(0));

        handle_transcript_key(
            KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE),
            &mut state,
        );
        assert_eq!(state.selected_entry, Some(2));

        // r loads User message into composer and focuses Composer
        handle_transcript_key(
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
            &mut state,
        );
        assert_eq!(state.focus, Focus::Composer);
        assert_eq!(state.composer.display_text(), "second");
    }
}
