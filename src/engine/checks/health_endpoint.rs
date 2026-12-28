//! A health endpoint on the deployed site, or failing that, a homepage
//! that answers.

use super::{fetch_failure, inconclusive_result, trim_slash, CheckResult, Context, Severity, Site};
use crate::engine::config::DefaultOn;
use crate::engine::go_trim_space;
use crate::engine::page::{fetch_on_site, try_url};

const ID: &str = "health_endpoint";
const TITLE: &str = "Health endpoint";

const DEFAULT_PATHS: [&str; 5] = ["/health", "/healthz", "/api/health", "/_health", "/status"];

pub fn run(ctx: &Context) -> CheckResult {
    // Staging first, then production: a local server that is not running
    // says nothing about whether the site has a health endpoint.
    let configured = [ctx.staging_url(), ctx.production_url()]
        .into_iter()
        .find(|u| !u.is_empty());
    let Some(configured) = configured else {
        return CheckResult {
            skipped: true,
            ..result(Severity::Info, "No URLs configured to check".into(), &[])
        };
    };
    // Every configured host was tried once already. When none answered,
    // say so now instead of waiting out each path.
    let site = ctx.site();
    let bases = ctx.probe_base_urls(&site);
    let Some(first_base) = bases.first() else {
        return unreachable(&configured);
    };

    let (configured_path, strict) = match &ctx.config.checks.health_endpoint {
        DefaultOn::Absent => (String::new(), false),
        DefaultOn::Unset(c) | DefaultOn::Disabled(c) => (health_path(&c.path), false),
        DefaultOn::Enabled(c) => {
            let path = health_path(&c.path);
            let strict = !path.is_empty();
            (path, strict)
        }
    };
    // A configured path is tried first; with `enabled: true` it is the
    // only one.
    let paths: Vec<&str> = if strict {
        vec![&configured_path]
    } else if configured_path.is_empty() {
        DEFAULT_PATHS.to_vec()
    } else {
        std::iter::once(configured_path.as_str())
            .chain(DEFAULT_PATHS.into_iter().filter(|p| *p != configured_path))
            .collect()
    };
    for path in paths {
        if let Some(found) = probe_path(&site, &bases, path, strict) {
            return found;
        }
    }

    // No health path answered. A reachable homepage is good enough to
    // confirm the site is live, unless the user named a path.
    let mut refusals = Vec::new();
    if let Some(mut up) = probe_root(ctx, &site, &bases, &mut refusals) {
        if strict {
            up = result(
                Severity::Warn,
                format!(
                    "Site reachable, but no health endpoint at {}{configured_path}",
                    trim_slash(first_base)
                ),
                &[
                    "Check that the health path is correct in launchkit.yml",
                    "Or remove the healthEndpoint block to rely on root URL reachability",
                ],
            );
        }
        return up;
    }
    if !refusals.is_empty() {
        return inconclusive_result(ID, TITLE, "the site is up", &refusals.join("; "));
    }
    unreachable(first_base)
}

/// "healthz" and "/healthz" name the same endpoint.
fn health_path(path: &[u8]) -> String {
    let path = String::from_utf8_lossy(go_trim_space(path));
    if path.is_empty() || path.starts_with('/') {
        path.into_owned()
    } else {
        format!("/{path}")
    }
}

/// Nothing answered at all. A local dev server that is not running looks
/// the same as a site that is down, so this is inconclusive.
fn unreachable(base: &str) -> CheckResult {
    CheckResult {
        inconclusive: true,
        ..result(
            Severity::Warn,
            format!("Site unreachable: {}", trim_slash(base)),
            &["Ensure your site is accessible"],
        )
    }
}

/// A pass when `path` answers 2xx on some base with something other than
/// the host's catch-all page. For a configured path (`strict`), demanding
/// credentials also shows the endpoint exists.
fn probe_path(site: &Site, bases: &[String], path: &str, strict: bool) -> Option<CheckResult> {
    for base in bases {
        let client = site.client_for(base);
        let answer = fetch_on_site(client, &format!("{base}{path}"));
        if answer.failed {
            continue;
        }
        if strict && !answer.redirected && matches!(answer.status, 401 | 403) {
            return Some(passed(format!(
                "Health endpoint at {} exists but requires authentication (HTTP {})",
                answer.url, answer.status
            )));
        }
        if !answer.ok() {
            continue;
        }
        // A catch-all host answers 200 with its shell for every path.
        // Where the shell differs between requests its digest cannot rule
        // an answer out, so only a non-HTML one counts there.
        let shell = site.probes.catch_all(client, base);
        if shell.answers
            && ((shell.unstable && answer.is_html())
                || (!shell.unstable && shell.serves(&answer.digest(path))))
        {
            continue;
        }
        return Some(passed(format!(
            "Health endpoint at {} returned {}",
            answer.url, answer.status
        )));
    }
    None
}

/// A pass when a base's homepage answers 2xx or 3xx, reusing the scan's
/// homepage request. Other answers go to `refusals`.
fn probe_root(
    ctx: &Context,
    site: &Site,
    bases: &[String],
    refusals: &mut Vec<String>,
) -> Option<CheckResult> {
    let homepages = [
        (ctx.staging_url(), &site.homepages.staging.fetch),
        (ctx.production_url(), &site.homepages.production.fetch),
    ];
    for base in bases {
        let prefetched = homepages
            .iter()
            .find(|(url, fetch)| trim_slash(url) == base && fetch.attempted() && fetch.status != 0);
        let (status, url) = match prefetched {
            Some((_, fetch)) => (fetch.status, fetch.url.clone()),
            None => match try_url(site.client_for(base), &format!("{base}/")) {
                (Ok(response), requested) => (response.status, requested),
                (Err(_), _) => continue,
            },
        };
        if (200..400).contains(&status) {
            return Some(passed(format!("Site reachable at {url} ({status})")));
        }
        if status != 0 {
            refusals.push(format!("{}: {}", ctx.env_name(base), fetch_failure(status)));
        }
    }
    None
}

fn passed(message: String) -> CheckResult {
    CheckResult {
        passed: true,
        ..result(Severity::Info, message, &[])
    }
}

fn result(severity: Severity, message: String, suggestions: &[&str]) -> CheckResult {
    CheckResult {
        details: Vec::new(),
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
        suggestions: suggestions.iter().map(|&s| s.into()).collect(),
    }
}
