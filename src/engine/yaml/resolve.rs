//! yaml.v3's tag resolution (resolve.go) for the scalars a config holds.

#[derive(Debug, PartialEq)]
pub enum Resolved {
    Null,
    Bool(bool),
    /// A string, or a value under a tag yaml.v3 does not resolve.
    Str,
    Other,
}

pub fn plain_tag(value: &str) -> &'static str {
    resolve_plain("", value).0
}

/// yaml.v3's `resolve`. An explicit tag the value does not fit is fatal.
pub fn resolve(tag: &str, value: &str) -> Result<(String, Resolved), String> {
    if !matches!(
        tag,
        "" | "!!str" | "!!bool" | "!!int" | "!!float" | "!!null" | "!!timestamp"
    ) {
        return Ok((tag.to_string(), Resolved::Str));
    }
    let (rtag, resolved) = resolve_plain(tag, value);
    if tag.is_empty() || tag == rtag || tag == "!!str" {
        return Ok((rtag.to_string(), resolved));
    }
    if tag == "!!float" && rtag == "!!int" {
        return Ok((tag.to_string(), Resolved::Other));
    }
    Err(format!("yaml: cannot decode {rtag} `{value}` as a {tag}"))
}

fn resolve_plain(tag: &str, value: &str) -> (&'static str, Resolved) {
    let hint = match value.as_bytes().first() {
        None => b'N',
        Some(b'+' | b'-') => b'S',
        Some(b'0'..=b'9') => b'D',
        Some(b'y' | b'Y' | b'n' | b'N' | b't' | b'T' | b'f' | b'F' | b'o' | b'O' | b'~') => b'M',
        Some(b'.') => b'.',
        Some(_) => 0,
    };
    if hint == 0 || tag == "!!str" {
        return ("!!str", Resolved::Str);
    }
    match value {
        "true" | "True" | "TRUE" => return ("!!bool", Resolved::Bool(true)),
        "false" | "False" | "FALSE" => return ("!!bool", Resolved::Bool(false)),
        "" | "~" | "null" | "Null" | "NULL" => return ("!!null", Resolved::Null),
        ".nan" | ".NaN" | ".NAN" | ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF"
        | "-.inf" | "-.Inf" | "-.INF" => return ("!!float", Resolved::Other),
        _ => {}
    }
    match hint {
        b'.' if value.parse::<f64>().is_ok_and(f64::is_finite) => ("!!float", Resolved::Other),
        b'D' | b'S' => {
            if (tag.is_empty() || tag == "!!timestamp") && is_timestamp(value) {
                return ("!!timestamp", Resolved::Other);
            }
            let plain = value.replace('_', "");
            if is_go_int(&plain) {
                ("!!int", Resolved::Other)
            } else if is_yaml_float(&plain) && plain.parse::<f64>().is_ok_and(f64::is_finite) {
                ("!!float", Resolved::Other)
            } else {
                ("!!str", Resolved::Str)
            }
        }
        _ => ("!!str", Resolved::Str),
    }
}

/// Go's `strconv.ParseInt(s, 0, 64)` or `ParseUint(s, 0, 64)` succeeds.
fn is_go_int(s: &str) -> bool {
    let (sign, digits) = match s.as_bytes().first() {
        Some(b'-') => (Some(true), &s[1..]),
        Some(b'+') => (Some(false), &s[1..]),
        _ => (None, s),
    };
    let b = digits.as_bytes();
    let (radix, body) = match b {
        [b'0', p, _, ..] if p.eq_ignore_ascii_case(&b'x') => (16, &digits[2..]),
        [b'0', p, _, ..] if p.eq_ignore_ascii_case(&b'o') => (8, &digits[2..]),
        [b'0', p, _, ..] if p.eq_ignore_ascii_case(&b'b') => (2, &digits[2..]),
        [b'0', ..] => (8, &digits[1..]),
        [] => return false,
        _ => (10, digits),
    };
    if !body.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    let value = if body.is_empty() {
        Some(0)
    } else {
        u64::from_str_radix(body, radix).ok()
    };
    match (value, sign) {
        (None, _) => false,
        (Some(v), Some(true)) => v <= 1 << 63,
        (Some(v), Some(false)) => v <= i64::MAX as u64,
        (Some(_), None) => true,
    }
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

// ponytail: checks yaml.v3's timestamp layouts by shape and date range only;
// a time-of-day or zone out of range still reads as a timestamp.
fn is_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 5 || !b[..4].iter().all(u8::is_ascii_digit) || b[4] != b'-' {
        return false;
    }
    let mut rest = &s[5..];
    let number = |rest: &mut &str| -> Option<u32> {
        let n = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let n = n.min(2);
        let value = rest.get(..n)?.parse().ok()?;
        *rest = &rest[n..];
        Some(value)
    };
    let year: u32 = s[..4].parse().unwrap_or(0);
    let Some(month) = number(&mut rest) else {
        return false;
    };
    let Some(day) = rest.strip_prefix('-').and_then(|r| {
        rest = r;
        number(&mut rest)
    }) else {
        return false;
    };
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    if day == 0 || day > days {
        return false;
    }
    let Some(separator) = rest.chars().next() else {
        return true;
    };
    if !matches!(separator, 'T' | 't' | ' ') {
        return false;
    }
    rest = &rest[1..];
    for (i, limit) in [24, 60, 60].into_iter().enumerate() {
        if i > 0 {
            match rest.strip_prefix(':') {
                Some(r) => rest = r,
                None => return false,
            }
        }
        if number(&mut rest).is_none_or(|v| v >= limit) {
            return false;
        }
    }
    if let Some(r) = rest.strip_prefix(['.', ',']) {
        if r.starts_with(|c: char| c.is_ascii_digit()) {
            rest = r.trim_start_matches(|c: char| c.is_ascii_digit());
        }
    }
    if separator == ' ' {
        return rest.is_empty();
    }
    if rest == "Z" {
        return true;
    }
    let zone = rest.as_bytes();
    zone.len() == 6
        && matches!(zone[0], b'+' | b'-')
        && zone[3] == b':'
        && [1, 2, 4, 5].iter().all(|&i| zone[i].is_ascii_digit())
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
