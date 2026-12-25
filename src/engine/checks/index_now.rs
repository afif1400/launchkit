//! IndexNow: whether search engines can fetch the key file. With a key and
//! a site to ask, the deployed /{key}.txt decides. Otherwise the project
//! shows it: a key file in a web root, or code that serves the key.

use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;

use regex::bytes::Regex;

use super::sitemap::{find_project_path, has_dependency_mentioning};
use super::wellknown::{first_existing, parent_base_urls, project_rel, walk_tree};
use super::{
    blocked_status, inconclusive_result, trim_slash, CheckResult, Context, Severity, Site,
};
use crate::engine::config::OptIn;
use crate::engine::page::{is_challenge_page, try_url};
use crate::engine::services::{Evidence, LiveProbe};
use crate::engine::text::{contains, go_lower, go_re, CommentRes};
use crate::engine::walk::read_source_file;
use crate::engine::{cancel, go_trim_space};

const ID: &str = "index_now";
const TITLE: &str = "IndexNow key file";

/// What asking the deployed site for /{key}.txt found.
#[derive(Debug, PartialEq)]
pub enum Probe {
    /// No key, no site, or no configured host gave a conclusive answer.
    Unknown,
    /// A host served exactly the key, at this URL.
    Served(String),
    /// A configured host answered without the key: "<url> (HTTP <status>)".
    NotServed(String),
    /// A bot challenge answered a configured host, at this URL.
    Challenged(String),
}

pub fn run(ctx: &Context) -> CheckResult {
    let OptIn::Enabled(cfg) = &ctx.config.checks.index_now else {
        let mut r = result(false, "IndexNow check not enabled".into(), Vec::new());
        r.skipped = true;
        r.severity = Severity::Info;
        return r;
    };
    let key: &[u8] = &cfg.key;
    let site = (ctx.url_configured() && !key.is_empty()).then(|| ctx.site());
    let probe = site
        .as_deref()
        .map_or(Probe::Unknown, |site| probe(ctx, site, key));
    let mut r = verdict(ctx, site.as_deref(), key, &probe);
    (r.live_probe, r.evidence_level) = match probe {
        Probe::Served(_) => (Some(LiveProbe::Observed), Some(Evidence::Live)),
        Probe::NotServed(_) => (Some(LiveProbe::KeyNotServed), Some(Evidence::Live)),
        Probe::Unknown | Probe::Challenged(_) => {
            let live = if !ctx.url_configured() {
                LiveProbe::NoUrl
            } else if key.is_empty() {
                LiveProbe::NoKey
            } else {
                LiveProbe::Unavailable
            };
            (Some(live), r.passed.then_some(Evidence::Source))
        }
    };
    r
}

fn verdict(ctx: &Context, site: Option<&Site>, key: &[u8], probe: &Probe) -> CheckResult {
    let shown = text(key);
    match probe {
        Probe::Challenged(url) => {
            let mut r = result(
                false,
                format!("A bot challenge prevented verification of the IndexNow key at {url}"),
                Vec::new(),
            );
            r.inconclusive = true;
            return r;
        }
        Probe::Served(url) => return pass(format!("IndexNow key file served at {url}")),
        Probe::NotServed(miss) => {
            return result(
                false,
                format!("IndexNow key file not served at {miss}"),
                vec![
                    format!("Serve /{shown}.txt containing: {shown}"),
                    "If the key file is in the repo, deploy it".into(),
                ],
            )
        }
        Probe::Unknown => {}
    }
    if let Some(message) = from_source(ctx.root, key) {
        return pass(message);
    }
    if key.is_empty() {
        return result(
            false,
            "IndexNow enabled but no key file found".into(),
            vec![
                "Create a 32-character hex key file (e.g., abc123...def.txt) in your web root"
                    .into(),
                "Or serve it dynamically via a controller/route".into(),
            ],
        );
    }
    // A site to ask that gave no conclusive answer is not a missing key.
    if let Some(site) = site {
        let mut reason = ctx.site_unverified(site);
        if reason.is_empty() {
            reason = "the deployed site gave no conclusive answer".into();
        }
        return inconclusive_result(
            ID,
            TITLE,
            "the IndexNow key file",
            &format!("{reason}, and not found in source"),
        );
    }
    result(
        false,
        "IndexNow key file not found".into(),
        vec![
            format!("Create {shown}.txt in your web root containing: {shown}"),
            format!("Or place it at .well-known/{shown}.txt"),
            "Or serve it dynamically via a controller/route".into(),
        ],
    )
}

/// Asks the configured environments, then production's parent domains,
/// for /{key}.txt. A parent that serves the key passes, but a parent's
/// miss is no verdict: the key only has to be on a configured host.
pub fn probe(ctx: &Context, site: &Site, key: &[u8]) -> Probe {
    let path = format!("/{}.txt", path_escape(key));
    let configured = ctx.probe_base_urls(site);
    let parents = parent_base_urls(&ctx.production_url());
    let (mut miss, mut challenged) = (None, None);
    let mut seen: Vec<&str> = Vec::new();
    for base in configured.iter().chain(&parents) {
        let base = trim_slash(base);
        if base.is_empty() || seen.contains(&base) || ctx.host_unreachable(site, base) {
            continue;
        }
        seen.push(base);
        if cancel::requested() {
            break;
        }
        let (Ok(response), url) = try_url(site.client_for(base), &format!("{base}{path}")) else {
            continue;
        };
        let status = response.status;
        let headers = response.headers.clone();
        let mut body = Vec::new();
        if response.into_body().read_to_end(&mut body).is_err() {
            continue;
        }
        let authoritative = configured.iter().any(|c| c == base);
        if status == 200 && is_challenge_page(&headers, &body) {
            if authoritative {
                challenged = Some(url);
            }
            continue;
        }
        let served = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&body);
        if status == 200 && go_trim_space(served) == key {
            return Probe::Served(url);
        }
        if miss.is_none() && authoritative && !blocked_status(status) && status < 500 {
            miss = Some(format!("{url} (HTTP {status})"));
        }
    }
    match (miss, challenged) {
        (Some(miss), _) => Probe::NotServed(miss),
        (None, Some(url)) => Probe::Challenged(url),
        (None, None) => Probe::Unknown,
    }
}

/// The key as one URL path segment: everything but letters, digits and
/// `-_.~$&+:=@` is percent-escaped.
fn path_escape(key: &[u8]) -> String {
    let mut out = String::new();
    for &b in key {
        if b.is_ascii_alphanumeric() || b"-_.~$&+:=@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The directories a static key file is served from, the project root last.
const WEB_ROOTS: [&str; 9] = [
    "public", "static", "web", "www", "dist", "build", "_site", "out", "",
];

/// Service, controller and job files that serve or submit the key.
const DYNAMIC_PATHS: &[&str] = &[
    // Ruby on Rails
    "app/services/index_now_service.rb",
    "app/services/indexnow_service.rb",
    "app/jobs/index_now_job.rb",
    "app/jobs/indexnow_job.rb",
    // Laravel
    "app/Services/IndexNowService.php",
    "app/Http/Controllers/IndexNowController.php",
    "app/Jobs/IndexNowJob.php",
    // Django
    "indexnow.py",
    // Phoenix
    "lib/*/services/index_now.ex",
    // net/http
    "handlers/indexnow.go",
    "internal/handlers/indexnow.go",
    // Node.js/Express
    "routes/indexnow.js",
    "routes/indexnow.ts",
    "src/routes/indexnow.js",
    "src/routes/indexnow.ts",
    "src/services/indexnow.js",
    "src/services/indexnow.ts",
    // ASP.NET
    "Controllers/IndexNowController.cs",
    "Services/IndexNowService.cs",
];

/// Rails and Laravel controller directories, any file of which may serve
/// the key.
const CONTROLLER_DIRS: [&str; 2] = ["app/controllers", "app/Http/Controllers"];

/// Rails, Laravel and Django route files.
const ROUTE_FILES: [&str; 4] = [
    "config/routes.rb",
    "routes/web.php",
    "urls.py",
    "config/urls.py",
];

const ENV_FILES: [&str; 5] = [
    ".env",
    ".env.example",
    ".env.development",
    ".env.production",
    ".env.local",
];

/// Next.js, SvelteKit, Nuxt and Remix routes that serve the key file.
const JS_ROUTES: &[&str] = &[
    "app/[key].txt/route.ts",
    "app/[key].txt/route.js",
    "src/app/[key].txt/route.ts",
    "src/app/[key].txt/route.js",
    "app/api/indexnow/route.ts",
    "app/api/indexnow/route.js",
    "src/app/api/indexnow/route.ts",
    "src/app/api/indexnow/route.js",
    "src/routes/[key].txt/+server.ts",
    "src/routes/[key].txt/+server.js",
    "server/routes/[key].txt.ts",
    "server/routes/[key].txt.js",
    "server/api/indexnow.ts",
    "server/api/indexnow.js",
    "app/routes/$key[.]txt.ts",
    "app/routes/$key[.]txt.tsx",
];

const DEPENDENCIES: [(&str, &str); 3] = [
    ("Gemfile", "IndexNow configured via Ruby gem"),
    ("package.json", "IndexNow configured via npm package"),
    ("composer.json", "IndexNow configured via Composer package"),
];

/// An INDEXNOW_KEY assignment with a value; a bare `INDEXNOW_KEY=` in an
/// example file configures nothing.
static ENV_KEY: LazyLock<Regex> = LazyLock::new(|| {
    go_re(r#"(?m)^[ \t]*(?:export[ \t]+)?INDEXNOW_KEY[ \t]*=[ \t]*["']?[^"'\s#]"#)
});

static COMMENTS: LazyLock<CommentRes> = LazyLock::new(CommentRes::new);

/// Where the project shows the key served, as the passing message, in the
/// order the places are looked at.
fn from_source(root: &Path, key: &[u8]) -> Option<String> {
    let mentions = |content: &[u8]| {
        let lower = go_lower(&COMMENTS.strip_comments(content));
        contains(&lower, b"indexnow") || contains(&lower, b"index_now")
    };
    let via = |path: &str| format!("IndexNow served dynamically via {path}");
    if let Some(path) = configured_key_file(root, key) {
        return Some(format!("IndexNow key file found at {path}"));
    }
    if let Some((path, found)) = any_key_file(root) {
        if !key.is_empty() && key != found.as_bytes() {
            return Some(format!(
                "IndexNow key file found at {path} (update launchkit.yml key to: {found})"
            ));
        }
        return Some(format!("IndexNow key file found at {path}"));
    }
    if let Some(path) = DYNAMIC_PATHS
        .iter()
        .find_map(|p| find_project_path(root, p))
    {
        return Some(via(&path));
    }
    for dir in CONTROLLER_DIRS {
        for (name, is_dir) in sorted_entries(&root.join(dir)) {
            if !is_dir && read_source_file(&root.join(dir).join(&name)).is_ok_and(|c| mentions(&c))
            {
                return Some(via(&format!("{dir}/{}", text(name.as_encoded_bytes()))));
            }
        }
    }
    for path in ROUTE_FILES {
        if read_source_file(&root.join(path)).is_ok_and(|c| mentions(&c)) {
            return Some(format!("IndexNow route configured in {path}"));
        }
    }
    for path in ENV_FILES {
        if read_source_file(&root.join(path)).is_ok_and(|c| ENV_KEY.is_match(&c)) {
            return Some(format!(
                "IndexNow key configured via environment variable in {path}"
            ));
        }
    }
    if let Some(path) = first_existing(root, JS_ROUTES) {
        return Some(via(path));
    }
    for (file, message) in DEPENDENCIES {
        if has_dependency_mentioning(root, file, &["indexnow", "index_now", "index-now"]) {
            return Some(message.into());
        }
    }
    key_in_source(root, key).map(|path| via(&path))
}

/// The web root copy of the configured key file whose content is the key.
/// A key that would name a file outside the project names none.
fn configured_key_file(root: &Path, key: &[u8]) -> Option<String> {
    let key = std::str::from_utf8(key).ok().filter(|k| !k.is_empty())?;
    for web_root in WEB_ROOTS {
        let dir = if web_root.is_empty() {
            String::new()
        } else {
            format!("{web_root}/")
        };
        for path in [
            format!("{dir}{key}.txt"),
            format!("{dir}.well-known/{key}.txt"),
        ] {
            let Some(rel) = project_rel(&path) else {
                continue;
            };
            if read_source_file(&root.join(rel)).is_ok_and(|c| go_trim_space(&c) == key.as_bytes())
            {
                return Some(path);
            }
        }
    }
    None
}

/// The first `<32 hex digits>.txt` in a web root that holds its own name,
/// and that name.
fn any_key_file(root: &Path) -> Option<(String, String)> {
    for web_root in WEB_ROOTS {
        let dir = root.join(web_root);
        for (name, is_dir) in sorted_entries(&dir) {
            let Some(found) = name
                .to_str()
                .and_then(|n| n.strip_suffix(".txt"))
                .filter(|k| is_key_name(k))
            else {
                continue;
            };
            if is_dir
                || !read_source_file(&dir.join(&name))
                    .is_ok_and(|c| go_trim_space(&c) == found.as_bytes())
            {
                continue;
            }
            let path = if web_root.is_empty() {
                format!("{found}.txt")
            } else {
                format!("{web_root}/{found}.txt")
            };
            return Some((path, found.to_string()));
        }
    }
    None
}

fn is_key_name(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The entries of `dir` by name in byte order, with whether each is a
/// directory (a symlink is not), or none when it cannot be listed.
fn sorted_entries(dir: &Path) -> Vec<(OsString, bool)> {
    let Ok(Ok(entries)) = std::fs::read_dir(dir).map(|it| it.collect::<Result<Vec<_>, _>>()) else {
        return Vec::new();
    };
    let mut names: Vec<(OsString, bool)> = entries
        .into_iter()
        .map(|e| (e.file_name(), e.file_type().is_ok_and(|t| t.is_dir())))
        .collect();
    names.sort_by(|a, b| a.0.as_encoded_bytes().cmp(b.0.as_encoded_bytes()));
    names
}

const SOURCE_ROOTS: [&str; 10] = [
    "internal", "handlers", "web", "server", "routes", "cmd", "pkg", "src", "app", "lib",
];

const SOURCE_EXTENSIONS: [&str; 11] = [
    ".go", ".rb", ".php", ".py", ".js", ".ts", ".cs", ".ex", ".rs", ".java", ".kt",
];

/// The first source file under the usual server directories whose code,
/// outside comments, holds the key: a route registering /{key}.txt or the
/// key as a constant, on a stack with no conventional file for it. The
/// word "indexnow" alone is not enough; a check catalog or a TODO says it.
pub fn key_in_source(root: &Path, key: &[u8]) -> Option<String> {
    if key.is_empty() {
        return None;
    }
    walk_tree(
        root,
        &SOURCE_ROOTS,
        &["node_modules", ".git", "vendor", "testdata"],
        |entry| {
            let ext = entry.name.rfind('.').map_or("", |i| &entry.name[i..]);
            if !SOURCE_EXTENSIONS.contains(&ext) {
                return false;
            }
            let Ok(content) = read_source_file(&root.join(&entry.rel)) else {
                return false;
            };
            let mut code = COMMENTS.strip_code_comments(&content);
            if matches!(ext, ".rb" | ".py" | ".ex") {
                code = COMMENTS.strip_comments(&code);
            }
            contains(&code, key)
        },
    )
}

/// Config text as message text: one U+FFFD per byte that is not UTF-8.
fn text(s: &[u8]) -> String {
    let mut out = String::new();
    for chunk in s.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    out
}

fn result(passed: bool, message: String, suggestions: Vec<String>) -> CheckResult {
    CheckResult {
        details: Vec::new(),
        id: ID,
        title: TITLE,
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
        suggestions: suggestions.into_iter().map(Into::into).collect(),
    }
}

fn pass(message: String) -> CheckResult {
    result(true, message, Vec::new())
}
