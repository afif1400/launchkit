pub mod canonical;
pub mod debug_statements;
#[cfg(test)]
mod debug_statements_tests;
pub mod email_auth;
#[cfg(test)]
mod email_auth_tests;
pub mod env_parity;
#[cfg(test)]
mod env_parity_tests;
pub mod error_pages;
#[cfg(test)]
mod error_pages_tests;
pub mod favicon;
#[cfg(test)]
mod favicon_tests;
pub mod health_endpoint;
#[cfg(test)]
mod health_endpoint_tests;
pub mod image_optimization;
#[cfg(test)]
mod image_optimization_tests;
pub mod index_now;
#[cfg(test)]
mod index_now_tests;
pub mod lang;
pub mod legal_pages;
#[cfg(test)]
mod legal_pages_tests;
pub mod license;
#[cfg(test)]
mod license_tests;
pub mod llms_txt;
pub mod og_twitter;
pub mod robots_txt;
pub mod secrets;
#[cfg(test)]
mod secrets_tests;
pub mod security_headers;
#[cfg(test)]
mod security_headers_tests;
pub mod seo_meta;
#[cfg(test)]
mod seo_tests;
pub mod sitemap;
pub mod ssl;
#[cfg(test)]
mod ssl_tests;
pub mod stripe_webhook;
#[cfg(test)]
mod stripe_webhook_tests;
pub mod structured_data;
pub mod viewport;
pub mod vulnerability;
pub mod wellknown;
#[cfg(test)]
mod wellknown_tests;
pub mod www_redirect;
#[cfg(test)]
mod www_redirect_tests;

use super::config::LaunchkitConfig;
use super::http::{is_local_url, Client, TIMEOUT};
use super::page::{prefetch_homepages, scan_client, Homepages, PageFetch, ProbeCache};
use super::report::{go_string, go_strings};
use super::services::{Evidence, LiveProbe};
use super::walk::Tracked;
use super::GoString;
use serde::Serialize;
use std::cell::Cell;
use std::collections::HashMap;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, Once, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warn,
    Error,
}

/// Go's `checks.FileCoverage`, in its JSON field order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FileCoverage {
    pub scanned: usize,
    pub oversized: usize,
    #[serde(rename = "unreadable_paths")]
    pub unreadable: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub bundled: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub excluded_lockfiles: usize,
    #[serde(rename = "size_limit_bytes")]
    pub size_limit: usize,
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "go_strings")]
    pub examples: Vec<GoString>,
}

impl FileCoverage {
    pub fn example(&mut self, path: &[u8], reason: &str) {
        if self.examples.len() < 5 {
            let text = [b"Not scanned: ", path, b" (", reason.as_bytes(), b")"].concat();
            self.examples.push(text.into());
        }
    }
}

/// Go's `checks.CheckResult`, in `output.JSONCheckResult` field order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CheckResult {
    pub id: &'static str,
    #[serde(serialize_with = "go_string")]
    pub title: &'static str,
    pub passed: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub skipped: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub inconclusive: bool,
    pub severity: Severity,
    #[serde(skip_serializing_if = "String::is_empty", serialize_with = "go_string")]
    pub message: String,
    /// What a service check saw on the live homepage.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_probe: Option<LiveProbe>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_coverage: Option<FileCoverage>,
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "go_strings")]
    pub finding_ids: Vec<GoString>,
    /// What a service check's verdict rests on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence_level: Option<Evidence>,
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "go_strings")]
    pub suggestions: Vec<GoString>,
    /// Lines the verbose human report prints under the result. Never in JSON.
    #[serde(skip)]
    pub details: Vec<GoString>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !b
}

pub struct Context<'a> {
    pub root: &'a Path,
    pub config: &'a LaunchkitConfig,
    pub tracked: Tracked,
}

/// The deployed site the checks ask: the scan's clients, each homepage
/// fetched once, and what each host serves for a path that cannot exist.
pub struct Site {
    /// The scan client, which may reach the configured local sites.
    pub client: Client,
    /// A client with no exemptions, for every other base.
    pub public: Client,
    /// The configured URLs that are local sites, without a trailing slash.
    pub local: Vec<String>,
    pub homepages: Homepages,
    pub probes: ProbeCache,
}

impl Site {
    /// The client for requests to `base`. Only a configured local site gets
    /// the scan client, so a public host cannot redirect a probe to it.
    pub fn client_for(&self, base: &str) -> &Client {
        if self.local.iter().any(|l| l == trim_slash(base)) {
            &self.client
        } else {
            &self.public
        }
    }
}

type SiteKey = (GoString, GoString);
type SiteCell = Arc<OnceLock<Arc<Site>>>;

// ponytail: one Site per configured URL pair for the life of the process,
// so every check of a scan shares one prefetch and one probe cache without
// a new Context field. Move it into Context when the scan builds one.
static SITES: LazyLock<Mutex<HashMap<SiteKey, SiteCell>>> = LazyLock::new(Mutex::default);

impl Context<'_> {
    /// The site for this scan's URLs, fetching the homepages on first use.
    pub fn site(&self) -> Arc<Site> {
        let urls = &self.config.urls;
        let cell = SITES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry((urls.staging.clone(), urls.production.clone()))
            .or_default()
            .clone();
        cell.get_or_init(|| {
            let client = scan_client(urls);
            let homepages = prefetch_homepages(urls, &client);
            let local = [&urls.staging, &urls.production]
                .into_iter()
                .map(|u| String::from_utf8_lossy(u))
                .filter(|u| !u.is_empty() && is_local_url(u))
                .map(|u| trim_slash(&u).to_string())
                .collect();
            Arc::new(Site {
                client,
                public: Client::new(TIMEOUT, &[]),
                local,
                homepages,
                probes: ProbeCache::default(),
            })
        })
        .clone()
    }

    pub fn staging_url(&self) -> String {
        String::from_utf8_lossy(&self.config.urls.staging).into_owned()
    }

    pub fn production_url(&self) -> String {
        String::from_utf8_lossy(&self.config.urls.production).into_owned()
    }

    pub fn url_configured(&self) -> bool {
        !self.config.urls.production.is_empty() || !self.config.urls.staging.is_empty()
    }

    /// Each environment's URL with what its homepage request found,
    /// staging first.
    fn environments<'s>(&self, site: &'s Site) -> [(&'static str, String, &'s PageFetch); 2] {
        [
            ("staging", self.staging_url(), &site.homepages.staging.fetch),
            (
                "prod",
                self.production_url(),
                &site.homepages.production.fetch,
            ),
        ]
    }

    /// Whether the homepage request to the environment at `raw_url` got no
    /// response at all, so probing more paths there would only wait out
    /// the timeout again.
    pub fn host_unreachable(&self, site: &Site, raw_url: &str) -> bool {
        if raw_url.is_empty() {
            return false;
        }
        let base = trim_slash(raw_url);
        self.environments(site)
            .into_iter()
            .find(|(_, url, _)| trim_slash(url) == base)
            .is_some_and(|(_, _, fetch)| fetch.attempted() && fetch.status == 0)
    }

    /// The configured environments to probe, staging first, each once,
    /// leaving out any the homepage request found down.
    pub fn probe_base_urls(&self, site: &Site) -> Vec<String> {
        let mut bases: Vec<String> = Vec::new();
        for raw in [self.staging_url(), self.production_url()] {
            let base = trim_slash(&raw).to_string();
            if base.is_empty() || bases.contains(&base) || self.host_unreachable(site, &base) {
                continue;
            }
            bases.push(base);
        }
        bases
    }

    /// "prod" or "staging" for a configured base URL, else the URL.
    pub fn env_name(&self, base_url: &str) -> String {
        let base = trim_slash(base_url);
        let production = self.production_url();
        let staging = self.staging_url();
        if !base.is_empty() && base == trim_slash(&production) {
            "prod".into()
        } else if !base.is_empty() && base == trim_slash(&staging) {
            "staging".into()
        } else {
            base.into()
        }
    }

    /// Why no configured environment could be measured, from the homepage
    /// requests: "prod: blocked (HTTP 403)". Empty when one answered
    /// normally, or when no request was made.
    pub fn site_unverified(&self, site: &Site) -> String {
        let mut reasons = Vec::new();
        let [staging, prod] = self.environments(site);
        for (name, url, fetch) in [prod, staging] {
            if url.is_empty() {
                continue;
            }
            if !fetch.attempted() {
                return String::new();
            }
            if fetch.status != 0 && !blocked_status(fetch.status) && fetch.status < 500 {
                return String::new();
            }
            reasons.push(format!("{name}: {}", fetch_failure(fetch.status)));
        }
        reasons.join("; ")
    }
}

pub fn trim_slash(url: &str) -> &str {
    url.strip_suffix('/').unwrap_or(url)
}

/// A status that means the host refused the scanner (bot protection, an
/// auth wall, a rate limit) rather than answering about the page.
pub fn blocked_status(status: u16) -> bool {
    matches!(status, 401 | 403 | 429)
}

/// What a request that produced nothing usable ran into, naming the
/// status so a blocked scan does not read as a site that is down.
pub fn fetch_failure(status: u16) -> String {
    match status {
        0 => "unreachable".into(),
        s if blocked_status(s) => format!("blocked (HTTP {s})"),
        s if s >= 500 => format!("server error (HTTP {s})"),
        s @ 200..=299 => format!("empty response (HTTP {s})"),
        s => format!("answered HTTP {s}"),
    }
}

/// One finding per missing item, so a later run can tell which are new.
fn missing_ids(items: &[&str]) -> Vec<GoString> {
    items
        .iter()
        .map(|item| format!("missing:{item}").into())
        .collect()
}

/// The result for a check that had a site to ask and got no usable
/// answer: a warning, never a miss.
pub fn inconclusive_result(
    id: &'static str,
    title: &'static str,
    subject: &str,
    reason: &str,
) -> CheckResult {
    CheckResult {
        details: Vec::new(),
        id,
        title,
        passed: false,
        skipped: false,
        inconclusive: true,
        severity: Severity::Warn,
        message: format!("Could not verify {subject}: {reason}"),
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: vec![
            "Run the scan again once the site answers, or from a network the site does not block"
                .into(),
        ],
    }
}

pub struct Check {
    pub id: &'static str,
    pub title: &'static str,
    pub run: fn(&Context) -> CheckResult,
}

/// The checks the Rust engine runs. Every other ID still needs the Go engine.
const PORTED: &[Check] = &[
    Check {
        id: "ads_txt",
        title: "ads.txt",
        run: wellknown::ads_txt,
    },
    Check {
        id: "debug_statements",
        title: "Debug statements",
        run: debug_statements::run,
    },
    Check {
        id: "email_auth",
        title: "Email authentication (SPF/DMARC)",
        run: email_auth::run,
    },
    Check {
        id: "env_parity",
        title: "Environment variables",
        run: env_parity::run,
    },
    Check {
        id: "error_pages",
        title: "Error pages (404, 500)",
        run: error_pages::run,
    },
    Check {
        id: "favicon",
        title: "Favicon and app icons",
        run: favicon::run,
    },
    Check {
        id: "humans_txt",
        title: "humans.txt",
        run: wellknown::humans_txt,
    },
    Check {
        id: "image_optimization",
        title: "Image optimization",
        run: image_optimization::run,
    },
    Check {
        id: "legal_pages",
        title: "Privacy & Terms pages",
        run: legal_pages::run,
    },
    Check {
        id: "license",
        title: "LICENSE file",
        run: license::run,
    },
    Check {
        id: "llms_txt",
        title: "llms.txt",
        run: llms_txt::run,
    },
    Check {
        id: "robots_txt",
        title: "robots.txt",
        run: robots_txt::run,
    },
    Check {
        id: "secrets",
        title: "Secrets scan",
        run: secrets::run,
    },
    Check {
        id: "sitemap",
        title: "sitemap.xml",
        run: sitemap::run,
    },
    Check {
        id: "seo_meta",
        title: "SEO metadata",
        run: seo_meta::run,
    },
    Check {
        id: "canonical",
        title: "Canonical URL",
        run: canonical::run,
    },
    Check {
        id: "og_twitter",
        title: "OG & Twitter cards configured",
        run: og_twitter::run,
    },
    Check {
        id: "viewport",
        title: "Viewport meta tag",
        run: viewport::run,
    },
    Check {
        id: "lang",
        title: "HTML lang attribute",
        run: lang::run,
    },
    Check {
        id: "structured_data",
        title: "Structured data (JSON-LD)",
        run: structured_data::run,
    },
    Check {
        id: "vulnerability",
        title: "Dependency vulnerabilities",
        run: vulnerability::run,
    },
    Check {
        id: "health_endpoint",
        title: "Health endpoint",
        run: health_endpoint::run,
    },
    Check {
        id: "security_headers",
        title: "Security headers",
        run: security_headers::run,
    },
    Check {
        id: "ssl",
        title: "SSL certificate",
        run: ssl::run,
    },
    Check {
        id: "www_redirect",
        title: "WWW redirect",
        run: www_redirect::run,
    },
    Check {
        id: "index_now",
        title: "IndexNow key file",
        run: index_now::run,
    },
    Check {
        id: "stripe",
        title: "Stripe",
        run: stripe_webhook::run,
    },
];

pub fn ported_ids() -> Vec<&'static str> {
    let mut ids: Vec<_> = PORTED.iter().map(|c| c.id).collect();
    ids.sort_unstable();
    ids
}

pub fn ported(id: &str) -> Option<&'static Check> {
    PORTED.iter().find(|c| c.id == id)
}

/// Go's `runOneCheck`: a panicking check reports itself as failed instead
/// of taking the scan down. A check that passes has no findings.
pub fn run_one(check: &Check, ctx: &Context) -> CheckResult {
    let mut r = guarded(check.id, check.title, || (check.run)(ctx));
    if r.passed {
        r.finding_ids.clear();
    }
    r
}

thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// Installed once, since checks run on several threads at a time: a
/// per-call swap of the global hook races and can leave a silent one.
static QUIET_HOOK: Once = Once::new();

/// Runs `run`, turning a panic into a failed result for the check `id`.
pub fn guarded(
    id: &'static str,
    title: &'static str,
    run: impl FnOnce() -> CheckResult,
) -> CheckResult {
    QUIET_HOOK.call_once(|| {
        let hook = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if !QUIET.get() {
                hook(info)
            }
        }));
    });
    let was = QUIET.replace(true);
    let outcome = panic::catch_unwind(AssertUnwindSafe(run));
    QUIET.set(was);
    outcome.unwrap_or_else(|payload| {
        let text = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        CheckResult {
            details: Vec::new(),
            id,
            title,
            passed: false,
            skipped: false,
            inconclusive: false,
            severity: Severity::Error,
            message: format!("Check failed: panic: {text}"),
            live_probe: None,
            evidence_level: None,
            file_coverage: None,
            finding_ids: Vec::new(),
            suggestions: Vec::new(),
        }
    })
}

#[cfg(test)]
mod guarded_tests {
    use super::guarded;
    use std::panic;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::thread;

    /// Two checks that overlap, the first finishing first, leave panics
    /// outside any check reported.
    #[test]
    fn overlapping_checks_keep_the_panic_hook() {
        guarded("a", "a", || panic!("installs the hook"));
        let seen = Arc::new(AtomicBool::new(false));
        let outer = panic::take_hook();
        let saw = seen.clone();
        panic::set_hook(Box::new(move |info| {
            if info.payload().downcast_ref::<&str>() == Some(&"outside") {
                saw.store(true, Ordering::SeqCst);
            } else {
                outer(info)
            }
        }));
        let overlap = |entered: mpsc::Sender<()>, go: mpsc::Receiver<()>| {
            thread::spawn(move || {
                guarded("a", "a", || {
                    entered.send(()).unwrap();
                    go.recv().unwrap();
                    panic!("inside")
                })
            })
        };
        let (a_in, a_entered) = mpsc::channel();
        let (a_go, a_wait) = mpsc::channel();
        let a = overlap(a_in, a_wait);
        a_entered.recv().unwrap();
        let (b_in, b_entered) = mpsc::channel();
        let (b_go, b_wait) = mpsc::channel();
        let b = overlap(b_in, b_wait);
        b_entered.recv().unwrap();
        a_go.send(()).unwrap();
        assert!(!a.join().unwrap().passed);
        b_go.send(()).unwrap();
        assert!(!b.join().unwrap().passed);
        let _ = panic::catch_unwind(|| panic!("outside"));
        assert!(seen.load(Ordering::SeqCst));
    }
}
