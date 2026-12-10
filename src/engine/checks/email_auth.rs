//! SPF and DMARC records of the email sending domain, looked up in DNS.

use super::{CheckResult, Context, Severity};
use crate::engine::config::{OptIn, PreflightConfig};
use crate::engine::dns;
use crate::engine::http::Url;
use crate::engine::{go_to_lower, go_trim_space};
use std::net::IpAddr;
use std::thread;

const ID: &str = "email_auth";
const TITLE: &str = "Email authentication (SPF/DMARC)";
const ADD_SPF: &str = "Add SPF record: v=spf1 include:... ~all";

/// What one domain's lookup found for one kind of record.
#[derive(Debug, PartialEq)]
pub enum Found {
    Valid(String),
    Absent,
    /// A record that exists and is wrong, which mail receivers ignore.
    Invalid {
        problem: String,
        record: String,
    },
    Failed(String),
}

pub fn run(ctx: &Context) -> CheckResult {
    judge(ctx.config, &dns::txt)
}

/// The check with `lookup` as its TXT lookup.
pub fn judge(
    config: &PreflightConfig,
    lookup: &(impl Fn(&str) -> Result<Vec<Vec<u8>>, dns::Error> + Sync),
) -> CheckResult {
    let OptIn::Enabled(cfg) = &config.checks.email_auth else {
        return skipped("Email authentication not enabled".into());
    };
    let mut domain = String::from_utf8_lossy(&cfg.domain).into_owned();
    let spf_domains;
    let dmarc_domains;
    let mut note = "";
    if domain.is_empty() {
        let host = production_host(&config.urls.production);
        if host.is_empty() {
            return skipped("Skipped: set checks.emailAuth.domain to the email sending domain (there is no production URL to take it from)".into());
        }
        // A name on a hosting platform's shared suffix (myapp.vercel.app)
        // cannot hold the site's mail records.
        if platform_host(&host) {
            return skipped(format!("Skipped: {host} is a hosting platform subdomain; set checks.emailAuth.domain to the email sending domain"));
        }
        spf_domains = mail_domain_candidates(&host);
        dmarc_domains = spf_domains.clone();
        // Advice names the organizational domain, where a missing record
        // belongs.
        domain = spf_domains.last().cloned().unwrap_or_default();
        note = " (domain from production URL; set checks.emailAuth.domain to choose it)";
    } else {
        spf_domains = vec![domain.clone()];
        dmarc_domains = mail_domain_candidates(&domain);
    }
    let ((spf, spf_domain), (dmarc, dmarc_domain)) = thread::scope(|s| {
        let dmarc = s.spawn(|| {
            lookup_first(&dmarc_domains, |d| {
                records(lookup(&format!("_dmarc.{d}")), evaluate_dmarc)
            })
        });
        let spf = lookup_first(&spf_domains, |d| records(lookup(d), evaluate_spf));
        (spf, dmarc.join().unwrap())
    });
    verdict(&domain, note, (&spf, &spf_domain), (&dmarc, &dmarc_domain))
}

fn verdict(
    domain: &str,
    note: &str,
    (spf, spf_domain): (&Found, &str),
    (dmarc, dmarc_domain): (&Found, &str),
) -> CheckResult {
    let mut result = CheckResult {
        details: Vec::new(),
        id: ID,
        title: TITLE,
        passed: false,
        skipped: false,
        inconclusive: false,
        severity: Severity::Warn,
        message: String::new(),
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: Vec::new(),
    };
    let mut problems = Vec::new();
    let mut suggestions: Vec<String> = Vec::new();
    if matches!(spf, Found::Invalid { .. }) || matches!(dmarc, Found::Invalid { .. }) {
        match spf {
            Found::Invalid { problem, record } => {
                problems.push(format!(
                    "SPF for {spf_domain}: {}",
                    describe(problem, record)
                ));
                suggestions.push(
                    "Publish exactly one SPF record, for example: v=spf1 include:... ~all".into(),
                );
            }
            Found::Absent => {
                problems.push("SPF missing".into());
                suggestions.push(ADD_SPF.into());
            }
            Found::Valid(_) | Found::Failed(_) => {}
        }
        match dmarc {
            Found::Invalid { problem, record } => {
                problems.push(format!(
                    "DMARC for {dmarc_domain}: {}",
                    describe(problem, record)
                ));
                suggestions.push(format!("Publish exactly one DMARC record at _dmarc.{domain} with a p= policy of none, quarantine, or reject"));
            }
            Found::Absent => {
                problems.push("DMARC missing".into());
                suggestions.push(format!("Add DMARC record at _dmarc.{domain}"));
            }
            Found::Valid(_) | Found::Failed(_) => {}
        }
        result.message = format!("Invalid record: {}{note}", problems.join("; "));
    } else if matches!(spf, Found::Failed(_)) || matches!(dmarc, Found::Failed(_)) {
        for (kind, found) in [("SPF", spf), ("DMARC", dmarc)] {
            if let Found::Failed(e) = found {
                problems.push(format!("{kind} lookup failed: {e}"));
            }
        }
        result.inconclusive = true;
        result.message = format!(
            "DNS lookup error for {domain}: {}{note}",
            problems.join("; ")
        );
        suggestions = vec![
            "Check your network connection and DNS resolver".into(),
            "Verify checks.emailAuth.domain is the email sending domain".into(),
        ];
    } else if let (Found::Valid(_), Found::Valid(_)) = (spf, dmarc) {
        result.passed = true;
        result.severity = Severity::Info;
        result.message = if spf_domain == dmarc_domain {
            format!("SPF and DMARC configured for {spf_domain}{note}")
        } else {
            format!("SPF configured for {spf_domain}, DMARC for {dmarc_domain}{note}")
        };
    } else {
        let mut missing = Vec::new();
        match spf {
            Found::Valid(record) => suggestions.push(format!("SPF: {}", truncate(record, 60))),
            _ => {
                missing.push("SPF");
                suggestions.push(ADD_SPF.into());
            }
        }
        match dmarc {
            Found::Valid(record) => suggestions.push(format!("DMARC: {}", truncate(record, 60))),
            _ => {
                missing.push("DMARC");
                suggestions.push(format!("Add DMARC record at _dmarc.{domain}"));
            }
        }
        result.message = format!("Missing: {} for {domain}{note}", missing.join(", "));
    }
    result.suggestions = suggestions.into_iter().map(Into::into).collect();
    result
}

fn skipped(message: String) -> CheckResult {
    CheckResult {
        details: Vec::new(),
        id: ID,
        title: TITLE,
        passed: false,
        skipped: true,
        inconclusive: false,
        severity: Severity::Info,
        message,
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: Vec::new(),
    }
}

/// The host of a production URL for the mail-domain fallback, or "" when
/// there is none worth looking up: no URL, an IP literal, or a single-label
/// host such as localhost.
pub fn production_host(raw: &[u8]) -> String {
    let raw = String::from_utf8_lossy(go_trim_space(raw));
    let Some(url) = Url::parse(&raw) else {
        return String::new();
    };
    let hostname = url.hostname();
    let host = go_to_lower(hostname.strip_suffix('.').unwrap_or(hostname));
    if host.parse::<IpAddr>().is_ok() || !host.contains('.') {
        return String::new();
    }
    host
}

/// Whether `host` is a name under a hosting platform's shared suffix.
fn platform_host(host: &str) -> bool {
    let host = go_to_lower(host.strip_suffix('.').unwrap_or(host));
    let suffix = psl::suffix(host.as_bytes());
    // An unlisted TLD also has no type, with the bare last label as its
    // suffix. A platform suffix always has a dot.
    suffix.is_some_and(|s| {
        s.typ() != Some(psl::Type::Icann) && s.as_bytes().contains(&b'.') && s != host.as_bytes()
    })
}

/// The domains to try for a host, most specific first: the host itself,
/// then its organizational domain when that differs.
pub fn mail_domain_candidates(host: &str) -> Vec<String> {
    let host = go_to_lower(go_trim_space(host.as_bytes()));
    let host = host.strip_suffix('.').unwrap_or(&host).to_string();
    let org = crate::engine::page::registrable_domain(&host).map(str::to_string);
    let mut candidates = vec![host];
    candidates.extend(org.filter(|o| *o != candidates[0]));
    candidates
}

/// The first domain whose lookup found anything but an absent record, with
/// that domain. A failure or a malformed record on a more specific domain
/// is never hidden by a valid record on its parent.
pub fn lookup_first(domains: &[String], lookup: impl Fn(&str) -> Found) -> (Found, String) {
    for d in domains {
        match lookup(d) {
            Found::Absent => {}
            found => return (found, d.clone()),
        }
    }
    (Found::Absent, String::new())
}

fn records(answer: Result<Vec<Vec<u8>>, dns::Error>, evaluate: fn(&[String]) -> Found) -> Found {
    match answer {
        Ok(records) => {
            let records: Vec<String> = records
                .iter()
                .map(|r| String::from_utf8_lossy(r).into_owned())
                .collect();
            evaluate(&records)
        }
        Err(dns::Error::NotFound) => Found::Absent,
        Err(dns::Error::Failed(e)) => Found::Failed(e),
    }
}

fn invalid(problem: impl Into<String>, record: &str) -> Found {
    Found::Invalid {
        problem: problem.into(),
        record: record.to_string(),
    }
}

pub fn evaluate_spf(records: &[String]) -> Found {
    let mut found: Option<&str> = None;
    for record in records {
        let first = record.split_whitespace().next().unwrap_or_default();
        if go_to_lower(first) != "v=spf1" {
            continue;
        }
        if let Some(found) = found {
            return invalid("multiple SPF records", found);
        }
        found = Some(record);
    }
    let Some(found) = found else {
        return Found::Absent;
    };
    let fields: Vec<&str> = found.split_whitespace().collect();
    if fields.len() < 2 {
        return invalid("SPF record has no mechanisms", found);
    }
    for field in &fields[1..] {
        let qualified = go_to_lower(field);
        let field = qualified.trim_start_matches(['+', '-', '~', '?']);
        let (name, argument) = match field.split_once(':') {
            Some((name, argument)) => (name, Some(argument)),
            None => (field, None),
        };
        if let Some((k, v)) = name.split_once('=') {
            if k.is_empty() || v.is_empty() {
                return invalid(format!("invalid SPF modifier {field}"), found);
            }
            continue;
        }
        match name {
            "all" if argument.is_some() => return invalid("invalid SPF all mechanism", found),
            // A bare "all" has the default "+" qualifier. Either way the
            // record lets every server on the internet send as the domain.
            "all" if qualified == "all" || qualified == "+all" => {
                return invalid(
                    format!(
                        "SPF record ends in {qualified}, which lets any server send as this domain"
                    ),
                    found,
                )
            }
            "include" | "exists" | "ip4" | "ip6" if argument.is_none_or(str::is_empty) => {
                return invalid(
                    format!("SPF mechanism {name} is missing its argument"),
                    found,
                )
            }
            "all" | "include" | "exists" | "ip4" | "ip6" | "a" | "mx" | "ptr" => {}
            _ if name.starts_with("a/") || name.starts_with("mx/") => {}
            _ => return invalid(format!("unknown SPF mechanism {name}"), found),
        }
    }
    Found::Valid(found.to_string())
}

pub fn evaluate_dmarc(records: &[String]) -> Found {
    let mut found: Option<&str> = None;
    for record in records {
        let mut tags = record.split(';');
        let version: String = tags.next().unwrap_or_default().split_whitespace().collect();
        // The version tag may have spaces around "=", and tag names and
        // policy values are case-insensitive (RFC 7489).
        if !version.eq_ignore_ascii_case("v=DMARC1") {
            continue;
        }
        if let Some(found) = found {
            return invalid("multiple DMARC records", found);
        }
        let mut policy = String::new();
        let mut seen = Vec::new();
        for tag in tags {
            let tag = tag.trim();
            if tag.is_empty() {
                continue;
            }
            let (k, v) = tag.split_once('=').unwrap_or((tag, ""));
            let k = go_to_lower(k.trim());
            if !tag.contains('=') || seen.contains(&k) {
                return invalid(format!("invalid or duplicate DMARC tag {k}"), record);
            }
            if k == "p" {
                policy = go_to_lower(v.trim());
            }
            seen.push(k);
        }
        if !matches!(policy.as_str(), "none" | "quarantine" | "reject") {
            return invalid("DMARC record has no valid p= policy", record);
        }
        found = Some(record);
    }
    found.map_or(Found::Absent, |r| Found::Valid(r.to_string()))
}

/// The problem followed by the record, shortened and kept to one line.
fn describe(problem: &str, record: &str) -> String {
    let record = record.split_whitespace().collect::<Vec<_>>().join(" ");
    if record.is_empty() {
        return problem.to_string();
    }
    format!("{problem} ({})", truncate(&record, 80))
}

/// `s` cut to at most `max` bytes with "..." at the end, at a character
/// boundary.
pub fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max - 3;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}
