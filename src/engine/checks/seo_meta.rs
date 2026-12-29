//! The page title, description and Open Graph title and description, from
//! the rendered homepage when a site is configured, else from the layout.
//! Also what the layout-based SEO checks share: the rendered verdict, the
//! layout lookup, template includes and the Next.js metadata object.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::bytes::Regex;

use super::favicon::{main_layout, read_project_file};
use super::{fetch_failure, missing_ids, CheckResult, Context, Severity};
use crate::engine::go_trim_space;
use crate::engine::html::{parse_rendered_html, RenderedDoc};
use crate::engine::text::{go_re, mask_code_strings, CommentRes};
use crate::engine::walk::read_source_file;

const ID: &str = "seo_meta";
const TITLE: &str = "SEO metadata";

const TAGS: [&str; 4] = ["title", "description", "og:title", "og:description"];

pub fn run(ctx: &Context) -> CheckResult {
    if let Some(r) = rendered_result(ctx, ID, TITLE, |_, doc| {
        TAGS.iter()
            .filter(|name| !rendered_has_tag(doc, name))
            .map(|name| name.to_string())
            .collect()
    }) {
        return r;
    }
    let layout = match read_layout(
        ctx,
        ID,
        TITLE,
        &["Check that the mainLayout path is correct in launchkit.yml"],
    ) {
        Ok(layout) => layout,
        Err(r) => return *r,
    };
    let content = COMMENTS.strip_comments(&layout.content);
    let next_sources = layout.next_sources();
    let missing: Vec<&str> = TAGS
        .iter()
        .zip(&*TAG_PATTERNS)
        .filter(|(name, pattern)| {
            !pattern.is_match(&content)
                && !alternate_patterns(&content, name)
                && !next_sources.iter().any(|s| next_metadata(s, name))
        })
        .map(|(name, _)| *name)
        .collect();
    if missing.is_empty() {
        return verdict(ID, TITLE, true, "All required SEO metadata present", &[]);
    }
    CheckResult {
        finding_ids: missing_ids(&missing),
        ..verdict(
            ID,
            TITLE,
            false,
            &format!("Missing SEO metadata: {}", missing.join(", ")),
            &[
                "Add missing meta tags to your layout",
                "Consider using a SEO component or helper",
            ],
        )
    }
}

fn rendered_has_tag(doc: &RenderedDoc, name: &str) -> bool {
    match name {
        "title" => !doc.title.is_empty(),
        "description" => doc
            .meta_name
            .get("description")
            .is_some_and(|d| !d.trim().is_empty()),
        _ => doc.has_meta(name),
    }
}

pub(super) static COMMENTS: LazyLock<CommentRes> = LazyLock::new(CommentRes::new);

static TAG_PATTERNS: LazyLock<[Regex; 4]> = LazyLock::new(|| {
    [
        go_re(r"<title[^>]*>"),
        go_re(r#"<meta[^>]+name=["']description["'][^>]*>"#),
        go_re(r#"<meta[^>]+property=["']og:title["'][^>]*>"#),
        go_re(r#"<meta[^>]+property=["']og:description["'][^>]*>"#),
    ]
});

/// A result with no skip and no site evidence: info when it passed, a
/// warning when it did not.
pub(super) fn verdict(
    id: &'static str,
    title: &'static str,
    passed: bool,
    message: &str,
    suggestions: &[&str],
) -> CheckResult {
    CheckResult {
        details: Vec::new(),
        id,
        title,
        passed,
        skipped: false,
        inconclusive: false,
        severity: if passed {
            Severity::Info
        } else {
            Severity::Warn
        },
        message: message.to_string(),
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: suggestions.iter().map(|&s| s.into()).collect(),
    }
}

/// The verdict on the deployed homepages whenever a site is configured,
/// whatever the source says: one part per environment, production first,
/// joined into one line. Only the first configured environment decides
/// whether the check passed. `inspect` is told "prod" or "staging" and
/// returns what the page lacks.
pub(super) fn rendered_result(
    ctx: &Context,
    id: &'static str,
    title: &'static str,
    inspect: impl Fn(&str, &RenderedDoc) -> Vec<String>,
) -> Option<CheckResult> {
    if !ctx.url_configured() {
        return None;
    }
    let site = ctx.site();
    let urls = &ctx.config.urls;
    let envs = [
        ("prod", &urls.production, &site.homepages.production),
        ("staging", &urls.staging, &site.homepages.staging),
    ];
    let mut parts = Vec::new();
    let mut ids = Vec::new();
    let mut passed = false;
    let configured = envs.iter().filter(|(_, url, _)| !url.is_empty());
    for (i, (name, _, page)) in configured.enumerate() {
        if page.html.is_empty() {
            parts.push(format!("{name}: {}", fetch_failure(page.fetch.status)));
            continue;
        }
        let missing = inspect(name, &parse_rendered_html(&page.html));
        if missing.is_empty() {
            parts.push(format!("{name}: ✓"));
            passed |= i == 0;
        } else {
            parts.push(format!("{name} missing: {}", missing.join(", ")));
            ids.extend(missing.iter().map(|item| {
                // Canonical adds what is wrong with its one tag.
                let item = if item.starts_with("canonical") {
                    "canonical"
                } else {
                    item
                };
                format!("{name} missing:{item}").into()
            }));
        }
    }
    let shown = if urls.production.is_empty() {
        &site.homepages.staging
    } else {
        &site.homepages.production
    };
    let mut r = verdict(id, title, passed, &parts.join("; "), &[]);
    r.inconclusive = go_trim_space(&shown.html).is_empty();
    r.finding_ids = ids;
    Some(r)
}

/// The layout a layout-based check reads: its project path and contents.
pub(super) struct Layout {
    pub rel: Vec<u8>,
    pub path: PathBuf,
    pub content: Vec<u8>,
}

impl Layout {
    /// For a Next.js App Router layout, the comment-stripped files beside
    /// it whose metadata export covers the root route (see
    /// [`next_root_route_sources`]); none for any other layout.
    pub fn next_sources(&self) -> Vec<Vec<u8>> {
        if !self.rel.windows(4).any(|w| w == b"app/") {
            return Vec::new();
        }
        self.path
            .parent()
            .map(next_root_route_sources)
            .unwrap_or_default()
    }
}

/// The configured or detected layout, or the result to report when there
/// is none (skipped) or it cannot be read (a warning with `unreadable`
/// suggestions).
pub(super) fn read_layout(
    ctx: &Context,
    id: &'static str,
    title: &'static str,
    unreadable: &[&str],
) -> Result<Layout, Box<CheckResult>> {
    let Some(rel) = layout_file(ctx) else {
        let mut r = verdict(id, title, false, "No layout file found, skipping", &[]);
        r.skipped = true;
        r.severity = Severity::Info;
        return Err(Box::new(r));
    };
    match read_project_file(ctx.root, &rel) {
        Some(content) => Ok(Layout {
            path: ctx.root.join(String::from_utf8_lossy(&rel).as_ref()),
            rel,
            content,
        }),
        None => Err(Box::new(verdict(
            id,
            title,
            false,
            &format!("Could not read layout file: {}", per_byte_lossy(&rel)),
            unreadable,
        ))),
    }
}

/// The text of `s` with U+FFFD for each byte that is not valid UTF-8.
pub(super) fn per_byte_lossy(s: &[u8]) -> String {
    let mut out = String::new();
    for chunk in s.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    out
}

/// The layout the SEO checks read for each stack, tried in order.
const STACK_LAYOUT_FILES: &[(&str, &[&str])] = &[
    (
        "next",
        &[
            "app/layout.tsx",
            "app/layout.js",
            "app/layout.jsx",
            "src/app/layout.tsx",
            "src/app/layout.js",
            "pages/_app.tsx",
            "pages/_app.js",
            "pages/_document.tsx",
            "pages/_document.js",
        ],
    ),
    (
        "react",
        &["index.html", "public/index.html", "src/index.html"],
    ),
    ("vite", &["index.html", "src/index.html"]),
    ("vue", &["index.html", "public/index.html", "src/App.vue"]),
    ("svelte", &["src/app.html", "index.html"]),
    ("remix", &["app/root.tsx", "app/root.jsx"]),
    (
        "nuxt",
        &[
            "app.vue",
            "app/app.vue",
            "layouts/default.vue",
            "nuxt.config.ts",
            "nuxt.config.js",
            "nuxt.config.mjs",
        ],
    ),
    ("angular", &["src/index.html"]),
    (
        "rails",
        &[
            "app/views/layouts/application.html.erb",
            "app/views/layouts/base.html.erb",
        ],
    ),
    (
        "laravel",
        &[
            "resources/views/layouts/app.blade.php",
            "resources/views/layouts/main.blade.php",
        ],
    ),
    ("django", &["templates/base.html", "templates/layout.html"]),
    (
        "craft",
        &[
            "templates/_layout.twig",
            "templates/_layouts/main.twig",
            "templates/_layouts/base.twig",
            "templates/_base.twig",
        ],
    ),
    (
        "hugo",
        &["layouts/_default/baseof.html", "layouts/_default/base.html"],
    ),
    ("jekyll", &["_layouts/default.html", "_layouts/base.html"]),
    (
        "gatsby",
        &[
            "src/components/layout.js",
            "src/components/Layout.js",
            "src/components/layout.tsx",
        ],
    ),
    (
        "astro",
        &[
            "src/layouts/Layout.astro",
            "src/layouts/Base.astro",
            "src/layouts/BaseLayout.astro",
        ],
    ),
    ("eleventy", &["_includes/base.njk", "_includes/layout.njk"]),
    (
        "php",
        &["templates/layout.php", "includes/header.php", "layout.php"],
    ),
    (
        "node",
        &[
            "views/layout.ejs",
            "views/layout.pug",
            "views/layouts/main.hbs",
        ],
    ),
];

/// Layouts tried for any stack after its own.
const COMMON_LAYOUT_FILES: [&str; 9] = [
    "app/layout.tsx",
    "app/layout.js",
    "index.html",
    "public/index.html",
    "src/app.html",
    "app/root.tsx",
    "app/root.jsx",
    "templates/_layout.twig",
    "app/views/layouts/application.html.erb",
];

/// The configured layout, else the first of the stack's layouts and then
/// the common ones that exists. A directory counts as existing here; it
/// is reported as unreadable.
pub(super) fn layout_file(ctx: &Context) -> Option<Vec<u8>> {
    let configured = main_layout(ctx);
    if !configured.is_empty() {
        return Some(configured.to_vec());
    }
    let own = STACK_LAYOUT_FILES
        .iter()
        .find(|(s, _)| s.as_bytes() == &ctx.config.stack[..])
        .map_or(&[][..], |(_, files)| files);
    own.iter()
        .chain(&COMMON_LAYOUT_FILES)
        .find(|rel| fs::metadata(ctx.root.join(rel)).is_ok())
        .map(|rel| rel.as_bytes().to_vec())
}

/// Title, description and Open Graph tags written the way frameworks and
/// SEO components set them rather than as literal meta tags.
pub(super) fn alternate_patterns(content: &[u8], name: &str) -> bool {
    let alternates: &[Regex] = match name {
        "title" => &ALT_TITLE[..],
        "description" => &ALT_DESCRIPTION[..],
        "og:title" => &ALT_OG_TITLE[..],
        "og:description" => &ALT_OG_DESCRIPTION[..],
        _ => &[],
    };
    if alternates.iter().any(|re| re.is_match(content)) {
        return true;
    }
    // A bare title key in a JS object. Quoted text is blanked first, line
    // by line, so "The title: a story" is not one and a stray apostrophe
    // can only hide the rest of its own line.
    if name == "title"
        && content
            .split(|&b| b == b'\n')
            .any(|line| TITLE_KEY.is_match(&mask_code_strings(line)))
    {
        return true;
    }
    next_metadata(content, name)
}

static ALT_TITLE: LazyLock<[Regex; 3]> = LazyLock::new(|| {
    [
        // A title prop on a component or a quoted title key. A bare title=
        // on an HTML element (<a title="Home">) is a tooltip.
        go_re(r"<[A-Z][\w.]*\b[^>]*\btitle\s*="),
        go_re(r#"["']title["']\s*:"#),
        go_re(r"<Title>"),
    ]
});
static ALT_DESCRIPTION: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    [
        go_re(r#"name:\s*["']description["']"#),
        go_re(r#"<meta\s+name="description""#),
    ]
});
static ALT_OG_TITLE: LazyLock<[Regex; 1]> =
    LazyLock::new(|| [go_re(r#"property:\s*["']og:title["']"#)]);
static ALT_OG_DESCRIPTION: LazyLock<[Regex; 1]> =
    LazyLock::new(|| [go_re(r#"property:\s*["']og:description["']"#)]);
static TITLE_KEY: LazyLock<Regex> = LazyLock::new(|| go_re(r"\btitle\s*:"));

static GENERATE_METADATA: LazyLock<Regex> =
    LazyLock::new(|| go_re(r"(?s)export\s+(async\s+)?function\s+generateMetadata"));
static METADATA_EXPORT: LazyLock<Regex> =
    LazyLock::new(|| go_re(r"(?s)export\s+(const|let|var)\s+metadata\s*[=:]"));
static METADATA_START: LazyLock<Regex> =
    LazyLock::new(|| go_re(r"(?s)export\s+(?:const|let|var)\s+metadata[^=]*=\s*\{"));

/// The object literal of a static Next.js `export const metadata = {...}`,
/// braces included. None for a `generateMetadata` function, which is no
/// evidence that any field exists.
pub(super) fn metadata_object(content: &[u8]) -> Option<&[u8]> {
    if GENERATE_METADATA.is_match(content) || !METADATA_EXPORT.is_match(content) {
        return None;
    }
    let start = METADATA_START.find(content)?.end() - 1;
    extract_brace_block(content, start)
}

static TOP_TITLE: LazyLock<Regex> =
    LazyLock::new(|| go_re(r#"(?:^|[{,\n])\s*["']?title["']?\s*:\s*[^\s,}]"#));
static TOP_DESCRIPTION: LazyLock<Regex> =
    LazyLock::new(|| go_re(r#"(?:^|[{,\n])\s*["']?description["']?\s*:\s*[^\s,}]"#));
static OG_TITLE: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?m)title\s*:\s*[^\s,}]"));
static OG_DESCRIPTION: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?m)description\s*:\s*[^\s,}]"));
static OPEN_GRAPH: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?s)openGraph\s*:\s*\{"));

/// Whether the Next.js metadata object in `content` sets `name`: title
/// and description as top-level keys, the Open Graph ones inside
/// `openGraph`.
pub(super) fn next_metadata(content: &[u8], name: &str) -> bool {
    let Some(object) = metadata_object(content) else {
        return false;
    };
    match name {
        "title" => TOP_TITLE.is_match(&top_level_only(object)),
        "description" => TOP_DESCRIPTION.is_match(&top_level_only(object)),
        "og:title" => nested_block(object, &OPEN_GRAPH).is_some_and(|b| OG_TITLE.is_match(b)),
        "og:description" => {
            nested_block(object, &OPEN_GRAPH).is_some_and(|b| OG_DESCRIPTION.is_match(b))
        }
        _ => false,
    }
}

/// `block` (an object literal, braces included) with everything nested in
/// it blanked, so only the outer object's own keys remain. The bracket
/// that opens a nested value stays, so `title: { ... }` still has a value.
/// String contents are kept; brackets inside strings do not count.
fn top_level_only(block: &[u8]) -> Vec<u8> {
    let mut out = block.to_vec();
    let mut depth = 0i64;
    let mut quote = None;
    for (i, &c) in block.iter().enumerate() {
        match quote {
            Some(q) => {
                if c == q && block[i - 1] != b'\\' {
                    quote = None;
                }
            }
            None if matches!(c, b'"' | b'\'' | b'`') => quote = Some(c),
            None if matches!(c, b'{' | b'[' | b'(') => {
                depth += 1;
                if depth > 2 {
                    out[i] = b' ';
                }
                continue;
            }
            None if matches!(c, b'}' | b']' | b')') => {
                if depth > 2 {
                    out[i] = b' ';
                }
                depth -= 1;
                continue;
            }
            None => {}
        }
        if depth > 1 && c != b'\n' {
            out[i] = b' ';
        }
    }
    out
}

/// The `{...}` block that opens at `pos`, skipping braces inside string
/// literals, or None when it does not open there or never closes.
pub(super) fn extract_brace_block(content: &[u8], pos: usize) -> Option<&[u8]> {
    if content.get(pos) != Some(&b'{') {
        return None;
    }
    let mut depth = 0;
    let mut quote = None;
    for i in pos..content.len() {
        let c = content[i];
        match quote {
            None if matches!(c, b'"' | b'\'' | b'`') => quote = Some(c),
            Some(q) if c == q && (i == 0 || content[i - 1] != b'\\') => quote = None,
            None if c == b'{' => depth += 1,
            None if c == b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&content[pos..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// The object a `key: {` pattern opens, braces included.
pub(super) fn nested_block<'a>(content: &'a [u8], key: &Regex) -> Option<&'a [u8]> {
    extract_brace_block(content, key.find(content)?.end() - 1)
}

/// The comment-stripped App Router files whose metadata export applies to
/// the site's root route, apart from the root layout in `app_dir`: the
/// root page, and the layout and page of each top-level route group,
/// `app/(marketing)/layout.tsx`. A nested page's export covers only that
/// page.
fn next_root_route_sources(app_dir: &Path) -> Vec<Vec<u8>> {
    let mut groups: Vec<_> = fs::read_dir(app_dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.file_name())
                .filter(|n| {
                    let n = n.as_encoded_bytes();
                    n.starts_with(b"(") && n.ends_with(b")")
                })
                .collect()
        })
        .unwrap_or_default();
    groups.sort();
    let dirs = std::iter::once((app_dir.to_path_buf(), &["page"][..])).chain(
        groups
            .into_iter()
            .map(|g| (app_dir.join(g), &["page", "layout"][..])),
    );
    let mut sources = Vec::new();
    for (dir, names) in dirs {
        for name in names {
            for ext in ["tsx", "ts", "jsx", "js"] {
                if let Ok(content) = read_source_file(&dir.join(format!("{name}.{ext}"))) {
                    sources.push(COMMENTS.strip_comments(&content));
                }
            }
        }
    }
    sources
}

static TWIG_INCLUDE: LazyLock<Regex> =
    LazyLock::new(|| go_re(r#"\{%[-\s]+(?:include|extends)\s+['"]([^'"]+)['"]"#));
static BLADE_INCLUDE: LazyLock<Regex> =
    LazyLock::new(|| go_re(r#"@(?:include|extends)\s*\(\s*['"]([^'"]+)['"]"#));
static ERB_RENDER: LazyLock<Regex> =
    LazyLock::new(|| go_re(r#"<%=\s*render\s+(?:partial:\s*)?['"]([^'"]+)['"]"#));

/// The files a layout includes or extends (Twig, Blade, ERB partials) that
/// exist under the stack's template roots.
pub(super) fn template_includes(content: &[u8], root: &Path, stack: &[u8]) -> Vec<PathBuf> {
    let roots: Vec<PathBuf> = match stack {
        b"craft" => vec![root.join("templates")],
        b"laravel" => vec![root.join("resources/views")],
        b"rails" => vec![root.join("app/views")],
        b"hugo" => vec![root.join("layouts")],
        b"jekyll" => vec![root.join("_layouts"), root.join("_includes")],
        _ => vec![root.to_path_buf()],
    };
    let mut raw: Vec<Vec<u8>> = TWIG_INCLUDE
        .captures_iter(content)
        .map(|c| {
            c[1].split(|&b| b == b'|')
                .next()
                .unwrap_or_default()
                .to_vec()
        })
        .collect();
    raw.extend(BLADE_INCLUDE.captures_iter(content).map(|c| {
        let dotted: Vec<u8> = c[1]
            .iter()
            .map(|&b| if b == b'.' { b'/' } else { b })
            .collect();
        [&dotted[..], b".blade.php"].concat()
    }));
    raw.extend(
        ERB_RENDER
            .captures_iter(content)
            .map(|c| erb_partial(&c[1])),
    );
    let mut paths: Vec<PathBuf> = Vec::new();
    for rel in raw {
        let rel = String::from_utf8_lossy(&rel);
        for base in &roots {
            let path = base.join(rel.trim_start_matches('/'));
            if fs::metadata(&path).is_ok() && !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

/// Rails' file for `render 'dir/name'`: `dir/_name.html.erb`.
fn erb_partial(raw: &[u8]) -> Vec<u8> {
    let trimmed = match raw.iter().rposition(|&b| b != b'/') {
        Some(end) => &raw[..=end],
        None => raw,
    };
    let base = match trimmed.iter().rposition(|&b| b == b'/') {
        Some(i) => &trimmed[i + 1..],
        None => trimmed,
    };
    let mut name = base.to_vec();
    if !name.starts_with(b"_") {
        name.insert(0, b'_');
    }
    if !name.ends_with(b".html.erb") {
        name.extend_from_slice(b".html.erb");
    }
    match raw.iter().rposition(|&b| b == b'/') {
        Some(i) => [&raw[..i], b"/", &name].concat(),
        None => name,
    }
}

/// Whether `content` or one of its includes passes `has`, reading each
/// include as a source file.
pub(super) fn in_includes(ctx: &Context, content: &[u8], has: impl Fn(&[u8]) -> bool) -> bool {
    template_includes(content, ctx.root, &ctx.config.stack)
        .iter()
        .filter_map(|p| read_source_file(p).ok())
        .any(|c| has(&c))
}

/// Whether any of `partials` under the project root passes `has`.
pub(super) fn in_partials(root: &Path, partials: &[&str], has: impl Fn(&[u8]) -> bool) -> bool {
    partials
        .iter()
        .filter_map(|rel| read_source_file(&root.join(rel)).ok())
        .any(|c| has(&c))
}
