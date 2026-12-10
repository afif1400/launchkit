//! env_parity.go: the variable names `.env` and `.env.example` declare,
//! compared both ways.

use super::{CheckResult, Context, Severity};
use crate::engine::fsutil::{self, ReadError};
use crate::engine::go_trim_space;
use crate::engine::walk::MAX_SOURCE_FILE_SIZE;
use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

const ID: &str = "env_parity";
const TITLE: &str = "Environment variables";
const MAX: usize = MAX_SOURCE_FILE_SIZE as usize;

/// envKeys: `KEY=value` names in `set`, `# KEY=value` names in `commented`.
#[derive(Debug, Default, PartialEq)]
pub struct EnvKeys {
    pub set: BTreeSet<String>,
    pub commented: BTreeSet<String>,
}

pub fn run(ctx: &Context) -> CheckResult {
    let result = |passed, skipped, severity, message: String| CheckResult {
        details: Vec::new(),
        id: ID,
        title: TITLE,
        passed,
        skipped,
        inconclusive: false,
        severity,
        message,
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: Vec::new(),
    };
    let Some(cfg) = ctx.config.checks.env_parity.block() else {
        return result(false, true, Severity::Info, "Check not configured".into());
    };
    let example_name = text(&cfg.example_file);
    let env_name = text(&cfg.env_file);
    let example = match parse_env_file(ctx.root, &cfg.example_file) {
        Ok(keys) => keys,
        Err(ReadError::NotFound) => {
            let message = format!("No {example_name} found (skipped)");
            return result(false, true, Severity::Info, message);
        }
        Err(ReadError::Failed(e)) => return read_failure(e),
    };
    let env = match parse_env_file(ctx.root, &cfg.env_file) {
        Ok(keys) => keys,
        Err(ReadError::NotFound) => {
            let message = format!(
                "{example_name} documents {} required variables",
                example.set.len()
            );
            return result(false, true, Severity::Info, message);
        }
        Err(ReadError::Failed(e)) => return read_failure(e),
    };

    let undocumented: Vec<&str> = env
        .set
        .iter()
        .filter(|k| !example.set.contains(*k) && !example.commented.contains(*k))
        .map(String::as_str)
        .collect();
    let missing: Vec<&str> = example
        .set
        .iter()
        .filter(|k| !env.set.contains(*k))
        .map(String::as_str)
        .collect();
    if undocumented.is_empty() && missing.is_empty() {
        return result(
            true,
            false,
            Severity::Info,
            "All environment variables are documented".into(),
        );
    }

    let mut out = result(false, false, Severity::Warn, String::new());
    let mut messages = Vec::new();
    for (keys, prefix, file) in [
        (&undocumented, "undocumented:", &example_name),
        (&missing, "missing_value:", &env_name),
    ] {
        if keys.is_empty() {
            continue;
        }
        out.finding_ids
            .extend(keys.iter().map(|k| format!("{prefix}{k}").into()));
        let list = keys.join(", ");
        messages.push(format!("Missing in {file}: {list}"));
        out.suggestions.push(format!("Add {list} to {file}").into());
    }
    out.message = messages.join("; ");
    out
}

fn read_failure(err: String) -> CheckResult {
    CheckResult {
        details: Vec::new(),
        id: ID,
        title: TITLE,
        passed: false,
        skipped: false,
        inconclusive: true,
        severity: Severity::Warn,
        message: format!("Environment comparison incomplete: {err}"),
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: Vec::new(),
    }
}

/// A config path as message text: one U+FFFD per byte that is not UTF-8,
/// as Go's JSON shows them.
fn text(s: &[u8]) -> String {
    let mut out = String::new();
    for chunk in s.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    out
}

/// parseEnvFile: the variable names in `rel`, a config path opened inside
/// `root` only.
pub fn parse_env_file(root: &Path, rel: &[u8]) -> Result<EnvKeys, ReadError> {
    let file = fsutil::open_regular_file_in(root, rel)?;
    let mut data = Vec::new();
    file.take(MAX as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| ReadError::Failed(fsutil::errno_text(&e)))?;
    parse_env(&data).map_err(|e| {
        ReadError::Failed(match e {
            ScanError::TooLong => "bufio.Scanner: token too long".into(),
            ScanError::OverLimit => format!("{}: exceeds read limit", text(rel)),
        })
    })
}

#[derive(Debug, PartialEq)]
pub enum ScanError {
    TooLong,
    OverLimit,
}

/// The line loop of parseEnvFile over at most MAX+1 bytes, split the way
/// bufio.Scanner with a MAX token buffer splits them.
pub fn parse_env(data: &[u8]) -> Result<EnvKeys, ScanError> {
    let mut keys = EnvKeys::default();
    let mut pos = 0;
    let mut closing = 0u8;
    while pos < data.len() {
        let first = pos == 0;
        let rest = &data[pos..];
        let line = match rest.iter().position(|&b| b == b'\n') {
            Some(i) if i < MAX => {
                pos += i + 1;
                &rest[..i]
            }
            None if rest.len() < MAX => {
                pos = data.len();
                rest
            }
            _ => return Err(ScanError::TooLong),
        };
        let mut text = line.strip_suffix(b"\r").unwrap_or(line);
        if pos > MAX {
            return Err(ScanError::OverLimit);
        }
        if first {
            text = text.strip_prefix("\u{FEFF}".as_bytes()).unwrap_or(text);
        }
        if closing != 0 {
            if ends_quoted_value(text, closing) {
                closing = 0;
            }
            continue;
        }
        let mut line = go_trim_space(text);
        if line.is_empty() {
            continue;
        }
        let commented = line[0] == b'#';
        if commented {
            let hashes = line.iter().take_while(|&&b| b == b'#').count();
            line = go_trim_space(&line[hashes..]);
        }
        line = go_trim_space(line.strip_prefix(b"export ").unwrap_or(line));
        let Some(eq) = line.iter().position(|&b| b == b'=').filter(|&i| i > 0) else {
            continue;
        };
        let key = go_trim_space(&line[..eq]);
        if !is_key_name(key) {
            continue;
        }
        let key = String::from_utf8_lossy(key).into_owned();
        if commented {
            keys.commented.insert(key);
            continue;
        }
        keys.set.insert(key);
        let value = go_trim_space(&line[eq + 1..]);
        if let Some(&quote @ (b'"' | b'\'')) = value.first() {
            if !ends_quoted_value(&value[1..], quote) {
                closing = quote;
            }
        }
    }
    Ok(keys)
}

/// envKeyName: `^[A-Za-z_][A-Za-z0-9_.-]*$`.
fn is_key_name(s: &[u8]) -> bool {
    matches!(s.first(), Some(b) if b.is_ascii_alphabetic() || *b == b'_')
        && s[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// endsQuotedValue: in double quotes a backslash escapes the next byte;
/// single quotes take everything literally.
fn ends_quoted_value(s: &[u8], quote: u8) -> bool {
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' && quote == b'"' {
            i += 1;
        } else if s[i] == quote {
            return true;
        }
        i += 1;
    }
    false
}
