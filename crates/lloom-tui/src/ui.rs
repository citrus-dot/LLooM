//! Codex / Antigravity style inline ratatui rendering (no fullscreen, no top header bar).

use crate::commands::{match_commands_with_indices, CommandMatch};
use crate::state::{AppState, MessageStatus, PickerModal, PromptWizard, TranscriptEntry};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};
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

/// One-time startup banner printed into native terminal scrollback.
pub fn welcome_lines(state: &AppState) -> Vec<Line<'static>> {
    let pal = palette();
    let conn = if state.connected {
        Span::styled(
            format!("● connected ({} models)", state.model_count),
            Style::default().fg(pal.success),
        )
    } else {
        Span::styled("○ offline", Style::default().fg(pal.error))
    };
    vec![Line::from(vec![
        Span::styled(
            "◆ LLooM ",
            Style::default()
                .fg(pal.primary)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{}  ", state.server_url),
            Style::default().fg(pal.muted),
        ),
        conn,
    ])]
}

/// Format a completed `TranscriptEntry` into styled lines for native scrollback (`insert_before`).
pub fn format_entry_lines(
    entry: &TranscriptEntry,
    show_reasoning: bool,
    tick: u64,
) -> Vec<Line<'static>> {
    let pal = palette();
    let spin = SPINNER[(tick as usize) % SPINNER.len()];
    let mut lines: Vec<Line<'static>> = Vec::new();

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
            plan,
            meta,
            status,
        } => {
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
                if show_reasoning {
                    lines.push(Line::from(Span::styled(
                        "  ▾ 思考过程",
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
                            "  ▸ 思考过程（{} 字 · Ctrl+O 切换默认展开）",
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
                render_markdown_lines(content, &mut lines, &pal);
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
                MessageStatus::Streaming => {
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
                MessageStatus::Done => {}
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
    lines
}

/// Render only the compact inline bottom viewport (no fullscreen, no top bar).
pub fn render(frame: &mut Frame, state: &mut AppState) {
    let pal = palette();
    let area = frame.area();

    // If a picker or wizard is open, render it directly inside the inline viewport.
    if let Some(ref picker) = state.picker {
        render_picker_inline(frame, area, picker, &pal);
        return;
    }
    if let Some(ref wizard) = state.wizard {
        render_wizard_inline(frame, area, wizard, &pal);
        return;
    }

    let composer_text = state.composer.display_text();
    let composer_lines = composer_text.split('\n').count().clamp(1, 5) as u16;
    let composer_height = composer_lines + 2; // top + bottom border
    let status_height: u16 = 1;
    let available_above = area.height.saturating_sub(composer_height + status_height);

    // Command completion popup: triggered by bottom `:` bar in Vim mode, or `/` in standard mode.
    let (cmd_matches, cmd_selected, cmd_sigil) = if let Some(ref bar) = state.cmd_bar {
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

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(available_above), // Dynamic area: command popup OR live stream line
            Constraint::Length(composer_height), // Composer input
            Constraint::Length(status_height),   // Bottom status / Ex command bar (:)
        ])
        .split(area);

    if available_above > 0 {
        if !cmd_matches.is_empty() {
            render_command_popup(frame, chunks[0], &cmd_matches, cmd_selected, cmd_sigil, &pal);
        } else if state.is_streaming() {
            render_live_line(frame, chunks[0], state, &pal);
        }
    }

    render_composer(frame, chunks[1], state, &composer_text, &pal);
    render_footer(frame, chunks[2], state, &pal);
}

fn render_live_line(frame: &mut Frame, area: Rect, state: &AppState, pal: &Palette) {
    let spin = SPINNER[(state.tick as usize) % SPINNER.len()];
    let partial = state
        .active_stream
        .as_ref()
        .map(|a| a.partial_line.as_str())
        .unwrap_or("");
    let line = if partial.is_empty() {
        Line::from(Span::styled(
            format!("  {spin} 正在生成… (Esc 停止)"),
            Style::default().fg(pal.warn),
        ))
    } else {
        Line::from(vec![
            Span::styled(format!("  {spin} "), Style::default().fg(pal.warn)),
            Span::styled(partial.to_string(), Style::default().fg(pal.text)),
        ])
    };
    let row_area = Rect {
        x: area.x,
        y: area.y + area.height.saturating_sub(1),
        width: area.width,
        height: 1,
    };
    frame.render_widget(Paragraph::new(line), row_area);
}

/// Format a single streaming Markdown line into a styled `Line` while updating `code_hl`.
/// Code blocks render as borderless `syntect`-highlighted code.
pub fn format_markdown_line(
    raw: &str,
    code_hl: &mut Option<crate::highlight::CodeHighlighter>,
) -> Option<Line<'static>> {
    let pal = palette();
    let trimmed = raw.trim_start();
    if let Some(lang) = trimmed.strip_prefix("```") {
        if code_hl.is_some() {
            *code_hl = None;
            return Some(Line::default());
        } else {
            *code_hl = Some(crate::highlight::CodeHighlighter::new(lang));
            return Some(Line::default());
        }
    }
    if let Some(hl) = code_hl.as_mut() {
        return Some(hl.highlight_line(raw));
    }
    if let Some(heading) = trimmed.strip_prefix("### ") {
        return Some(Line::from(Span::styled(
            format!("  {heading}"),
            Style::default()
                .fg(pal.primary)
                .add_modifier(Modifier::BOLD),
        )));
    }
    if let Some(heading) = trimmed
        .strip_prefix("## ")
        .or_else(|| trimmed.strip_prefix("# "))
    {
        return Some(Line::from(Span::styled(
            format!("  {heading}"),
            Style::default()
                .fg(pal.accent)
                .add_modifier(Modifier::BOLD),
        )));
    }
    if let Some(quote) = trimmed.strip_prefix("> ") {
        return Some(Line::from(vec![
            Span::styled("  ▎ ", Style::default().fg(pal.muted)),
            Span::styled(
                quote.to_string(),
                Style::default()
                    .fg(pal.muted)
                    .add_modifier(Modifier::ITALIC),
            ),
        ]));
    }
    let mut spans = vec![Span::raw("  ".to_string())];
    spans.extend(parse_inline_spans(raw, &pal));
    Some(Line::from(spans))
}

/// Format the compact footer badge line emitted when a streamed assistant turn finishes.
pub fn format_assistant_footer(
    reasoning: &str,
    meta: &crate::state::ResponseMeta,
    status: &MessageStatus,
    show_reasoning: bool,
) -> Vec<Line<'static>> {
    let pal = palette();
    let mut lines = Vec::new();
    if !reasoning.is_empty() {
        if show_reasoning {
            lines.push(Line::from(Span::styled(
                "  ▾ 思考过程",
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
                    "  ▸ 思考过程（{} 字 · Ctrl+O 切换默认展开）",
                    reasoning.chars().count()
                ),
                Style::default().fg(pal.muted),
            )));
        }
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
        _ if !badges.is_empty() => {
            lines.push(Line::from(Span::styled(
                format!("  [{}]", badges.join(" · ")),
                Style::default().fg(pal.muted),
            )));
        }
        _ => {}
    }
    lines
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
    let popup_h = (visible_count as u16) + 2;
    let popup_area = Rect {
        x: area.x,
        y: area.y + area.height.saturating_sub(popup_h),
        width: area.width,
        height: popup_h,
    };
    let block = Block::default()
        .title(format!(
            " {sigil} {}/{} (Tab/S-Tab 切换 · Space 补全 · Enter 执行) ",
            matches.len(),
            crate::commands::SLASH_COMMANDS.len()
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(pal.primary));
    frame.render_widget(Paragraph::new(rows).block(block), popup_area);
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
    } else if state.cmd_bar.is_some() {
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

    // Position cursor inside composer only when bottom Ex command bar is inactive.
    if state.cmd_bar.is_none() && inner.width > 2 && inner.height > 0 {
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
    // When Ex command bar is active (iamb / Vim style), the bottom status line becomes `:...`.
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

    let mut spans: Vec<Span<'static>> = Vec::new();
    if state.composer.vim_enabled {
        let badge = state.composer.vim.mode_badge();
        let mode_color = if badge.contains("INSERT") {
            pal.success
        } else if badge.contains("VISUAL") {
            pal.warn
        } else {
            pal.primary
        };
        spans.push(Span::styled(
            format!(" [{badge}]"),
            Style::default()
                .fg(mode_color)
                .add_modifier(Modifier::BOLD),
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
        } else if state.composer.vim_enabled {
            // Keep Vim footer minimal without redundant tutorial text.
        } else {
            spans.push(Span::styled(
                " · / 指令 · Shift+Enter 换行 · Ctrl+C 退出",
                Style::default().fg(pal.muted),
            ));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_picker_inline(frame: &mut Frame, area: Rect, picker: &PickerModal, pal: &Palette) {
    let block = Block::default()
        .title(format!(" {} ", picker.title))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(pal.primary));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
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

    let filtered = picker.filtered();
    let max_rows = chunks[1].height as usize;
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
    frame.render_widget(Paragraph::new(rows), chunks[1]);
    frame.render_widget(
        Paragraph::new(picker.hint.clone()).style(Style::default().fg(pal.muted)),
        chunks[2],
    );
}

fn render_wizard_inline(frame: &mut Frame, area: Rect, wizard: &PromptWizard, pal: &Palette) {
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
    let inner = block.inner(area);
    frame.render_widget(block, area);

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

fn render_markdown_lines(content: &str, out: &mut Vec<Line<'static>>, _pal: &Palette) {
    let mut code_hl: Option<crate::highlight::CodeHighlighter> = None;
    for raw in content.lines() {
        if let Some(line) = format_markdown_line(raw, &mut code_hl) {
            out.push(line);
        }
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
                    spans.push(Span::styled(rest[ci..].to_string(), Style::default().fg(pal.text)));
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
                    spans.push(Span::styled(rest[ci..].to_string(), Style::default().fg(pal.text)));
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
                    spans.push(Span::styled(rest[bi..].to_string(), Style::default().fg(pal.text)));
                    break;
                }
            }
            (None, None) => {
                spans.push(Span::styled(rest.to_string(), Style::default().fg(pal.text)));
                break;
            }
        }
    }
    spans
}
