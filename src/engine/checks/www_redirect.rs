//! Whether the www and bare names of the production domain both answer,
//! and land on one canonical host.

use std::net::IpAddr;
use std::thread;

use super::{blocked_status, fetch_failure, inconclusive_result, CheckResult, Context, Severity};
use crate::engine::http::{is_local_url, Client, Error, Url, TIMEOUT};
use crate::engine::page::registrable_domain;

const ID: &str = "www_redirect";
const TITLE: &str = "WWW redirect";

/// Why a request got no response.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Failure {
    Unresolved,
    Certificate,
    Timeout,
    Unreachable,
}

impl Failure {
    pub(super) fn of(e: &Error) -> Failure {
        match e {
            Error::Unresolved(_) => Failure::Unresolved,
            Error::Certificate(_) => Failure::Certificate,
            Error::Timeout(_) => Failure::Timeout,
            Error::PrivateAddress(_) | Error::Request(_) => Failure::Unreachable,
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Failure::Unresolved => "does not resolve",
            Failure::Certificate => "has a TLS certificate error",
            Failure::Timeout => "timed out",
            Failure::Unreachable => "is unreachable",
        }
    }
}

/// Where a request ended up after redirects, and the status of that last
/// response.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Landed {
    pub url: String,
    pub status: u16,
}

pub(super) type Answer = Result<Landed, Failure>;

pub fn run(ctx: &Context) -> CheckResult {
    let client = Client::new(TIMEOUT, &[]);
    judge(&ctx.production_url(), |url| final_answer(&client, url))
}

/// The verdict for `production`, with `fetch` asking where a URL lands.
pub(super) fn judge(production: &str, fetch: impl Fn(&str) -> Answer + Sync) -> CheckResult {
    if production.is_empty() {
        return skipped("No production URL configured".into());
    }
    let Some(url) = Url::parse(production) else {
        return result(Severity::Warn, "Invalid production URL".into(), &[]);
    };
    let host = url.hostname();
    if is_local_url(production) {
        return skipped("Skipped for local URL".into());
    }
    // An address has no www name to ask for.
    if host.parse::<IpAddr>().is_ok() {
        return skipped(format!("Skipped for IP address {host}"));
    }
    // Only the registrable domain has a www counterpart: nobody types
    // www.app.example.com.
    if registrable_domain(host).is_some_and(|apex| host != apex && host != format!("www.{apex}")) {
        return skipped(format!("Skipped for subdomain {host}"));
    }
    // A name directly under a hosting platform's shared suffix is the whole
    // site; its owner cannot create a www record under it.
    if platform_host(host) {
        return skipped(format!("Skipped for platform subdomain {host}"));
    }

    let (www_host, bare_host) = match host.strip_prefix("www.") {
        Some(bare) => (host.to_string(), bare.to_string()),
        None => (format!("www.{host}"), host.to_string()),
    };
    let scheme = if url.scheme.is_empty() {
        "https"
    } else {
        &url.scheme
    };
    // The port stays: without it the check would ask another server.
    let port = match url.port() {
        "" => String::new(),
        p => format!(":{p}"),
    };
    let www_url = format!("{scheme}://{www_host}{port}");
    let bare_url = format!("{scheme}://{bare_host}{port}");
    let fetch = &fetch;
    let (www, bare) = thread::scope(|s| {
        let www = s.spawn(|| fetch(&www_url));
        let bare = fetch(&bare_url);
        (www.join().unwrap_or(Err(Failure::Unreachable)), bare)
    });

    let (www, bare) = match (www, bare) {
        (Err(w), Err(b)) => {
            return result(
                Severity::Warn,
                format!(
                    "Neither www nor non-www is reachable (www {}, non-www {})",
                    w.describe(),
                    b.describe()
                ),
                &[
                    "Check your DNS configuration",
                    "Ensure both www and non-www have DNS records",
                ],
            )
        }
        (Err(w), _) => {
            return result(
                Severity::Warn,
                format!("www.{bare_host} {}", w.describe()),
                &[
                    "Add a CNAME or A record for www subdomain",
                    "Or redirect www to non-www in your DNS/CDN",
                ],
            )
        }
        (_, Err(b)) => {
            return result(
                Severity::Warn,
                format!("{bare_host} (non-www) {}", b.describe()),
                &[
                    "Add an A record for the apex domain",
                    "Or redirect non-www to www in your DNS/CDN",
                ],
            )
        }
        (Ok(w), Ok(b)) => (w, b),
    };

    let www_final = landed_host(&www.url);
    let bare_final = landed_host(&bare.url);
    let www_norm = www_final.strip_prefix("www.").unwrap_or(&www_final);
    let bare_norm = bare_final.strip_prefix("www.").unwrap_or(&bare_final);
    if www_norm != bare_norm {
        return result(
            Severity::Warn,
            "www and non-www resolve to different domains".into(),
            &[
                "Configure redirects so both point to your canonical URL",
                &format!("www → {www_final}, non-www → {bare_final}"),
            ],
        );
    }
    if www_final == bare_final {
        let canonical = if www_final.starts_with("www.") {
            "www"
        } else {
            "non-www"
        };
        return passed(format!("Both redirect to {canonical} ({www_final})"));
    }
    // Each name answers on its own host. Resolving is not serving: an
    // unconfigured vhost answers 404 or 5xx on a name that resolves fine.
    let sides = [(&www_host, &www), (&bare_host, &bare)];
    if let Some((host, side)) = sides.iter().find(|(_, a)| blocked_status(a.status)) {
        let reason = format!("{host} {}", fetch_failure(side.status));
        return inconclusive_result(ID, TITLE, "the www redirect", &reason);
    }
    if let Some((host, side)) = sides.iter().find(|(_, a)| a.status >= 400) {
        return result(
            Severity::Warn,
            format!(
                "{host} resolves but answers HTTP {} instead of serving or redirecting",
                side.status
            ),
            &["Configure the web server or CDN to redirect this name to your canonical URL"],
        );
    }
    passed("Both www and non-www resolve correctly".into())
}

/// Asks with HEAD, and again with GET when HEAD gets an error status:
/// some servers reject HEAD or answer it differently.
pub(super) fn final_answer(client: &Client, url: &str) -> Answer {
    let ask = |head: bool| {
        let response = if head {
            client.head(url)
        } else {
            client.get(url)
        };
        response
            .map(|r| Landed {
                url: r.url,
                status: r.status,
            })
            .map_err(|e| Failure::of(&e))
    };
    match ask(true) {
        Ok(landed) if landed.status >= 400 => ask(false).or(Ok(landed)),
        answer => answer,
    }
}

fn landed_host(url: &str) -> String {
    Url::parse(url).map_or_else(|| url.to_string(), |u| u.hostname().to_string())
}

/// Whether `host` sits directly under a suffix a hosting platform hands
/// out (myapp.vercel.app, user.github.io).
pub(super) fn platform_host(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host).to_lowercase();
    psl::suffix(host.as_bytes()).is_some_and(|suffix| {
        suffix.typ() != Some(psl::Type::Icann)
            && suffix.as_bytes().contains(&b'.')
            && host.as_bytes() != suffix.as_bytes()
    })
}

fn passed(message: String) -> CheckResult {
    CheckResult {
        passed: true,
        ..result(Severity::Info, message, &[])
    }
}

fn skipped(message: String) -> CheckResult {
    CheckResult {
        skipped: true,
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
