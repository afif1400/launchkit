pub mod catalog;
pub mod config;
pub mod fsutil;
mod isprint;
pub mod yaml;

/// Go's `strconv.Quote`, which the engine's messages use for `%q`.
pub fn go_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            _ if isprint::is_print(c) => out.push(c),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            _ if c < ' ' || c == '\x7f' => out.push_str(&format!("\\x{:02x}", c as u32)),
            _ if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
            _ => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push('"');
    out
}

/// Go's `strings.ToLower`, which maps each character on its own: `İ` is
/// `i`, where Rust's `to_lowercase` gives `i` and a combining dot.
// ponytail: Rust's case tables are a newer Unicode than Go's 15.0.0, so a
// character with a case added since then lowers here and not in Go.
pub fn go_to_lower(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{130}' => 'i',
            _ => c.to_lowercase().next().unwrap_or(c),
        })
        .collect()
}

/// Go's `output.Sanitize`: drops terminal control characters, newlines
/// included, keeping tabs.
pub fn sanitize(s: &str) -> String {
    s.chars().filter(|&c| !is_terminal_control(c)).collect()
}

/// Go's `output.SanitizeLines`: `sanitize` that keeps newlines.
pub fn sanitize_lines(s: &str) -> String {
    s.chars()
        .filter(|&c| c == '\n' || !is_terminal_control(c))
        .collect()
}

fn is_terminal_control(c: char) -> bool {
    c != '\t' && (c < ' ' || ('\x7f'..='\u{9f}').contains(&c))
}
