pub mod catalog;
pub mod config;
pub mod fsutil;
mod isprint;
pub mod yaml;

use std::sync::Arc;

/// A Go `string`: bytes that are usually UTF-8. A `!!binary` value in the
/// config can decode to any bytes, and Go keeps them as they are. Clones
/// share the bytes, so every use of an alias holds one copy.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GoString(Arc<[u8]>);

impl GoString {
    pub fn as_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.0).ok()
    }
}

impl std::ops::Deref for GoString {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl AsRef<[u8]> for GoString {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl From<&[u8]> for GoString {
    fn from(s: &[u8]) -> Self {
        GoString(s.into())
    }
}

impl From<Vec<u8>> for GoString {
    fn from(s: Vec<u8>) -> Self {
        GoString(s.into())
    }
}

impl From<&str> for GoString {
    fn from(s: &str) -> Self {
        s.as_bytes().into()
    }
}

impl From<String> for GoString {
    fn from(s: String) -> Self {
        s.into_bytes().into()
    }
}

impl PartialEq<&str> for GoString {
    fn eq(&self, other: &&str) -> bool {
        *self.0 == *other.as_bytes()
    }
}

impl std::fmt::Debug for GoString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&go_quote(self))
    }
}

/// The text each capped list of errors or notes keeps.
pub const MAX_LIST_TEXT: usize = 1 << 20;

/// A list's text so far, which keeps each message until the kept text
/// reaches `MAX_LIST_TEXT` (the message that crosses it is kept) and then
/// counts the rest.
// PORT: Go writes every message, so an 8 MiB file can ask for hundreds of
// megabytes of errors or notes.
#[derive(Default)]
pub struct TextCap {
    bytes: usize,
    pub left_out: u64,
}

impl TextCap {
    pub fn is_full(&self) -> bool {
        self.bytes >= MAX_LIST_TEXT
    }

    /// The message `build` makes, built only while the list has room.
    pub fn keep(&mut self, build: impl FnOnce() -> String) -> Option<String> {
        if self.is_full() {
            self.left_out += 1;
            return None;
        }
        let msg = build();
        self.bytes += msg.len();
        Some(msg)
    }
}

/// Go's `strconv.Quote`, which the engine's messages use for `%q`. A byte
/// that is not part of valid UTF-8 prints as `\xNN`.
pub fn go_quote(s: impl AsRef<[u8]>) -> String {
    let mut out = String::with_capacity(s.as_ref().len() + 2);
    out.push('"');
    for chunk in s.as_ref().utf8_chunks() {
        for c in chunk.valid().chars() {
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
        for b in chunk.invalid() {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    out.push('"');
    out
}

/// Go's `strings.ToLower`, which maps each character on its own: `İ` is
/// `i`, where Rust's `to_lowercase` gives `i` and a combining dot. Each
/// byte that is not valid UTF-8 becomes U+FFFD, as Go's `strings.Map` does.
// PORT: Rust's case tables are a newer Unicode than Go's 15.0.0, so a
// character with a case added since then lowers here and not in Go.
pub fn go_to_lower(s: impl AsRef<[u8]>) -> String {
    let mut out = String::with_capacity(s.as_ref().len());
    for chunk in s.as_ref().utf8_chunks() {
        out.extend(chunk.valid().chars().map(|c| match c {
            '\u{130}' => 'i',
            _ => c.to_lowercase().next().unwrap_or(c),
        }));
        out.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    out
}

/// Go's `strings.TrimSpace`. Bytes that are not valid UTF-8 are not space.
pub fn go_trim_space(s: &[u8]) -> &[u8] {
    let mut start = 0;
    for chunk in s.utf8_chunks() {
        let valid = chunk.valid();
        let kept = valid.trim_start();
        start += valid.len() - kept.len();
        if !kept.is_empty() || !chunk.invalid().is_empty() {
            break;
        }
    }
    let s = &s[start..];
    let end = match s.utf8_chunks().last() {
        Some(chunk) if chunk.invalid().is_empty() => {
            s.len() - (chunk.valid().len() - chunk.valid().trim_end().len())
        }
        _ => s.len(),
    };
    &s[..end]
}

/// The text of `s` without its invalid UTF-8 bytes.
pub fn valid_text(s: &[u8]) -> String {
    s.utf8_chunks().map(|chunk| chunk.valid()).collect()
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
