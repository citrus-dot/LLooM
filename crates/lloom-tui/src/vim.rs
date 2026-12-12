//! Modal Vim editor engine backed by `modalkit` (same crate powering `iamb`).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use modalkit::actions::{Action, CommandBarAction, Editable};
use modalkit::crossterm::event::{
    KeyCode as MkKeyCode, KeyEvent as MkKeyEvent, KeyModifiers as MkKeyModifiers,
};
use modalkit::editing::application::EmptyInfo;
use modalkit::editing::buffer::{CursorGroupId, EditBuffer};
use modalkit::editing::context::EditContext;
use modalkit::editing::cursor::Cursor;
use modalkit::editing::key::KeyManager;
use modalkit::editing::store::Store;
use modalkit::env::vim::keybindings::default_vim_keys;
use modalkit::key::TerminalKey;
use modalkit::keybindings::BindingMachine;
use modalkit::prelude::{CommandType, RepeatType, ViewportContext};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimOutcome {
    Handled,
    /// User pressed `:` in Normal mode — open the bottom Ex command bar.
    OpenCommandBar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimCursorShape {
    Block,
    Bar,
    Underline,
}

pub struct VimEngine {
    bindings: KeyManager<TerminalKey, Action<EmptyInfo>, RepeatType>,
    store: Store<EmptyInfo>,
    buffer: EditBuffer<EmptyInfo>,
    gid: CursorGroupId,
}

impl VimEngine {
    pub fn new() -> Self {
        let bindings = KeyManager::new(default_vim_keys::<EmptyInfo>());
        let store = Store::default();
        let mut buffer = EditBuffer::new(String::new());
        let gid = buffer.create_group();
        Self {
            bindings,
            store,
            buffer,
            gid,
        }
    }

    pub fn set_text(&mut self, text: &str) {
        self.buffer.set_text(text);
        let lines = self.buffer.get_lines();
        let last_y = lines.saturating_sub(1);
        let last_x = self.buffer.get_columns(last_y);
        self.buffer.set_leader(self.gid, Cursor::new(last_y, last_x));
    }

    pub fn get_text(&self) -> String {
        let mut s = self.buffer.get_text();
        // EditBuffer always maintains a trailing newline internally; strip one trailing `\n`.
        if s.ends_with('\n') {
            s.pop();
        }
        s
    }

    pub fn clear(&mut self) -> String {
        let text = self.get_text();
        let _ = self.buffer.reset_text();
        self.buffer.set_leader(self.gid, Cursor::new(0, 0));
        text
    }

    /// Return `(row, col_chars)` of the primary cursor.
    pub fn cursor_row_col(&mut self) -> (usize, usize) {
        let c = self.buffer.get_leader(self.gid);
        (c.y, c.x)
    }

    pub fn is_insert_mode(&self) -> bool {
        self.bindings
            .show_mode()
            .is_some_and(|m| m.to_ascii_uppercase().contains("INSERT"))
    }

    pub fn is_normal_mode(&self) -> bool {
        self.bindings.show_mode().is_none()
    }

    pub fn mode_badge(&self) -> String {
        match self.bindings.show_mode() {
            Some(m) => {
                let cleaned = m.trim_matches(|c: char| c == '-' || c.is_whitespace());
                if cleaned.is_empty() {
                    "NORMAL".to_string()
                } else {
                    cleaned.to_ascii_uppercase()
                }
            }
            None => "NORMAL".to_string(),
        }
    }

    pub fn cursor_shape(&self) -> VimCursorShape {
        if self.is_insert_mode() {
            VimCursorShape::Bar
        } else if self
            .bindings
            .show_mode()
            .is_some_and(|m| m.to_ascii_uppercase().contains("REPLACE"))
        {
            VimCursorShape::Underline
        } else {
            VimCursorShape::Block
        }
    }

    /// Switch into Insert mode by feeding `i` if currently in Normal mode.
    pub fn enter_insert(&mut self) {
        if self.is_normal_mode() {
            let _ = self.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        }
    }

    /// Always send `Esc` to `modalkit` so any pending sub-mode (Insert, Visual,
    /// OperationPending, Command, CharSearchSuffix) cleanly resets back to Normal.
    pub fn force_normal(&mut self) {
        let esc = TerminalKey::from(MkKeyEvent::new(MkKeyCode::Esc, MkKeyModifiers::NONE));
        self.bindings.input_key(esc);
        while let Some((act, ctx)) = self.bindings.pop() {
            if let Action::Editor(ed) = act {
                let vctx = ViewportContext::<Cursor>::default();
                let cctx = (self.gid, &vctx, &ctx);
                let _ = self.buffer.editor_command(&ed, &cctx, &mut self.store);
            }
        }
        // If we were nested (e.g. OperatorPending / Command), send one more Esc if still not Normal.
        if !self.is_normal_mode() {
            self.bindings.input_key(esc);
            while self.bindings.pop().is_some() {}
        }
    }

    /// Insert pasted text directly at cursor.
    pub fn insert_paste(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let was_normal = self.is_normal_mode();
        if was_normal {
            self.enter_insert();
        }
        for ch in normalized.chars() {
            if ch == '\n' {
                let _ = self.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            } else {
                let _ = self.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> VimOutcome {
        // In Normal mode, ignore non-ASCII characters (e.g. accidental CJK IME input)
        // so they can never leak into the buffer while in NORMAL state.
        if self.is_normal_mode() {
            if let KeyCode::Char(c) = key.code {
                if !c.is_ascii() {
                    return VimOutcome::Handled;
                }
            }
        }
        let Some(tk) = to_terminal_key(key) else {
            return VimOutcome::Handled;
        };
        let was_normal = self.is_normal_mode();
        self.bindings.input_key(tk);
        let mut outcome = VimOutcome::Handled;
        let mut reset_to_normal = false;
        while let Some((act, ctx)) = self.bindings.pop() {
            match act {
                Action::Editor(ed) => {
                    // Guard: never allow raw text insertion while staying in Normal mode.
                    if was_normal
                        && self.is_normal_mode()
                        && matches!(ed, modalkit::actions::EditorAction::InsertText(_))
                    {
                        continue;
                    }
                    let vctx = ViewportContext::<Cursor>::default();
                    let cctx = (self.gid, &vctx, &ctx);
                    let _ = self.buffer.editor_command(&ed, &cctx, &mut self.store);
                }
                Action::Macro(m) => {
                    let _ = self.bindings.macro_command(&m, &ctx, &mut self.store);
                }
                Action::Repeat(r) => {
                    self.bindings.repeat(r, Some(ctx));
                }
                Action::CommandBar(CommandBarAction::Focus(_, cmd_type, _)) => {
                    // Exit modalkit's internal Command mode immediately so it never traps
                    // future keypresses (we render and handle the bottom `:` bar ourselves).
                    reset_to_normal = true;
                    if cmd_type == CommandType::Command {
                        outcome = VimOutcome::OpenCommandBar;
                    }
                }
                _ => {
                    let _ = ctx;
                }
            }
        }
        if reset_to_normal {
            self.force_normal();
        }
        outcome
    }

    /// Insert a literal newline in Insert mode (for Shift+Enter / Ctrl+J).
    pub fn insert_newline(&mut self) {
        let was_normal = self.is_normal_mode();
        if was_normal {
            self.enter_insert();
        }
        let _ = self.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }

    /// Current pending key sequence hint (not exposed by BindingMachine, so keep empty).
    #[allow(dead_code)]
    pub fn context_dummy(&self) -> Option<EditContext> {
        None
    }
}

impl Default for VimEngine {
    fn default() -> Self {
        Self::new()
    }
}

fn to_terminal_key(key: KeyEvent) -> Option<TerminalKey> {
    let code = match key.code {
        KeyCode::Backspace => MkKeyCode::Backspace,
        KeyCode::Enter => MkKeyCode::Enter,
        KeyCode::Left => MkKeyCode::Left,
        KeyCode::Right => MkKeyCode::Right,
        KeyCode::Up => MkKeyCode::Up,
        KeyCode::Down => MkKeyCode::Down,
        KeyCode::Home => MkKeyCode::Home,
        KeyCode::End => MkKeyCode::End,
        KeyCode::PageUp => MkKeyCode::PageUp,
        KeyCode::PageDown => MkKeyCode::PageDown,
        KeyCode::Tab => MkKeyCode::Tab,
        KeyCode::BackTab => MkKeyCode::BackTab,
        KeyCode::Delete => MkKeyCode::Delete,
        KeyCode::Insert => MkKeyCode::Insert,
        KeyCode::F(n) => MkKeyCode::F(n),
        KeyCode::Char(c) => MkKeyCode::Char(c),
        KeyCode::Esc => MkKeyCode::Esc,
        _ => return None,
    };
    let mut mods = MkKeyModifiers::NONE;
    if key.modifiers.contains(KeyModifiers::SHIFT) {
        mods.insert(MkKeyModifiers::SHIFT);
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        mods.insert(MkKeyModifiers::CONTROL);
    }
    if key.modifiers.contains(KeyModifiers::ALT) {
        mods.insert(MkKeyModifiers::ALT);
    }
    Some(TerminalKey::from(MkKeyEvent::new(code, mods)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modalkit_vim_supports_insert_motions_text_objects_and_command_bar() {
        let mut vim = VimEngine::new();
        assert!(vim.is_normal_mode());

        // Enter insert and type text
        vim.enter_insert();
        assert!(vim.is_insert_mode());
        for c in "hello world".chars() {
            vim.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert_eq!(vim.get_text(), "hello world");

        // Esc -> Normal, `dw` at start deletes "hello "
        vim.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(vim.is_normal_mode());
        vim.handle_key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE));
        vim.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        vim.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
        assert_eq!(vim.get_text(), "world");

        // Undo restores "hello world"
        vim.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE));
        assert_eq!(vim.get_text(), "hello world");

        // Pressing `:` in Normal mode triggers bottom Ex command bar
        let out = vim.handle_key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE));
        assert_eq!(out, VimOutcome::OpenCommandBar);
        assert!(vim.is_normal_mode());

        // Non-ASCII characters in Normal mode must not insert text
        vim.handle_key(KeyEvent::new(KeyCode::Char('你'), KeyModifiers::NONE));
        assert_eq!(vim.get_text(), "hello world");

        // Pressing `/` (search) or `d` (pending op) must not trap `i` from entering Insert
        vim.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        assert!(vim.is_normal_mode());
        vim.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        vim.force_normal();
        vim.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        assert!(vim.is_insert_mode());
        vim.handle_key(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE));
        assert!(vim.get_text().contains('!'));
    }
}
