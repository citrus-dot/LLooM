//! Lightweight, zero-dependency syntax highlighter for Markdown code blocks.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

struct SyntaxColors {
    keyword: Color,
    ty: Color,
    string: Color,
    number: Color,
    comment: Color,
    func: Color,
    text: Color,
    punct: Color,
}

fn syntax_colors() -> SyntaxColors {
    if std::env::var_os("NO_COLOR").is_some() {
        return SyntaxColors {
            keyword: Color::Reset,
            ty: Color::Reset,
            string: Color::Reset,
            number: Color::Reset,
            comment: Color::DarkGray,
            func: Color::Reset,
            text: Color::Reset,
            punct: Color::Reset,
        };
    }
    SyntaxColors {
        keyword: Color::Rgb(187, 154, 247), // Tokyo Night purple
        ty: Color::Rgb(125, 207, 255),      // cyan
        string: Color::Rgb(158, 206, 106),  // green
        number: Color::Rgb(255, 158, 100),  // orange
        comment: Color::Rgb(115, 122, 162), // muted gray
        func: Color::Rgb(122, 162, 247),    // blue
        text: Color::Rgb(220, 224, 240),    // foreground
        punct: Color::Rgb(137, 221, 255),   // light cyan
    }
}

/// Highlight a single line of code with 2-space left indent and no box borders.
pub fn highlight_code_line(raw: &str, lang: &str) -> Line<'static> {
    let colors = syntax_colors();
    let lang = lang.trim().to_ascii_lowercase();
    let mut spans: Vec<Span<'static>> = vec![Span::raw("  ".to_string())];

    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let hash_comment = matches!(
        lang.as_str(),
        "py" | "python" | "sh" | "bash" | "zsh" | "shell" | "yaml" | "yml" | "toml" | "rb" | "ruby"
    );
    let dash_comment = matches!(lang.as_str(), "sql" | "lua" | "haskell");

    while i < len {
        // Line comments: //, #, --
        if (bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'/')
            || (hash_comment && bytes[i] == b'#')
            || (dash_comment && bytes[i] == b'-' && i + 1 < len && bytes[i + 1] == b'-')
        {
            spans.push(Span::styled(
                raw[i..].to_string(),
                Style::default()
                    .fg(colors.comment)
                    .add_modifier(Modifier::ITALIC),
            ));
            break;
        }

        // Block comment on single line: /* ... */
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let end = raw[i + 2..]
                .find("*/")
                .map(|off| i + 2 + off + 2)
                .unwrap_or(len);
            spans.push(Span::styled(
                raw[i..end].to_string(),
                Style::default()
                    .fg(colors.comment)
                    .add_modifier(Modifier::ITALIC),
            ));
            i = end;
            continue;
        }

        // Strings: "...", '...', `...`
        if matches!(bytes[i], b'"' | b'\'' | b'`') {
            // Avoid treating Rust lifetimes like `'a` as single-quoted strings.
            if bytes[i] == b'\''
                && matches!(lang.as_str(), "rs" | "rust" | "")
                && i + 1 < len
                && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_')
                && (i + 2 >= len || bytes[i + 2] != b'\'')
            {
                let start = i;
                i += 1;
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                spans.push(Span::styled(
                    raw[start..i].to_string(),
                    Style::default().fg(colors.ty),
                ));
                continue;
            }
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            // JSON keys ("key":) get distinct cyan color.
            let is_json_key = quote == b'"'
                && matches!(lang.as_str(), "json" | "jsonc")
                && raw[i..].trim_start().starts_with(':');
            let style = if is_json_key {
                Style::default().fg(colors.ty)
            } else {
                Style::default().fg(colors.string)
            };
            spans.push(Span::styled(raw[start..i].to_string(), style));
            continue;
        }

        // Numbers
        if bytes[i].is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
            {
                i += 1;
            }
            spans.push(Span::styled(
                raw[start..i].to_string(),
                Style::default().fg(colors.number),
            ));
            continue;
        }

        // Identifiers / keywords / types / macros / function calls
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &raw[start..i];
            // Rust macro invocation (e.g., println!)
            if i < len && bytes[i] == b'!' && matches!(lang.as_str(), "rs" | "rust" | "") {
                i += 1;
                spans.push(Span::styled(
                    raw[start..i].to_string(),
                    Style::default().fg(colors.ty),
                ));
                continue;
            }
            let style = if is_keyword(ident, &lang) {
                Style::default()
                    .fg(colors.keyword)
                    .add_modifier(Modifier::BOLD)
            } else if is_literal_const(ident) {
                Style::default().fg(colors.number)
            } else if ident
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
                && ident.chars().any(|c| c.is_ascii_lowercase())
            {
                Style::default().fg(colors.ty)
            } else if i < len && bytes[i] == b'(' {
                Style::default().fg(colors.func)
            } else {
                Style::default().fg(colors.text)
            };
            spans.push(Span::styled(ident.to_string(), style));
            continue;
        }

        // Punctuation & non-ASCII text
        let ch = raw[i..].chars().next().unwrap();
        let next = i + ch.len_utf8();
        let style = if matches!(
            ch,
            '(' | ')' | '{' | '}' | '[' | ']' | ':' | ';' | ',' | '=' | '+' | '-' | '*' | '/' | '<' | '>' | '&' | '|' | '!' | '.'
        ) {
            Style::default().fg(colors.punct)
        } else {
            Style::default().fg(colors.text)
        };
        spans.push(Span::styled(raw[i..next].to_string(), style));
        i = next;
    }

    Line::from(spans)
}

fn is_literal_const(word: &str) -> bool {
    matches!(
        word,
        "true" | "false" | "True" | "False" | "None" | "null" | "nil" | "undefined" | "self" | "Self" | "this"
    )
}

fn is_keyword(word: &str, lang: &str) -> bool {
    let common = matches!(
        word,
        "if" | "else"
            | "for"
            | "while"
            | "return"
            | "break"
            | "continue"
            | "in"
            | "as"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "new"
            | "switch"
            | "case"
            | "default"
            | "async"
            | "await"
            | "import"
            | "export"
            | "from"
            | "class"
            | "struct"
            | "enum"
            | "type"
            | "const"
            | "let"
            | "var"
            | "static"
            | "public"
            | "private"
            | "void"
    );
    if common {
        return true;
    }
    match lang {
        "rs" | "rust" => matches!(
            word,
            "fn" | "mut"
                | "pub"
                | "impl"
                | "trait"
                | "match"
                | "loop"
                | "use"
                | "mod"
                | "crate"
                | "super"
                | "where"
                | "move"
                | "ref"
                | "unsafe"
                | "extern"
                | "dyn"
        ),
        "py" | "python" => matches!(
            word,
            "def" | "elif"
                | "pass"
                | "lambda"
                | "with"
                | "yield"
                | "and"
                | "or"
                | "not"
                | "is"
                | "except"
                | "raise"
                | "global"
                | "nonlocal"
                | "assert"
                | "del"
        ),
        "js" | "ts" | "jsx" | "tsx" | "javascript" | "typescript" => matches!(
            word,
            "function" | "interface" | "extends" | "implements" | "typeof" | "instanceof" | "of" | "readonly"
        ),
        "go" | "golang" => matches!(
            word,
            "func" | "package" | "go" | "defer" | "chan" | "select" | "range" | "map" | "interface"
        ),
        "sh" | "bash" | "zsh" | "shell" => matches!(
            word,
            "then" | "fi" | "do" | "done" | "elif" | "esac" | "function" | "local" | "echo" | "exit"
        ),
        "sql" => matches!(
            word.to_ascii_uppercase().as_str(),
            "SELECT"
                | "FROM"
                | "WHERE"
                | "INSERT"
                | "INTO"
                | "VALUES"
                | "UPDATE"
                | "SET"
                | "DELETE"
                | "CREATE"
                | "TABLE"
                | "INDEX"
                | "JOIN"
                | "LEFT"
                | "RIGHT"
                | "INNER"
                | "ON"
                | "GROUP"
                | "ORDER"
                | "BY"
                | "LIMIT"
                | "AND"
                | "OR"
                | "NOT"
                | "NULL"
                | "PRIMARY"
                | "KEY"
        ),
        _ => matches!(
            word,
            "fn" | "mut" | "pub" | "impl" | "match" | "use" | "def" | "function" | "func"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust_and_python_without_borders() {
        let line = highlight_code_line("pub fn main() { println!(\"hi\"); // ok", "rust");
        let full: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(full, "  pub fn main() { println!(\"hi\"); // ok");
        assert!(!full.contains('│'));
        assert!(!full.contains('┌'));

        let py = highlight_code_line("def add(x, y): return x + 1 # sum", "python");
        let py_full: String = py.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(py_full, "  def add(x, y): return x + 1 # sum");
    }
}
