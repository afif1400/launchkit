//! doublestar v4.10.4 `Match`, the matcher behind the engine's ignore globs.
//!
//! A line-for-line port, because globset differs from it: doublestar reads
//! runes, so `?` takes one `é`; `[...]` can match `/`; and a bad pattern is an
//! error that callers treat as no match.
//!
//! Ported from github.com/bmatcuk/doublestar v4.10.4, Copyright (c) 2014 Bob
//! Matcuk, under the MIT License in LICENSE-doublestar at the repository root.

const SEP: u32 = '/' as u32;
const MAX_RUNE: u32 = 0x10FFFF;

struct BadPattern;

/// ponytail: doublestar copies the pattern for each alternative it tries, so
/// nested or repeated `{a,b}` groups cost length times alternatives, and Go
/// spends minutes or overflows its stack on them. Each call here spends the
/// pattern's length plus CALL_WORK from this budget, and a match that runs
/// out is a bad pattern, so a pattern over 4 KiB never matches. Each step of
/// the match loop, `*` retries and class scans included, spends 1/16 of a
/// byte, so one pattern stays near 65,536 steps per file; matching
/// alternatives without the copies would lift it.
const STEPS_PER_BYTE: usize = 16;
const MAX_WORK: usize = (1 << 12) * STEPS_PER_BYTE;
const CALL_WORK: usize = 32;

/// `ok, _ := doublestar.Match(pattern, name); ok`
pub fn matches(pattern: &[u8], name: &[u8]) -> bool {
    let mut work = MAX_WORK;
    matches!(
        do_match(pattern, name, -1, -1, -1, -1, 0, 0, &mut work),
        Ok(true)
    )
}

fn spend(work: &mut usize, pattern: &[u8]) -> Result<(), BadPattern> {
    *work = work
        .checked_sub((pattern.len() + CALL_WORK) * STEPS_PER_BYTE)
        .ok_or(BadPattern)?;
    Ok(())
}

fn step(work: &mut usize) -> Result<(), BadPattern> {
    *work = work.checked_sub(1).ok_or(BadPattern)?;
    Ok(())
}

/// utf8.DecodeRuneInString: invalid input is (RuneError, 1).
fn decode(s: &[u8]) -> (u32, usize) {
    let n = match s.first() {
        None => return (0xFFFD, 0),
        Some(0..=0x7f) => 1,
        Some(0xc2..=0xdf) => 2,
        Some(0xe0..=0xef) => 3,
        Some(0xf0..=0xf4) => 4,
        Some(_) => return (0xFFFD, 1),
    };
    match s.get(..n).and_then(|b| std::str::from_utf8(b).ok()) {
        Some(c) => (c.chars().next().unwrap() as u32, n),
        None => (0xFFFD, 1),
    }
}

#[allow(clippy::too_many_arguments)]
fn do_match(
    pattern: &[u8],
    name: &[u8],
    mut ds_pat: isize,
    mut ds_name: isize,
    mut star_pat: isize,
    mut star_name: isize,
    mut p: usize,
    mut n: usize,
    work: &mut usize,
) -> Result<bool, BadPattern> {
    spend(work, pattern)?;
    let plen = pattern.len();
    let mut start_of_segment = p == 0 || pattern[p - 1] == b'/';
    'outer: while n < name.len() {
        step(work)?;
        // Leaving this block without `continue` means the pattern did not
        // match here: backtrack.
        'here: {
            if p >= plen {
                break 'here;
            }
            match pattern[p] {
                b'*' => {
                    p += 1;
                    if p < plen && pattern[p] == b'*' {
                        p += 1;
                        if start_of_segment {
                            if p >= plen {
                                return Ok(true);
                            }
                            let (r, l) = decode(&pattern[p..]);
                            if r == SEP {
                                p += l;
                                (ds_pat, ds_name, star_pat, star_name) =
                                    (p as isize, n as isize, -1, -1);
                                continue 'outer;
                            }
                        }
                    }
                    start_of_segment = false;
                    (star_pat, star_name) = (p as isize, n as isize);
                    continue 'outer;
                }
                b'?' => {
                    start_of_segment = false;
                    let (r, l) = decode(&name[n..]);
                    if r == SEP {
                        break 'here;
                    }
                    p += 1;
                    n += l;
                    continue 'outer;
                }
                b'[' => {
                    start_of_segment = false;
                    p += 1;
                    if p >= plen {
                        return Err(BadPattern);
                    }
                    let (nr, nl) = decode(&name[n..]);
                    let negate = pattern[p] == b'!' || pattern[p] == b'^';
                    if negate {
                        p += 1;
                    }
                    if p >= plen || pattern[p] == b']' {
                        return Err(BadPattern);
                    }
                    let (mut matched, mut last) = (false, MAX_RUNE);
                    while p < plen && pattern[p] != b']' {
                        step(work)?;
                        let (mut pr, mut pl) = decode(&pattern[p..]);
                        p += pl;
                        if last < MAX_RUNE && pr == '-' as u32 && p < plen && pattern[p] != b']' {
                            if pattern[p] == b'\\' {
                                p += 1;
                            }
                            (pr, pl) = decode(&pattern[p..]);
                            p += pl;
                            if last <= nr && nr <= pr {
                                matched = true;
                                break;
                            }
                            last = MAX_RUNE;
                            continue;
                        }
                        if pr == '\\' as u32 {
                            (pr, pl) = decode(&pattern[p..]);
                            p += pl;
                        }
                        if pr == nr {
                            matched = true;
                            break;
                        }
                        last = pr;
                    }
                    if matched == negate {
                        if p >= plen {
                            return Err(BadPattern);
                        }
                        break 'here;
                    }
                    let Some(close) = index_unescaped(&pattern[p..], b']') else {
                        return Err(BadPattern);
                    };
                    *work = work.checked_sub(close).ok_or(BadPattern)?;
                    p += close + 1;
                    n += nl;
                    continue 'outer;
                }
                b'{' => {
                    let before = p;
                    p += 1;
                    let Some(close) = index_closing_alt(&pattern[p..]) else {
                        return Err(BadPattern);
                    };
                    let close = close + p;
                    while let Some(comma) = index_next_alt(&pattern[p..close]) {
                        let comma = comma + p;
                        let alt = [
                            &pattern[..before],
                            &pattern[p..comma],
                            &pattern[close + 1..],
                        ]
                        .concat();
                        let r = do_match(
                            &alt, name, ds_pat, ds_name, star_pat, star_name, before, n, work,
                        );
                        if !matches!(r, Ok(false)) {
                            return r;
                        }
                        p = comma + 1;
                    }
                    let alt = [
                        &pattern[..before],
                        &pattern[p..close],
                        &pattern[close + 1..],
                    ]
                    .concat();
                    return do_match(
                        &alt, name, ds_pat, ds_name, star_pat, star_name, before, n, work,
                    );
                }
                c => {
                    if c == b'\\' {
                        p += 1;
                        if p >= plen {
                            return Err(BadPattern);
                        }
                    }
                    let (pr, pl) = decode(&pattern[p..]);
                    let (nr, nl) = decode(&name[n..]);
                    if pr != nr {
                        if p > 0 && pattern[p - 1] == b'\\' {
                            p -= 1;
                        }
                        break 'here;
                    }
                    p += pl;
                    n += nl;
                    start_of_segment = pr == SEP;
                    continue 'outer;
                }
            }
        }

        if star_pat >= 0 {
            let (r, l) = decode(&name[star_name as usize..]);
            if r != SEP {
                star_name += l as isize;
                (p, n, start_of_segment) = (star_pat as usize, star_name as usize, false);
                continue;
            }
        }
        if ds_pat >= 0 {
            n = ds_name as usize;
            while n < name.len() {
                step(work)?;
                let (r, l) = decode(&name[n..]);
                n += l;
                if r == SEP {
                    ds_name = n as isize;
                    (p, start_of_segment) = (ds_pat as usize, true);
                    continue 'outer;
                }
            }
        }
        if p < plen && !valid(&pattern[p..]) {
            return Err(BadPattern);
        }
        return Ok(false);
    }
    zero_length(&pattern[p..], work)
}

/// isZeroLengthPattern: whether what is left of the pattern matches "".
fn zero_length(pat: &[u8], work: &mut usize) -> Result<bool, BadPattern> {
    spend(work, pat)?;
    if matches!(pat, b"" | b"*" | b"**" | b"/**" | b"**/" | b"/**/") {
        return Ok(true);
    }
    if pat[0] == b'{' {
        let Some(close) = index_closing_alt(&pat[1..]) else {
            return Err(BadPattern);
        };
        let close = close + 1;
        let mut p = 1;
        while let Some(comma) = index_next_alt(&pat[p..close]) {
            let comma = comma + p;
            let r = zero_length(&[&pat[p..comma], &pat[close + 1..]].concat(), work);
            if !matches!(r, Ok(false)) {
                return r;
            }
            p = comma + 1;
        }
        return zero_length(&[&pat[p..close], &pat[close + 1..]].concat(), work);
    }
    if !valid(pat) {
        return Err(BadPattern);
    }
    Ok(false)
}

/// doValidatePattern.
pub fn valid(s: &[u8]) -> bool {
    let (mut depth, mut i) = (0, 0);
    while i < s.len() {
        match s[i] {
            b'\\' => {
                i += 1;
                if i >= s.len() {
                    return false;
                }
            }
            b'[' => {
                i += 1;
                if i < s.len() && (s[i] == b'^' || s[i] == b'!') {
                    i += 1;
                }
                if i >= s.len() || s[i] == b']' {
                    return false;
                }
                match index_unescaped(&s[i..], b']') {
                    Some(close) => i += close,
                    None => return false,
                }
            }
            b'{' => depth += 1,
            b'}' if depth == 0 => return false,
            b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    depth == 0
}

fn index_unescaped(s: &[u8], c: u8) -> Option<usize> {
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' {
            i += 1;
        } else if s[i] == c {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// indexMatchedClosingAlt finds the `}` closing the alternation, and
/// indexNextAlt the next top-level `,`. Both skip escapes and bracket classes.
fn scan_alts(s: &[u8], comma: bool) -> Option<usize> {
    let (mut depth, mut i) = (1, 0);
    while i < s.len() {
        match s[i] {
            b'\\' => i += 1,
            b'[' => {
                i += 1;
                while i < s.len() {
                    if s[i] == b'\\' {
                        i += 1;
                    } else if s[i] == b']' {
                        break;
                    }
                    i += 1;
                }
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 && !comma {
                    return Some(i);
                }
            }
            b',' if comma && depth == 1 => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn index_closing_alt(s: &[u8]) -> Option<usize> {
    scan_alts(s, false)
}

fn index_next_alt(s: &[u8]) -> Option<usize> {
    scan_alts(s, true)
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn bounds_the_work_of_alternatives() {
        let nested = format!("{}x.js{}", "{".repeat(20_000), "}".repeat(20_000));
        let long = "a".repeat(5000);
        let short_z = format!("{}z", "a".repeat(100));
        let cases = [
            (
                "{a,b}/{c,d}/{e,f}/{g,h}/*.js".to_string(),
                "b/d/f/h/x.js",
                true,
            ),
            (format!("{}x.js", "{,}".repeat(24)), "x.js", true),
            (format!("{}x.js", "{,}".repeat(24)), "y.js", false),
            (nested, "x.js", false),
            (long.clone(), long.as_str(), false),
            (format!("*[{}a]", "b".repeat(4000)), long.as_str(), false),
            (
                format!("*[a{}]z", "b".repeat(4000)),
                short_z.as_str(),
                false,
            ),
            ("**/*.test.js".to_string(), "a/b/c/d/e/f/g/x.test.js", true),
        ];
        for (pattern, name, want) in cases {
            assert_eq!(
                matches(pattern.as_bytes(), name.as_bytes()),
                want,
                "{}",
                &pattern[..pattern.len().min(40)]
            );
        }
    }
}
