//! TUI state machine: transcript, multi-line composer (with modalkit Vim), bottom Ex command bar,
//! interactive pickers, and step-by-step wizards.

use crate::vim::VimEngine;
use std::sync::Arc;
use tokio::sync::Notify;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageStatus {
    Streaming,
    Done,
    Interrupted,
    Error,
}

#[derive(Debug, Clone)]
pub struct SubTaskView {
    pub id: usize,
    pub description: String,
    pub model: String,
    pub status: String, // "pending" | "running" | "done" | "error"
    pub duration: Option<f64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct PlanView {
    pub sub_tasks: Vec<SubTaskView>,
}

#[derive(Debug, Clone, Default)]
pub struct ResponseMeta {
    pub model: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost: f64,
    pub saved_cost: f64,
    pub duration: f64,
    pub cache_hit: bool,
    pub cache_sim: Option<f64>,
}

#[derive(Debug, Clone)]
pub enum TranscriptEntry {
    User {
        content: String,
    },
    Assistant {
        content: String,
        reasoning: String,
        /// Per-message reasoning fold override (`None` follows global `show_reasoning`).
        reasoning_expanded: Option<bool>,
        plan: Option<PlanView>,
        meta: ResponseMeta,
        status: MessageStatus,
    },
    System {
        title: String,
        lines: Vec<String>,
        is_error: bool,
    },
}

impl TranscriptEntry {
    pub fn copyable_text(&self) -> String {
        match self {
            TranscriptEntry::User { content } => content.clone(),
            TranscriptEntry::Assistant { content, .. } => content.clone(),
            TranscriptEntry::System { title, lines, .. } => {
                if lines.is_empty() {
                    title.clone()
                } else {
                    format!("{title}\n{}", lines.join("\n"))
                }
            }
        }
    }

    pub fn quote_for_composer(&self) -> String {
        match self {
            TranscriptEntry::User { content } => content.clone(),
            TranscriptEntry::Assistant { content, .. } => content
                .lines()
                .map(|l| format!("> {l}"))
                .collect::<Vec<_>>()
                .join("\n")
                + "\n\n",
            TranscriptEntry::System { title, lines, .. } => {
                let body = if lines.is_empty() {
                    title.clone()
                } else {
                    format!("{title}\n{}", lines.join("\n"))
                };
                body.lines()
                    .map(|l| format!("> {l}"))
                    .collect::<Vec<_>>()
                    .join("\n")
                    + "\n\n"
            }
        }
    }
}

/// Bottom Ex command line (`:...`), modeled after Vim and `iamb`.
#[derive(Debug, Clone, Default)]
pub struct CommandBar {
    pub input: String,
    pub selected: usize,
}

/// Bottom Vim search bar (`/...` or `?...`) for searching the transcript.
#[derive(Debug, Clone, Default)]
pub struct SearchBar {
    pub query: String,
    pub reverse: bool,
}

/// Active focus pane (aligned with `iamb`: message history vs message composer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    Composer,
    Transcript,
}

/// Multi-line chat input composer.
/// - Standard mode (default): direct UTF-8 editing, `/` triggers slash-command autocomplete.
/// - Vim mode (`/vim` or `--vim`): backed by `modalkit`'s full Vim engine; composer is pure chat,
///   while commands live in the bottom `:` Ex command bar.
#[derive(Default)]
pub struct Composer {
    pub text: String,
    /// Byte offset into `text` (used in standard mode; Vim mode reads cursor from `vim`).
    pub cursor: usize,
    pub history: Vec<String>,
    pub history_idx: Option<usize>,
    pub draft_before_history: String,
    pub vim_enabled: bool,
    pub vim: VimEngine,
}

impl Composer {
    pub fn enable_vim(&mut self, enabled: bool) {
        if enabled == self.vim_enabled {
            return;
        }
        if enabled {
            self.vim = VimEngine::new();
            if !self.text.is_empty() {
                self.vim.set_text(&self.text);
            }
            self.vim.enter_insert();
        } else {
            let current = self.vim.get_text();
            self.text = current;
            self.cursor = self.text.len();
        }
        self.vim_enabled = enabled;
    }

    pub fn display_text(&self) -> String {
        if self.vim_enabled {
            self.vim.get_text()
        } else {
            self.text.clone()
        }
    }

    pub fn is_empty(&self) -> bool {
        if self.vim_enabled {
            self.vim.get_text().is_empty()
        } else {
            self.text.is_empty()
        }
    }

    pub fn insert_char(&mut self, c: char) {
        self.text.insert(self.cursor, c);
        self.cursor += c.len_utf8();
        self.history_idx = None;
    }

    pub fn insert_str(&mut self, s: &str) {
        if self.vim_enabled {
            self.vim.insert_paste(s);
            return;
        }
        let normalized = s.replace("\r\n", "\n").replace('\r', "\n");
        self.text.insert_str(self.cursor, &normalized);
        self.cursor += normalized.len();
        self.history_idx = None;
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.text.drain(prev..self.cursor);
        self.cursor = prev;
        self.history_idx = None;
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.text.len() {
            return;
        }
        let next = self.text[self.cursor..]
            .chars()
            .next()
            .map(|c| self.cursor + c.len_utf8())
            .unwrap_or(self.cursor);
        self.text.drain(self.cursor..next);
        self.history_idx = None;
    }

    pub fn move_left(&mut self) {
        if self.cursor == 0 {
            return;
        }
        self.cursor = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0);
    }

    pub fn move_right(&mut self) {
        if self.cursor >= self.text.len() {
            return;
        }
        if let Some(c) = self.text[self.cursor..].chars().next() {
            self.cursor += c.len_utf8();
        }
    }

    pub fn move_home(&mut self) {
        let line_start = self.text[..self.cursor]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        self.cursor = line_start;
    }

    pub fn move_end(&mut self) {
        let line_end = self.text[self.cursor..]
            .find('\n')
            .map(|i| self.cursor + i)
            .unwrap_or(self.text.len());
        self.cursor = line_end;
    }

    pub fn clear(&mut self) -> String {
        self.history_idx = None;
        if self.vim_enabled {
            self.vim.clear()
        } else {
            self.cursor = 0;
            std::mem::take(&mut self.text)
        }
    }

    pub fn set_text(&mut self, value: String) {
        if self.vim_enabled {
            self.vim.set_text(&value);
        } else {
            self.cursor = value.len();
            self.text = value;
        }
    }

    pub fn push_history(&mut self, value: String) {
        if value.trim().is_empty() {
            return;
        }
        if self.history.last().is_some_and(|last| last == &value) {
            return;
        }
        self.history.push(value);
        if self.history.len() > 200 {
            self.history.remove(0);
        }
        self.history_idx = None;
    }

    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_idx = match self.history_idx {
            None => {
                self.draft_before_history = self.display_text();
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_idx = Some(next_idx);
        let entry = self.history[next_idx].clone();
        self.set_text(entry);
    }

    pub fn history_next(&mut self) {
        let Some(idx) = self.history_idx else {
            return;
        };
        if idx + 1 < self.history.len() {
            let next_idx = idx + 1;
            self.history_idx = Some(next_idx);
            let entry = self.history[next_idx].clone();
            self.set_text(entry);
        } else {
            self.history_idx = None;
            let draft = std::mem::take(&mut self.draft_before_history);
            self.set_text(draft);
        }
    }

    /// Returns the slash-command query in standard (non-Vim) mode when composer starts with `/`.
    /// In Vim mode the composer is purely for chat; commands go to the bottom `:` command bar.
    pub fn slash_prefix(&self) -> Option<&str> {
        if self.vim_enabled {
            return None;
        }
        let t = self.text.as_str();
        if !t.starts_with('/') || t.contains('\n') || t.contains(' ') {
            return None;
        }
        Some(t)
    }
}

#[derive(Debug, Clone)]
pub struct PickerOption {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub badge: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerKind {
    SelectModel,
    ProbeModel,
    ResumeSession,
    ToggleSetting,
}

#[derive(Debug, Clone)]
pub struct PickerModal {
    pub kind: PickerKind,
    pub title: String,
    pub hint: String,
    pub filter: String,
    pub options: Vec<PickerOption>,
    pub selected: usize,
}

impl PickerModal {
    pub fn filtered(&self) -> Vec<(usize, &PickerOption)> {
        use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
        use nucleo_matcher::{Config, Matcher, Utf32Str};

        let q = self.filter.trim();
        if q.is_empty() {
            return self.options.iter().enumerate().collect();
        }
        let mut matcher = Matcher::new(Config::DEFAULT);
        let pattern = Pattern::parse(q, CaseMatching::Smart, Normalization::Smart);
        let mut buf = Vec::new();
        let mut scored: Vec<(u32, usize, &PickerOption)> = Vec::new();
        for (idx, opt) in self.options.iter().enumerate() {
            let combined = format!("{} {} {}", opt.label, opt.detail, opt.id);
            if let Some(score) = pattern.score(Utf32Str::new(&combined, &mut buf), &mut matcher) {
                scored.push((score, idx, opt));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, idx, opt)| (idx, opt)).collect()
    }

    pub fn move_up(&mut self) {
        let len = self.filtered().len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = if self.selected == 0 {
            len - 1
        } else {
            self.selected - 1
        };
    }

    pub fn move_down(&mut self) {
        let len = self.filtered().len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected + 1) % len;
    }

    pub fn current_option(&self) -> Option<&PickerOption> {
        let list = self.filtered();
        list.get(self.selected).map(|(_, o)| *o)
    }
}

#[derive(Debug, Clone)]
pub struct WizardStep {
    pub key: &'static str,
    pub prompt: &'static str,
    pub default: String,
    pub required: bool,
}

#[derive(Debug, Clone)]
pub struct PromptWizard {
    pub title: String,
    pub steps: Vec<WizardStep>,
    pub step_idx: usize,
    pub answers: std::collections::HashMap<String, String>,
    pub input: String,
}

impl PromptWizard {
    pub fn new(title: impl Into<String>, steps: Vec<WizardStep>) -> Self {
        let input = steps.first().map(|s| s.default.clone()).unwrap_or_default();
        Self {
            title: title.into(),
            steps,
            step_idx: 0,
            answers: std::collections::HashMap::new(),
            input,
        }
    }

    pub fn current_step(&self) -> Option<&WizardStep> {
        self.steps.get(self.step_idx)
    }
}

pub struct ActiveStream {
    pub cancel: Arc<Notify>,
    pub conv_id: Option<String>,
    pub asst_seq: Option<i64>,
    pub entry_idx: usize,
    pub started_at: std::time::Instant,
}

pub struct AppState {
    pub server_url: String,
    pub connected: bool,
    pub model_count: usize,
    pub total_spend: f64,
    pub pinned_model: Option<String>,
    pub conversation_id: Option<String>,
    pub conversation_title: Option<String>,
    pub last_user_query: Option<String>,
    pub transcript: Vec<TranscriptEntry>,
    pub composer: Composer,
    pub focus: Focus,
    pub slash_selected: usize,
    /// Active bottom Ex command bar (`:...`) opened from Vim Normal mode.
    pub cmd_bar: Option<CommandBar>,
    /// Active bottom search bar (`/...` or `?...`).
    pub search_bar: Option<SearchBar>,
    /// Last executed transcript search query (for highlighting & `n`/`N` jumps).
    pub active_search: Option<String>,
    /// Visual line offsets of transcript lines matching `active_search`.
    pub search_match_lines: Vec<usize>,
    pub search_match_idx: usize,
    /// Transcript-focus Vim numeric prefix (e.g. `10j`) and pending multi-key (`g`, `z`, `Ctrl+W`).
    pub transcript_count: usize,
    pub transcript_pending: Option<char>,
    /// Selected message index when `focus == Focus::Transcript` (iamb-style message selection).
    pub selected_entry: Option<usize>,
    /// Visual line `[start, end)` ranges for each `transcript` entry from the last render.
    pub entry_line_ranges: Vec<(usize, usize)>,
    /// When true, next render adjusts `scroll_from_bottom` so `selected_entry` is in view.
    pub scroll_to_selected: bool,
    pub last_transcript_height: u16,
    pub last_transcript_max_scroll: u16,
    pub picker: Option<PickerModal>,
    pub wizard: Option<PromptWizard>,
    pub active_stream: Option<ActiveStream>,
    pub show_reasoning: bool,
    /// Lines scrolled up from the bottom of the transcript (0 = pinned to latest).
    pub scroll_from_bottom: u16,
    pub status_hint: String,
    pub tick: u64,
    pub should_quit: bool,
    pub last_ctrl_c: Option<std::time::Instant>,
}

impl AppState {
    pub fn new(server_url: String, pinned_model: Option<String>, vim_enabled: bool) -> Self {
        let mut composer = Composer::default();
        if vim_enabled {
            composer.enable_vim(true);
        }
        Self {
            server_url,
            connected: false,
            model_count: 0,
            total_spend: 0.0,
            pinned_model,
            conversation_id: None,
            conversation_title: None,
            last_user_query: None,
            transcript: Vec::new(),
            composer,
            focus: Focus::Composer,
            slash_selected: 0,
            cmd_bar: None,
            search_bar: None,
            active_search: None,
            search_match_lines: Vec::new(),
            search_match_idx: 0,
            transcript_count: 0,
            transcript_pending: None,
            selected_entry: None,
            entry_line_ranges: Vec::new(),
            scroll_to_selected: false,
            last_transcript_height: 20,
            last_transcript_max_scroll: 0,
            picker: None,
            wizard: None,
            active_stream: None,
            show_reasoning: false,
            scroll_from_bottom: 0,
            status_hint: String::new(),
            tick: 0,
            should_quit: false,
            last_ctrl_c: None,
        }
    }

    pub fn push_entry(&mut self, entry: TranscriptEntry) {
        self.transcript.push(entry);
        self.scroll_from_bottom = 0;
    }

    pub fn push_info(&mut self, title: impl Into<String>, lines: Vec<String>) {
        self.transcript.push(TranscriptEntry::System {
            title: title.into(),
            lines,
            is_error: false,
        });
        self.scroll_from_bottom = 0;
    }

    pub fn push_error(&mut self, title: impl Into<String>, message: impl Into<String>) {
        self.transcript.push(TranscriptEntry::System {
            title: title.into(),
            lines: vec![message.into()],
            is_error: true,
        });
        self.scroll_from_bottom = 0;
    }

    pub fn is_streaming(&self) -> bool {
        self.active_stream.is_some()
    }

    pub fn active_model_label(&self) -> &str {
        self.pinned_model.as_deref().unwrap_or("auto")
    }

    pub fn focus_transcript(&mut self) {
        self.focus = Focus::Transcript;
        self.transcript_count = 0;
        self.transcript_pending = None;
        if !self.transcript.is_empty() {
            let max_idx = self.transcript.len() - 1;
            let idx = self.selected_entry.map(|i| i.min(max_idx)).unwrap_or(max_idx);
            self.selected_entry = Some(idx);
            self.scroll_to_selected = true;
        } else {
            self.selected_entry = None;
        }
    }

    pub fn focus_composer(&mut self) {
        self.focus = Focus::Composer;
        self.transcript_count = 0;
        self.transcript_pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composer_handles_utf8_editing_and_history() {
        let mut c = Composer::default();
        c.insert_str("你好世界");
        assert_eq!(c.cursor, "你好世界".len());
        c.move_left();
        c.backspace();
        assert_eq!(c.text, "你好界");
        c.insert_char('!');
        assert_eq!(c.text, "你好!界");

        c.push_history("first".into());
        c.push_history("second".into());
        c.clear();
        c.history_prev();
        assert_eq!(c.text, "second");
        c.history_prev();
        assert_eq!(c.text, "first");
        c.history_next();
        assert_eq!(c.text, "second");
        c.history_next();
        assert_eq!(c.text, "");
    }

    #[test]
    fn composer_slash_prefix_disabled_in_vim_mode() {
        let mut c = Composer::default();
        c.set_text("/mod".into());
        assert_eq!(c.slash_prefix(), Some("/mod"));
        c.enable_vim(true);
        assert_eq!(c.slash_prefix(), None);
        assert_eq!(c.display_text(), "/mod");
    }
}
