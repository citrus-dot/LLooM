//! TUI state machine: transcript, multi-line composer, interactive pickers, and wizards.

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimMode {
    Insert,
    Normal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimPending {
    None,
    Delete, // d...
    Change, // c...
    Yank,   // y...
    Goto,   // g...
}

/// Multi-line text input supporting cursor movement, Shift+Enter/Ctrl+J newlines,
/// bracketed paste, history navigation, and optional Vim modal editing.
#[derive(Debug)]
pub struct Composer {
    pub text: String,
    /// Byte offset into `text` (always on a UTF-8 char boundary).
    pub cursor: usize,
    pub history: Vec<String>,
    pub history_idx: Option<usize>,
    pub draft_before_history: String,
    pub vim_enabled: bool,
    pub vim_mode: VimMode,
    pub vim_pending: VimPending,
    pub yank_buf: String,
    pub undo_stack: Vec<(String, usize)>,
    pub redo_stack: Vec<(String, usize)>,
}

impl Default for Composer {
    fn default() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            history: Vec::new(),
            history_idx: None,
            draft_before_history: String::new(),
            vim_enabled: false,
            vim_mode: VimMode::Insert,
            vim_pending: VimPending::None,
            yank_buf: String::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }
}

impl Composer {
    pub fn save_undo(&mut self) {
        if self
            .undo_stack
            .last()
            .is_some_and(|(t, c)| t == &self.text && *c == self.cursor)
        {
            return;
        }
        self.undo_stack.push((self.text.clone(), self.cursor));
        if self.undo_stack.len() > 100 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) {
        if let Some((prev_text, prev_cursor)) = self.undo_stack.pop() {
            self.redo_stack.push((self.text.clone(), self.cursor));
            self.text = prev_text;
            self.cursor = prev_cursor.min(self.text.len());
        }
    }

    pub fn redo(&mut self) {
        if let Some((next_text, next_cursor)) = self.redo_stack.pop() {
            self.undo_stack.push((self.text.clone(), self.cursor));
            self.text = next_text;
            self.cursor = next_cursor.min(self.text.len());
        }
    }

    pub fn current_line_bounds(&self) -> (usize, usize) {
        let start = self.text[..self.cursor]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let end = self.text[self.cursor..]
            .find('\n')
            .map(|i| self.cursor + i)
            .unwrap_or(self.text.len());
        (start, end)
    }

    pub fn move_up_line(&mut self) -> bool {
        let (line_start, _) = self.current_line_bounds();
        if line_start == 0 {
            return false;
        }
        let col_chars = self.text[line_start..self.cursor].chars().count();
        let prev_end = line_start - 1;
        let prev_start = self.text[..prev_end]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let target_offset = self.text[prev_start..prev_end]
            .char_indices()
            .nth(col_chars)
            .map(|(i, _)| prev_start + i)
            .unwrap_or(prev_end);
        self.cursor = target_offset;
        true
    }

    pub fn move_down_line(&mut self) -> bool {
        let (line_start, line_end) = self.current_line_bounds();
        if line_end >= self.text.len() {
            return false;
        }
        let col_chars = self.text[line_start..self.cursor].chars().count();
        let next_start = line_end + 1;
        let next_end = self.text[next_start..]
            .find('\n')
            .map(|i| next_start + i)
            .unwrap_or(self.text.len());
        let target_offset = self.text[next_start..next_end]
            .char_indices()
            .nth(col_chars)
            .map(|(i, _)| next_start + i)
            .unwrap_or(next_end);
        self.cursor = target_offset;
        true
    }

    pub fn move_first_non_ws(&mut self) {
        let (start, end) = self.current_line_bounds();
        let rel = self.text[start..end]
            .char_indices()
            .find(|(_, c)| !c.is_whitespace())
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.cursor = start + rel;
    }

    pub fn word_forward_pos(&self) -> usize {
        let rest = &self.text[self.cursor..];
        let mut iter = rest.char_indices().peekable();
        if let Some(&(_, first)) = iter.peek() {
            if is_word_char(first) {
                while iter.peek().is_some_and(|&(_, c)| is_word_char(c)) {
                    iter.next();
                }
            } else if !first.is_whitespace() {
                while iter
                    .peek()
                    .is_some_and(|&(_, c)| !c.is_whitespace() && !is_word_char(c))
                {
                    iter.next();
                }
            }
            while iter.peek().is_some_and(|&(_, c)| c.is_whitespace()) {
                iter.next();
            }
        }
        iter.peek()
            .map(|&(i, _)| self.cursor + i)
            .unwrap_or(self.text.len())
    }

    pub fn word_backward_pos(&self) -> usize {
        let before = &self.text[..self.cursor];
        let mut chars: Vec<(usize, char)> = before.char_indices().collect();
        while chars.last().is_some_and(|&(_, c)| c.is_whitespace()) {
            chars.pop();
        }
        let Some(&(_, last)) = chars.last() else {
            return 0;
        };
        if is_word_char(last) {
            while chars.len() > 1 && is_word_char(chars[chars.len() - 2].1) {
                chars.pop();
            }
        } else {
            while chars.len() > 1
                && !chars[chars.len() - 2].1.is_whitespace()
                && !is_word_char(chars[chars.len() - 2].1)
            {
                chars.pop();
            }
        }
        chars.last().map(|&(i, _)| i).unwrap_or(0)
    }

    pub fn word_end_pos(&self) -> usize {
        let rest = &self.text[self.cursor..];
        let mut iter = rest.char_indices().peekable();
        // Advance past current char
        iter.next();
        while iter.peek().is_some_and(|&(_, c)| c.is_whitespace()) {
            iter.next();
        }
        let Some((mut last_i, first)) = iter.peek().copied() else {
            return self.text.len();
        };
        if is_word_char(first) {
            while let Some(&(i, c)) = iter.peek() {
                if is_word_char(c) {
                    last_i = i;
                    iter.next();
                } else {
                    break;
                }
            }
        } else {
            while let Some(&(i, c)) = iter.peek() {
                if !c.is_whitespace() && !is_word_char(c) {
                    last_i = i;
                    iter.next();
                } else {
                    break;
                }
            }
        }
        self.cursor + last_i
    }

    pub fn delete_range(&mut self, start: usize, end: usize) {
        if start >= end || end > self.text.len() {
            return;
        }
        self.save_undo();
        self.yank_buf = self.text[start..end].to_string();
        self.text.drain(start..end);
        self.cursor = start.min(self.text.len());
    }

    pub fn delete_current_line(&mut self) {
        self.save_undo();
        let (start, end) = self.current_line_bounds();
        self.yank_buf = self.text[start..end].to_string();
        if end < self.text.len() {
            self.text.drain(start..=end);
        } else if start > 0 {
            self.text.drain(start - 1..end);
        } else {
            self.text.clear();
        }
        self.cursor = start.min(self.text.len());
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn insert_char(&mut self, c: char) {
        self.text.insert(self.cursor, c);
        self.cursor += c.len_utf8();
        self.history_idx = None;
    }

    pub fn insert_str(&mut self, s: &str) {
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
        self.cursor = 0;
        self.history_idx = None;
        std::mem::take(&mut self.text)
    }

    pub fn set_text(&mut self, value: String) {
        self.cursor = value.len();
        self.text = value;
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
                self.draft_before_history = self.text.clone();
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_idx = Some(next_idx);
        self.set_text(self.history[next_idx].clone());
    }

    pub fn history_next(&mut self) {
        let Some(idx) = self.history_idx else {
            return;
        };
        if idx + 1 < self.history.len() {
            let next_idx = idx + 1;
            self.history_idx = Some(next_idx);
            self.set_text(self.history[next_idx].clone());
        } else {
            self.history_idx = None;
            let draft = std::mem::take(&mut self.draft_before_history);
            self.set_text(draft);
        }
    }

    /// Returns the slash-command query if the composer starts with `/` and has no spaces/newlines yet.
    pub fn slash_prefix(&self) -> Option<&str> {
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
        let q = self.filter.trim().to_ascii_lowercase();
        self.options
            .iter()
            .enumerate()
            .filter(|(_, o)| {
                q.is_empty()
                    || o.label.to_ascii_lowercase().contains(&q)
                    || o.detail.to_ascii_lowercase().contains(&q)
                    || o.id.to_ascii_lowercase().contains(&q)
            })
            .collect()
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

/// Step-by-step single-line wizard (e.g. `/model add`), avoiding overflowing multi-field forms.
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
    pub started_at: std::time::Instant,
    /// Unterminated partial line currently streaming (displayed live above composer).
    pub partial_line: String,
    /// Active `syntect` code highlighter when streaming inside a fenced code block.
    pub code_hl: Option<crate::highlight::CodeHighlighter>,
    /// Whether we have already emitted the leading blank line for this assistant turn.
    pub started_output: bool,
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
    /// Completed entries queued to be flushed into the terminal's native scrollback.
    pub pending_entries: Vec<TranscriptEntry>,
    /// Pre-formatted lines queued for immediate live streaming into native scrollback.
    pub pending_raw_lines: Vec<ratatui::text::Line<'static>>,
    /// Currently streaming assistant response (holds accumulated content/meta/plan).
    pub live_assistant: Option<TranscriptEntry>,
    pub composer: Composer,
    pub slash_selected: usize,
    pub picker: Option<PickerModal>,
    pub wizard: Option<PromptWizard>,
    pub active_stream: Option<ActiveStream>,
    pub show_reasoning: bool,
    pub status_hint: String,
    pub tick: u64,
    pub should_quit: bool,
    pub last_ctrl_c: Option<std::time::Instant>,
}

impl AppState {
    pub fn new(server_url: String, pinned_model: Option<String>, vim_enabled: bool) -> Self {
        let composer = Composer {
            vim_enabled,
            ..Default::default()
        };
        Self {
            server_url,
            connected: false,
            model_count: 0,
            total_spend: 0.0,
            pinned_model,
            conversation_id: None,
            conversation_title: None,
            last_user_query: None,
            pending_entries: Vec::new(),
            pending_raw_lines: Vec::new(),
            live_assistant: None,
            composer,
            slash_selected: 0,
            picker: None,
            wizard: None,
            active_stream: None,
            show_reasoning: false,
            status_hint: String::new(),
            tick: 0,
            should_quit: false,
            last_ctrl_c: None,
        }
    }

    pub fn push_entry(&mut self, entry: TranscriptEntry) {
        self.pending_entries.push(entry);
    }

    pub fn push_info(&mut self, title: impl Into<String>, lines: Vec<String>) {
        self.pending_entries.push(TranscriptEntry::System {
            title: title.into(),
            lines,
            is_error: false,
        });
    }

    pub fn push_error(&mut self, title: impl Into<String>, message: impl Into<String>) {
        self.pending_entries.push(TranscriptEntry::System {
            title: title.into(),
            lines: vec![message.into()],
            is_error: true,
        });
    }

    pub fn is_streaming(&self) -> bool {
        self.active_stream.is_some()
    }

    pub fn active_model_label(&self) -> &str {
        self.pinned_model.as_deref().unwrap_or("auto")
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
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
    fn composer_slash_prefix_detection() {
        let mut c = Composer::default();
        c.set_text("/mod".into());
        assert_eq!(c.slash_prefix(), Some("/mod"));
        c.set_text("/model qwen".into());
        assert_eq!(c.slash_prefix(), None);
        c.set_text("hello".into());
        assert_eq!(c.slash_prefix(), None);
    }

    #[test]
    fn vim_motions_delete_and_undo_work() {
        let mut c = Composer::default();
        c.set_text("hello world\nsecond line".into());
        c.cursor = 0;
        assert_eq!(c.word_forward_pos(), 6); // "world"
        c.cursor = 6;
        assert_eq!(c.word_end_pos(), 10); // 'd'
        assert_eq!(c.word_backward_pos(), 0); // "hello"

        assert!(c.move_down_line());
        assert_eq!(&c.text[c.cursor..], " line");
        assert!(c.move_up_line());
        assert_eq!(&c.text[c.cursor..c.cursor + 5], "world");

        c.delete_current_line();
        assert_eq!(c.text, "second line");
        assert_eq!(c.yank_buf, "hello world");
        c.undo();
        assert_eq!(c.text, "hello world\nsecond line");
        c.redo();
        assert_eq!(c.text, "second line");
    }
}
