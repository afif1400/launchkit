//! The scan's view of the deployed site: each environment's homepage,
//! fetched once, and what each host serves for a path that cannot exist,
//! asked once per host and shared by every check that needs it.

use std::collections::HashMap;
use std::io::Read;
use std::net::IpAddr;
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::Duration;

use regex::bytes::Regex;
use sha2::{Digest, Sha256};
use ureq::http::HeaderMap;

use super::cancel;
use super::checks::blocked_status;
use super::config::UrlConfig;
use super::http::{addr_from_url, header, is_local_url, Client, Error, Response, Url, TIMEOUT};
use super::GoString;

/// How a homepage request went, apart from the body. The default value
/// means no request was made.
#[derive(Clone, Debug, Default)]
pub struct PageFetch {
    /// The URL requested, with the protocol a local URL lacked filled in.
    pub url: String,
    /// 0 when nothing answered.
    pub status: u16,
    pub headers: HeaderMap,
}

impl PageFetch {
    pub fn attempted(&self) -> bool {
        !self.url.is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    /// Empty unless the response was a usable page.
    pub html: GoString,
    pub fetch: PageFetch,
}

#[derive(Debug, Default)]
pub struct Homepages {
    pub staging: Page,
    pub production: Page,
}

impl Homepages {
    /// The first page that arrived, staging first, for checks that do not
    /// care which environment served it.
    pub fn html(&self) -> &GoString {
        if self.staging.html.is_empty() {
            &self.production.html
        } else {
            &self.staging.html
        }
    }
}

/// The scan's client. A configured local URL is trusted for its exact
/// `host:port` only, so a page on it cannot point the scan at any other
/// internal address.
pub fn scan_client(urls: &UrlConfig) -> Client {
    let exempt: Vec<String> = [&urls.production, &urls.staging]
        .into_iter()
        .map(|u| String::from_utf8_lossy(u).into_owned())
        .filter(|u| !u.is_empty() && is_local_url(u))
        .map(|u| addr_from_url(&u))
        .filter(|a| !a.is_empty())
        .collect();
    Client::new(TIMEOUT, &exempt)
}

/// Fetches both homepages in parallel. Production gets a client with no
/// exemptions unless production itself is a local URL, so a typo in the
/// config cannot aim it at an internal address.
pub fn prefetch_homepages(urls: &UrlConfig, scan: &Client) -> Homepages {
    let staging = String::from_utf8_lossy(&urls.staging).into_owned();
    let production = String::from_utf8_lossy(&urls.production).into_owned();
    thread::scope(|s| {
        let staging = s.spawn(|| fetch_page(scan, &staging));
        let production = s.spawn(|| {
            let client = if is_local_url(&production) {
                scan.clone()
            } else {
                Client::new(TIMEOUT, &[])
            };
            fetch_page(&client, &production)
        });
        Homepages {
            staging: staging.join().unwrap_or_default(),
            production: production.join().unwrap_or_default(),
        }
    })
}

const RETRY_DELAY: Duration = Duration::from_millis(500);

/// Fetches one page. A failed first request is retried once: on a host
/// that scales to zero, the first request is the one that wakes it.
pub fn fetch_page(client: &Client, raw_url: &str) -> Page {
    if raw_url.is_empty() {
        return Page::default();
    }
    let target = format!("{}/", raw_url.strip_suffix('/').unwrap_or(raw_url));
    let mut attempt = try_url(client, &target);
    if attempt.0.is_err() && !cancel::requested() {
        thread::sleep(RETRY_DELAY);
        if !cancel::requested() {
            attempt = try_url(client, &target);
        }
    }
    let (result, url) = attempt;
    let mut fetch = PageFetch {
        url,
        ..PageFetch::default()
    };
    let html = result.ok().and_then(|response| {
        fetch.status = response.status;
        fetch.headers = response.headers.clone();
        if !(200..400).contains(&fetch.status) {
            return None;
        }
        let mut body = Vec::new();
        response.into_body().read_to_end(&mut body).ok()?;
        if is_challenge_page(&fetch.headers, &body) {
            fetch.status = 403;
            return None;
        }
        Some(body)
    });
    Page {
        html: html.unwrap_or_default().into(),
        fetch,
    }
}

/// Requests `url`. A local URL written without a protocol tries https,
/// then http; one written with a protocol falls back to the other.
pub fn try_url(client: &Client, url: &str) -> (Result<Response, Error>, String) {
    let has_protocol = url.starts_with("http://") || url.starts_with("https://");
    if !is_local_url(url) {
        return (client.get(url), url.to_string());
    }
    let candidates = if has_protocol {
        let alternate = match url.strip_prefix("http://") {
            Some(rest) => format!("https://{rest}"),
            None => format!("http://{}", &url["https://".len()..]),
        };
        [url.to_string(), alternate]
    } else {
        [format!("https://{url}"), format!("http://{url}")]
    };
    let mut last = None;
    for candidate in candidates {
        match client.get(&candidate) {
            Ok(response) => return (Ok(response), candidate),
            Err(e) => last = Some(e),
        }
    }
    (Err(last.expect("two candidates")), url.to_string())
}

const CHALLENGE_TITLES: [&str; 2] = [
    "<title>just a moment...</title>",
    "<title>attention required! | cloudflare</title>",
];

/// Whether a successful response is a bot-protection interstitial rather
/// than the page asked for. Loading a vendor's detection script is not
/// enough; these are signals only a challenge carries.
pub fn is_challenge_page(headers: &HeaderMap, body: &[u8]) -> bool {
    if header(headers, "cf-mitigated")
        .trim()
        .eq_ignore_ascii_case("challenge")
    {
        return true;
    }
    let lower = String::from_utf8_lossy(&body[..body.len().min(4096)]).to_lowercase();
    CHALLENGE_TITLES.iter().any(|t| lower.contains(t))
        || lower.contains("sucuri_cloudproxy_js")
        || (body.len() < 2048 && lower.contains("_incapsula_resource"))
}

pub const CATCH_ALL_PROBE_PATHS: [&str; 2] = [
    "/preflight-404-probe-please-do-not-exist",
    "/preflight-404-probe-also-does-not-exist",
];

/// What a host serves for paths that cannot exist.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CatchAll {
    /// The host answers 2xx (an SPA rewrite or catch-all route) instead of 404.
    pub answers: bool,
    pub digest: [u8; 32],
    /// Two such paths got different bodies, so the digest cannot recognise
    /// the shell.
    pub unstable: bool,
    pub html: bool,
}

impl CatchAll {
    /// Whether a 2xx body could be the catch-all answer rather than a real
    /// page.
    pub fn serves(&self, digest: &[u8; 32]) -> bool {
        self.answers && (self.unstable || self.digest == *digest)
    }

    /// `serves` for a body known not to be HTML. An unstable HTML shell
    /// cannot be a text file, so a real file on such a host still counts.
    pub fn serves_file(&self, digest: &[u8; 32]) -> bool {
        self.answers && (self.digest == *digest || (self.unstable && !self.html))
    }
}

#[derive(Default)]
pub struct ProbeCache {
    shells: Mutex<HashMap<String, Arc<Mutex<Option<CatchAll>>>>>,
}

impl ProbeCache {
    /// What `base_url` serves for paths that cannot exist, asking the host
    /// once per scan however many checks want it. An answer cut short by
    /// the client's deadline is not kept, so a later check asks again.
    pub fn catch_all(&self, client: &Client, base_url: &str) -> CatchAll {
        let base = base_url.strip_suffix('/').unwrap_or(base_url);
        if base.is_empty() {
            return CatchAll::default();
        }
        let entry = self
            .shells
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(base.to_string())
            .or_default()
            .clone();
        let mut cached = entry.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(found) = &*cached {
            return found.clone();
        }
        let found = probe_catch_all(client, base);
        if !client.expired() {
            *cached = Some(found.clone());
        }
        found
    }
}

fn probe_catch_all(client: &Client, base: &str) -> CatchAll {
    let [first, second] = thread::scope(|s| {
        CATCH_ALL_PROBE_PATHS
            .map(|path| s.spawn(move || fetch_on_site(client, &format!("{base}{path}"))))
            .map(|h| h.join().unwrap_or_default())
    });
    if !first.ok() {
        return CatchAll::default();
    }
    let digest = first.digest(CATCH_ALL_PROBE_PATHS[0]);
    CatchAll {
        answers: true,
        digest,
        unstable: second.ok() && second.digest(CATCH_ALL_PROBE_PATHS[1]) != digest,
        html: first.is_html(),
    }
}

/// The final answer to a request that followed redirects only while they
/// stayed on the site.
#[derive(Debug, Default)]
pub struct ProbeAnswer {
    /// Nothing answered.
    pub failed: bool,
    pub status: u16,
    pub headers: HeaderMap,
    /// The first MiB of a 2xx body; empty otherwise.
    pub body: Vec<u8>,
    /// The URL that produced the final response.
    pub url: String,
    pub redirected: bool,
    /// The host redirected to another site; `status` is that redirect's.
    pub off_site: bool,
    /// The host redirected to a login page.
    pub auth_wall: bool,
}

impl ProbeAnswer {
    /// A usable 2xx answer.
    pub fn ok(&self) -> bool {
        !self.failed && (200..300).contains(&self.status) && !self.off_site && !self.auth_wall
    }

    /// Whether the answer says anything about the path. A host that could
    /// not be reached, refused the scanner, failed with a 5xx, or bounced
    /// the request to a login page or another site has not answered.
    pub fn conclusive(&self) -> bool {
        !self.failed
            && !self.off_site
            && !self.auth_wall
            && !blocked_status(self.status)
            && self.status < 500
    }

    pub fn digest(&self, request_path: &str) -> [u8; 32] {
        page_digest(&self.body, request_path)
    }

    pub fn is_html(&self) -> bool {
        looks_like_html(&header(&self.headers, "content-type"), &self.body)
    }
}

const MAX_SITE_HOPS: usize = 4;

const PROBE_BODY_LIMIT: u64 = 1 << 20;

/// Requests `raw_url`, following redirects by hand and stopping at the
/// first one that leaves the site or lands on a login page. Judging the
/// final response tells an apex-to-www or trailing-slash redirect from a
/// page that exists. Every hop goes through the client's address check.
pub fn fetch_on_site(client: &Client, raw_url: &str) -> ProbeAnswer {
    let mut client = client.without_redirects();
    let mut current = raw_url.to_string();
    let mut answer = ProbeAnswer::default();
    let mut hop = 0;
    loop {
        client = client.for_hop(&current);
        let (result, requested) = try_url(&client, &current);
        let Ok(response) = result else {
            return ProbeAnswer {
                failed: true,
                url: current,
                ..ProbeAnswer::default()
            };
        };
        answer.status = response.status;
        answer.headers = response.headers.clone();
        answer.url = requested;
        if !(300..400).contains(&answer.status) || hop >= MAX_SITE_HOPS {
            if (200..300).contains(&answer.status) {
                let _ = response
                    .into_body()
                    .take(PROBE_BODY_LIMIT)
                    .read_to_end(&mut answer.body);
            }
            return answer;
        }
        let location = response.header("location");
        if is_auth_redirect(&location) {
            answer.auth_wall = true;
            return answer;
        }
        match resolve_on_site(&answer.url, &location) {
            Some(next) => {
                answer.redirected = true;
                current = next;
                hop += 1;
            }
            None => {
                answer.off_site = true;
                return answer;
            }
        }
    }
}

/// Resolves a redirect's Location against the URL that sent it, when the
/// target stays on the same site.
pub fn resolve_on_site(from: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty() {
        return None;
    }
    let base = Url::parse(from)?;
    let target = base.resolve(&Url::parse(location)?);
    if target.user.is_some() || !matches!(target.scheme.as_str(), "http" | "https") {
        return None;
    }
    same_site(base.hostname(), target.hostname()).then(|| target.to_string())
}

/// The same host, or the same registrable domain (example.com and
/// www.example.com). Hosts under a platform's shared suffix, such as two
/// vercel.app apps, are different sites.
pub fn same_site(a: &str, b: &str) -> bool {
    let a = a.strip_suffix('.').unwrap_or(a).to_lowercase();
    let b = b.strip_suffix('.').unwrap_or(b).to_lowercase();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    if a.parse::<IpAddr>().is_ok() || b.parse::<IpAddr>().is_ok() {
        return false;
    }
    matches!((registrable_domain(&a), registrable_domain(&b)), (Some(x), Some(y)) if x == y)
}

pub fn registrable_domain(host: &str) -> Option<&str> {
    if host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return None;
    }
    psl::domain_str(host)
}

/// Whether a redirect points at a login or sign-in page, which must not
/// count as the requested page existing.
pub fn is_auth_redirect(location: &str) -> bool {
    if location.is_empty() {
        return false;
    }
    let path = match Url::parse(location) {
        Some(url) if !url.path.is_empty() => url.path.to_lowercase(),
        _ => location.to_lowercase(),
    };
    [
        "login",
        "signin",
        "sign-in",
        "sign_in",
        "/auth",
        "authenticate",
        "session/new",
        "/account",
    ]
    .iter()
    .any(|marker| path.contains(marker))
}

static PER_REQUEST_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i-u)<input\b[^>]*\btype[\t\n\f\r ]*=[\t\n\f\r ]*["']?hidden\b[^>]*>|<meta\b[^>]*(?:csrf|xsrf|_token)[^>]*>"#,
    )
    .unwrap()
});

static PER_REQUEST_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i-u)[\w-]*(?:nonce|csrf|xsrf|authenticity_token)[\w-]*["']?[\t\n\f\r ]*[:=][\t\n\f\r ]*(?:"[^"]*"|'[^']*')"#,
    )
    .unwrap()
});

static HTML_COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s-u)<!--.*?-->").unwrap());

/// sha256 of the first MiB of a body without what a server stamps fresh on
/// every request (CSP nonces, CSRF tokens, hidden inputs) and without the
/// request path, which soft-404 pages often echo.
pub fn page_digest(body: &[u8], request_path: &str) -> [u8; 32] {
    let mut text = body[..body.len().min(PROBE_BODY_LIMIT as usize)].to_vec();
    if !request_path.is_empty() {
        text = replace_all(&text, request_path.as_bytes());
    }
    let text = PER_REQUEST_TAG.replace_all(&text, &b""[..]);
    let text = PER_REQUEST_VALUE.replace_all(&text, &b""[..]);
    Sha256::digest(&text).into()
}

fn replace_all(haystack: &[u8], needle: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(haystack.len());
    let mut rest = haystack;
    while let Some(i) = rest.windows(needle.len()).position(|w| w == needle) {
        out.extend_from_slice(&rest[..i]);
        rest = &rest[i + needle.len()..];
    }
    out.extend_from_slice(rest);
    out
}

/// Whether a response is an HTML page, by its content type or by its first
/// bytes once a byte order mark and leading comments are out of the way.
pub fn looks_like_html(content_type: &str, body: &[u8]) -> bool {
    if content_type.to_lowercase().contains("text/html") {
        return true;
    }
    let head = &body[..body.len().min(2048)];
    let head = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
    let lower = String::from_utf8_lossy(head).trim().to_lowercase();
    let stripped = HTML_COMMENT.replace_all(lower.as_bytes(), &b""[..]);
    let stripped = String::from_utf8_lossy(&stripped);
    let start = stripped.trim();
    ["<!doctype html", "<html", "<head", "<body"]
        .iter()
        .any(|prefix| start.starts_with(prefix))
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
