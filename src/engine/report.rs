//! The schema-2 JSON report: engine/internal/output/{json.go,output.go} and
//! `determineExitCode` in engine/cmd/scan.go.

use super::checks::{CheckResult, Severity};
use super::select::CoreCoverage;
use super::GoString;
use serde::{Serialize, Serializer};
use serde_json::value::RawValue;

pub const SCHEMA_VERSION: u32 = 2;

pub const EXIT_OK: u8 = 0;
pub const EXIT_WARN: u8 = 1;
pub const EXIT_FAIL: u8 = 2;

/// Go's `output.Summary`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub ok: usize,
    pub warn: usize,
    pub fail: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub skipped: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub inconclusive: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Go's `output.CalculateSummary`.
pub fn summary(results: &[CheckResult]) -> Summary {
    let mut s = Summary::default();
    for r in results {
        if r.skipped {
            s.skipped += 1;
            continue;
        }
        if r.inconclusive {
            s.inconclusive += 1;
        }
        if r.passed && !r.inconclusive {
            s.ok += 1;
        } else if !r.passed && r.severity == Severity::Error {
            s.fail += 1;
        } else {
            s.warn += 1;
        }
    }
    s
}

/// Go's `determineExitCode`. A scan that verified nothing is not a pass.
pub fn exit_code(results: &[CheckResult]) -> u8 {
    let counted = results.iter().filter(|r| !r.skipped);
    let mut code = None;
    for r in counted {
        let level = if !r.passed && r.severity == Severity::Error {
            EXIT_FAIL
        } else if !r.passed || r.inconclusive {
            EXIT_WARN
        } else {
            EXIT_OK
        };
        code = Some(code.unwrap_or(EXIT_OK).max(level));
    }
    code.unwrap_or(EXIT_WARN)
}

/// Go's `output.JSONOutput`, without `engine_revision`, which Go reads
/// from its build info.
#[derive(Serialize)]
struct Report<'a> {
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    core_coverage: &'a [CoreCoverage],
    schema_version: u32,
    #[serde(skip_serializing_if = "str::is_empty")]
    cli_version: &'a str,
    #[serde(serialize_with = "go_string")]
    project: &'a GoString,
    summary: Summary,
    checks: &'a [CheckResult],
}

/// The document `json.Encoder` with a two-space indent writes.
pub fn json(
    project: &GoString,
    cli_version: &str,
    core_coverage: &[CoreCoverage],
    results: &[CheckResult],
) -> String {
    let report = Report {
        core_coverage,
        schema_version: SCHEMA_VERSION,
        cli_version,
        project,
        summary: summary(results),
        checks: results,
    };
    let mut text = serde_json::to_string_pretty(&report).expect("report serializes");
    text.push('\n');
    text
}

/// A Go string literal as `encoding/json` writes it: HTML-safe, and each
/// byte that is not valid UTF-8 written as `�`.
pub fn go_json_string(s: &[u8]) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for chunk in s.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\x08' => out.push_str("\\b"),
                '\x0c' => out.push_str("\\f"),
                '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                    out.push_str(&format!("\\u{:04x}", c as u32))
                }
                c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        for _ in chunk.invalid() {
            out.push_str("\\ufffd");
        }
    }
    out.push('"');
    out
}

struct GoJson<'a>(&'a [u8]);

impl Serialize for GoJson<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        RawValue::from_string(go_json_string(self.0))
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}

pub fn go_string<S: Serializer>(s: &impl AsRef<[u8]>, serializer: S) -> Result<S::Ok, S::Error> {
    GoJson(s.as_ref()).serialize(serializer)
}

pub fn go_strings<S: Serializer>(list: &[GoString], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(list.iter().map(|s| GoJson(s)))
}
