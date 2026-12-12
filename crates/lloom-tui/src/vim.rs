//! Full `modalkit`-backed Vim engine aligned with `iamb` (Editor, Scroll, Window focus, Search, Ex bar).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use modalkit::actions::{Action, CommandBarAction, Editable, WindowAction};
use modalkit::crossterm::event::{
    KeyCode as MkKeyCode, KeyEvent as MkKeyEvent, KeyModifiers as MkKeyModifiers,
};
use modalkit::editing::application::EmptyInfo;
use modalkit::editing::buffer::{CursorGroupId, EditBuffer};
use modalkit::editing::context::Resolve;
use modalkit::editing::cursor::Cursor;
use modalkit::editing::key::KeyManager;
use modalkit::editing::store::Store;
use modalkit::env::vim::keybindings::default_vim_keys;
use modalkit::key::TerminalKey;
use modalkit::keybindings::BindingMachine;
use modalkit::prelude::{
    CommandType, FocusChange, MoveDir1D, MoveDir2D, RepeatType, ScrollSize, ScrollStyle,
    ViewportContext,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollDelta {
    Up(usize),
    Down(usize),
    HalfPageUp(usize),
    HalfPageDown(usize),
    PageUp(usize),
    PageDown(usize),
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowFocusDir {
    Up,
    Down,
    Toggle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VimEffect {
    /// Open bottom `:` Ex command bar.
    OpenCommandBar,
    /// Open bottom `/` or `?` transcript search bar.
    OpenSearchBar { reverse: bool },
    /// Jump to next/previous search match (`n` / `N`).
    SearchNext { reverse: bool, count: usize },
    /// Scroll the transcript viewport (`<C-u>`, `<C-d>`, `<C-f>`, `<C-b>`, `<C-e>`, `<C-y>`).
    Scroll(ScrollDelta),
    /// Switch focus between Transcript and Composer (`<C-w>k`, `<C-w>j`, `<C-w>w`, `<C-w>p`).
    FocusWindow(WindowFocusDir),
    /// Redraw screen (`<C-l>`).
    Redraw,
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

    pub fn enter_insert(&mut self) {
        if self.is_normal_mode() {
            let _ = self.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        }
    }

    /// Always send `Esc` to `modalkit` so any pending sub-mode cleanly resets back to Normal.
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
        if !self.is_normal_mode() {
            self.bindings.input_key(esc);
            while self.bindings.pop().is_some() {}
        }
    }

    pub fn insert_paste(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        if self.is_normal_mode() {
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

    pub fn insert_newline(&mut self) {
        if self.is_normal_mode() {
            self.enter_insert();
        }
        let _ = self.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Vec<VimEffect> {
        if self.is_normal_mode() {
            if let KeyCode::Char(c) = key.code {
                if !c.is_ascii() {
                    return Vec::new();
                }
            }
        }
        let Some(tk) = to_terminal_key(key) else {
            return Vec::new();
        };
        let was_normal = self.is_normal_mode();
        self.bindings.input_key(tk);
        let mut effects = Vec::new();
        let mut reset_to_normal = false;

        while let Some((act, ctx)) = self.bindings.pop() {
            match act {
                Action::Editor(ed) => {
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
                Action::Scroll(style) => {
                    if let Some(delta) = map_scroll_style(&style, &ctx) {
                        effects.push(VimEffect::Scroll(delta));
                    }
                }
                Action::Window(WindowAction::Focus(fc)) => {
                    if let Some(dir) = map_window_focus(&fc) {
                        effects.push(VimEffect::FocusWindow(dir));
                    }
                }
                Action::Search(dir, count) => {
                    let n = ctx.resolve(&count).max(1);
                    let reverse = matches!(dir, modalkit::prelude::MoveDirMod::Flip);
                    effects.push(VimEffect::SearchNext { reverse, count: n });
                }
                Action::CommandBar(CommandBarAction::Focus(_, cmd_type, _)) => {
                    reset_to_normal = true;
                    match cmd_type {
                        CommandType::Command => effects.push(VimEffect::OpenCommandBar),
                        CommandType::Search => {
                            let reverse = matches!(ctx.get_search_regex_dir(), MoveDir1D::Previous);
                            effects.push(VimEffect::OpenSearchBar { reverse });
                        }
                        _ => {}
                    }
                }
                Action::RedrawScreen => {
                    effects.push(VimEffect::Redraw);
                }
                _ => {
                    let _ = ctx;
                }
            }
        }
        if reset_to_normal {
            self.force_normal();
        }
        effects
    }
}

impl Default for VimEngine {
    fn default() -> Self {
        Self::new()
    }
}

fn map_scroll_style(
    style: &ScrollStyle,
    ctx: &modalkit::editing::context::EditContext,
) -> Option<ScrollDelta> {
    match style {
        ScrollStyle::Direction2D(dir, size, count) => {
            let n = ctx.resolve(count).max(1);
            match (dir, size) {
                (MoveDir2D::Up, ScrollSize::Cell) => Some(ScrollDelta::Up(n)),
                (MoveDir2D::Down, ScrollSize::Cell) => Some(ScrollDelta::Down(n)),
                (MoveDir2D::Up, ScrollSize::HalfPage) => Some(ScrollDelta::HalfPageUp(n)),
                (MoveDir2D::Down, ScrollSize::HalfPage) => Some(ScrollDelta::HalfPageDown(n)),
                (MoveDir2D::Up, ScrollSize::Page) => Some(ScrollDelta::PageUp(n)),
                (MoveDir2D::Down, ScrollSize::Page) => Some(ScrollDelta::PageDown(n)),
                _ => None,
            }
        }
        _ => None,
    }
}

fn map_window_focus(fc: &FocusChange) -> Option<WindowFocusDir> {
    match fc {
        FocusChange::Direction2D(MoveDir2D::Up, _) => Some(WindowFocusDir::Up),
        FocusChange::Direction2D(MoveDir2D::Down, _) => Some(WindowFocusDir::Down),
        FocusChange::Offset(_, _) | FocusChange::PreviouslyFocused => Some(WindowFocusDir::Toggle),
        _ => None,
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
    fn modalkit_vim_dispatches_editor_window_scroll_and_search_actions() {
        let mut vim = VimEngine::new();
        assert!(vim.is_normal_mode());

        // Insert & edit
        vim.enter_insert();
        assert!(vim.is_insert_mode());
        for c in "hello world".chars() {
            vim.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert_eq!(vim.get_text(), "hello world");

        vim.force_normal();
        assert!(vim.is_normal_mode());
        vim.handle_key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE));
        vim.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        vim.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
        assert_eq!(vim.get_text(), "world");

        // Undo
        vim.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE));
        assert_eq!(vim.get_text(), "hello world");

        // `:` opens Ex command bar
        let fx = vim.handle_key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE));
        assert!(fx.contains(&VimEffect::OpenCommandBar));
        assert!(vim.is_normal_mode());

        // `/` opens Search bar without trapping `i`
        let fx_s = vim.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        assert!(fx_s.contains(&VimEffect::OpenSearchBar { reverse: false }));
        assert!(vim.is_normal_mode());

        // `<C-w>k` switches focus up to Transcript
        vim.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        let fx_w = vim.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert!(fx_w.contains(&VimEffect::FocusWindow(WindowFocusDir::Up)));

        // `<C-u>` scrolls half page up
        let fx_u = vim.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert!(fx_u.contains(&VimEffect::Scroll(ScrollDelta::HalfPageUp(1))));

        // `i` still enters Insert cleanly
        vim.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        assert!(vim.is_insert_mode());
    }
}
