//! The security headers each environment's homepage sends, judged by
//! production once it answered.

use super::{blocked_status, fetch_failure, inconclusive_result, CheckResult, Context, Severity};
use crate::engine::html::parse_rendered_html;
use crate::engine::http::header;
use crate::engine::page::Page;

const ID: &str = "security_headers";
const TITLE: &str = "Security headers";

const CSP: &str = "Content-Security-Policy";
const HSTS: &str = "Strict-Transport-Security";
const TIGHTEN_CSP: &str = "Tighten script-src: replace 'unsafe-inline' with nonces or hashes, drop 'unsafe-eval' and wildcard sources";

/// What one environment's homepage showed: the headers it lacks and notes
/// on present but weak ones, or the status that kept it from being
/// measured (0 when nothing answered).
type Measured = Result<(Vec<String>, Vec<String>), u16>;

pub fn run(ctx: &Context) -> CheckResult {
    let (production, staging) = (ctx.production_url(), ctx.staging_url());
    if production.is_empty() && staging.is_empty() {
        return CheckResult {
            skipped: true,
            ..result(
                Severity::Info,
                "No staging or production URL configured, skipping".into(),
                Vec::new(),
            )
        };
    }
    let site = ctx.site();
    judge(
        (!production.is_empty()).then_some(&site.homepages.production),
        (!staging.is_empty()).then_some(&site.homepages.staging),
    )
}

/// The verdict from each configured environment's homepage request.
pub(super) fn judge(production: Option<&Page>, staging: Option<&Page>) -> CheckResult {
    let mut results = Vec::new();
    let mut all_missing: Vec<String> = Vec::new();
    let mut weak_notes = Vec::new();
    let mut has_failure = false;
    // Set when the authoritative environment could not be measured, which
    // is not a header finding.
    let mut unverified = false;
    // Production is authoritative once it answered: a staging host that is
    // down, or lacks headers only the production edge adds, is noted but
    // does not fail the check.
    let mut prod_answered = false;
    let mut prod_passed = false;

    if let Some(page) = production {
        match measure(page) {
            Err(status) => {
                results.push(format!("prod: {}", fetch_failure(status)));
                unverified = true;
            }
            Ok((missing, weak)) => {
                if missing.is_empty() {
                    results.push(format!("prod: ✓{}", weak_suffix(&weak)));
                    prod_passed = true;
                } else {
                    results.push(format!(
                        "prod missing: {}{}",
                        missing.join(", "),
                        weak_suffix(&weak)
                    ));
                    all_missing.extend(missing);
                    has_failure = true;
                }
                weak_notes.extend(weak);
                prod_answered = true;
            }
        }
    }
    if let Some(page) = staging {
        match measure(page) {
            Err(status) => {
                results.push(format!("staging: {}", fetch_failure(status)));
                unverified |= !prod_answered;
            }
            Ok((missing, weak)) => {
                let listed = format!(
                    "staging missing: {}{}",
                    missing.join(", "),
                    weak_suffix(&weak)
                );
                if missing.is_empty() {
                    results.push(format!("staging: ✓{}", weak_suffix(&weak)));
                } else if prod_passed {
                    results.push(listed + " (not a failure: production sends them)");
                } else {
                    results.push(listed);
                    all_missing.extend(missing);
                    has_failure = true;
                }
                weak_notes.extend(weak);
            }
        }
    }

    // A weak CSP is still a CSP: worth tightening, but no failure alone.
    let csp_suggestions: Vec<&str> = if weak_notes.is_empty() {
        Vec::new()
    } else {
        vec![TIGHTEN_CSP]
    };
    let message = results.join("; ");
    if !has_failure && unverified {
        let mut r = inconclusive_result(ID, TITLE, "security headers", &message);
        r.suggestions
            .extend(csp_suggestions.iter().map(|&s| s.into()));
        return r;
    }
    if !has_failure {
        return CheckResult {
            passed: true,
            ..result(Severity::Info, message, csp_suggestions)
        };
    }
    let mut suggestions = vec!["Add missing security headers to your server configuration"];
    let mut seen = Vec::new();
    for header in &all_missing {
        if seen.contains(&header) {
            continue;
        }
        seen.push(header);
        suggestions.extend(match header.as_str() {
            HSTS => Some("HSTS: Strict-Transport-Security: max-age=31536000; includeSubDomains"),
            "X-Content-Type-Options" => Some("X-Content-Type-Options: nosniff"),
            "Referrer-Policy" => Some("Referrer-Policy: strict-origin-when-cross-origin"),
            CSP => Some("Consider adding a Content-Security-Policy header"),
            _ => None,
        });
    }
    suggestions.extend(csp_suggestions);
    result(Severity::Warn, message, suggestions)
}

fn weak_suffix(weak: &[String]) -> String {
    if weak.is_empty() {
        String::new()
    } else {
        format!(" ({})", weak.join(", "))
    }
}

/// Judges the headers on the scan's homepage response. Any answer short
/// of a block or a 5xx is measured, a 404 included: an API whose root is
/// a 404 sends its headers on it. A policy in `<meta http-equiv>` counts,
/// as the only way a static host can send one.
fn measure(page: &Page) -> Measured {
    let fetch = &page.fetch;
    if fetch.status == 0 {
        return Err(0);
    }
    if blocked_status(fetch.status) || fetch.status >= 500 {
        return Err(fetch.status);
    }
    // HSTS only means something over HTTPS.
    let required: &[&str] = if fetch.url.starts_with("https://") {
        &[HSTS, "X-Content-Type-Options", "Referrer-Policy", CSP]
    } else {
        &["X-Content-Type-Options", "Referrer-Policy", CSP]
    };
    let (mut missing, mut weak) = (Vec::new(), Vec::new());
    for &name in required {
        let mut value = header(&fetch.headers, name);
        if name == CSP && value.trim().is_empty() && !page.html.is_empty() {
            value = parse_rendered_html(&page.html)
                .http_equiv
                .remove("content-security-policy")
                .unwrap_or_default();
        }
        if value.trim().is_empty() {
            missing.push(name.to_string());
        } else if name == CSP {
            if let Some(w) = csp_weakness(&value) {
                weak.push(format!("weak Content-Security-Policy: {w}"));
            }
        } else if !valid_header(name, &value) {
            missing.push(format!("{name} (invalid or ineffective)"));
        }
    }
    Ok((missing, weak))
}

/// Why a Content-Security-Policy does little against script injection
/// ("script-src allows 'unsafe-inline'"), or None for one that restricts
/// scripts.
pub(super) fn csp_weakness(value: &str) -> Option<String> {
    let value = value.trim().to_lowercase();
    let mut directives: Vec<(&str, Vec<&str>)> = Vec::new();
    for part in value.split(';') {
        let mut fields = part.split_whitespace();
        if let Some(name) = fields.next() {
            if !directives.iter().any(|(n, _)| *n == name) {
                directives.push((name, fields.collect()));
            }
        }
    }
    let found = ["script-src", "default-src"]
        .iter()
        .find_map(|&n| directives.iter().find(|(d, _)| *d == n));
    let Some((name, sources)) = found.filter(|(_, sources)| !sources.is_empty()) else {
        return Some("no script-src or default-src".into());
    };
    // A nonce or hash makes browsers ignore 'unsafe-inline', and next to
    // 'strict-dynamic' it makes them ignore host and scheme sources: the
    // strict policy lists those only as fallbacks for old browsers.
    let nonce = sources.iter().any(|v| {
        ["'nonce-", "'sha256-", "'sha384-", "'sha512-"]
            .iter()
            .any(|p| v.starts_with(p))
    });
    let ignores_hosts = nonce && sources.contains(&"'strict-dynamic'");
    sources.iter().find_map(|&v| {
        let weak = v == "'unsafe-eval'"
            || (v == "'unsafe-inline'" && !nonce)
            || (matches!(v, "*" | "http:" | "https:") && !ignores_hosts);
        weak.then(|| format!("{name} allows {v}"))
    })
}

pub(super) fn valid_header(name: &str, value: &str) -> bool {
    let value = value.trim().to_lowercase();
    match name {
        "X-Content-Type-Options" => value == "nosniff",
        HSTS => value
            .split(';')
            .find_map(|part| match part.trim().split_once('=') {
                Some(("max-age", age)) => {
                    Some(age.trim_matches('"').parse::<i64>().is_ok_and(|n| n > 0))
                }
                _ => None,
            })
            .unwrap_or(false),
        "Referrer-Policy" => value.split(',').any(|p| {
            matches!(
                p.trim(),
                "no-referrer"
                    | "same-origin"
                    | "strict-origin"
                    | "strict-origin-when-cross-origin"
                    | "no-referrer-when-downgrade"
                    | "origin"
                    | "origin-when-cross-origin"
            )
        }),
        CSP => csp_weakness(&value).is_none(),
        _ => false,
    }
}

fn result(severity: Severity, message: String, suggestions: Vec<&str>) -> CheckResult {
    CheckResult {
        id: ID,
        title: TITLE,
        passed: false,
        skipped: false,
        inconclusive: false,
        severity,
        message,
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: suggestions.into_iter().map(Into::into).collect(),
    }
}
