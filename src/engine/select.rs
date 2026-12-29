//! Which checks a scan runs and why the others did not: `configuredChecks`,
//! `buildEnabledChecks`, `filterChecksByFlags` and `coreCoverage` in
//! engine/cmd/scan.go.

use super::catalog::{self, canonical};
use super::checks::CheckResult;
use super::config::{LaunchkitConfig, OptIn};
use super::report::go_string;
use super::{go_quote, go_trim_space, GoString};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// `--only` and `--skip`, each ID trimmed and empty ones dropped, as
/// `executeScan` keeps them for everything after flag parsing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flags {
    only: Vec<GoString>,
    skip: Vec<GoString>,
}

impl Flags {
    pub fn new(only: &[GoString], skip: &[GoString]) -> Self {
        let trim = |ids: &[GoString]| {
            ids.iter()
                .map(|id| GoString::from(go_trim_space(id)))
                .filter(|id| !id.is_empty())
                .collect()
        };
        Flags {
            only: trim(only),
            skip: trim(skip),
        }
    }

    pub fn only(&self) -> &[GoString] {
        &self.only
    }

    pub fn skip(&self) -> &[GoString] {
        &self.skip
    }
}

fn names(ids: &[GoString], target: &str) -> bool {
    ids.iter()
        .any(|id| id.as_str().map(canonical) == Some(target))
}

const SEO_CHECKS: &[&str] = &["seo_meta", "canonical", "og_twitter", "viewport", "lang"];

/// `configuredChecks`: the IDs the config turns on, in report order, before
/// the ignore list removes check IDs. `seo_default` is whether a layout was
/// detected or a URL is configured.
fn configured(
    cfg: &LaunchkitConfig,
    seo_default: bool,
    ignored: &HashSet<&str>,
) -> Vec<&'static str> {
    let checks = &cfg.checks;
    let has_url = !cfg.urls.production.is_empty() || !cfg.urls.staging.is_empty();
    let enabled = |block: bool, id: &'static str| block.then_some(id);
    let mut ids = Vec::new();
    if checks.seo_meta.runs(seo_default) {
        ids.extend(SEO_CHECKS);
    }
    ids.push("structured_data");
    ids.extend(enabled(
        matches!(checks.index_now, OptIn::Enabled(_)),
        "index_now",
    ));
    ids.extend(enabled(
        match checks.security {
            OptIn::Absent => !cfg.urls.production.is_empty(),
            OptIn::Enabled(_) => true,
            OptIn::Disabled(_) => false,
        },
        "security_headers",
    ));
    if !cfg.urls.production.is_empty() {
        ids.extend(["ssl", "www_redirect"]);
    }
    ids.extend(enabled(
        matches!(checks.email_auth, OptIn::Enabled(_)),
        "email_auth",
    ));
    ids.extend(enabled(
        matches!(checks.secrets, OptIn::Enabled(_)),
        "secrets",
    ));
    ids.extend(enabled(
        matches!(checks.env_parity, OptIn::Enabled(_)),
        "env_parity",
    ));
    ids.extend(enabled(
        checks.health_endpoint.runs(has_url),
        "health_endpoint",
    ));
    let stripe = matches!(checks.stripe_webhook, OptIn::Enabled(_)) && !ignored.contains("stripe");
    ids.extend(enabled(stripe, "stripe"));
    for (id, _) in catalog::SERVICES {
        // Stripe is gated above, and indexnow is the index_now check.
        if matches!(*id, "stripe" | "indexnow") {
            continue;
        }
        let declared = cfg
            .services
            .get(&GoString::from(*id))
            .is_some_and(|s| s.declared);
        ids.extend(enabled(declared && !ignored.contains(id), id));
    }
    ids.extend([
        "vulnerability",
        "debug_statements",
        "error_pages",
        "image_optimization",
        "legal_pages",
        "favicon",
        "robots_txt",
        "sitemap",
        "llms_txt",
    ]);
    ids.extend(enabled(
        matches!(checks.ads_txt, OptIn::Enabled(_)),
        "ads_txt",
    ));
    ids.extend(enabled(
        matches!(checks.humans_txt, OptIn::Enabled(_)),
        "humans_txt",
    ));
    ids.extend(enabled(
        matches!(checks.license, OptIn::Enabled(_)),
        "license",
    ));
    ids
}

/// `buildEnabledChecks` then `filterChecksByFlags`: the checks to run, in
/// report order, or the message Go exits 64 with.
pub fn enabled(
    cfg: &LaunchkitConfig,
    seo_default: bool,
    flags: &Flags,
) -> Result<Vec<&'static str>, String> {
    let ignored: HashSet<&str> = cfg
        .ignore
        .iter()
        .filter_map(|id| id.as_str())
        .map(canonical)
        .collect();
    let kept = configured(cfg, seo_default, &ignored)
        .into_iter()
        .filter(|id| !ignored.contains(id));
    if flags.only.is_empty() && flags.skip.is_empty() {
        return Ok(kept.collect());
    }
    if let Some(id) = flags
        .only
        .iter()
        .chain(&flags.skip)
        .find(|id| !id.as_str().is_some_and(catalog::is_known))
    {
        return Err(format!(
            "unknown check ID {} (run 'launchkit checks' to list IDs)",
            go_quote(id)
        ));
    }
    let filtered: Vec<_> = kept
        .filter(|id| flags.only.is_empty() || names(&flags.only, id))
        .filter(|id| !names(&flags.skip, id))
        .collect();
    if !flags.only.is_empty() && filtered.is_empty() {
        return Err(
            "no enabled checks match --only (the checks may not apply to this project's config)"
                .into(),
        );
    }
    Ok(filtered)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ran,
    Skipped,
    Inconclusive,
    Omitted,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Ran => "ran",
            Status::Skipped => "skipped",
            Status::Inconclusive => "inconclusive",
            Status::Omitted => "omitted",
        }
    }
}

impl Serialize for Status {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// Go's `output.CoreCoverage`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CoreCoverage {
    pub id: &'static str,
    pub status: Status,
    #[serde(skip_serializing_if = "String::is_empty", serialize_with = "go_string")]
    pub reason: String,
}

/// `coreCoverage`: every core check, and whether it ran or why not.
pub fn core_coverage(
    cfg: &LaunchkitConfig,
    flags: &Flags,
    results: &[CheckResult],
) -> Vec<CoreCoverage> {
    let by_id: HashMap<&str, &CheckResult> = results.iter().map(|r| (canonical(r.id), r)).collect();
    let ignored = |id: &str| names(&cfg.ignore, id);
    catalog::CHECKS
        .iter()
        .map(|check| {
            let id = check.id;
            let (status, reason) = match by_id.get(id) {
                Some(r) if r.skipped => (Status::Skipped, r.message.clone()),
                Some(r) if r.inconclusive => (Status::Inconclusive, r.message.clone()),
                Some(_) => (Status::Ran, String::new()),
                None => (
                    Status::Omitted,
                    omitted_reason(cfg, flags, check, ignored(id)).into(),
                ),
            };
            CoreCoverage { id, status, reason }
        })
        .collect()
}

fn omitted_reason(
    cfg: &LaunchkitConfig,
    flags: &Flags,
    check: &catalog::CoreCheck,
    ignored: bool,
) -> &'static str {
    let id = check.id;
    if names(&flags.skip, id) {
        "Excluded by --skip"
    } else if !flags.only.is_empty() && !names(&flags.only, id) {
        "Outside --only selection"
    } else if ignored {
        "Ignored in launchkit.yml"
    } else if check.opt_in || id == "security_headers" {
        "Optional check disabled in launchkit.yml"
    } else if id == "ssl" || id == "www_redirect" {
        "No production URL configured"
    } else if id == "health_endpoint" && cfg.checks.health_endpoint.runs(true) {
        "No production or staging URL configured"
    } else if SEO_CHECKS.contains(&id) && cfg.checks.seo_meta.runs(true) {
        "No supported layout or site URL detected"
    } else {
        "Disabled by scan configuration"
    }
}
