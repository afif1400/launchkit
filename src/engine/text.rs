//! Go string semantics the port depends on: Go regexp syntax on raw bytes,
//! strings.TrimSpace, strings.ToLower, and the comment/string helpers from
//! engine/internal/checks/checks.go and strings.go.

use regex::bytes::Regex;

/// Compiles a Go regexp so it matches like Go's on arbitrary bytes.
///
/// Go's `\w`, `\s` and `\b` are ASCII-only; the regex crate's are Unicode.
/// Go's `.` and negated classes also match a single invalid UTF-8 byte (as
/// U+FFFD); a Unicode-mode `regex::bytes` pattern does not. Unicode mode stays
/// on so `(?i)` folds like Go's (k/K/U+212A, s/S/U+017F).
pub fn go_re(pat: &str) -> Regex {
    const HIGH: &str = r"(?-u:[\x80-\xFF])";
    let mut out = String::new();
    let mut it = pat.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                let n = it.next().expect("dangling escape");
                match n {
                    'd' => out.push_str("[0-9]"),
                    'w' => out.push_str("[0-9A-Za-z_]"),
                    's' => out.push_str(r"[\t\n\f\r ]"),
                    'b' => out.push_str(r"(?-u:\b)"),
                    _ => {
                        out.push('\\');
                        out.push(n);
                    }
                }
            }
            '.' => out.push_str(&format!("(?:.|{HIGH})")),
            '[' => {
                let negated = it.peek() == Some(&'^');
                if negated {
                    it.next();
                }
                let mut body = String::new();
                loop {
                    let c = it.next().expect("unterminated class");
                    match c {
                        ']' => break,
                        '\\' => match it.next().expect("dangling escape") {
                            'd' => body.push_str("0-9"),
                            'w' => body.push_str("0-9A-Za-z_"),
                            's' => body.push_str(r"\t\n\f\r "),
                            n => {
                                body.push('\\');
                                body.push(n);
                            }
                        },
                        _ => body.push(c),
                    }
                }
                if negated {
                    out.push_str(&format!("(?:[^{body}]|{HIGH})"));
                } else {
                    out.push_str(&format!("[{body}]"));
                }
            }
            _ => out.push(c),
        }
    }
    Regex::new(&out).unwrap_or_else(|e| panic!("{pat}: {e}"))
}

/// utf8.DecodeRune: the rune at the start of s and its width, or
/// (None, 1) for an invalid byte (Go's RuneError, width 1).
pub fn decode_rune(s: &[u8]) -> (Option<char>, usize) {
    for n in 1..=s.len().min(4) {
        if let Ok(v) = std::str::from_utf8(&s[..n]) {
            return (v.chars().next(), n);
        }
    }
    (None, 1)
}

fn decode_last_rune(s: &[u8]) -> (Option<char>, usize) {
    for n in 1..=s.len().min(4) {
        if let Ok(v) = std::str::from_utf8(&s[s.len() - n..]) {
            return (v.chars().next(), n);
        }
    }
    (None, 1)
}

/// strings.TrimSpace (unicode.IsSpace, which is the White_Space property).
pub fn trim_space(mut s: &[u8]) -> &[u8] {
    while !s.is_empty() {
        match decode_rune(s) {
            (Some(c), n) if c.is_whitespace() => s = &s[n..],
            _ => break,
        }
    }
    while !s.is_empty() {
        match decode_last_rune(s) {
            (Some(c), n) if c.is_whitespace() => s = &s[..s.len() - n],
            _ => break,
        }
    }
    s
}

pub fn trim_left_blank(s: &[u8]) -> &[u8] {
    let i = s
        .iter()
        .position(|&b| b != b' ' && b != b'\t')
        .unwrap_or(s.len());
    &s[i..]
}

/// strings.ToLower on Go's terms: simple per-rune mapping (İ -> i), and each
/// invalid byte becomes U+FFFD.
pub fn go_lower(s: &[u8]) -> Vec<u8> {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        let (c, n) = decode_rune(&s[i..]);
        out.push(c.map_or('\u{FFFD}', |c| c.to_lowercase().next().unwrap()));
        i += n;
    }
    out.into_bytes()
}

pub fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn replace_all(hay: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(hay.len());
    let mut i = 0;
    while i < hay.len() {
        if hay[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(hay[i]);
            i += 1;
        }
    }
    out
}

pub struct CommentRes {
    single_line: Regex,
    multi_line: Regex,
    html: Regex,
    twig: Regex,
    erb: Regex,
    protocol_relative: Regex,
    leading_block: Regex,
    same_line_block: Regex,
    hash_line: Regex,
}

impl CommentRes {
    pub fn new() -> Self {
        CommentRes {
            single_line: go_re(r"//[^\n]*"),
            multi_line: go_re(r"(?s)/\*.*?\*/"),
            html: go_re(r"(?s)<!--.*?-->"),
            twig: go_re(r"(?s)\{#.*?#\}"),
            erb: go_re(r"(?s)<%#.*?%>"),
            protocol_relative: go_re(r#"([="'])//"#),
            leading_block: go_re(r"(?ms)^[ \t]*/\*.*?\*/"),
            same_line_block: go_re(r"/\*\s[^\n]*?\*/"),
            hash_line: go_re(r"(?m)^\s*#[^{].*$"),
        }
    }

    fn protect_url_slashes(&self, content: &[u8]) -> Vec<u8> {
        let c = replace_all(content, b"://", SCHEME);
        self.protocol_relative
            .replace_all(&c, |caps: &regex::bytes::Captures| {
                [&caps[1], SLASHES].concat()
            })
            .into_owned()
    }

    /// stripCodeComments (checks.go).
    pub fn strip_code_comments(&self, content: &[u8]) -> Vec<u8> {
        let mut c = self.protect_url_slashes(content);
        for re in [
            &self.single_line,
            &self.multi_line,
            &self.html,
            &self.twig,
            &self.erb,
        ] {
            c = re.replace_all(&c, &b""[..]).into_owned();
        }
        restore_url_slashes(&c)
    }

    /// stripComments (checks.go): code comments, then `#` line comments.
    pub fn strip_comments(&self, content: &[u8]) -> Vec<u8> {
        let c = self.strip_code_comments(content);
        self.hash_line.replace_all(&c, &b""[..]).into_owned()
    }

    /// stripSourceComments (service_scan.go). A `/*` counts as a comment
    /// only when it opens a line or closes on the line it opened, so the
    /// glob in `route('/api/*')` does not blank the rest of the file.
    pub fn strip_source_comments(&self, content: &[u8], hash: bool) -> Vec<u8> {
        let mut c = self.protect_url_slashes(content);
        for re in [
            &self.leading_block,
            &self.same_line_block,
            &self.single_line,
            &self.html,
            &self.twig,
            &self.erb,
        ] {
            c = re.replace_all(&c, &b""[..]).into_owned();
        }
        c = restore_url_slashes(&c);
        if hash {
            c = self.hash_line.replace_all(&c, &b""[..]).into_owned();
        }
        c
    }

    /// blankBlockComments (checks.go): blank block comments, keep newlines.
    pub fn blank_block_comments(&self, content: &[u8]) -> Vec<u8> {
        let mut c = self.protect_url_slashes(content);
        for re in [&self.leading_block, &self.html, &self.twig, &self.erb] {
            c = re
                .replace_all(&c, |caps: &regex::bytes::Captures| {
                    vec![b'\n'; caps[0].iter().filter(|&&b| b == b'\n').count()]
                })
                .into_owned();
        }
        restore_url_slashes(&c)
    }
}

const SCHEME: &[u8] = b"\x00launchkit-scheme\x00";
const SLASHES: &[u8] = b"\x00launchkit-slashes\x00";

fn restore_url_slashes(content: &[u8]) -> Vec<u8> {
    replace_all(&replace_all(content, SCHEME, b"://"), SLASHES, b"//")
}

/// maskCodeStrings (strings.go): blank quoted contents, keep positions.
pub fn mask_code_strings(code: &[u8]) -> Vec<u8> {
    let mut out = code.to_vec();
    let mut quote = 0u8;
    let mut escaped = false;
    for b in out.iter_mut() {
        let c = *b;
        if quote != 0 {
            if c != b'\n' {
                *b = b' ';
            }
            if escaped {
                escaped = false;
                continue;
            }
            if c == b'\\' {
                escaped = true;
                continue;
            }
            if c == quote {
                quote = 0;
            }
        } else if c == b'\'' || c == b'"' || c == b'`' {
            quote = c;
            *b = b' ';
        }
    }
    out
}
