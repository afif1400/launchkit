//! Favicon, apple-touch-icon and web manifest: files in the web roots and
//! app directories, declarations in layouts, and links in the rendered
//! homepage.

use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;

use regex::bytes::Regex;

use super::wellknown::{find_in_tree, monorepo_paths, project_rel};
use super::{inconclusive_result, missing_ids, CheckResult, Context, Severity};
use crate::engine::config::DefaultOn;
use crate::engine::fsutil::open_regular_file_in;
use crate::engine::go_trim_space;
use crate::engine::html::parse_rendered_html;
use crate::engine::text::{go_re, CommentRes};
use crate::engine::walk::{read_source_file, MAX_SOURCE_FILE_SIZE};

const ID: &str = "favicon";
const TITLE: &str = "Favicon and app icons";

/// One asset the check looks for.
struct Icon {
    /// How the result names it when it is missing.
    name: &'static str,
    /// The `<link rel>` token that declares it in a rendered page.
    rel: &'static str,
    suggestions: &'static [&'static str],
    in_source: fn(&Context) -> bool,
}

const ICONS: [Icon; 3] = [
    Icon {
        name: "favicon",
        rel: "icon",
        suggestions: &[
            "Add favicon.ico or favicon.png to public/",
            "Use https://realfavicongenerator.net for complete icon set",
        ],
        in_source: favicon_in_source,
    },
    Icon {
        name: "apple-touch-icon",
        rel: "apple-touch-icon",
        suggestions: &["Add apple-touch-icon.png (180x180px) for iOS"],
        in_source: apple_icon_in_source,
    },
    Icon {
        name: "web manifest",
        rel: "manifest",
        suggestions: &["Add manifest.json for PWA support"],
        in_source: manifest_in_source,
    },
];

pub fn run(ctx: &Context) -> CheckResult {
    let mut missing: Vec<&Icon> = ICONS.iter().filter(|i| !(i.in_source)(ctx)).collect();
    // The rendered homepage is the last word for CMS and plugin-driven
    // sites, whose icons never appear in the repository.
    let site = ctx.url_configured().then(|| ctx.site());
    let page: &[u8] = site.as_ref().map_or(&[], |s| s.homepages.html());
    if !page.is_empty() && !missing.is_empty() {
        let doc = parse_rendered_html(page);
        missing.retain(|i| !doc.has_link_rel(i.rel));
    }
    if missing.is_empty() {
        return result(true, "All icons and manifest present".into(), Vec::new());
    }
    let names: Vec<&str> = missing.iter().map(|i| i.name).collect();
    let finding_ids = missing_ids(&names);
    let names = names.join(", ");
    if let Some(site) = &site {
        let reason = ctx.site_unverified(site);
        if go_trim_space(page).is_empty() && !reason.is_empty() {
            return inconclusive_result(
                ID,
                TITLE,
                &names,
                &format!("{reason}, and not found in source"),
            );
        }
    }
    let suggestions = missing.iter().flat_map(|i| i.suggestions).copied();
    CheckResult {
        finding_ids,
        ..result(false, format!("Missing: {names}"), suggestions.collect())
    }
}

fn result(passed: bool, message: String, suggestions: Vec<&str>) -> CheckResult {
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

/// Where static files are served from across frameworks, plus the Next.js
/// App Router directories and Angular's src/.
const WEB_ROOTS: [&str; 12] = [
    "public", "static", "web", "www", "dist", "build", "_site", "out", "app", "src/app", "src", "",
];

/// Subdirectories of a web root that icon generators fill.
const ICON_DIRS: [&str; 7] = [
    "",
    "assets/",
    "assets/images/",
    "images/",
    "img/",
    "favicons/",
    "favicon/",
];

/// Whether any of `files` sits in a web root or one of its icon
/// directories.
fn in_web_roots(root: &Path, files: &[&str]) -> bool {
    WEB_ROOTS.iter().any(|web_root| {
        let dirs: &[&str] = if web_root.is_empty() {
            &[""]
        } else {
            &ICON_DIRS
        };
        dirs.iter().any(|dir| {
            files.iter().any(|file| {
                let rel = if web_root.is_empty() {
                    file.to_string()
                } else {
                    format!("{web_root}/{dir}{file}")
                };
                root.join(rel).exists()
            })
        })
    })
}

/// The `src/app/<file>` and `app/<file>` paths of every monorepo app.
fn monorepo_app_files(root: &Path, files: &[&str]) -> Vec<std::path::PathBuf> {
    let patterns: Vec<String> = files
        .iter()
        .flat_map(|f| [format!("src/app/{f}"), format!("app/{f}")])
        .collect();
    monorepo_paths(root, &patterns)
        .into_iter()
        .map(|(full, _)| full)
        .collect()
}

/// A file in the App Router directories whose lowercased name `matches`.
fn in_app_dirs(root: &Path, matches: impl Fn(&str) -> bool) -> bool {
    find_in_tree(root, &["app", "src/app"], |name, _| matches(name)).is_some()
}

const SCRIPT_EXTENSIONS: [&str; 4] = [".tsx", ".ts", ".jsx", ".js"];

/// Whether `name` is `stem` with the extension of a route that generates
/// the file.
fn script(name: &str, stem: &str) -> bool {
    SCRIPT_EXTENSIONS
        .iter()
        .any(|ext| name.strip_prefix(stem) == Some(ext))
}

fn favicon_in_source(ctx: &Context) -> bool {
    let files = [
        "favicon.ico",
        "favicon.png",
        "favicon.svg",
        "favicon.webp",
        "icon.png",
        "icon.svg",
    ];
    in_web_roots(ctx.root, &files)
        || monorepo_app_files(
            ctx.root,
            &["favicon.ico", "favicon.png", "icon.png", "icon.svg"],
        )
        .iter()
        .any(|p| p.exists())
        || in_app_dirs(ctx.root, |name| {
            script(name, "icon") || script(name, "favicon")
        })
        || declares_favicon(ctx)
}

fn apple_icon_in_source(ctx: &Context) -> bool {
    let files = [
        "apple-touch-icon.png",
        "apple-touch-icon.webp",
        "apple-touch-icon.jpg",
        "apple-touch-icon.svg",
        "apple-icon.png",
        "apple-icon.webp",
        "apple-icon.jpg",
        "apple-icon.svg",
    ];
    if in_web_roots(ctx.root, &files) {
        return true;
    }
    let mentions =
        |content: &[u8]| APPLE_TOUCH_ICON.is_match(&COMMENTS.strip_code_comments(content));
    let layout = main_layout(ctx);
    if !layout.is_empty() && read_project_file(ctx.root, layout).is_some_and(|c| mentions(&c)) {
        return true;
    }
    let reads = |rel: &&str| read_source_file(&ctx.root.join(rel)).ok();
    if LAYOUT_TEMPLATES
        .iter()
        .filter_map(reads)
        .any(|c| mentions(&c))
    {
        return true;
    }
    let next_layouts = [
        "app/layout.tsx",
        "app/layout.js",
        "src/app/layout.tsx",
        "src/app/layout.js",
    ]
    .map(|rel| ctx.root.join(rel));
    let monorepo = monorepo_app_files(ctx.root, &["layout.tsx", "layout.js"]);
    if next_layouts
        .iter()
        .chain(&monorepo)
        .filter_map(|p| read_source_file(p).ok())
        .any(|c| NEXT_APPLE_ICON.is_match(&COMMENTS.strip_code_comments(&c)))
    {
        return true;
    }
    in_app_dirs(ctx.root, |name| {
        name.starts_with("apple-icon.") && SCRIPT_EXTENSIONS.iter().any(|ext| name.ends_with(ext))
    })
}

fn manifest_in_source(ctx: &Context) -> bool {
    let rooted = WEB_ROOTS.iter().any(|web_root| {
        let files: &[&str] = if web_root.is_empty() {
            &["manifest.json", "site.webmanifest"]
        } else {
            &[
                "manifest.json",
                "site.webmanifest",
                "manifest.ts",
                "manifest.js",
                "favicons/site.webmanifest",
                "favicons/manifest.json",
                "favicon/site.webmanifest",
                "favicon/manifest.json",
            ]
        };
        files.iter().any(|f| {
            let rel = if web_root.is_empty() {
                f.to_string()
            } else {
                format!("{web_root}/{f}")
            };
            ctx.root.join(rel).exists()
        })
    });
    rooted
        || [
            "app/manifest.ts",
            "app/manifest.js",
            "src/app/manifest.ts",
            "src/app/manifest.js",
        ]
        .iter()
        .any(|rel| ctx.root.join(rel).exists())
        || monorepo_app_files(ctx.root, &["manifest.ts", "manifest.js"])
            .iter()
            .any(|p| p.exists())
        || in_app_dirs(ctx.root, |name| script(name, "manifest"))
}

static COMMENTS: LazyLock<CommentRes> = LazyLock::new(CommentRes::new);

static APPLE_TOUCH_ICON: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?i)apple-touch-icon"));

/// The Next.js metadata icons API with an apple entry.
static NEXT_APPLE_ICON: LazyLock<Regex> =
    LazyLock::new(|| go_re(r"(?i)icons\s*[:=]\s*\{[^}]*apple\s*:"));

/// `<link rel="icon">`, `rel="shortcut icon"` or `rel="icon shortcut"`, in
/// any attribute order. apple-touch-icon is its own token.
static FAVICON_LINK: LazyLock<Regex> = LazyLock::new(|| {
    go_re(r#"(?i)<link\b[^>]*\brel\s*=\s*["'](?:shortcut\s+)?icon(?:\s+shortcut)?["']"#)
});

/// The Next.js metadata icons API: `icons: '/x.png'`, `icons: ['/x.png']`,
/// `icons: { icon: ... }` or `icons: { shortcut: ... }`.
static NEXT_FAVICON: LazyLock<Regex> =
    LazyLock::new(|| go_re(r#"(?i)\bicons\s*:\s*(?:["'`\[]|\{[^}]*\b(?:icon|shortcut)\s*:)"#));

/// Rails' helper that emits `<link rel="icon">`.
static RAILS_FAVICON_TAG: LazyLock<Regex> = LazyLock::new(|| go_re(r"\bfavicon_link_tag\b"));

/// Layouts and head partials that commonly declare the icons.
const LAYOUT_TEMPLATES: [&str; 24] = [
    "templates/_layout.twig",
    "templates/_layout.html",
    "templates/_head.twig",
    "templates/_head.html",
    "templates/_partials/head.twig",
    "templates/_partials/header.twig",
    "app/views/layouts/application.html.erb",
    "resources/views/layouts/app.blade.php",
    "_includes/head.html",
    "layouts/_default/baseof.html",
    "src/layouts/Layout.astro",
    "index.html",
    "public/index.html",
    "src/index.html",
    "src/app.html",
    "app/root.tsx",
    "app/root.jsx",
    "app.vue",
    "nuxt.config.ts",
    "nuxt.config.js",
    "pages/_document.tsx",
    "pages/_document.js",
    "src/pages/_document.tsx",
    "src/pages/_document.js",
];

/// The layout launchkit.yml names under seoMeta, or empty.
pub(super) fn main_layout<'a>(ctx: &Context<'a>) -> &'a [u8] {
    match &ctx.config.checks.seo_meta {
        DefaultOn::Absent => b"",
        DefaultOn::Unset(c) | DefaultOn::Enabled(c) | DefaultOn::Disabled(c) => &c.main_layout,
    }
}

/// A file named in launchkit.yml, read only if it is a regular file inside
/// the project.
pub(super) fn read_project_file(root: &Path, rel: &[u8]) -> Option<Vec<u8>> {
    let file = open_regular_file_in(root, rel).ok()?;
    let mut data = Vec::new();
    file.take(MAX_SOURCE_FILE_SIZE + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() as u64 <= MAX_SOURCE_FILE_SIZE).then_some(data)
}

/// Whether a layout declares a favicon through a `<link rel="icon">` tag,
/// the Next.js metadata icons API or Rails' favicon_link_tag, outside
/// comments: the configured layout, the common templates, the App Router
/// root layouts and those of monorepo apps.
fn declares_favicon(ctx: &Context) -> bool {
    let layout = String::from_utf8_lossy(main_layout(ctx));
    let configured = (!layout.is_empty())
        .then(|| project_rel(&layout))
        .flatten()
        .and_then(|rel| read_project_file(ctx.root, rel.as_bytes()));
    let fixed = LAYOUT_TEMPLATES
        .iter()
        .chain(&[
            "app/layout.tsx",
            "app/layout.js",
            "app/layout.jsx",
            "src/app/layout.tsx",
            "src/app/layout.js",
            "src/app/layout.jsx",
        ])
        .map(|rel| ctx.root.join(rel));
    configured
        .into_iter()
        .chain(
            fixed
                .chain(monorepo_app_files(ctx.root, &["layout.tsx", "layout.js"]))
                .filter_map(|p| read_source_file(&p).ok()),
        )
        .any(|content| {
            let text = COMMENTS.strip_code_comments(&content);
            FAVICON_LINK.is_match(&text)
                || NEXT_FAVICON.is_match(&text)
                || RAILS_FAVICON_TAG.is_match(&text)
        })
}
