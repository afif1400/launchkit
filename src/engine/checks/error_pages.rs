//! Custom 404 and 500 pages: the stack's own conventions, static pages in
//! the web roots, monorepo apps, and a 404 the deployed site renders.

use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Instant;

use regex::bytes::Regex;

use super::wellknown::monorepo_paths;
use super::{blocked_status, fetch_failure, inconclusive_result, trim_slash, CheckResult, Context};
use super::{Severity, Site};
use crate::engine::go_trim_space;
use crate::engine::http::TIMEOUT;
use crate::engine::page::{try_url, CATCH_ALL_PROBE_PATHS};
use crate::engine::text::{contains, go_lower, go_re};

const ID: &str = "error_pages";
const TITLE: &str = "Error pages (404, 500)";

/// Where a stack keeps its 404 and 500 pages.
struct StackPages {
    not_found: &'static [&'static str],
    server_error: &'static [&'static str],
}

fn stack_pages(stack: &[u8]) -> StackPages {
    let (not_found, server_error): (&[&str], &[&str]) = match stack {
        b"rails" => (
            &["public/404.html"],
            &["public/500.html", "public/422.html"],
        ),
        b"laravel" => (
            &[
                "resources/views/errors/404.blade.php",
                "resources/views/errors/404.html",
            ],
            &[
                "resources/views/errors/500.blade.php",
                "resources/views/errors/500.html",
            ],
        ),
        b"next" => (
            &[
                "pages/404.tsx",
                "pages/404.js",
                "pages/404.jsx",
                "src/pages/404.tsx",
                "src/pages/404.js",
                "src/pages/404.jsx",
                "app/not-found.tsx",
                "app/not-found.js",
                "app/not-found.jsx",
                "src/app/not-found.tsx",
                "src/app/not-found.js",
                "src/app/not-found.jsx",
            ],
            &[
                "pages/500.tsx",
                "pages/500.js",
                "pages/500.jsx",
                "pages/_error.tsx",
                "pages/_error.js",
                "pages/_error.jsx",
                "src/pages/500.tsx",
                "src/pages/500.js",
                "src/pages/500.jsx",
                "app/error.tsx",
                "app/error.js",
                "app/error.jsx",
                "app/global-error.tsx",
                "app/global-error.js",
                "app/global-error.jsx",
                "src/app/error.tsx",
                "src/app/error.js",
                "src/app/error.jsx",
            ],
        ),
        b"django" => (
            &["templates/404.html", "templates/errors/404.html"],
            &["templates/500.html", "templates/errors/500.html"],
        ),
        b"wordpress" => (&["404.php", "wp-content/themes/theme/404.php"], &[]),
        b"craft" => (
            &[
                "templates/404.twig",
                "templates/404.html",
                "templates/error.twig",
                "templates/errors/404.twig",
                "templates/errors/404.html",
            ],
            &[
                "templates/500.twig",
                "templates/500.html",
                "templates/error.twig",
                "templates/errors/500.twig",
            ],
        ),
        b"drupal" => (
            &[
                "themes/custom/theme/templates/page--404.html.twig",
                "web/themes/custom/theme/templates/page--404.html.twig",
            ],
            &[],
        ),
        b"hugo" => (&["layouts/404.html", "themes/theme/layouts/404.html"], &[]),
        b"jekyll" => (
            &["404.html", "404.md", "_pages/404.html", "_pages/404.md"],
            &[],
        ),
        b"gatsby" => (
            &["src/pages/404.js", "src/pages/404.tsx", "src/pages/404.jsx"],
            &[],
        ),
        b"astro" => (
            &["src/pages/404.astro", "src/pages/404.md"],
            &["src/pages/500.astro"],
        ),
        b"eleventy" => (
            &[
                "404.html",
                "404.md",
                "404.njk",
                "404.liquid",
                "src/404.html",
                "src/404.md",
                "src/404.njk",
            ],
            &[],
        ),
        b"ghost" => (
            &[
                "content/themes/casper/error.hbs",
                "content/themes/casper/error-404.hbs",
            ],
            &[],
        ),
        b"vue" | b"vite" | b"react" | b"angular" | b"svelte" => (
            &[
                "src/pages/404.vue",
                "src/views/404.vue",
                "src/pages/NotFound.vue",
                "src/pages/404.tsx",
                "src/pages/404.jsx",
                "src/pages/NotFound.tsx",
                "src/routes/404.svelte",
                "src/pages/404.svelte",
                "src/routes/+error.svelte",
                "public/404.html",
            ],
            &["src/routes/+error.svelte"],
        ),
        // A splat route catches unknown URLs; the root ErrorBoundary that
        // renders server errors lives in app/root.tsx, which every app has.
        b"remix" => (
            &[
                "app/routes/$.tsx",
                "app/routes/$.jsx",
                "app/routes/$.ts",
                "app/routes/$.js",
            ],
            &[],
        ),
        b"nuxt" => (
            &["error.vue", "app/error.vue"],
            &["error.vue", "app/error.vue"],
        ),
        b"php" => (
            &[
                "public/errors/404.php",
                "public/404.php",
                "errors/404.php",
                "404.php",
                "public/errors/404.html",
                "public/404.html",
                "public/errors/404.htm",
                "public/404.htm",
            ],
            &[
                "public/errors/500.php",
                "public/500.php",
                "errors/500.php",
                "500.php",
                "public/errors/500.html",
                "public/500.html",
                "public/errors/500.htm",
                "public/500.htm",
            ],
        ),
        b"go" | b"rust" | b"node" | b"python" => (
            &["public/404.html", "static/404.html", "templates/404.html"],
            &["public/500.html", "static/500.html", "templates/500.html"],
        ),
        b"static" => (&["404.html"], &["500.html"]),
        _ => (
            &["404.html", "public/404.html"],
            &["500.html", "public/500.html"],
        ),
    };
    StackPages {
        not_found,
        server_error,
    }
}

fn suggestions(stack: &[u8]) -> &'static [&'static str] {
    match stack {
        b"rails" => &["Add custom public/404.html and public/500.html"],
        b"laravel" => &[
            "Run: php artisan vendor:publish --tag=laravel-errors",
            "Or create resources/views/errors/404.blade.php",
        ],
        b"next" => &[
            "Create pages/404.tsx (Pages Router)",
            "Or create app/not-found.tsx (App Router)",
        ],
        b"django" => &["Create templates/404.html and templates/500.html"],
        b"wordpress" => &["Create 404.php in your theme directory"],
        b"craft" => &["Create templates/404.twig for custom 404 page"],
        b"php" => &["Create public/errors/404.php or public/404.php"],
        b"hugo" => &["Create layouts/404.html for custom 404 page"],
        b"jekyll" => &["Create 404.html or 404.md in project root"],
        b"gatsby" => &["Create src/pages/404.js for custom 404 page"],
        b"astro" => &["Create src/pages/404.astro for custom 404 page"],
        b"eleventy" => &["Create 404.md or 404.njk in project root"],
        b"vue" | b"vite" => &[
            "Create src/pages/404.vue or handle in router",
            "Add public/404.html for server-side fallback",
        ],
        b"remix" => &[
            "Create app/routes/$.tsx to catch unknown URLs",
            "Export an ErrorBoundary from app/root.tsx for server errors",
        ],
        b"nuxt" => &["Create error.vue in the project root (it handles 404 and 500)"],
        b"svelte" => &["Create src/routes/+error.svelte"],
        b"react" => &[
            "Handle 404 in your router (e.g., React Router's '*' route)",
            "Add public/404.html for server-side fallback",
        ],
        _ => &["Add a custom 404.html page"],
    }
}

const WEB_ROOTS: [&str; 9] = [
    "public", "static", "web", "www", "dist", "build", "_site", "out", "",
];
const EXTENSIONS: [&str; 8] = [
    ".html", ".php", ".htm", ".twig", ".hbs", ".njk", ".liquid", ".erb",
];

/// The first page for `code` that exists: the stack's own paths, then a
/// static page in a web root or its errors/ directory, then, for Next.js
/// and React, a page in a monorepo app.
fn find_page(root: &Path, stack: &[u8], listed: &[&str], code: &str) -> Option<String> {
    if let Some(path) = listed.iter().find(|p| root.join(p).exists()) {
        return Some(path.to_string());
    }
    let static_page = WEB_ROOTS.iter().find_map(|web_root| {
        ["", "errors"].iter().find_map(|sub| {
            EXTENSIONS.iter().find_map(|ext| {
                let rel = [*web_root, *sub, &format!("{code}{ext}")]
                    .iter()
                    .filter(|p| !p.is_empty())
                    .copied()
                    .collect::<Vec<_>>()
                    .join("/");
                root.join(&rel).exists().then_some(rel)
            })
        })
    });
    if static_page.is_some() || !matches!(stack, b"next" | b"react") {
        return static_page;
    }
    let names: &[&str] = if code == "404" {
        &["404", "not-found"]
    } else {
        &["500", "error", "global-error"]
    };
    let patterns: Vec<String> = names
        .iter()
        .flat_map(|name| {
            [".tsx", ".ts", ".js", ".jsx"].iter().flat_map(move |ext| {
                ["pages", "src/pages", "app", "src/app"].map(|dir| format!("{dir}/{name}{ext}"))
            })
        })
        .collect();
    monorepo_paths(root, &patterns)
        .into_iter()
        .find(|(full, _)| full.exists())
        .map(|(_, rel)| rel)
}

pub fn run(ctx: &Context) -> CheckResult {
    let stack: &[u8] = &ctx.config.stack;
    let pages = stack_pages(stack);
    let mut found_404 = find_page(ctx.root, stack, pages.not_found, "404");
    let has_500 = find_page(ctx.root, stack, pages.server_error, "500").is_some();

    // A server-rendered app returns its 404 dynamically, with no file on
    // disk to find, so a configured site is asked for a path that cannot
    // exist.
    let mut unverified = String::new();
    if found_404.is_none() {
        match probe_live_404(ctx) {
            Live404::Custom => found_404 = Some("served dynamically (HTTP 404)".into()),
            Live404::Unverified(reason) => unverified = reason,
            Live404::NotCustom => {}
        }
    }

    let result = |passed: bool, message: String, suggestions: &[&str]| CheckResult {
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
        suggestions: suggestions.iter().map(|&s| s.into()).collect(),
    };
    match found_404 {
        Some(_) if has_500 => result(true, "Custom error pages configured".into(), &[]),
        Some(path) => result(
            true,
            format!("404 page found ({path}), 500 page not found"),
            &[],
        ),
        None if !unverified.is_empty() => inconclusive_result(
            ID,
            TITLE,
            "a custom 404 page",
            &format!("{unverified}, and none found in source"),
        ),
        None => result(false, "No custom 404 page found".into(), suggestions(stack)),
    }
}

/// What the deployed site serves for a path that cannot exist.
#[derive(Debug, PartialEq)]
pub enum Live404 {
    /// The site's own HTML 404 page.
    Custom,
    /// No URL is configured, or a host answered without a custom page.
    NotCustom,
    /// No configured host answered the question, and why.
    Unverified(String),
}

fn probe_live_404(ctx: &Context) -> Live404 {
    if !ctx.url_configured() {
        return Live404::NotCustom;
    }
    let site = ctx.site();
    let mut reasons = Vec::new();
    let mut answered = false;
    for base in ctx.probe_base_urls(&site) {
        match html_404(&site, &base) {
            Ok(true) => return Live404::Custom,
            Ok(false) => answered = true,
            Err(why) => reasons.push(format!("{}: {why}", ctx.env_name(&base))),
        }
    }
    if answered {
        return Live404::NotCustom;
    }
    if reasons.is_empty() {
        let reason = ctx.site_unverified(&site);
        return Live404::Unverified(if reason.is_empty() {
            "site unreachable".into()
        } else {
            reason
        });
    }
    Live404::Unverified(reasons.join("; "))
}

/// Whether `base` answers a path that cannot exist with its own HTML 404
/// page, or why it could not say.
pub fn html_404(site: &Site, base: &str) -> Result<bool, String> {
    let client = site
        .client_for(base)
        .with_deadline(Instant::now() + TIMEOUT);
    let url = format!("{}{}", trim_slash(base), CATCH_ALL_PROBE_PATHS[0]);
    let Ok(response) = try_url(&client, &url).0 else {
        return Err("unreachable".into());
    };
    let status = response.status;
    if blocked_status(status) || status >= 500 {
        return Err(fetch_failure(status));
    }
    if status != 404 {
        return Ok(false);
    }
    let content_type = go_lower(response.header("content-type").as_bytes());
    let mut body = Vec::new();
    if response.into_body().read_to_end(&mut body).is_err() {
        return Err("unreachable".into());
    }
    let lower = go_lower(go_trim_space(&body));
    let html = contains(&content_type, b"text/html")
        || contains(&lower, b"<html")
        || contains(&lower, b"<!doctype html");
    Ok(html && !is_stock_error_page(&lower))
}

/// Markers of the 404 pages web servers and platforms render on their
/// own: HTML, but nobody's custom page.
const STOCK_MARKERS: [&str; 9] = [
    "<center>nginx",
    "<address>apache",
    "was not found on this server",
    "<h2>404 - file or directory not found.</h2>",
    "cannot get /",
    "404: not_found",
    "code: <code>not_found</code>",
    "looks like you've followed a broken link",
    "next-error-h1",
];

/// The whole visible text of a default 404 page.
const BARE_NOT_FOUND: [&str; 7] = [
    "404",
    "not found",
    "404 not found",
    "404 not found 404 not found",
    "page not found",
    "404 page not found",
    "file not found",
];

static HTML_TAG: LazyLock<Regex> = LazyLock::new(|| go_re(r"<[^>]*>"));

/// Whether a lowercased 404 body is a server or platform default.
pub fn is_stock_error_page(lower: &[u8]) -> bool {
    let text = HTML_TAG.replace_all(lower, &b" "[..]);
    BARE_NOT_FOUND.contains(&words(&text).as_str())
        || STOCK_MARKERS.iter().any(|m| contains(lower, m.as_bytes()))
}

/// The words of `text` joined by single spaces. Bytes that are not valid
/// UTF-8 stay in their word, as U+FFFD.
pub fn words(text: &[u8]) -> String {
    String::from_utf8_lossy(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
