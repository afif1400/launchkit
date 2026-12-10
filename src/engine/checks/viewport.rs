//! A `<meta name="viewport">`, or a framework that writes one itself.

use std::fs;
use std::sync::LazyLock;

use regex::bytes::Regex;

use super::seo_meta::{in_includes, in_partials, read_layout, rendered_result, verdict, COMMENTS};
use super::{CheckResult, Context};
use crate::engine::text::go_re;

const ID: &str = "viewport";
const TITLE: &str = "Viewport meta tag";

const APP_ROUTER_LAYOUTS: [&str; 6] = [
    "app/layout.tsx",
    "app/layout.js",
    "app/layout.jsx",
    "src/app/layout.tsx",
    "src/app/layout.js",
    "src/app/layout.jsx",
];

pub fn run(ctx: &Context) -> CheckResult {
    if let Some(r) = rendered_result(ctx, ID, TITLE, |_, doc| {
        if doc.meta_name.get("viewport").is_some_and(|v| !v.is_empty()) {
            Vec::new()
        } else {
            vec!["viewport".into()]
        }
    }) {
        return r;
    }
    if APP_ROUTER_LAYOUTS
        .iter()
        .any(|rel| fs::metadata(ctx.root.join(rel)).is_ok())
    {
        return verdict(
            ID,
            TITLE,
            true,
            "Next.js App Router (viewport auto-generated)",
            &[],
        );
    }
    let layout = match read_layout(ctx, ID, TITLE, &[]) {
        Ok(layout) => layout,
        Err(r) => return *r,
    };
    let nuxt = &ctx.config.stack[..] == b"nuxt";
    let has = |content: &[u8]| nuxt || has_viewport(content);
    if has(&layout.content) {
        return verdict(ID, TITLE, true, "Viewport meta tag configured", &[]);
    }
    if in_includes(ctx, &layout.content, has) {
        return verdict(
            ID,
            TITLE,
            true,
            "Viewport meta tag configured (in included template)",
            &[],
        );
    }
    if in_partials(ctx.root, PARTIALS, has) {
        return verdict(
            ID,
            TITLE,
            true,
            "Viewport meta tag configured (in partial)",
            &[],
        );
    }
    verdict(
        ID,
        TITLE,
        false,
        "No viewport meta tag found",
        &[
            "Add to <head>: <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">",
            "This ensures proper mobile responsiveness",
        ],
    )
}

static PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r#"(?i)<meta[^>]+name=["']viewport["'][^>]*>"#,
        r#"(?i)<meta[^>]+content=["'][^"']*width[^"']*["'][^>]+name=["']viewport["'][^>]*>"#,
        r"(?i)export\s+(const|let|var)\s+viewport\s*=",
        r"(?i)viewport\s*:\s*\{",
        r"(?i)<Helmet[^>]*>.*viewport.*</Helmet>",
        r#"(?i)name:\s*["']viewport["']"#,
    ]
    .into_iter()
    .map(go_re)
    .collect()
});

/// Whether `content`, outside comments, sets the viewport: a meta tag in
/// either attribute order, a Next.js viewport export or metadata key,
/// React Helmet, or Vue Meta.
pub(super) fn has_viewport(content: &[u8]) -> bool {
    let content = COMMENTS.strip_comments(content);
    PATTERNS.iter().any(|re| re.is_match(&content))
}

/// Head partials that commonly hold the viewport tag.
const PARTIALS: &[&str] = &[
    "_includes/head.html",
    "partials/head.html",
    "includes/head.html",
    "app/views/layouts/_head.html.erb",
    "app/views/shared/_head.html.erb",
    "resources/views/partials/head.blade.php",
    "resources/views/layouts/partials/head.blade.php",
    "templates/_partials/head.twig",
    "templates/_head.twig",
    "layouts/partials/head.html",
    "themes/theme/layouts/partials/head.html",
    "_includes/head.html",
    "app/layout.tsx",
    "app/layout.jsx",
    "src/app/layout.tsx",
    "src/app/layout.jsx",
    "src/components/Head.astro",
    "src/layouts/Layout.astro",
];
