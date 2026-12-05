pub mod catalog;
pub mod config;
pub mod fsutil;
pub mod yaml;

/// Go's `strconv.Quote`, which the engine's messages use for `%q`.
pub fn go_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            _ if is_go_printable(c) => out.push(c),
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

// ponytail: Go's unicode.IsPrint also rejects unassigned code points; this
// approximation knows only controls, spaces, format and private-use ranges.
fn is_go_printable(c: char) -> bool {
    if c == ' ' {
        return true;
    }
    let u = c as u32;
    let format_or_private = matches!(u,
        0xad | 0x600..=0x605 | 0x61c | 0x6dd | 0x70f | 0x180e | 0x200b..=0x200f
        | 0x202a..=0x202e | 0x2060..=0x2064 | 0x2066..=0x206f | 0xfeff | 0xfff9..=0xfffb
        | 0xe000..=0xf8ff | 0xe0001 | 0xe0020..=0xe007f | 0xf0000..);
    !c.is_control() && !c.is_whitespace() && !format_or_private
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
