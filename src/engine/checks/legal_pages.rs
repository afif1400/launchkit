//! Privacy policy and terms of service: the deployed site first, then the
//! homepage's links, then the project's pages, then links in its layout
//! and footer templates.

use std::collections::HashSet;
use std::path::Path;
use std::sync::LazyLock;
use std::thread;
use std::time::Instant;

use regex::bytes::Regex;

use super::error_pages::words;
use super::favicon::{main_layout, read_project_file};
use super::wellknown::{project_rel, walk_tree};
use super::{missing_ids, trim_slash, CheckResult, Context, Severity};
use crate::engine::cancel;
use crate::engine::http::{Client, Url, TIMEOUT};
use crate::engine::page::{fetch_on_site, CatchAll, ProbeAnswer};
use crate::engine::text::{contains, go_lower, go_re, CommentRes};
use crate::engine::{go_to_lower, go_trim_space};

const ID: &str = "legal_pages";
const TITLE: &str = "Privacy & Terms pages";

/// One legal page and everything that can show it exists.
struct LegalPage {
    /// How a miss names it.
    name: &'static str,
    /// How a find names it.
    label: &'static str,
    /// Paths to ask the deployed site for, in order.
    urls: &'static [&'static str],
    /// A redirect counts only when its target's path carries one of these.
    redirect_words: &'static [&'static str],
    /// A homepage link counts when its href's path carries one of these...
    href_words: &'static [&'static str],
    /// ...or its lowercased text passes this.
    link_text: fn(&str) -> bool,
    /// Paths, without extension, of the page in a source directory.
    source_paths: &'static [&'static str],
    /// Exact file stems of the page anywhere under the source directories.
    stems: &'static [&'static str],
    /// The lowercased name of a directory whose page.* is this page.
    page_dir: fn(&str) -> bool,
    /// Text in a template that links the page.
    link_markers: &'static [&'static str],
}

const PAGES: [LegalPage; 2] = [
    LegalPage {
        name: "privacy policy",
        label: "privacy",
        urls: &[
            "/privacy",
            "/privacy-policy",
            "/privacypolicy",
            "/legal/privacy",
            "/legal/privacy-policy",
            "/policies/privacy",
            "/policies/privacy-policy",
            "/privacy-notice",
            "/privacy-statement",
            "/info/privacy",
            "/about/privacy",
            "/privacy.html",
            "/privacy-policy.html",
        ],
        redirect_words: &["privacy"],
        href_words: &["privacy"],
        link_text: |text| text.contains("privacy"),
        source_paths: &[
            "privacy",
            "privacy-policy",
            "privacy_policy",
            "privacypolicy",
            "legal/privacy",
            "legal/privacy-policy",
            "pages/privacy",
            "pages/privacy-policy",
            "policies/privacy",
            "policies/privacy-policy",
            "legalese/privacy",
            "legalese/privacy-policy",
            "info/privacy",
            "about/privacy",
            "privacy-notice",
            "privacy-statement",
        ],
        stems: &[
            "privacy",
            "privacy-policy",
            "privacy_policy",
            "privacypolicy",
            "privacy-notice",
            "privacy-statement",
        ],
        page_dir: |dir| dir.contains("privacy"),
        link_markers: &["/privacy", "privacy-policy", "privacy.php", "privacy.html"],
    },
    LegalPage {
        name: "terms of service",
        label: "terms",
        urls: &[
            "/terms",
            "/terms-of-service",
            "/termsofservice",
            "/tos",
            "/legal/terms",
            "/legal/terms-of-service",
            "/legal/tos",
            "/policies/terms",
            "/policies/terms-of-service",
            "/terms-and-conditions",
            "/terms-conditions",
            "/info/terms",
            "/about/terms",
            "/eula",
            "/terms.html",
            "/terms-of-service.html",
        ],
        redirect_words: &["terms", "tos", "eula"],
        href_words: &["terms", "/tos", "eula"],
        link_text: |text| {
            ["terms of", "terms and", "terms &"]
                .iter()
                .any(|t| text.contains(t))
                || text == "terms"
        },
        source_paths: &[
            "terms",
            "terms-of-service",
            "terms_of_service",
            "tos",
            "termsofservice",
            "legal/terms",
            "legal/terms-of-service",
            "legal/tos",
            "pages/terms",
            "pages/terms-of-service",
            "policies/terms",
            "policies/terms-of-service",
            "legalese/terms",
            "legalese/terms-of-service",
            "info/terms",
            "about/terms",
            "terms-and-conditions",
            "terms-conditions",
            "eula",
        ],
        stems: &[
            "terms",
            "terms-of-service",
            "terms_of_service",
            "termsofservice",
            "tos",
            "terms-and-conditions",
            "terms-conditions",
            "eula",
        ],
        page_dir: |dir| dir.contains("terms") || dir == "tos" || dir == "eula",
        link_markers: &["/terms", "terms-of-service", "terms.php", "terms.html"],
    },
];

/// Where a page was found.
#[derive(Clone, Debug, PartialEq)]
enum Found {
    /// At this URL path or project file, with how it was found.
    At(String),
    /// A layout or partial links it.
    Linked,
}

type Finds = [Option<Found>; 2];

fn all_found(found: &Finds) -> bool {
    found.iter().all(Option::is_some)
}

fn found_message(found: &Finds) -> String {
    let parts: Vec<String> = PAGES
        .iter()
        .zip(found)
        .map(|(page, f)| match f {
            Some(Found::At(at)) => format!("{} at {at}", page.label),
            _ => format!("{} link", page.label),
        })
        .collect();
    format!("Found {}", parts.join(", "))
}

pub fn run(ctx: &Context) -> CheckResult {
    let mut found: Finds = [None, None];
    let mut unverified = String::new();
    if ctx.url_configured() {
        let site = ctx.site();
        let bases = ctx.probe_base_urls(&site);
        let mut conclusive = 0;
        for base in &bases {
            if all_found(&found) {
                break;
            }
            let client = site
                .client_for(base)
                .with_deadline(Instant::now() + TIMEOUT);
            let shell = site.probes.catch_all(&client, base);
            for (page, slot) in PAGES.iter().zip(&mut found) {
                if slot.is_none() {
                    let hit = first_hit(&client, &shell, base, page, &mut conclusive);
                    *slot = hit.map(|path| Found::At(format!("{path} (via HTTP)")));
                }
            }
        }
        // The homepage usually links both pages from its footer, wherever
        // they live: another domain, a localized slug, a prefix.
        for html in [
            &site.homepages.staging.html,
            &site.homepages.production.html,
        ] {
            for (slot, link) in found.iter_mut().zip(legal_links_in(html)) {
                if slot.is_none() {
                    *slot =
                        link.map(|href| Found::At(format!("{href} (linked from the homepage)")));
                }
            }
        }
        if all_found(&found) {
            return result(true, found_message(&found), &[]);
        }
        if bases.is_empty() {
            unverified = "unreachable".into();
        } else if conclusive == 0 {
            unverified = "blocked or no conclusive answer".into();
        }
        let reason = ctx.site_unverified(&site);
        if !unverified.is_empty() && !reason.is_empty() {
            unverified = reason;
        }
    }
    // A site that answered without the pages does not end the search: a
    // page in the repository under a URL the list misses still counts.
    let deployed_miss = ctx.url_configured() && unverified.is_empty();

    find_in_source(ctx.root, &mut found);
    if !all_found(&found) {
        find_links(ctx, &mut found);
    }

    if all_found(&found) {
        let mut message = found_message(&found);
        if !unverified.is_empty() {
            message += &format!(" (not verified on the deployed site: {unverified})");
        } else if deployed_miss {
            message += " (from source; not at the URLs probed on the deployed site)";
        }
        return result(true, message, &[]);
    }
    let missing: Vec<&str> = PAGES
        .iter()
        .zip(&found)
        .filter(|(_, f)| f.is_none())
        .map(|(page, _)| page.name)
        .collect();
    let finding_ids = missing_ids(&missing);
    let missing = missing.join(", ");
    if !unverified.is_empty() {
        let mut r = result(
            false,
            format!("Could not verify {missing} on the deployed site ({unverified}), and not found in source"),
            &[],
        );
        r.inconclusive = true;
        return r;
    }
    CheckResult {
        finding_ids,
        ..result(
            false,
            format!("Missing: {missing}"),
            &[
                "Add a privacy policy page (e.g., /privacy)",
                "Add terms of service page (e.g., /terms)",
            ],
        )
    }
}

fn result(passed: bool, message: String, suggestions: &[&str]) -> CheckResult {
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
        suggestions: suggestions.iter().map(|&s| s.into()).collect(),
    }
}

/// How many candidate paths are requested at once.
const BATCH: usize = 5;

/// The first of the page's URLs, in list order, where `base` serves a real
/// page, asking a batch of paths at a time. An answer counts when, after
/// any redirect that stays on the site, it is a 2xx that is not the host's
/// catch-all shell, at a URL that still names the page. `conclusive`
/// counts the answers that said anything about a path.
fn first_hit(
    client: &Client,
    shell: &CatchAll,
    base: &str,
    page: &LegalPage,
    conclusive: &mut usize,
) -> Option<&'static str> {
    let base = trim_slash(base);
    for batch in page.urls.chunks(BATCH) {
        if client.expired() || cancel::requested() {
            return None;
        }
        let answers: Vec<ProbeAnswer> = thread::scope(|s| {
            let handles: Vec<_> = batch
                .iter()
                .map(|path| s.spawn(move || fetch_on_site(client, &format!("{base}{path}"))))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_default())
                .collect()
        });
        let hits: Vec<bool> = batch
            .iter()
            .zip(&answers)
            .map(|(path, answer)| {
                if !answer.conclusive() {
                    return false;
                }
                if !(200..300).contains(&answer.status) {
                    *conclusive += 1;
                    return false;
                }
                if shell.serves(&answer.digest(path)) {
                    return false;
                }
                *conclusive += 1;
                !answer.redirected || path_mentions(&answer.url, page.redirect_words)
            })
            .collect();
        if let Some(i) = hits.iter().position(|&hit| hit) {
            return Some(batch[i]);
        }
    }
    None
}

/// Whether the path of `location`, decoded and lowercased, or the whole of
/// it when it does not parse, contains any of `words`.
fn path_mentions(location: &str, words: &[&str]) -> bool {
    if location.is_empty() {
        return false;
    }
    let path = match Url::parse(location) {
        Some(url) if !url.path.is_empty() => unescape(&url.path),
        _ => location.as_bytes().to_vec(),
    };
    let lower = go_lower(&path);
    words.iter().any(|w| contains(&lower, w.as_bytes()))
}

/// A path's %XX escapes decoded. The URL parser has checked them.
fn unescape(path: &str) -> Vec<u8> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

static HTML_COMMENT: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?s)<!--.*?-->"));

static ANCHOR: LazyLock<Regex> =
    LazyLock::new(|| go_re(r#"(?is)<a\b[^>]*?\bhref\s*=\s*["']?([^"'\s>]+)[^>]*>(.*?)</a>"#));

static TAG: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?s)<[^>]*>"));

/// How many anchors of a page are looked at.
const MAX_ANCHORS: usize = 2000;

/// The hrefs of the privacy and terms links on a rendered page. A link
/// counts when its href or its visible text names the page. Comments are
/// removed first, so a commented-out footer link is not evidence.
fn legal_links_in(page: &[u8]) -> [Option<String>; 2] {
    let mut links = [None, None];
    if go_trim_space(page).is_empty() {
        return links;
    }
    let page = HTML_COMMENT.replace_all(page, &b""[..]);
    for caps in ANCHOR.captures_iter(&page).take(MAX_ANCHORS) {
        let href = go_to_lower(go_trim_space(&caps[1]));
        let raw = lossy(go_trim_space(&caps[1]));
        if raw.is_empty()
            || ["#", "javascript:", "mailto:"]
                .iter()
                .any(|p| href.starts_with(p))
        {
            continue;
        }
        let text = go_to_lower(words(&TAG.replace_all(&caps[2], &b" "[..])));
        for (slot, page) in links.iter_mut().zip(&PAGES) {
            if slot.is_none() && (path_mentions(&raw, page.href_words) || (page.link_text)(&text)) {
                *slot = Some(raw.clone());
            }
        }
        if links.iter().all(Option::is_some) {
            break;
        }
    }
    links
}

/// `s` as text, each byte that is not valid UTF-8 becoming U+FFFD.
fn lossy(s: &[u8]) -> String {
    let mut out = String::new();
    for chunk in s.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    out
}

/// Directories a legal page sits in, by its path.
const SOURCE_DIRS: [&str; 15] = [
    "",
    "app",
    "src/app",
    "src/pages",
    "pages",
    "views",
    "resources/views",
    "templates",
    "content",
    "public",
    "static",
    "web",
    "www",
    "htdocs",
    "public_html",
];

const SOURCE_EXTENSIONS: [&str; 20] = [
    "",
    ".html",
    ".htm",
    ".php",
    ".md",
    ".mdx",
    ".tsx",
    ".jsx",
    ".js",
    ".ts",
    ".vue",
    ".svelte",
    ".erb",
    ".erb.html",
    ".html.erb",
    ".blade.php",
    ".twig",
    ".njk",
    ".liquid",
    ".astro",
];

/// Directories walked for a page file by name.
const WALKED_DIRS: [&str; 6] = ["app", "src", "pages", "views", "templates", "content"];

fn regular_file(root: &Path, rel: &str) -> bool {
    root.join(rel)
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_file())
}

/// Fills each missing page from a file at a known path, then from a file
/// named for the page anywhere under the source directories.
fn find_in_source(root: &Path, found: &mut Finds) {
    for (page, slot) in PAGES.iter().zip(found.iter_mut()) {
        if slot.is_some() {
            continue;
        }
        *slot = SOURCE_DIRS.iter().find_map(|dir| {
            page.source_paths.iter().find_map(|path| {
                SOURCE_EXTENSIONS.iter().find_map(|ext| {
                    let file = join(dir, &format!("{path}{ext}"));
                    if regular_file(root, &file) {
                        return Some(Found::At(file));
                    }
                    let app_page = join(dir, &format!("{path}/page{ext}"));
                    (matches!(*dir, "app" | "src/app") && regular_file(root, &app_page))
                        .then_some(Found::At(app_page))
                })
            })
        });
    }
    if all_found(found) {
        return;
    }
    // Only a file that is the page counts: privacy.tsx or
    // privacy/page.tsx, not privacy-settings.tsx or usePrivacy.ts.
    walk_tree(
        root,
        &WALKED_DIRS,
        &["node_modules", "vendor", ".git", "dist", "build"],
        |entry| {
            if !entry.regular {
                return false;
            }
            let stem = entry
                .name
                .rfind('.')
                .map_or(&*entry.name, |i| &entry.name[..i]);
            for (page, slot) in PAGES.iter().zip(found.iter_mut()) {
                let hit = if entry.name.starts_with("page.") {
                    (page.page_dir)(&entry.parent)
                } else {
                    page.stems.contains(&stem)
                };
                if slot.is_none() && hit {
                    *slot = Some(Found::At(entry.rel.clone()));
                }
            }
            all_found(found)
        },
    );
}

fn join(dir: &str, file: &str) -> String {
    if dir.is_empty() {
        file.to_string()
    } else {
        format!("{dir}/{file}")
    }
}

static COMMENTS: LazyLock<CommentRes> = LazyLock::new(CommentRes::new);
static HASH_LINE_COMMENT: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?m)^\s*#[^{].*$"));

/// Fills each missing page from a link in the configured layout, the
/// templates it includes, or a common footer or partial.
fn find_links(ctx: &Context, found: &mut Finds) {
    let layout = String::from_utf8_lossy(main_layout(ctx)).into_owned();
    let files = (!layout.is_empty())
        .then(|| layout.clone())
        .into_iter()
        .chain(layout_chrome(ctx.root, &layout))
        .chain(PARTIALS.iter().map(|p| p.to_string()));
    for file in files {
        if all_found(found) {
            break;
        }
        let Some(content) =
            project_rel(&file).and_then(|rel| read_project_file(ctx.root, rel.as_bytes()))
        else {
            continue;
        };
        let code = COMMENTS.strip_code_comments(&content);
        let lower = go_lower(&HASH_LINE_COMMENT.replace_all(&code, &b""[..]));
        for (page, slot) in PAGES.iter().zip(found.iter_mut()) {
            if slot.is_none()
                && page
                    .link_markers
                    .iter()
                    .any(|m| contains(&lower, m.as_bytes()))
            {
                *slot = Some(Found::Linked);
            }
        }
    }
}

/// Footers and partials that often hold the legal links.
const PARTIALS: &[&str] = &[
    "footer.php",
    "includes/footer.php",
    "inc/footer.php",
    "partials/footer.php",
    "_footer.php",
    "_includes/footer.php",
    "footer.html",
    "includes/footer.html",
    "_includes/footer.html",
    "components/Footer.tsx",
    "components/Footer.jsx",
    "components/footer.tsx",
    "src/components/Footer.tsx",
    "src/components/Footer.jsx",
    "app/components/Footer.tsx",
    "app/components/footer.tsx",
    "templates/_footer.twig",
    "templates/partials/footer.twig",
    "templates/_partials/footer.twig",
    "templates/footer.twig",
    "templates/partials/_footer.twig",
    "templates/_partials/_footer.twig",
    "templates/globals/_footer.twig",
    "templates/globals/footer.twig",
    "templates/_globals/_footer.twig",
    "templates/_includes/_footer.twig",
    "templates/_includes/footer.twig",
    "templates/components/footer.twig",
    "resources/views/partials/footer.blade.php",
    "resources/views/layouts/partials/footer.blade.php",
    "app/views/layouts/_footer.html.erb",
    "app/views/shared/_footer.html.erb",
    "_includes/footer.html",
    "layouts/partials/footer.html",
    "index.php",
    "index.html",
    "public/index.html",
];

/// The quoted template name in the include tags of Twig and Nunjucks,
/// Blade, Liquid and ERB. Word boundaries keep JavaScript's includes()
/// out.
static TEMPLATE_INCLUDE: LazyLock<Regex> = LazyLock::new(|| {
    go_re(
        r#"(?i)\b(?:include|includeif|includewhen|embed|render|section|component)\b(?:\s*\(\s*|\s+)['"]([^'"\n]+)['"]"#,
    )
});

/// Layouts walked when launchkit.yml names none.
const CONVENTIONAL_LAYOUTS: [&str; 6] = [
    "templates/_layout.twig",
    "templates/_layout/index.twig",
    "resources/views/layouts/app.blade.php",
    "app/views/layouts/application.html.erb",
    "_layouts/default.html",
    "layouts/default.vue",
];

const MAX_DEPTH: usize = 3;
const MAX_FILES: usize = 40;
/// Includes read per file, so a wall of inline script cannot turn every
/// include-shaped string into a directory probe.
const MAX_INCLUDES: usize = 60;

/// The site-wide templates the layout reaches through include tags, as
/// project-relative paths: its header, footer and nav, not the whole
/// template tree.
pub fn layout_chrome(root: &Path, main_layout: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut queue = Vec::new();
    for layout in std::iter::once(main_layout).chain(CONVENTIONAL_LAYOUTS) {
        let Some(rel) = (!layout.is_empty()).then(|| project_rel(layout)).flatten() else {
            continue;
        };
        if !seen.contains(&rel) && regular_file(root, &rel) {
            seen.insert(rel.clone());
            queue.push(rel);
        }
    }
    let mut found = Vec::new();
    for _ in 0..MAX_DEPTH {
        if queue.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for file in &queue {
            let Some(content) = read_project_file(root, file.as_bytes()) else {
                continue;
            };
            let from_dir = file.rsplit_once('/').map_or(".", |(dir, _)| dir);
            for caps in TEMPLATE_INCLUDE.captures_iter(&content).take(MAX_INCLUDES) {
                let Some(resolved) = resolve_template(root, from_dir, &lossy(&caps[1])) else {
                    continue;
                };
                if !seen.insert(resolved.clone()) {
                    continue;
                }
                found.push(resolved.clone());
                next.push(resolved);
                if found.len() >= MAX_FILES {
                    return found;
                }
            }
        }
        queue = next;
    }
    found
}

/// The project file an include target names, across the directory roots
/// and extensions of the template languages read here. Blade's dotted
/// names and the leading underscore Craft and Rails give partials are both
/// tried. None when nothing matches, including dynamic targets.
pub fn resolve_template(root: &Path, from_dir: &str, target: &str) -> Option<String> {
    let target = target.trim().trim_matches('/').trim();
    if target.is_empty() || target.contains(['{', '}', '$', '~', '*']) || target.contains("..") {
        return None;
    }
    let target = target.strip_prefix("./").unwrap_or(target);
    let mut names = vec![target.to_string()];
    if !target.contains('/') && target.contains('.') {
        names.push(target.replace('.', "/"));
    }
    for i in 0..names.len() {
        let (dir, base) = match names[i].rsplit_once('/') {
            Some((dir, base)) => (format!("{dir}/"), base.to_string()),
            None => (String::new(), names[i].clone()),
        };
        if !base.starts_with('_') {
            names.push(format!("{dir}_{base}"));
        }
    }
    const EXTENSIONS: [&str; 11] = [
        "",
        ".twig",
        ".html.twig",
        ".njk",
        ".liquid",
        ".blade.php",
        ".php",
        ".html",
        ".html.erb",
        ".erb",
        ".vue",
    ];
    let dirs = [
        from_dir,
        "templates",
        "resources/views",
        "views",
        "app/views",
        "src",
        ".",
    ];
    dirs.iter()
        .flat_map(|dir| {
            names.iter().flat_map(move |name| {
                EXTENSIONS
                    .iter()
                    .map(move |ext| format!("{dir}/{name}{ext}"))
            })
        })
        .filter_map(|candidate| project_rel(&candidate))
        .find(|rel| regular_file(root, rel))
}
