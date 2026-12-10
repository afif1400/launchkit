//! The terminal report: engine/internal/output/human.go.

use super::catalog::{self, canonical};
use super::checks::{CheckResult, Severity};
use super::report::summary;
use super::select::{CoreCoverage, Status};
use super::text::go_re;
use super::{sanitize, valid_text, GoString};
use regex::bytes::Regex;
use std::fmt::Write;
use std::sync::LazyLock;

/// The escape sequences Go prints, or none when stdout is not a terminal,
/// `NO_COLOR` is set or `TERM` is `dumb`.
struct Colors {
    reset: &'static str,
    red: &'static str,
    green: &'static str,
    yellow: &'static str,
    cyan: &'static str,
    gray: &'static str,
    bold: &'static str,
}

const COLORS: Colors = Colors {
    reset: "\x1b[0m",
    red: "\x1b[31m",
    green: "\x1b[32m",
    yellow: "\x1b[33m",
    cyan: "\x1b[36m",
    gray: "\x1b[90m",
    bold: "\x1b[1m",
};

const PLAIN: Colors = Colors {
    reset: "",
    red: "",
    green: "",
    yellow: "",
    cyan: "",
    gray: "",
    bold: "",
};

fn shown(s: &[u8]) -> String {
    sanitize(&valid_text(s))
}

/// Go's `HumanOutputter.Output`.
pub fn render(
    project: &GoString,
    results: &[CheckResult],
    core_coverage: &[CoreCoverage],
    verbose: bool,
    color: bool,
) -> String {
    let c = if color { &COLORS } else { &PLAIN };
    let mut w = String::new();
    w.push('\n');
    let _ = writeln!(
        w,
        "{}{} ✈  Preflight Scan Results{}",
        c.bold, c.cyan, c.reset
    );
    let _ = writeln!(w, "{}   Project: {}{}", c.gray, shown(project), c.reset);
    w.push('\n');

    let (services, core): (Vec<&CheckResult>, Vec<&CheckResult>) = results
        .iter()
        .filter(|r| !r.skipped)
        .partition(|r| catalog::is_service(canonical(r.id)));

    for (i, r) in core.iter().enumerate() {
        print_result(
            &mut w,
            c,
            r,
            verbose,
            i + 1 == core.len() && services.is_empty(),
        );
    }
    if !services.is_empty() {
        if !core.is_empty() {
            w.push('\n');
            let _ = writeln!(
                w,
                "  {}────────────────────────────────────────────────────────{}",
                c.gray, c.reset
            );
        }
        w.push('\n');
        let _ = writeln!(w, "{}{} 🔌 Checked Services{}", c.bold, c.cyan, c.reset);
        w.push('\n');
        for (i, r) in services.iter().enumerate() {
            print_result(&mut w, c, r, verbose, i + 1 == services.len());
        }
    }

    let s = summary(results);
    w.push('\n');
    let _ = writeln!(
        w,
        "  {}────────────────────────────────────────────────────────{}",
        c.gray, c.reset
    );
    w.push('\n');
    let _ = write!(
        w,
        "  {}✓ Passed:{}  {}{}{}",
        c.green, c.reset, c.bold, s.ok, c.reset
    );
    if s.warn > 0 {
        let _ = write!(
            w,
            "    {}⚠ Warnings:{} {}{}{}",
            c.yellow, c.reset, c.bold, s.warn, c.reset
        );
    }
    if s.fail > 0 {
        let _ = write!(
            w,
            "    {}✗ Failed:{}  {}{}{}",
            c.red, c.reset, c.bold, s.fail, c.reset
        );
    }
    w.push_str("\n\n");
    if s.skipped > 0 {
        let _ = writeln!(w, "  Skipped: {} (not verified)", s.skipped);
    }
    if s.inconclusive > 0 {
        let _ = writeln!(w, "  Inconclusive: {}", s.inconclusive);
    }
    if s.ok == 0 && s.warn == 0 && s.fail == 0 {
        w.push_str("  No checks were verified.\n");
    } else if s.fail > 0 {
        let _ = writeln!(w, "  {}{}✗ Not ready for launch{}", c.bold, c.red, c.reset);
    } else if s.warn > 0 {
        let _ = writeln!(
            w,
            "  {}{}⚠ Review warnings before launch{}",
            c.bold, c.yellow, c.reset
        );
    } else {
        let _ = writeln!(w, "  {}{}✓ Ready for launch!{}", c.bold, c.green, c.reset);
    }
    w.push('\n');
    if !core_coverage.is_empty() {
        let ran = core_coverage
            .iter()
            .filter(|e| e.status == Status::Ran)
            .count();
        let _ = writeln!(
            w,
            "Core coverage: {ran} of {} checks produced a verdict.",
            core_coverage.len()
        );
        if verbose {
            for e in core_coverage {
                let _ = writeln!(
                    w,
                    "  {}: {} {}",
                    e.id,
                    e.status.as_str(),
                    shown(e.reason.as_bytes())
                );
            }
        }
    }
    w
}

fn print_result(w: &mut String, c: &Colors, r: &CheckResult, verbose: bool, is_last: bool) {
    let id = canonical(r.id);
    let category = catalog::category(id).map_or_else(|| r.id.to_uppercase(), str::to_string);
    let label = format!("{}  {:<10}", catalog::icon(&category), category);
    let _ = writeln!(
        w,
        "  {label} {}{:<45}{} {}",
        c.reset,
        shown(r.title.as_bytes()),
        c.reset,
        status(c, r)
    );
    if let Some(evidence) = r.evidence_level {
        let _ = writeln!(w, "    Evidence: {}", evidence.as_str().replace('_', " "));
    }
    if let Some(probe) = r.live_probe {
        let _ = writeln!(w, "    Live page: {}", probe.as_str().replace('_', " "));
    }
    let useful = r.file_coverage.is_some() || !r.passed || useful_passed_message(&r.message);
    if !r.message.is_empty() && useful {
        let _ = writeln!(
            w,
            "  {}                  └─ {}{}",
            c.gray,
            shown(r.message.as_bytes()),
            c.reset
        );
    }
    if let Some(coverage) = &r.file_coverage {
        for example in &coverage.examples {
            let _ = writeln!(w, "    {}", shown(example));
        }
    }
    if !r.passed {
        for s in &r.suggestions {
            let _ = writeln!(
                w,
                "  {}                     • {}{}",
                c.gray,
                shown(s),
                c.reset
            );
        }
    }
    if verbose {
        for d in &r.details {
            let _ = writeln!(
                w,
                "  {}                  │  {}{}",
                c.gray,
                shown(d),
                c.reset
            );
        }
    }
    if !is_last {
        let _ = writeln!(
            w,
            "  {}· · · · · · · · · · · · · · · · · · · · · · · · · · · ·{}",
            c.gray, c.reset
        );
    }
}

fn status(c: &Colors, r: &CheckResult) -> String {
    match (r.passed, r.severity) {
        (true, _) => format!("{}{}✓ OK{}", c.bold, c.green, c.reset),
        (false, Severity::Error) => format!("{}{}✗ FAIL{}", c.bold, c.red, c.reset),
        (false, _) => format!("{}{}⚠ WARN{}", c.bold, c.yellow, c.reset),
    }
}

const USEFUL_PASSED_PHRASES: &[&str] = &[
    "license found",
    "(at ",
    "not enabled",
    "not configured",
    "skipped",
    "not declared",
    "prod:",
    "staging:",
];

/// Go's `hasUsefulPassedMessage`.
fn useful_passed_message(msg: &str) -> bool {
    static LICENSE_NAME: LazyLock<Regex> =
        LazyLock::new(|| go_re(r"\b(MIT|Apache|GPL|LGPL|AGPL|BSD|ISC|MPL)\b"));
    if LICENSE_NAME.is_match(msg.as_bytes()) {
        return true;
    }
    let lower = super::go_to_lower(msg);
    USEFUL_PASSED_PHRASES.iter().any(|p| lower.contains(p))
}
