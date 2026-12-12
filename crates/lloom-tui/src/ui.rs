//! Fullscreen ratatui UI (no top header bar, iamb-style bottom Ex command bar, fzf-tab popup).

use crate::commands::{match_commands_with_indices, CommandMatch};
use crate::state::{AppState, Focus, MessageStatus, PickerModal, PromptWizard, TranscriptEntry};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub struct Palette {
    pub primary: Color,
    pub accent: Color,
    pub success: Color,
    pub warn: Color,
    pub error: Color,
    pub muted: Color,
    pub text: Color,
    pub border: Color,
}

pub fn palette() -> Palette {
    if std::env::var_os("NO_COLOR").is_some() {
        return Palette {
            primary: Color::Reset,
            accent: Color::Reset,
            success: Color::Reset,
            warn: Color::Reset,
            error: Color::Reset,
            muted: Color::DarkGray,
            text: Color::Reset,
            border: Color::DarkGray,
        };
    }
    Palette {
        primary: Color::Rgb(122, 162, 247),
        accent: Color::Rgb(125, 207, 255),
        success: Color::Rgb(158, 206, 106),
        warn: Color::Rgb(224, 175, 104),
        error: Color::Rgb(247, 118, 142),
        muted: Color::Rgb(120, 128, 156),
        text: Color::Rgb(220, 224, 240),
        border: Color::Rgb(59, 66, 97),
    }
}

pub fn render(frame: &mut Frame, state: &mut AppState) {
    let pal = palette();
    let area = frame.area();

    let composer_text = state.composer.display_text();
    let composer_lines = composer_text.split('\n').count().clamp(1, 6) as u16;
    let composer_height = composer_lines + 2;
    let status_height: u16 = 1;

    let (cmd_matches, cmd_selected, cmd_sigil) = if state.picker.is_some() || state.wizard.is_some()
    {
        (Vec::new(), 0, '/')
    } else if let Some(ref bar) = state.cmd_bar {
        if !bar.input.contains(' ') {
            (match_commands_with_indices(&bar.input), bar.selected, ':')
        } else {
            (Vec::new(), 0, ':')
        }
    } else if let Some(prefix) = state.composer.slash_prefix() {
        (match_commands_with_indices(prefix), state.slash_selected, '/')
    } else {
        (Vec::new(), 0, '/')
    };

    let popup_height: u16 = if cmd_matches.is_empty() {
        0
    } else {
        (cmd_matches.len().min(8) as u16) + 2
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(3),                  // Fullscreen transcript (no top header bar)
            Constraint::Length(popup_height),    // fzf-tab command popup
            Constraint::Length(composer_height), // Multi-line chat composer
            Constraint::Length(status_height),   // Bottom status / Ex command bar (:)
        ])
        .split(area);

    render_transcript(frame, chunks[0], state, &pal);
    if popup_height > 0 {
        render_command_popup(frame, chunks[1], &cmd_matches, cmd_selected, cmd_sigil, &pal);
    }
    render_composer(frame, chunks[2], state, &composer_text, &pal);
    render_footer(frame, chunks[3], state, &pal);

    if let Some(ref picker) = state.picker {
        render_picker_modal(frame, area, picker, &pal);
    } else if let Some(ref wizard) = state.wizard {
        render_wizard_modal(frame, area, wizard, &pal);
    }
}

fn render_transcript(frame: &mut Frame, area: Rect, state: &mut AppState, pal: &Palette) {
    let spin = SPINNER[(state.tick as usize) % SPINNER.len()];
    let mut lines: Vec<Line<'static>> = Vec::new();

    let mut entry_raw_ranges: Vec<(usize, usize)> = Vec::with_capacity(state.transcript.len());
    let selected_idx = if state.focus == Focus::Transcript && !state.transcript.is_empty() {
        let clamped = state
            .selected_entry
            .map(|i| i.min(state.transcript.len() - 1))
            .unwrap_or(state.transcript.len() - 1);
        state.selected_entry = Some(clamped);
        Some(clamped)
    } else {
        if state.transcript.is_empty() {
            state.selected_entry = None;
        }
        None
    };

    if state.transcript.is_empty() {
        let conn = if state.connected {
            Span::styled(
                format!("● connected ({} models)", state.model_count),
                Style::default().fg(pal.success),
            )
        } else {
            Span::styled("○ offline", Style::default().fg(pal.error))
        };
        lines.push(Line::default());
        lines.push(Line::from(vec![
            Span::styled(
                "  ◆ LLooM ",
                Style::default()
                    .fg(pal.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{}  ", state.server_url),
                Style::default().fg(pal.muted),
            ),
            conn,
        ]));
    } else {
        let no_color = std::env::var_os("NO_COLOR").is_some();
        for (idx, entry) in state.transcript.iter().enumerate() {
            let start = lines.len();
            format_entry_lines(entry, state.show_reasoning, spin, pal, &mut lines);
            let end = lines.len();
            entry_raw_ranges.push((start, end));

            if selected_idx == Some(idx) {
                let sel_bg = if no_color {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default().bg(Color::Rgb(36, 40, 59))
                };
                for line in &mut lines[start..end] {
                    if line.spans.is_empty() {
                        continue;
                    }
                    line.spans.insert(
                        0,
                        Span::styled(
                            "▎",
                            Style::default()
                                .fg(pal.accent)
                                .add_modifier(Modifier::BOLD),
                        ),
                    );
                    line.style = line.style.patch(sel_bg);
                }
            }
        }
    }

    let search_needle = state
        .search_bar
        .as_ref()
        .map(|s| s.query.as_str())
        .filter(|q| !q.is_empty())
        .or(state.active_search.as_deref())
        .map(str::to_ascii_lowercase);

    let viewport_w = area.width.max(1);
    let mut total_visual_lines: usize = 0;
    let mut raw_to_visual_start: Vec<usize> = Vec::with_capacity(lines.len() + 1);
    let mut match_lines: Vec<usize> = Vec::new();
    for line in &mut lines {
        raw_to_visual_start.push(total_visual_lines);
        if let Some(ref needle) = search_needle {
            let plain: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            if plain.to_ascii_lowercase().contains(needle) {
                match_lines.push(total_visual_lines);
                highlight_search_in_line(line, needle, pal);
            }
        }
        total_visual_lines += exact_wrapped_line_count(line, viewport_w);
    }
    raw_to_visual_start.push(total_visual_lines);

    state.entry_line_ranges = entry_raw_ranges
        .into_iter()
        .map(|(s, e)| {
            // Skip the leading blank spacer line when computing the entry's visible top.
            let content_s = if s + 1 < e && lines[s].spans.is_empty() {
                s + 1
            } else {
                s
            };
            (raw_to_visual_start[content_s], raw_to_visual_start[e])
        })
        .collect();

    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    // Use ratatui's own exact line_count so max_scroll can never underestimate wrapped height.
    let exact_total = paragraph.line_count(viewport_w);
    let viewport_h = area.height.max(1) as usize;
    let max_scroll = exact_total.saturating_sub(viewport_h);
    state.last_transcript_height = area.height.max(1);
    state.last_transcript_max_scroll = max_scroll.min(u16::MAX as usize) as u16;
    state.scroll_from_bottom = state.scroll_from_bottom.min(state.last_transcript_max_scroll);
    state.search_match_lines = match_lines;

    if state.scroll_to_selected {
        state.scroll_to_selected = false;
        if let Some(idx) = selected_idx {
            if let Some(&(entry_top, entry_bottom)) = state.entry_line_ranges.get(idx) {
                let cur_top = max_scroll.saturating_sub(state.scroll_from_bottom as usize);
                let cur_bottom = cur_top + viewport_h;
                let entry_h = entry_bottom.saturating_sub(entry_top);
                let new_top = if entry_h >= viewport_h || entry_top < cur_top {
                    entry_top.min(max_scroll)
                } else if entry_bottom > cur_bottom {
                    entry_bottom.saturating_sub(viewport_h).min(max_scroll)
                } else {
                    cur_top
                };
                state.scroll_from_bottom = max_scroll.saturating_sub(new_top) as u16;
            }
        }
    }

    let scroll_y = max_scroll.saturating_sub(state.scroll_from_bottom as usize) as u16;
    frame.render_widget(paragraph.scroll((scroll_y, 0)), area);
}

/// Exact visual line count for a single `Line` under `Paragraph::wrap(Wrap { trim: false })`.
fn exact_wrapped_line_count(line: &Line<'static>, width: u16) -> usize {
    let w: usize = line.spans.iter().map(|s| s.content.width()).sum();
    let has_tab = line.spans.iter().any(|s| s.content.contains('\t'));
    if !has_tab && w <= width as usize {
        return 1;
    }
    Paragraph::new(line.clone())
        .wrap(Wrap { trim: false })
        .line_count(width)
        .max(1)
}

fn highlight_search_in_line(line: &mut Line<'static>, needle_lower: &str, pal: &Palette) {
    if needle_lower.is_empty() {
        return;
    }
    let hl_style = Style::default()
        .fg(Color::Black)
        .bg(pal.warn)
        .add_modifier(Modifier::BOLD);
    let mut new_spans: Vec<Span<'static>> = Vec::with_capacity(line.spans.len());
    for span in std::mem::take(&mut line.spans) {
        let text = span.content.into_owned();
        let lower = text.to_ascii_lowercase();
        if !lower.contains(needle_lower) {
            new_spans.push(Span::styled(text, span.style));
            continue;
        }
        // Only split ASCII-safe byte indices when lower length matches original length.
        if lower.len() != text.len() {
            new_spans.push(Span::styled(text, hl_style));
            continue;
        }
        let mut cursor = 0usize;
        while let Some(rel) = lower[cursor..].find(needle_lower) {
            let start = cursor + rel;
            let end = start + needle_lower.len();
            if start > cursor {
                new_spans.push(Span::styled(text[cursor..start].to_string(), span.style));
            }
            new_spans.push(Span::styled(text[start..end].to_string(), hl_style));
            cursor = end;
        }
        if cursor < text.len() {
            new_spans.push(Span::styled(text[cursor..].to_string(), span.style));
        }
    }
    line.spans = new_spans;
}

fn format_entry_lines(
    entry: &TranscriptEntry,
    show_reasoning: bool,
    spin: &str,
    pal: &Palette,
    lines: &mut Vec<Line<'static>>,
) {
    match entry {
        TranscriptEntry::User { content } => {
            lines.push(Line::default());
            for (idx, raw) in content.lines().enumerate() {
                let prefix = if idx == 0 { "❯ " } else { "  " };
                lines.push(Line::from(vec![
                    Span::styled(
                        prefix.to_string(),
                        Style::default()
                            .fg(pal.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        raw.to_string(),
                        Style::default()
                            .fg(pal.text)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]));
            }
        }
        TranscriptEntry::Assistant {
            content,
            reasoning,
            reasoning_expanded,
            plan,
            meta,
            status,
        } => {
            let reasoning_open = reasoning_expanded.unwrap_or(show_reasoning);
            lines.push(Line::default());
            if let Some(plan) = plan {
                if !plan.sub_tasks.is_empty() {
                    lines.push(Line::from(Span::styled(
                        format!("  ┌─ 编排计划 ({} tasks)", plan.sub_tasks.len()),
                        Style::default().fg(pal.primary),
                    )));
                    for t in &plan.sub_tasks {
                        let (icon, color) = match t.status.as_str() {
                            "done" => ("✓", pal.success),
                            "running" => (spin, pal.warn),
                            "error" => ("✗", pal.error),
                            _ => ("○", pal.muted),
                        };
                        let dur = t
                            .duration
                            .map(|d| format!(" · {d:.1}s"))
                            .unwrap_or_default();
                        let err = t
                            .error
                            .as_deref()
                            .map(|e| format!(" [{e}]"))
                            .unwrap_or_default();
                        lines.push(Line::from(vec![
                            Span::styled("  │ ", Style::default().fg(pal.border)),
                            Span::styled(format!("{icon} "), Style::default().fg(color)),
                            Span::styled(
                                format!("#{} {} ", t.id, t.description),
                                Style::default().fg(pal.text),
                            ),
                            Span::styled(
                                format!("[{}{dur}]{err}", t.model),
                                Style::default().fg(pal.muted),
                            ),
                        ]));
                    }
                    lines.push(Line::from(Span::styled(
                        "  └──────────────────────────",
                        Style::default().fg(pal.border),
                    )));
                }
            }

            if !reasoning.is_empty() {
                if reasoning_open {
                    lines.push(Line::from(Span::styled(
                        "  ▾ 思考过程（Ctrl+O 折叠）",
                        Style::default().fg(pal.muted),
                    )));
                    for r in reasoning.lines() {
                        lines.push(Line::from(Span::styled(
                            format!("    │ {r}"),
                            Style::default()
                                .fg(pal.muted)
                                .add_modifier(Modifier::ITALIC),
                        )));
                    }
                } else {
                    lines.push(Line::from(Span::styled(
                        format!(
                            "  ▸ 思考过程（{} 字 · Ctrl+O 展开）",
                            reasoning.chars().count()
                        ),
                        Style::default().fg(pal.muted),
                    )));
                }
            }

            if content.is_empty() && *status == MessageStatus::Streaming {
                lines.push(Line::from(Span::styled(
                    format!("  {spin} 正在路由并生成回答…（Esc 停止）"),
                    Style::default().fg(pal.warn),
                )));
            } else {
                render_markdown_lines(content, lines, pal);
            }

            let mut badges: Vec<String> = Vec::new();
            if !meta.model.is_empty() {
                badges.push(meta.model.clone());
            }
            if meta.input_tokens > 0 || meta.output_tokens > 0 {
                badges.push(format!("{}→{} tok", meta.input_tokens, meta.output_tokens));
            }
            if meta.cost > 0.0 {
                badges.push(format!("${:.4}", meta.cost));
            }
            if meta.duration > 0.0 {
                badges.push(format!("{:.1}s", meta.duration));
            }
            if meta.cache_hit {
                if let Some(sim) = meta.cache_sim {
                    badges.push(format!("semantic-cache {sim:.2}"));
                } else {
                    badges.push("cache".into());
                }
            }
            match status {
                MessageStatus::Streaming if !content.is_empty() => {
                    lines.push(Line::from(Span::styled(
                        format!("  {spin} streaming… (Esc 停止)"),
                        Style::default().fg(pal.warn),
                    )));
                }
                MessageStatus::Interrupted => {
                    lines.push(Line::from(Span::styled(
                        "  [stopped] 已停止生成（部分内容已保存）",
                        Style::default().fg(pal.warn),
                    )));
                }
                MessageStatus::Error => {
                    lines.push(Line::from(Span::styled(
                        "  ✗ 生成失败",
                        Style::default().fg(pal.error),
                    )));
                }
                MessageStatus::Done if !badges.is_empty() => {
                    lines.push(Line::from(Span::styled(
                        format!("  [{}]", badges.join(" · ")),
                        Style::default().fg(pal.muted),
                    )));
                }
                _ => {}
            }
        }
        TranscriptEntry::System {
            title,
            lines: body,
            is_error,
        } => {
            lines.push(Line::default());
            let color = if *is_error { pal.error } else { pal.primary };
            lines.push(Line::from(vec![
                Span::styled("  ┃ ", Style::default().fg(color)),
                Span::styled(
                    title.clone(),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
            ]));
            for l in body {
                lines.push(Line::from(vec![
                    Span::styled("  ┃ ", Style::default().fg(color)),
                    Span::styled(
                        l.clone(),
                        Style::default().fg(if *is_error { pal.error } else { pal.text }),
                    ),
                ]));
            }
        }
    }
}

fn render_markdown_lines(content: &str, out: &mut Vec<Line<'static>>, pal: &Palette) {
    let mut code_hl: Option<crate::highlight::CodeHighlighter> = None;
    for raw in content.lines() {
        let trimmed = raw.trim_start();
        if let Some(lang) = trimmed.strip_prefix("```") {
            if code_hl.is_some() {
                code_hl = None;
            } else {
                code_hl = Some(crate::highlight::CodeHighlighter::new(lang));
            }
            out.push(Line::default());
            continue;
        }
        if let Some(hl) = code_hl.as_mut() {
            out.push(hl.highlight_line(raw));
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("### ") {
            out.push(Line::from(Span::styled(
                format!("  {heading}"),
                Style::default()
                    .fg(pal.primary)
                    .add_modifier(Modifier::BOLD),
            )));
            continue;
        }
        if let Some(heading) = trimmed
            .strip_prefix("## ")
            .or_else(|| trimmed.strip_prefix("# "))
        {
            out.push(Line::from(Span::styled(
                format!("  {heading}"),
                Style::default()
                    .fg(pal.accent)
                    .add_modifier(Modifier::BOLD),
            )));
            continue;
        }
        if let Some(quote) = trimmed.strip_prefix("> ") {
            out.push(Line::from(vec![
                Span::styled("  ▎ ", Style::default().fg(pal.muted)),
                Span::styled(
                    quote.to_string(),
                    Style::default()
                        .fg(pal.muted)
                        .add_modifier(Modifier::ITALIC),
                ),
            ]));
            continue;
        }
        let mut spans = vec![Span::raw("  ".to_string())];
        spans.extend(parse_inline_spans(raw, pal));
        out.push(Line::from(spans));
    }
}

fn parse_inline_spans(line: &str, pal: &Palette) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut rest = line;
    while !rest.is_empty() {
        let next_code = rest.find('`');
        let next_bold = rest.find("**");
        match (next_code, next_bold) {
            (Some(ci), None) => {
                if ci > 0 {
                    spans.push(Span::styled(
                        rest[..ci].to_string(),
                        Style::default().fg(pal.text),
                    ));
                }
                let after = &rest[ci + 1..];
                if let Some(end) = after.find('`') {
                    spans.push(Span::styled(
                        after[..end].to_string(),
                        Style::default().fg(pal.warn),
                    ));
                    rest = &after[end + 1..];
                } else {
                    spans.push(Span::styled(
                        rest[ci..].to_string(),
                        Style::default().fg(pal.text),
                    ));
                    break;
                }
            }
            (Some(ci), Some(bi)) if ci < bi => {
                if ci > 0 {
                    spans.push(Span::styled(
                        rest[..ci].to_string(),
                        Style::default().fg(pal.text),
                    ));
                }
                let after = &rest[ci + 1..];
                if let Some(end) = after.find('`') {
                    spans.push(Span::styled(
                        after[..end].to_string(),
                        Style::default().fg(pal.warn),
                    ));
                    rest = &after[end + 1..];
                } else {
                    spans.push(Span::styled(
                        rest[ci..].to_string(),
                        Style::default().fg(pal.text),
                    ));
                    break;
                }
            }
            (_, Some(bi)) => {
                if bi > 0 {
                    spans.push(Span::styled(
                        rest[..bi].to_string(),
                        Style::default().fg(pal.text),
                    ));
                }
                let after = &rest[bi + 2..];
                if let Some(end) = after.find("**") {
                    spans.push(Span::styled(
                        after[..end].to_string(),
                        Style::default()
                            .fg(pal.text)
                            .add_modifier(Modifier::BOLD),
                    ));
                    rest = &after[end + 2..];
                } else {
                    spans.push(Span::styled(
                        rest[bi..].to_string(),
                        Style::default().fg(pal.text),
                    ));
                    break;
                }
            }
            (None, None) => {
                spans.push(Span::styled(
                    rest.to_string(),
                    Style::default().fg(pal.text),
                ));
                break;
            }
        }
    }
    spans
}

fn render_command_popup(
    frame: &mut Frame,
    area: Rect,
    matches: &[CommandMatch],
    selected: usize,
    sigil: char,
    pal: &Palette,
) {
    let max_rows = area.height.saturating_sub(2) as usize;
    if max_rows == 0 {
        return;
    }
    let visible_count = matches.len().min(max_rows);
    let sel = selected.min(matches.len().saturating_sub(1));
    let start = if sel >= visible_count {
        sel + 1 - visible_count
    } else {
        0
    };
    let rows: Vec<Line<'static>> = matches[start..start + visible_count]
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let cmd = m.spec;
            let is_sel = start + i == sel;
            let prefix = if is_sel { "▸ " } else { "  " };
            let name_style = if is_sel {
                Style::default()
                    .fg(pal.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(pal.primary)
            };
            let match_style = Style::default()
                .fg(pal.warn)
                .add_modifier(Modifier::BOLD);
            let desc_style = if is_sel {
                Style::default().fg(pal.text)
            } else {
                Style::default().fg(pal.muted)
            };
            let bare_name = cmd.name.trim_start_matches('/');
            let mut spans = vec![
                Span::styled(prefix.to_string(), name_style),
                Span::styled(sigil.to_string(), name_style),
            ];
            for (ci, ch) in bare_name.chars().enumerate() {
                let st = if m.name_indices.binary_search(&(ci as u32)).is_ok() {
                    match_style
                } else {
                    name_style
                };
                spans.push(Span::styled(ch.to_string(), st));
            }
            let pad = 11usize.saturating_sub(bare_name.chars().count());
            spans.push(Span::raw(" ".repeat(pad.max(1))));
            spans.push(Span::styled(cmd.description.to_string(), desc_style));
            Line::from(spans)
        })
        .collect();
    let block = Block::default()
        .title(format!(
            " {sigil} {}/{} (Tab/S-Tab 切换 · Space 补全 · Enter 执行) ",
            matches.len(),
            crate::commands::SLASH_COMMANDS.len()
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(pal.primary));
    frame.render_widget(Paragraph::new(rows).block(block), area);
}

fn render_composer(
    frame: &mut Frame,
    area: Rect,
    state: &mut AppState,
    composer_text: &str,
    pal: &Palette,
) {
    let is_vim_normal = state.composer.vim_enabled && state.composer.vim.is_normal_mode();
    let border_color = if state.is_streaming() {
        pal.warn
    } else if state.cmd_bar.is_some()
        || state.search_bar.is_some()
        || state.focus == Focus::Transcript
    {
        pal.border
    } else if is_vim_normal {
        pal.primary
    } else if state.composer.slash_prefix().is_some() {
        pal.accent
    } else {
        pal.border
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let placeholder = if state.is_streaming() {
        "生成中… 按 Esc 停止"
    } else if state.composer.vim_enabled {
        "Ask anything…"
    } else {
        "Ask anything, or type / for commands…"
    };

    let display_lines: Vec<Line<'static>> = if composer_text.is_empty() {
        vec![Line::from(vec![
            Span::styled(
                "❯ ",
                Style::default()
                    .fg(pal.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(placeholder, Style::default().fg(pal.muted)),
        ])]
    } else {
        composer_text
            .split('\n')
            .enumerate()
            .map(|(idx, l)| {
                let prefix = if idx == 0 { "❯ " } else { "  " };
                Line::from(vec![
                    Span::styled(
                        prefix.to_string(),
                        Style::default()
                            .fg(pal.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(l.to_string(), Style::default().fg(pal.text)),
                ])
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(display_lines), inner);

    if state.picker.is_none()
        && state.wizard.is_none()
        && state.cmd_bar.is_none()
        && state.search_bar.is_none()
        && state.focus == Focus::Composer
        && inner.width > 2
        && inner.height > 0
    {
        let (row, col_display_w) = if state.composer.vim_enabled {
            let (r, c_chars) = state.composer.vim.cursor_row_col();
            let line_str = composer_text.split('\n').nth(r).unwrap_or("");
            let prefix_w: usize = line_str
                .chars()
                .take(c_chars)
                .map(|ch| unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0))
                .sum();
            (r as u16, prefix_w as u16)
        } else {
            let before = &state.composer.text[..state.composer.cursor];
            let r = before.matches('\n').count() as u16;
            let last_line = before.rsplit('\n').next().unwrap_or("");
            (r, last_line.width() as u16)
        };
        let col = 2 + col_display_w;
        let cx = inner.x + col.min(inner.width.saturating_sub(1));
        let cy = inner.y + row.min(inner.height.saturating_sub(1));
        frame.set_cursor_position((cx, cy));
    }
}

fn render_footer(frame: &mut Frame, area: Rect, state: &AppState, pal: &Palette) {
    if let Some(ref bar) = state.cmd_bar {
        let line = Line::from(vec![
            Span::styled(
                ":",
                Style::default()
                    .fg(pal.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(bar.input.clone(), Style::default().fg(pal.text)),
        ]);
        frame.render_widget(Paragraph::new(line), area);
        let cx = area.x + 1 + bar.input.width() as u16;
        if cx < area.x + area.width {
            frame.set_cursor_position((cx, area.y));
        }
        return;
    }
    if let Some(ref sbar) = state.search_bar {
        let sigil = if sbar.reverse { "?" } else { "/" };
        let line = Line::from(vec![
            Span::styled(
                sigil,
                Style::default()
                    .fg(pal.warn)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(sbar.query.clone(), Style::default().fg(pal.text)),
        ]);
        frame.render_widget(Paragraph::new(line), area);
        let cx = area.x + 1 + sbar.query.width() as u16;
        if cx < area.x + area.width {
            frame.set_cursor_position((cx, area.y));
        }
        return;
    }

    let mut spans: Vec<Span<'static>> = Vec::new();
    if state.composer.vim_enabled {
        let (label, mode_color) = if state.focus == Focus::Transcript {
            let mut tag = if let Some(idx) = state.selected_entry {
                format!("NORMAL · MSG {}/{}", idx + 1, state.transcript.len())
            } else {
                "NORMAL · TRANSCRIPT".to_string()
            };
            if state.transcript_count > 0 {
                tag.push_str(&format!(" {}", state.transcript_count));
            }
            if let Some(p) = state.transcript_pending {
                tag.push(' ');
                tag.push(p);
            }
            (tag, pal.accent)
        } else {
            let badge = state.composer.vim.mode_badge();
            let color = if badge.contains("INSERT") {
                pal.success
            } else if badge.contains("VISUAL") {
                pal.warn
            } else {
                pal.primary
            };
            (badge, color)
        };
        spans.push(Span::styled(
            format!(" [{label}]"),
            Style::default()
                .fg(mode_color)
                .add_modifier(Modifier::BOLD),
        ));
    } else if state.focus == Focus::Transcript {
        let tag = if let Some(idx) = state.selected_entry {
            format!(" [MSG {}/{}]", idx + 1, state.transcript.len())
        } else {
            " [TRANSCRIPT]".to_string()
        };
        spans.push(Span::styled(
            tag,
            Style::default()
                .fg(pal.accent)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(ref q) = state.active_search {
        let total = state.search_match_lines.len();
        let cur = if total > 0 {
            (state.search_match_idx % total) + 1
        } else {
            0
        };
        spans.push(Span::styled(
            format!(" [/{q} {cur}/{total}]"),
            Style::default().fg(pal.warn),
        ));
    }
    if !state.connected {
        spans.push(Span::styled(
            format!(" ○ offline ({}) ", state.server_url),
            Style::default().fg(pal.error),
        ));
    } else {
        let model_label = match &state.pinned_model {
            Some(m) => format!(" ★ {m}"),
            None => format!(" ● auto ({})", state.model_count),
        };
        spans.push(Span::styled(
            model_label,
            Style::default().fg(if state.pinned_model.is_some() {
                pal.warn
            } else {
                pal.muted
            }),
        ));
        if let Some(ref cid) = state.conversation_id {
            spans.push(Span::styled(
                format!(" · #{}", &cid[..cid.len().min(8)]),
                Style::default().fg(pal.muted),
            ));
        }
        if state.scroll_from_bottom > 0 {
            spans.push(Span::styled(
                format!(" · ↑{}", state.scroll_from_bottom),
                Style::default().fg(pal.accent),
            ));
        }
        if !state.status_hint.is_empty() {
            spans.push(Span::styled(
                format!(" · {}", state.status_hint),
                Style::default().fg(pal.accent),
            ));
        } else if state.is_streaming() {
            spans.push(Span::styled(
                " · Esc 停止生成 · Ctrl+O 思考链",
                Style::default().fg(pal.warn),
            ));
        } else if !state.composer.vim_enabled {
            spans.push(Span::styled(
                " · / 指令 · Shift+Enter 换行 · Ctrl+C 退出",
                Style::default().fg(pal.muted),
            ));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_picker_modal(frame: &mut Frame, area: Rect, picker: &PickerModal, pal: &Palette) {
    let popup = centered_rect(72, 62, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(format!(" {} ", picker.title))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(pal.primary));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .split(inner);

    let filter_line = Line::from(vec![
        Span::styled("Filter: ", Style::default().fg(pal.accent)),
        Span::styled(
            if picker.filter.is_empty() {
                "输入关键词过滤…".to_string()
            } else {
                picker.filter.clone()
            },
            Style::default().fg(if picker.filter.is_empty() {
                pal.muted
            } else {
                pal.text
            }),
        ),
    ]);
    frame.render_widget(Paragraph::new(filter_line), chunks[0]);
    frame.render_widget(
        Paragraph::new("─".repeat(chunks[1].width as usize))
            .style(Style::default().fg(pal.border)),
        chunks[1],
    );

    let filtered = picker.filtered();
    let max_rows = chunks[2].height as usize;
    let sel = picker.selected.min(filtered.len().saturating_sub(1));
    let start = if sel >= max_rows && max_rows > 0 {
        sel + 1 - max_rows
    } else {
        0
    };
    let rows: Vec<Line<'static>> = if filtered.is_empty() {
        vec![Line::from(Span::styled(
            "  无匹配项",
            Style::default().fg(pal.muted),
        ))]
    } else {
        filtered
            .iter()
            .skip(start)
            .take(max_rows.max(1))
            .enumerate()
            .map(|(i, (_, opt))| {
                let active = start + i == sel;
                let prefix = if active { "▸ " } else { "  " };
                let label_style = if active {
                    Style::default()
                        .fg(pal.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(pal.text)
                };
                let mut spans = vec![
                    Span::styled(prefix.to_string(), label_style),
                    Span::styled(opt.label.clone(), label_style),
                ];
                if !opt.badge.is_empty() {
                    spans.push(Span::styled(
                        format!(" [{}]", opt.badge),
                        Style::default().fg(pal.success),
                    ));
                }
                if !opt.detail.is_empty() {
                    spans.push(Span::styled(
                        format!("  {}", opt.detail),
                        Style::default().fg(pal.muted),
                    ));
                }
                Line::from(spans)
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(rows), chunks[2]);
    frame.render_widget(
        Paragraph::new(picker.hint.clone()).style(Style::default().fg(pal.muted)),
        chunks[3],
    );
}

fn render_wizard_modal(frame: &mut Frame, area: Rect, wizard: &PromptWizard, pal: &Palette) {
    let popup = centered_rect(70, 30, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(format!(
            " {} ({}/{}) ",
            wizard.title,
            wizard.step_idx + 1,
            wizard.steps.len()
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(pal.primary));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let Some(step) = wizard.current_step() else {
        return;
    };
    let req_tag = if step.required { " (必填)" } else { " (可选)" };
    let lines = vec![
        Line::from(Span::styled(
            format!("{}{req_tag}", step.prompt),
            Style::default().fg(pal.text).add_modifier(Modifier::BOLD),
        )),
        Line::default(),
        Line::from(vec![
            Span::styled("❯ ", Style::default().fg(pal.accent)),
            Span::styled(wizard.input.clone(), Style::default().fg(pal.text)),
        ]),
        Line::default(),
        Line::from(Span::styled(
            "Enter 下一步/提交 · Esc 取消",
            Style::default().fg(pal.muted),
        )),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    let cx = inner.x + 2 + wizard.input.width() as u16;
    let cy = inner.y + 2;
    if cx < inner.x + inner.width && cy < inner.y + inner.height {
        frame.set_cursor_position((cx, cy));
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ResponseMeta;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn transcript_shows_bottom_of_long_wrapped_response_without_truncation() {
        let mut state = AppState::new("http://127.0.0.1:7861".into(), None, true);
        let mut body = String::new();
        for i in 1..=10 {
            body.push_str(&format!(
                "{i}. 这是一段非常长的中英文混合说明文字用于验证 WordWrapper 换行后不会少算行数 RefCell Mutex Arc::clone(&mutex) borrow_mut()\n\n"
            ));
        }
        body.push_str("```rust\nfn main() {\n    println!(\"END_MARKER_VISIBLE\");\n}\n```");
        state.push_entry(TranscriptEntry::Assistant {
            content: body,
            reasoning: String::new(),
            reasoning_expanded: None,
            plan: None,
            meta: ResponseMeta {
                model: "qwen-local-7b".into(),
                output_tokens: 123,
                duration: 1.5,
                ..Default::default()
            },
            status: MessageStatus::Done,
        });

        let backend = TestBackend::new(60, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &mut state)).unwrap();

        let buf = terminal.backend().buffer();
        let rendered: String = (0..20)
            .map(|y| {
                (0..60)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("END_MARKER_VISIBLE"),
            "bottom code line should be visible at scroll_from_bottom=0:\n{rendered}"
        );
        assert!(
            rendered.contains("qwen-local-7b"),
            "bottom meta badge should be visible at scroll_from_bottom=0:\n{rendered}"
        );
        assert!(state.last_transcript_max_scroll > 0);
    }
}
