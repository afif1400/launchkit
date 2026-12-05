//! yaml.v3's tag resolution (resolve.go) for the scalars a config holds,
//! with the parts of Go's strconv and time.Parse it relies on.
//!
//! Translated to Rust from gopkg.in/yaml.v3 v3.0.1 resolve.go, Copyright (c)
//! 2011-2019 Canonical Ltd, under the Apache License 2.0 in LICENSE-yaml at
//! the repository root. Modified: translated to Rust, returning only the tag
//! and the value kinds the config needs, with comments pruned. The strconv
//! and time parsing follows Go 1.26.11, under LICENSE-go. `// PORT:` marks
//! each deliberate departure from Go.

/// What yaml.v3 resolves a scalar to, as far as the config can tell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resolved {
    Null,
    Bool(bool),
    /// A string, or a value under a tag yaml.v3 does not resolve.
    Str,
    /// An integer that fits an int64.
    Int,
    /// An integer that fits only a uint64.
    Uint,
    Float,
    Timestamp,
}

impl Resolved {
    fn tag(self) -> &'static str {
        match self {
            Resolved::Null => "!!null",
            Resolved::Bool(_) => "!!bool",
            Resolved::Str => "!!str",
            Resolved::Int | Resolved::Uint => "!!int",
            Resolved::Float => "!!float",
            Resolved::Timestamp => "!!timestamp",
        }
    }
}

pub fn plain_tag(value: &str) -> &'static str {
    resolve_plain("", value).tag()
}

/// yaml.v3's `resolve`. An explicit tag the value does not fit is fatal;
/// `!!float` takes an integer only when it fits an int64.
pub fn resolve(tag: &str, value: &str) -> Result<Resolved, String> {
    if !matches!(
        tag,
        "" | "!!str" | "!!bool" | "!!int" | "!!float" | "!!null" | "!!timestamp"
    ) {
        return Ok(Resolved::Str);
    }
    let resolved = resolve_plain(tag, value);
    let rtag = resolved.tag();
    if tag.is_empty() || tag == rtag || tag == "!!str" {
        return Ok(resolved);
    }
    if tag == "!!float" && resolved == Resolved::Int {
        return Ok(Resolved::Float);
    }
    Err(format!("yaml: cannot decode {rtag} `{value}` as a {tag}"))
}

fn resolve_plain(tag: &str, value: &str) -> Resolved {
    let hint = match value.as_bytes().first() {
        None => b'N',
        Some(b'+' | b'-') => b'S',
        Some(b'0'..=b'9') => b'D',
        Some(b'y' | b'Y' | b'n' | b'N' | b't' | b'T' | b'f' | b'F' | b'o' | b'O' | b'~') => b'M',
        Some(b'.') => b'.',
        Some(_) => 0,
    };
    if hint == 0 || tag == "!!str" {
        return Resolved::Str;
    }
    match value {
        "true" | "True" | "TRUE" => return Resolved::Bool(true),
        "false" | "False" | "FALSE" => return Resolved::Bool(false),
        "" | "~" | "null" | "Null" | "NULL" => return Resolved::Null,
        ".nan" | ".NaN" | ".NAN" | ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF"
        | "-.inf" | "-.Inf" | "-.INF" => return Resolved::Float,
        _ => {}
    }
    let int = |s: &str, base: u32| {
        if parse_int(s, base) {
            Some(Resolved::Int)
        } else {
            parse_uint(s, base).map(|_| Resolved::Uint)
        }
    };
    match hint {
        b'.' if parse_float(value) => Resolved::Float,
        b'D' | b'S' => {
            if (tag.is_empty() || tag == "!!timestamp") && is_timestamp(value) {
                return Resolved::Timestamp;
            }
            let plain = value.replace('_', "");
            if let Some(resolved) = int(&plain, 0) {
                return resolved;
            }
            if is_yaml_float(&plain) && parse_float(&plain) {
                return Resolved::Float;
            }
            if let Some(digits) = plain.strip_prefix("0b") {
                if let Some(resolved) = int(digits, 2) {
                    return resolved;
                }
            } else if let Some(digits) = plain.strip_prefix("-0b") {
                if parse_int(&format!("-{digits}"), 2) {
                    return Resolved::Int;
                }
            }
            if let Some(digits) = plain.strip_prefix("0o") {
                if let Some(resolved) = int(digits, 8) {
                    return resolved;
                }
            } else if let Some(digits) = plain.strip_prefix("-0o") {
                if parse_int(&format!("-{digits}"), 8) {
                    return Resolved::Int;
                }
            }
            Resolved::Str
        }
        _ => Resolved::Str,
    }
}

/// Go's `strconv.ParseUint(s, base, 64)`. Base 0 reads the `0x`, `0o`,
/// `0b` and leading-`0` prefixes. `s` has no underscores.
fn parse_uint(s: &str, base: u32) -> Option<u64> {
    let (base, digits) = match (base, s.as_bytes()) {
        (_, []) => return None,
        (0, [b'0', p, _, ..]) if matches!(p.to_ascii_lowercase(), b'b' | b'o' | b'x') => {
            let base = match p.to_ascii_lowercase() {
                b'b' => 2,
                b'o' => 8,
                _ => 16,
            };
            (base, &s[2..])
        }
        (0, [b'0', ..]) => (8, &s[1..]),
        (0, _) => (10, s),
        (base, _) => (base, s),
    };
    if !digits.chars().all(|c| c.is_digit(base)) {
        return None;
    }
    if digits.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(digits, base).ok()
}

/// Go's `strconv.ParseInt(s, base, 64)` succeeds.
fn parse_int(s: &str, base: u32) -> bool {
    let (negative, unsigned) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    parse_uint(unsigned, base).is_some_and(|v| {
        if negative {
            v <= 1 << 63
        } else {
            v <= i64::MAX as u64
        }
    })
}

/// Go's `strconv.ParseFloat(s, 64)` succeeds, for the decimal forms resolve
/// hands it: a leading `.`, or a match of `is_yaml_float`.
// PORT: Go also reads hex floats, `inf` and `nan`; resolve never passes them.
fn parse_float(s: &str) -> bool {
    if s.contains('_') && !underscores_ok(s) {
        return false;
    }
    let plain = s.replace('_', "");
    let body = plain.strip_prefix(['+', '-']).unwrap_or(&plain);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(i) => (&body[..i], Some(&body[i + 1..])),
        None => (body, None),
    };
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    let mantissa_ok = match mantissa.split_once('.') {
        Some((int, frac)) => digits(int) && digits(frac) && int.len() + frac.len() > 0,
        None => !mantissa.is_empty() && digits(mantissa),
    };
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && digits(e)
    });
    mantissa_ok && exponent_ok && plain.parse::<f64>().is_ok_and(f64::is_finite)
}

/// Go's `strconv.underscoreOK` for base 10: each `_` sits between digits.
fn underscores_ok(s: &str) -> bool {
    let s = s.strip_prefix(['+', '-']).unwrap_or(s);
    let mut saw = b'^';
    for b in s.bytes() {
        if b.is_ascii_digit() {
            saw = b'0';
        } else if b == b'_' {
            if saw != b'0' {
                return false;
            }
            saw = b'_';
        } else if saw == b'_' {
            return false;
        } else {
            saw = b'!';
        }
    }
    saw != b'_'
}

/// `^[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?$`
fn is_yaml_float(s: &str) -> bool {
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    let digits = |t: &str| t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (mantissa, exponent) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    let mantissa_ok = match mantissa.split_once('.') {
        Some(("", frac)) => !frac.is_empty() && digits(frac) == frac.len(),
        Some((int, frac)) => digits(int) == int.len() && digits(frac) == frac.len(),
        None => !mantissa.is_empty() && digits(mantissa) == mantissa.len(),
    };
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['-', '+']).unwrap_or(e);
        !e.is_empty() && digits(e) == e.len()
    });
    mantissa_ok && exponent_ok
}

/// One piece of a Go time layout, as `time.Parse` reads it.
#[derive(Clone, Copy)]
enum Chunk {
    Lit(&'static [u8]),
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Fraction,
    Zone,
}

use Chunk::{Day, Fraction, Hour, Lit, Minute, Month, Second, Year, Zone};

/// yaml.v3's `allowedTimestampFormats`.
const LAYOUTS: [&[Chunk]; 4] = [
    // 2006-1-2T15:4:5.999999999Z07:00
    &[
        Year,
        Lit(b"-"),
        Month,
        Lit(b"-"),
        Day,
        Lit(b"T"),
        Hour,
        Lit(b":"),
        Minute,
        Lit(b":"),
        Second,
        Fraction,
        Zone,
    ],
    // 2006-1-2t15:4:5.999999999Z07:00
    &[
        Year,
        Lit(b"-"),
        Month,
        Lit(b"-"),
        Day,
        Lit(b"t"),
        Hour,
        Lit(b":"),
        Minute,
        Lit(b":"),
        Second,
        Fraction,
        Zone,
    ],
    // 2006-1-2 15:4:5.999999999
    &[
        Year,
        Lit(b"-"),
        Month,
        Lit(b"-"),
        Day,
        Lit(b" "),
        Hour,
        Lit(b":"),
        Minute,
        Lit(b":"),
        Second,
        Fraction,
    ],
    // 2006-1-2
    &[Year, Lit(b"-"), Month, Lit(b"-"), Day],
];

/// yaml.v3's `parseTimestamp`: `YYYY-` and then one of the layouts.
fn is_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    let year_digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
    year_digits == 4
        && b.get(4) == Some(&b'-')
        && LAYOUTS.iter().any(|layout| time_parse(layout, b))
}

/// Go's `getnum`: one or two digits, or exactly two when `fixed`.
fn getnum(s: &[u8], fixed: bool) -> Option<(u32, &[u8])> {
    let digit = |i: usize| {
        s.get(i)
            .filter(|c| c.is_ascii_digit())
            .map(|c| u32::from(c - b'0'))
    };
    let first = digit(0)?;
    match digit(1) {
        Some(second) => Some((first * 10 + second, &s[2..])),
        None if fixed => None,
        None => Some((first, &s[1..])),
    }
}

/// Go's `skip`: a space in the layout matches any run of spaces.
fn skip<'a>(mut value: &'a [u8], mut prefix: &[u8]) -> Option<&'a [u8]> {
    let cut = |s: &'a [u8]| &s[s.iter().take_while(|&&c| c == b' ').count()..];
    while let Some(&p) = prefix.first() {
        if p == b' ' {
            if value.first().is_some_and(|&c| c != b' ') {
                return None;
            }
            prefix = &prefix[prefix.iter().take_while(|&&c| c == b' ').count()..];
            value = cut(value);
            continue;
        }
        if value.first() != Some(&p) {
            return None;
        }
        prefix = &prefix[1..];
        value = &value[1..];
    }
    Some(value)
}

/// Go's `time.Parse` succeeds on `value` with `layout`.
fn time_parse(layout: &[Chunk], mut value: &[u8]) -> bool {
    let (mut year, mut month, mut day) = (0, 0, 0);
    for &chunk in layout {
        let rest = match chunk {
            Lit(prefix) => skip(value, prefix),
            Year => {
                let digits = value.get(..4).filter(|d| d.iter().all(u8::is_ascii_digit));
                digits.map(|d| {
                    year = d.iter().fold(0, |n, &c| n * 10 + u32::from(c - b'0'));
                    &value[4..]
                })
            }
            Month => getnum(value, false)
                .filter(|&(m, _)| (1..=12).contains(&m))
                .map(|(m, rest)| {
                    month = m;
                    rest
                }),
            Day => getnum(value, false).map(|(d, rest)| {
                day = d;
                rest
            }),
            Hour => getnum(value, false)
                .filter(|&(h, _)| h < 24)
                .map(|(_, rest)| rest),
            Minute | Second => getnum(value, false)
                .filter(|&(n, _)| n < 60)
                .map(|(_, rest)| rest),
            Fraction => match value {
                [b'.' | b',', d, ..] if d.is_ascii_digit() => {
                    let n = value[1..].iter().take_while(|c| c.is_ascii_digit()).count();
                    Some(&value[1 + n..])
                }
                _ => Some(value),
            },
            Zone => match value {
                [b'Z', rest @ ..] => Some(rest),
                _ => zone(value),
            },
        };
        match rest {
            Some(rest) => value = rest,
            None => return false,
        }
    }
    value.is_empty() && day >= 1 && day <= days_in(month, year)
}

/// Go's numeric `Z07:00` zone: sign, two-digit hours up to 24, a colon and
/// two-digit minutes up to 60.
fn zone(value: &[u8]) -> Option<&[u8]> {
    if value.len() < 6 || value[3] != b':' {
        return None;
    }
    let (hours, _) = getnum(&value[1..3], true)?;
    let (minutes, _) = getnum(&value[4..6], true)?;
    (matches!(value[0], b'+' | b'-') && hours <= 24 && minutes <= 60).then_some(&value[6..])
}

fn days_in(month: u32, year: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => 0,
    }
}

/// Go's `base64.StdEncoding.DecodeString`, which skips line breaks.
pub fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = s.bytes().filter(|b| !matches!(b, b'\r' | b'\n')).collect();
    if !clean.len().is_multiple_of(4) {
        return None;
    }
    let sextet = |b: u8| match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let quads = clean.len() / 4;
    let mut out = Vec::with_capacity(quads * 3);
    for (i, quad) in clean.chunks(4).enumerate() {
        let pad = quad.iter().rev().take_while(|&&b| b == b'=').count();
        if pad > 2 || (pad > 0 && i + 1 != quads) {
            return None;
        }
        let mut bits = 0u32;
        for &b in &quad[..4 - pad] {
            bits = bits << 6 | u32::from(sextet(b)?);
        }
        bits <<= 6 * pad;
        out.extend_from_slice(&bits.to_be_bytes()[1..4 - pad]);
    }
    Some(out)
}
