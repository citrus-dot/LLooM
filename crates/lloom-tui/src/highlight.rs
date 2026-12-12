//! Syntax highlighting for Markdown code blocks powered by `syntect`.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::sync::OnceLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Theme, ThemeSet};
use syntect::parsing::SyntaxSet;

fn syntax_set() -> &'static SyntaxSet {
    static SS: OnceLock<SyntaxSet> = OnceLock::new();
    SS.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn theme() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(|| {
        let ts = ThemeSet::load_defaults();
        ts.themes
            .get("base16-ocean.dark")
            .or_else(|| ts.themes.values().next())
            .expect("syntect default themes should not be empty")
            .clone()
    })
}

/// Stateful per-code-block highlighter backed by `syntect::easy::HighlightLines`
/// (supports multi-line comments, docstrings, and 50+ built-in languages).
pub struct CodeHighlighter {
    inner: HighlightLines<'static>,
}

impl CodeHighlighter {
    pub fn new(lang: &str) -> Self {
        let ss = syntax_set();
        let token = lang.trim();
        let syntax = if token.is_empty() {
            ss.find_syntax_plain_text()
        } else {
            ss.find_syntax_by_token(token)
                .or_else(|| ss.find_syntax_by_extension(token))
                .or_else(|| ss.find_syntax_by_name(token))
                .unwrap_or_else(|| ss.find_syntax_plain_text())
        };
        Self {
            inner: HighlightLines::new(syntax, theme()),
        }
    }

    pub fn highlight_line(&mut self, raw: &str) -> Line<'static> {
        if std::env::var_os("NO_COLOR").is_some() {
            return Line::from(format!("  {raw}"));
        }
        let ss = syntax_set();
        // syntect's `load_defaults_newlines` expects a trailing newline for accurate state transitions.
        let mut with_nl = String::with_capacity(raw.len() + 1);
        with_nl.push_str(raw);
        with_nl.push('\n');

        let mut spans: Vec<Span<'static>> = vec![Span::raw("  ".to_string())];
        match self.inner.highlight_line(&with_nl, ss) {
            Ok(ranges) => {
                for (style, text) in ranges {
                    let clean = text.trim_end_matches(['\r', '\n']);
                    if clean.is_empty() {
                        continue;
                    }
                    let fg = style.foreground;
                    let mut rt_style = Style::default().fg(Color::Rgb(fg.r, fg.g, fg.b));
                    if style.font_style.contains(FontStyle::BOLD) {
                        rt_style = rt_style.add_modifier(Modifier::BOLD);
                    }
                    if style.font_style.contains(FontStyle::ITALIC) {
                        rt_style = rt_style.add_modifier(Modifier::ITALIC);
                    }
                    if style.font_style.contains(FontStyle::UNDERLINE) {
                        rt_style = rt_style.add_modifier(Modifier::UNDERLINED);
                    }
                    spans.push(Span::styled(clean.to_string(), rt_style));
                }
            }
            Err(_) => {
                spans.push(Span::raw(raw.to_string()));
            }
        }
        Line::from(spans)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntect_highlights_rust_and_python_without_borders() {
        let mut rs = CodeHighlighter::new("rust");
        let line = rs.highlight_line("pub fn main() { println!(\"hi\"); }");
        let full: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(full, "  pub fn main() { println!(\"hi\"); }");
        assert!(line.spans.len() > 2, "expected multiple syntax-colored spans");

        let mut py = CodeHighlighter::new("python");
        let py_line = py.highlight_line("def add(x, y): return x + 1");
        let py_full: String = py_line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(py_full, "  def add(x, y): return x + 1");
    }
}
