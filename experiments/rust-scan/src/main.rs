//! rust-scan: the engine's debug_statements check, ported from Go for PP-17.
//!
//! `rust-scan [--root DIR]` prints the check object `launchkit-engine scan
//! --ci --format json --only debug_statements` would, and exits as the engine
//! would for that one check: 0 pass, 1 warn or inconclusive, 2 error.

mod debug;
mod glob;
#[cfg(test)]
mod tests;
mod text;
mod walk;

use serde_json::{json, Value};
use std::path::PathBuf;

/// The top-level `ignore:` list of preflight.yml. Only the two YAML forms
/// people write for it are read: a block list (`- "*.js"`) and a flow list
/// (`[a, b]`). The engine uses a full YAML parser.
fn read_ignore(root: &std::path::Path) -> Vec<String> {
    let Ok(data) = walk::read_source_file(&root.join("preflight.yml")) else { return Vec::new() };
    let text = String::from_utf8_lossy(&data);
    let unquote = |s: &str| {
        let s = s.trim();
        if s.starts_with('"') {
            // YAML's double-quoted escapes are JSON's for everything a glob
            // holds. Anything after the closing quote is a comment.
            return serde_json::Deserializer::from_str(s).into_iter::<String>().next().and_then(Result::ok).unwrap_or_default();
        }
        if let Some(rest) = s.strip_prefix('\'') {
            // '' is an escaped quote; the first lone ' closes the string.
            let mut out = String::new();
            let mut chars = rest.chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    '\'' if chars.next_if_eq(&'\'').is_some() => out.push('\''),
                    '\'' => break,
                    c => out.push(c),
                }
            }
            return out;
        }
        s.find(" #").map_or(s, |i| &s[..i]).trim().to_string()
    };
    let mut lines = text.lines().skip_while(|l| !l.starts_with("ignore:"));
    let Some(head) = lines.next() else { return Vec::new() };
    let rest = head["ignore:".len()..].trim();
    if let Some(flow) = rest.strip_prefix('[') {
        return flow.trim_end().trim_end_matches(']').split(',').map(unquote).filter(|s| !s.is_empty()).collect();
    }
    lines
        .take_while(|l| l.is_empty() || l.starts_with([' ', '\t', '-', '#']))
        .filter_map(|l| l.trim_start().strip_prefix('-').map(unquote))
        .collect()
}

/// DebugStatementsCheck.Run, as the JSON check object, and its exit code.
fn run(root: &std::path::Path, ignore: &[String]) -> (Value, i32) {
    let res = debug::Res::new();
    let scan = match std::panic::catch_unwind(|| debug::scan(&res, root, ignore)) {
        Ok(s) => s,
        // runOneCheck recovers a panicking check into an error result.
        Err(e) => {
            let msg = e.downcast_ref::<String>().cloned().unwrap_or_default();
            let v = json!({"id": "debug_statements", "title": "Debug statements", "passed": false,
                           "severity": "error", "message": format!("Check failed: panic: {msg}")});
            return (v, 2);
        }
    };
    let cov = &scan.coverage;
    let (mut passed, mut inconclusive, mut severity) = (true, false, "info");
    let mut message = "No debug statements found".to_string();
    let mut suggestions: Vec<String> = Vec::new();
    let count = scan.findings.len();
    if count > 0 {
        (passed, severity) = (false, "warn");
        message = format!("Found {count} debug statement(s)");
        suggestions.extend(scan.findings.iter().take(5).cloned());
        if count > 5 {
            suggestions.push(format!("... and {} more", count - 5));
        }
    }
    if cov.oversized + cov.unreadable + cov.bundled > 0 {
        if passed {
            (passed, inconclusive, severity) = (false, true, "warn");
            message = "Debug scan incomplete".into();
        }
        if cov.oversized + cov.unreadable > 0 {
            message += &format!(
                ". Partial coverage: {} file(s) over {} KiB, {} unreadable path(s)",
                cov.oversized,
                cov.size_limit / 1024,
                cov.unreadable
            );
        }
    }
    message += &format!(". Scanned {} source file(s)", cov.scanned);
    if cov.bundled > 0 {
        message += &format!(", excluded {} suspected bundle(s)", cov.bundled);
    }

    // Field order and omitempty follow output.JSONCheckResult and FileCoverage.
    let mut fc = serde_json::Map::new();
    fc.insert("scanned".into(), json!(cov.scanned));
    fc.insert("oversized".into(), json!(cov.oversized));
    fc.insert("unreadable_paths".into(), json!(cov.unreadable));
    if cov.bundled > 0 {
        fc.insert("bundled".into(), json!(cov.bundled));
    }
    fc.insert("size_limit_bytes".into(), json!(cov.size_limit));
    if !cov.examples.is_empty() {
        fc.insert("examples".into(), json!(cov.examples));
    }
    let mut v = serde_json::Map::new();
    v.insert("id".into(), json!("debug_statements"));
    v.insert("title".into(), json!("Debug statements"));
    v.insert("passed".into(), json!(passed));
    if inconclusive {
        v.insert("inconclusive".into(), json!(true));
    }
    v.insert("severity".into(), json!(severity));
    v.insert("message".into(), json!(message));
    v.insert("file_coverage".into(), Value::Object(fc));
    if !suggestions.is_empty() {
        v.insert("suggestions".into(), json!(suggestions));
    }
    // determineExitCode for a single check.
    let code = if !passed || inconclusive { 1 } else { 0 };
    (Value::Object(v), code)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // --findings prints every finding, uncapped, for compare.py.
    let all = args.first().is_some_and(|a| a == "--findings");
    let root = match &args[all as usize..] {
        [] => PathBuf::from("."),
        [flag, dir] if flag == "--root" => PathBuf::from(dir),
        _ => {
            eprintln!("usage: rust-scan [--findings] [--root DIR]");
            std::process::exit(64);
        }
    };
    let root = std::path::absolute(&root).unwrap_or(root);
    std::panic::set_hook(Box::new(|_| {}));
    if all {
        let found = std::panic::catch_unwind(|| debug::scan(&debug::Res::new(), &root, &read_ignore(&root)).findings);
        println!("{}", serde_json::to_string(&found.ok()).unwrap());
        return;
    }
    let (v, code) = run(&root, &read_ignore(&root));
    println!("{}", serde_json::to_string_pretty(&v).unwrap());
    std::process::exit(code);
}
