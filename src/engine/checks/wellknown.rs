//! What robots.txt, sitemap.xml, llms.txt, ads.txt and humans.txt share:
//! finding the file in the project's web roots, asking the deployed site
//! for it, checking that what came back is that kind of file, and combining
//! the two answers into one result.

use std::ffi::OsString;
use std::io::Read;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Instant;

use regex::bytes::Regex;

use super::{
    blocked_status, fetch_failure, inconclusive_result, trim_slash, CheckResult, Context, Severity,
    Site,
};
use crate::engine::config::OptIn;
use crate::engine::http::{Url, TIMEOUT};
use crate::engine::page::{looks_like_html, page_digest, registrable_domain, try_url};
use crate::engine::text::{contains, go_lower, go_re};
use crate::engine::walk::read_source_file;
use crate::engine::{cancel, go_to_lower, go_trim_space};

/// One well-known file: where a project keeps it, where a site serves it,
/// and how to tell it from a page that only answered 200.
pub struct WellKnownFile {
    pub id: &'static str,
    /// The file name, which is also the check's title.
    pub name: &'static str,
    /// Paths under a web root where the file can sit.
    static_names: &'static [&'static str],
    /// Paths to ask the deployed site for, in order.
    url_paths: &'static [&'static str],
    /// Also ask production's parent domains, for a file that legitimately
    /// lives on the organization's main site.
    parents: bool,
    valid: fn(&[u8]) -> bool,
    /// The format is too free-form for `valid` to rule out a catch-all
    /// answer, so a hit is also compared with what the host serves for a
    /// path that cannot exist.
    weak_shape: bool,
}

pub const ROBOTS_TXT: WellKnownFile = WellKnownFile {
    id: "robots_txt",
    name: "robots.txt",
    static_names: &["robots.txt"],
    url_paths: &["/robots.txt"],
    parents: false,
    valid: valid_robots_txt,
    weak_shape: false,
};

pub const SITEMAP: WellKnownFile = WellKnownFile {
    id: "sitemap",
    name: "sitemap.xml",
    static_names: &["sitemap.xml"],
    // sitemap-index.xml is what Astro's integration writes and
    // sitemap_index.xml is what Yoast serves.
    url_paths: &[
        "/sitemap.xml",
        "/sitemap_index.xml",
        "/sitemap-index.xml",
        "/sitemap.xml.gz",
    ],
    parents: true,
    valid: valid_sitemap,
    weak_shape: false,
};

pub const LLMS_TXT: WellKnownFile = WellKnownFile {
    id: "llms_txt",
    name: "llms.txt",
    static_names: &["llms.txt", ".well-known/llms.txt"],
    url_paths: &["/llms.txt", "/.well-known/llms.txt"],
    parents: true,
    valid: valid_llms_txt,
    weak_shape: true,
};

pub const ADS_TXT: WellKnownFile = WellKnownFile {
    id: "ads_txt",
    name: "ads.txt",
    static_names: &["ads.txt"],
    url_paths: &["/ads.txt"],
    parents: false,
    valid: valid_ads_txt,
    weak_shape: false,
};

pub const HUMANS_TXT: WellKnownFile = WellKnownFile {
    id: "humans_txt",
    name: "humans.txt",
    static_names: &["humans.txt"],
    url_paths: &["/humans.txt"],
    parents: false,
    valid: valid_plain_text,
    weak_shape: true,
};

/// The directories a static file is served from across frameworks: Laravel
/// and Rails, Hugo, Craft and Symfony, PHP apps, build outputs, Jekyll, a
/// Next.js static export, and the project root.
const WEB_ROOTS: [&str; 9] = [
    "public", "static", "web", "www", "dist", "build", "_site", "out", "",
];

/// What one request for the file found.
pub(super) enum Answer {
    Served {
        url: String,
        body: Vec<u8>,
    },
    /// The host answered without the file; the note names the URL.
    Miss(String),
    /// The answer says nothing about the file: unreachable, blocked, a 5xx.
    Unusable(String),
}

/// What the deployed site said about the file.
pub enum Live {
    /// No URL is configured.
    NoSite,
    /// No configured host gave a usable answer, and why.
    Unverified(String),
    /// A configured host answered without it, at the first such URL.
    NotServed(String),
    /// Served at this URL.
    Served(String),
}

pub struct LiveFile {
    pub state: Live,
    /// Where production served the file, and what it served.
    pub production: Option<(String, Vec<u8>)>,
}

impl WellKnownFile {
    pub fn result(&self, passed: bool, message: String, suggestions: &[&str]) -> CheckResult {
        CheckResult {
            details: Vec::new(),
            id: self.id,
            title: self.name,
            passed,
            skipped: false,
            inconclusive: false,
            severity: if passed {
                Severity::Info
            } else {
                Severity::Warn
            },
            message,
            live_probe: None,
            evidence_level: None,
            file_coverage: None,
            finding_ids: Vec::new(),
            suggestions: suggestions.iter().map(|&s| s.into()).collect(),
        }
    }

    pub fn pass(&self, message: String) -> CheckResult {
        self.result(true, message, &[])
    }

    /// The project-relative path of the first copy in a web root that is
    /// this kind of file, and of the first that exists with something
    /// else in it (an HTML page saved as sitemap.xml).
    pub fn find_static(&self, root: &Path) -> (Option<String>, Option<String>) {
        let mut rejected = None;
        let mut consider = |full: &Path, rel: String| -> Option<String> {
            let content = read_source_file(full).ok()?;
            if go_trim_space(&content).is_empty() {
                return None;
            }
            if (self.valid)(&content) {
                return Some(rel);
            }
            rejected.get_or_insert(rel);
            None
        };
        for web_root in WEB_ROOTS {
            for name in self.static_names {
                let rel = if web_root.is_empty() {
                    name.to_string()
                } else {
                    format!("{web_root}/{name}")
                };
                if let Some(found) = consider(&root.join(&rel), rel) {
                    return (Some(found), rejected);
                }
            }
        }
        let file = self.static_names[0].rsplit('/').next().unwrap_or_default();
        for (full, rel) in monorepo_public_files(root, file) {
            if let Some(found) = consider(&full, rel) {
                return (Some(found), rejected);
            }
        }
        (None, rejected)
    }

    /// Asks one base URL for one path. Redirects are followed, off the site
    /// included: a sitemap that redirects to a CDN is still the sitemap.
    pub(super) fn fetch(
        &self,
        ctx: &Context,
        site: &Site,
        deadline: Instant,
        base_url: &str,
        path: &str,
    ) -> Answer {
        let base = trim_slash(base_url);
        if base.is_empty() || ctx.host_unreachable(site, base) {
            return Answer::Unusable("unreachable".into());
        }
        let client = site.client_for(base).with_deadline(deadline);
        let (result, url) = try_url(&client, &format!("{base}{path}"));
        let Ok(response) = result else {
            return Answer::Unusable("unreachable".into());
        };
        let status = response.status;
        if blocked_status(status) || status >= 500 {
            return Answer::Unusable(fetch_failure(status));
        }
        if !(200..300).contains(&status) {
            return Answer::Miss(format!("{url} (HTTP {status})"));
        }
        let content_type = response.header("content-type");
        let mut body = Vec::new();
        if response.into_body().read_to_end(&mut body).is_err() {
            return Answer::Unusable("unreachable".into());
        }
        let wrong_shape = || {
            Answer::Miss(format!(
                "{url} (answered, but not with a {} file)",
                self.name
            ))
        };
        if go_trim_space(&body).is_empty()
            || looks_like_html(&content_type, &body)
            || !(self.valid)(&body)
        {
            return wrong_shape();
        }
        if self.weak_shape
            && site
                .probes
                .catch_all(&client, base)
                .serves_file(&page_digest(&body, path))
        {
            return wrong_shape();
        }
        Answer::Served { url, body }
    }

    /// Tries each URL path on one base: the first that served the file, or
    /// else a miss over an answer that could not be used. The paths, the
    /// protocol fallback and the catch-all probe share one deadline, so a
    /// host that stalls every request costs one timeout in all.
    fn first_answer(&self, ctx: &Context, site: &Site, base_url: &str) -> Answer {
        let deadline = Instant::now() + TIMEOUT;
        let (mut miss, mut unusable) = (None, None);
        for path in self.url_paths {
            if Instant::now() >= deadline {
                break;
            }
            match self.fetch(ctx, site, deadline, base_url, path) {
                served @ Answer::Served { .. } => return served,
                Answer::Miss(note) => {
                    miss.get_or_insert(note);
                }
                Answer::Unusable(note) => {
                    unusable.get_or_insert(note);
                }
            }
            if cancel::requested() {
                break;
            }
        }
        match (miss, unusable) {
            (Some(note), _) => Answer::Miss(note),
            (None, note) => Answer::Unusable(note.unwrap_or_default()),
        }
    }

    /// Asks every configured environment for the file, then production's
    /// parent domains when the file may live there.
    pub fn probe(&self, ctx: &Context) -> LiveFile {
        let mut live = LiveFile {
            state: Live::NoSite,
            production: None,
        };
        if !ctx.url_configured() {
            return live;
        }
        let site = ctx.site();
        let production = ctx.production_url();
        let prod = trim_slash(&production);
        let (mut served_at, mut miss_at, mut reasons) = (None, None, Vec::new());
        for base in ctx.probe_base_urls(&site) {
            match self.first_answer(ctx, &site, &base) {
                Answer::Served { url, body } => {
                    if base == prod {
                        live.production = Some((url.clone(), body));
                    }
                    served_at.get_or_insert(url);
                }
                Answer::Miss(note) => {
                    miss_at.get_or_insert(note);
                }
                Answer::Unusable(note) => reasons.push(format!("{}: {note}", ctx.env_name(&base))),
            }
        }
        if served_at.is_none() && self.parents {
            // A miss on a parent domain is not a verdict: the file only
            // has to be on the configured host.
            served_at = parent_base_urls(&production).iter().find_map(|base| {
                match self.first_answer(ctx, &site, base) {
                    Answer::Served { url, .. } => Some(url),
                    _ => None,
                }
            });
        }
        live.state = match (served_at, miss_at) {
            (Some(url), _) => Live::Served(url),
            (None, Some(note)) => Live::NotServed(note),
            (None, None) => {
                if reasons.is_empty() {
                    let unverified = ctx.site_unverified(&site);
                    reasons.push(if unverified.is_empty() {
                        "site unreachable".into()
                    } else {
                        unverified
                    });
                }
                Live::Unverified(reasons.join("; "))
            }
        };
        live
    }

    /// The check result from the project's copy, the deployed site, and
    /// source that generates the file. A copy in a web root has a known
    /// URL, so a host that answered without it is the finding. Generating
    /// source has no certain URL and passes on its own. A site that could
    /// not be asked makes the result inconclusive rather than "not found".
    pub fn check(&self, ctx: &Context, from_source: impl FnOnce() -> CheckResult) -> CheckResult {
        let (static_copy, rejected) = self.find_static(ctx.root);
        let live = self.probe(ctx);
        self.combine(static_copy, rejected, &live, from_source)
    }

    pub fn combine(
        &self,
        static_copy: Option<String>,
        rejected: Option<String>,
        live: &LiveFile,
        from_source: impl FnOnce() -> CheckResult,
    ) -> CheckResult {
        let name = self.name;
        if let Some(found) = static_copy {
            if let Live::NotServed(miss) = &live.state {
                return self.result(
                    false,
                    format!("{name} found at {found} but not served at {miss}"),
                    &["Deploy the file, or check that the web server serves that directory at the site root"],
                );
            }
            return self.pass(format!("{name} found at {found}"));
        }
        let mut source = from_source();
        if source.passed {
            return source;
        }
        match &live.state {
            Live::Served(url) => return self.pass(format!("{name} served at {url}")),
            Live::Unverified(reason) => {
                return inconclusive_result(
                    self.id,
                    self.name,
                    name,
                    &format!("{reason}, and not found in source"),
                )
            }
            Live::NoSite | Live::NotServed(_) => {}
        }
        if let Some(rejected) = rejected {
            source.message =
                format!("{name} not found ({rejected} exists but is not a {name} file)");
        }
        source
    }
}

pub fn ads_txt(ctx: &Context) -> CheckResult {
    let enabled = matches!(ctx.config.checks.ads_txt, OptIn::Enabled(_));
    optional(
        ctx,
        &ADS_TXT,
        enabled,
        &[
            "Add ads.txt for authorized digital sellers",
            "Required if running programmatic ads",
        ],
    )
}

pub fn humans_txt(ctx: &Context) -> CheckResult {
    let enabled = matches!(ctx.config.checks.humans_txt, OptIn::Enabled(_));
    optional(
        ctx,
        &HUMANS_TXT,
        enabled,
        &[
            "Add humans.txt to credit the team behind the site",
            "See https://humanstxt.org for format",
        ],
    )
}

/// An opt-in file with no generating source to look for.
fn optional(
    ctx: &Context,
    file: &WellKnownFile,
    enabled: bool,
    suggestions: &[&str],
) -> CheckResult {
    if !enabled {
        let mut skipped = file.result(false, format!("{} check not enabled", file.name), &[]);
        skipped.skipped = true;
        skipped.severity = Severity::Info;
        return skipped;
    }
    file.check(ctx, || {
        file.result(false, format!("{} not found", file.name), suggestions)
    })
}

/// Production's parent domains, one subdomain label at a time up to the
/// registrable domain: app.example.com gives https://example.com. None for
/// an IP, a bare name, or a host that is already the registrable domain.
pub fn parent_base_urls(raw: &str) -> Vec<String> {
    let Some(url) = Url::parse(raw).filter(|_| !raw.is_empty()) else {
        return Vec::new();
    };
    let host = url.hostname();
    if host.is_empty() || host.parse::<IpAddr>().is_ok() {
        return Vec::new();
    }
    let Some(apex) = registrable_domain(host).filter(|apex| *apex != host) else {
        return Vec::new();
    };
    let scheme = if url.scheme.is_empty() {
        "https"
    } else {
        &url.scheme
    };
    let mut out = Vec::new();
    let mut rest = host;
    while let Some((_, parent)) = rest.split_once('.') {
        out.push(format!("{scheme}://{parent}"));
        if parent == apex {
            break;
        }
        rest = parent;
    }
    out
}

/// The directories inside `dir` by name, sorted, or None when it cannot
/// be listed in full. A symlink to a directory is not one.
fn sorted_dirs(dir: &Path) -> Option<Vec<OsString>> {
    let entries = std::fs::read_dir(dir)
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let mut names: Vec<_> = entries
        .into_iter()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name())
        .collect();
    names.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
    Some(names)
}

const MONOREPO_ROOTS: [&str; 3] = ["apps", "packages", "services"];

/// Every `<root>/<app>/<pattern>` path in a monorepo's apps, packages and
/// services, with its project-relative form.
pub(super) fn monorepo_paths(root: &Path, patterns: &[String]) -> Vec<(PathBuf, String)> {
    let mut paths = Vec::new();
    for mono in MONOREPO_ROOTS {
        for app in sorted_dirs(&root.join(mono)).unwrap_or_default() {
            let full = root.join(mono).join(&app);
            let app = String::from_utf8_lossy(app.as_encoded_bytes()).into_owned();
            for pattern in patterns {
                paths.push((full.join(pattern), format!("{mono}/{app}/{pattern}")));
            }
        }
    }
    paths
}

/// A monorepo app's public directories, and their .well-known.
fn monorepo_public_files(root: &Path, file: &str) -> Vec<(PathBuf, String)> {
    let patterns: Vec<String> = ["public", "static", "web"]
        .iter()
        .flat_map(|dir| [format!("{dir}/{file}"), format!("{dir}/.well-known/{file}")])
        .collect();
    monorepo_paths(root, &patterns)
}

/// The first Next.js App Router file in a monorepo app that exists, as a
/// project-relative path.
pub(super) fn monorepo_next_file(root: &Path, files: &[&str]) -> Option<String> {
    let patterns: Vec<String> = files
        .iter()
        .flat_map(|f| [format!("src/app/{f}"), format!("app/{f}")])
        .collect();
    monorepo_paths(root, &patterns)
        .into_iter()
        .find(|(full, _)| full.exists())
        .map(|(_, rel)| rel)
}

/// The first project-relative path in `rels` that exists.
pub(super) fn first_existing<'a>(root: &Path, rels: &[&'a str]) -> Option<&'a str> {
    rels.iter().copied().find(|rel| root.join(rel).exists())
}

/// Walks each of `dirs` depth first in name order, skipping node_modules
/// and .git, and returns the project-relative path of the first entry
/// that is not a directory and that `matches` accepts, given its
/// lowercased name and the lowercased name of the directory holding it.
/// Symlinks are not followed.
pub(super) fn find_in_tree(
    root: &Path,
    dirs: &[&str],
    matches: impl Fn(&str, &str) -> bool,
) -> Option<String> {
    walk_tree(root, dirs, &["node_modules", ".git"], |e| {
        matches(&e.name, &e.parent)
    })
}

/// An entry `walk_tree` found that is not a directory.
pub(super) struct TreeEntry {
    /// The lowercased name.
    pub name: String,
    /// The lowercased name of the directory holding it.
    pub parent: String,
    /// The project-relative path.
    pub rel: String,
    pub regular: bool,
}

/// `find_in_tree` that skips the directories named in `skip` and hands
/// `visit` each entry, stopping at the first it accepts whose path can be
/// looked up. A name listed in a directory without search permission, or
/// one past the path length limit, does not count.
pub(super) fn walk_tree(
    root: &Path,
    dirs: &[&str],
    skip: &[&str],
    mut visit: impl FnMut(&TreeEntry) -> bool,
) -> Option<String> {
    enum Item {
        Dir(PathBuf, String),
        Leaf(PathBuf, TreeEntry),
    }
    for dir in dirs {
        let top = root.join(dir);
        if !top.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let mut stack = vec![Item::Dir(top, dir.to_string())];
        while let Some(item) = stack.pop() {
            let (path, rel) = match item {
                Item::Leaf(path, entry) => {
                    if path.symlink_metadata().is_ok() && visit(&entry) {
                        return Some(entry.rel);
                    }
                    continue;
                }
                Item::Dir(path, rel) => (path, rel),
            };
            let Ok(Ok(entries)) =
                std::fs::read_dir(&path).map(|it| it.collect::<Result<Vec<_>, _>>())
            else {
                continue;
            };
            let parent = go_to_lower(rel.rsplit('/').next().unwrap_or_default());
            let mut entries: Vec<_> = entries
                .into_iter()
                .filter_map(|e| Some((e.file_name(), e.file_type().ok()?)))
                .collect();
            entries.sort_by(|a, b| a.0.as_encoded_bytes().cmp(b.0.as_encoded_bytes()));
            for (os_name, kind) in entries.into_iter().rev() {
                let name = String::from_utf8_lossy(os_name.as_encoded_bytes()).into_owned();
                let child = format!("{rel}/{name}");
                if kind.is_dir() {
                    if !skip.contains(&name.as_str()) {
                        stack.push(Item::Dir(path.join(os_name), child));
                    }
                } else {
                    stack.push(Item::Leaf(
                        path.join(os_name),
                        TreeEntry {
                            name: go_to_lower(&name),
                            parent: parent.clone(),
                            rel: child,
                            regular: kind.is_file(),
                        },
                    ));
                }
            }
        }
    }
    None
}

/// `rel` joined onto the project root and cleaned the way a path join
/// does, as a slash-separated relative path; None when it leaves the
/// project. A leading slash is a path inside the project, not an absolute
/// one.
pub(super) fn project_rel(rel: &str) -> Option<String> {
    project_rel_on(rel, cfg!(windows))
}

/// `project_rel` with Windows path rules when `windows`: a backslash
/// separates parts, and a drive (`C:\x`, `C:x`) or a leading backslash
/// names a path outside the project.
pub(super) fn project_rel_on(rel: &str, windows: bool) -> Option<String> {
    if windows && (rel.contains(':') || rel.starts_with('\\')) {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in rel.split(|c| c == '/' || (windows && c == '\\')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    })
}

fn trim_bom(body: &[u8]) -> &[u8] {
    body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body)
}

fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(|&b| b == b'\n')
}

/// A short body that is an error message served with a 200: "Not Found",
/// "404", "Error: no such file".
fn looks_like_error_body(text: &[u8]) -> bool {
    let t = go_lower(go_trim_space(text));
    if t.len() > 200 {
        return false;
    }
    contains(&t, b"not found")
        || t.starts_with(b"404")
        || t.starts_with(b"error")
        || contains(&t, b"forbidden")
        || contains(&t, b"access denied")
}

static ROBOTS_DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| {
    go_re(r"(?im)^[ \t]*(user-agent|disallow|allow|sitemap|crawl-delay|host|clean-param)[ \t]*:")
});

/// At least one robots directive, or only comments (an intentionally empty
/// policy).
pub fn valid_robots_txt(body: &[u8]) -> bool {
    let text = trim_bom(body);
    ROBOTS_DIRECTIVE.is_match(text) || comments_only(text)
}

/// Every non-blank line starts with "#", and there is at least one.
fn comments_only(text: &[u8]) -> bool {
    let mut seen = false;
    for line in lines(text) {
        let line = go_trim_space(line);
        if line.is_empty() {
            continue;
        }
        if !line.starts_with(b"#") {
            return false;
        }
        seen = true;
    }
    seen
}

/// Sitemap XML (a urlset or a sitemap index), a feed used as a sitemap, or
/// a gzip stream for the .gz variants.
pub fn valid_sitemap(body: &[u8]) -> bool {
    if body.starts_with(b"\x1f\x8b") {
        return true;
    }
    let lower = go_lower(trim_bom(&body[..body.len().min(8192)]));
    ["<urlset", "<sitemapindex", "<rss", "<feed"]
        .iter()
        .any(|root| contains(&lower, root.as_bytes()))
}

/// Text that is not a page, not JSON, and not an error message.
pub fn valid_plain_text(body: &[u8]) -> bool {
    let text = go_trim_space(trim_bom(body));
    !text.is_empty() && !text.starts_with(b"<") && !json_valid(text) && !looks_like_error_body(text)
}

/// Markdown-ish text: llms.txt opens with a heading and lists links.
pub fn valid_llms_txt(body: &[u8]) -> bool {
    if !valid_plain_text(body) {
        return false;
    }
    let text = trim_bom(body);
    lines(text).any(|line| go_trim_space(line).starts_with(b"#"))
        || contains(text, b"](")
        || go_trim_space(text).len() >= 80
}

/// At least one seller record (domain, account ID, relationship) or
/// variable (contact=, subdomain=), or only comments.
pub fn valid_ads_txt(body: &[u8]) -> bool {
    if !valid_plain_text(body) {
        return false;
    }
    let text = trim_bom(body);
    for line in lines(text) {
        let line = line.split(|&b| b == b'#').next().unwrap_or_default();
        let line = go_trim_space(line);
        if line.is_empty() {
            continue;
        }
        if line.iter().filter(|&&b| b == b',').count() >= 2 {
            return true;
        }
        if let Some(eq) = line.iter().position(|&b| b == b'=') {
            let (key, value) = (&line[..eq], &line[eq + 1..]);
            if !go_trim_space(key).is_empty()
                && !go_trim_space(value).is_empty()
                && !key.iter().any(|&b| b == b' ' || b == b'\t')
            {
                return true;
            }
        }
    }
    comments_only(text)
}

/// How deep arrays and objects may nest before a JSON document is refused.
const MAX_JSON_DEPTH: usize = 10_000;

/// Whether `s` is one JSON value with only whitespace around it. Strings
/// may hold any byte from 0x20 up, valid UTF-8 or not.
fn json_valid(s: &[u8]) -> bool {
    let mut i = 0;
    let mut open: Vec<u8> = Vec::new();
    let skip_ws = |i: &mut usize| {
        while s
            .get(*i)
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        {
            *i += 1;
        }
    };
    let key = |i: &mut usize| -> bool {
        skip_ws(i);
        if !json_string(s, i) {
            return false;
        }
        skip_ws(i);
        if s.get(*i) != Some(&b':') {
            return false;
        }
        *i += 1;
        true
    };
    loop {
        skip_ws(&mut i);
        let Some(&c) = s.get(i) else { return false };
        match c {
            b'{' | b'[' => {
                open.push(c);
                if open.len() > MAX_JSON_DEPTH {
                    return false;
                }
                i += 1;
                skip_ws(&mut i);
                let close = if c == b'{' { b'}' } else { b']' };
                if s.get(i) == Some(&close) {
                    open.pop();
                    i += 1;
                } else {
                    if c == b'{' && !key(&mut i) {
                        return false;
                    }
                    continue;
                }
            }
            b'"' => {
                if !json_string(s, &mut i) {
                    return false;
                }
            }
            b'-' | b'0'..=b'9' => {
                if !json_number(s, &mut i) {
                    return false;
                }
            }
            _ => match ["true", "false", "null"]
                .iter()
                .find(|lit| s[i..].starts_with(lit.as_bytes()))
            {
                Some(lit) => i += lit.len(),
                None => return false,
            },
        }
        loop {
            skip_ws(&mut i);
            let Some(&container) = open.last() else {
                return i == s.len();
            };
            let close = if container == b'{' { b'}' } else { b']' };
            match s.get(i) {
                Some(b',') => {
                    i += 1;
                    if container == b'{' && !key(&mut i) {
                        return false;
                    }
                    break;
                }
                Some(&b) if b == close => {
                    open.pop();
                    i += 1;
                }
                _ => return false,
            }
        }
    }
}

fn json_string(s: &[u8], i: &mut usize) -> bool {
    if s.get(*i) != Some(&b'"') {
        return false;
    }
    *i += 1;
    while let Some(&b) = s.get(*i) {
        *i += 1;
        match b {
            b'"' => return true,
            b'\\' => match s.get(*i) {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => *i += 1,
                Some(b'u')
                    if s.len() >= *i + 5 && s[*i + 1..*i + 5].iter().all(u8::is_ascii_hexdigit) =>
                {
                    *i += 5
                }
                _ => return false,
            },
            0..=0x1f => return false,
            _ => {}
        }
    }
    false
}

fn json_number(s: &[u8], i: &mut usize) -> bool {
    let digits = |i: &mut usize| {
        let start = *i;
        while s.get(*i).is_some_and(u8::is_ascii_digit) {
            *i += 1;
        }
        *i > start
    };
    if s.get(*i) == Some(&b'-') {
        *i += 1;
    }
    match s.get(*i) {
        Some(b'0') => *i += 1,
        Some(b'1'..=b'9') => {
            digits(i);
        }
        _ => return false,
    }
    if s.get(*i) == Some(&b'.') {
        *i += 1;
        if !digits(i) {
            return false;
        }
    }
    if matches!(s.get(*i), Some(b'e' | b'E')) {
        *i += 1;
        if matches!(s.get(*i), Some(b'+' | b'-')) {
            *i += 1;
        }
        if !digits(i) {
            return false;
        }
    }
    true
}
