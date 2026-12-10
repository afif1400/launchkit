//! A `<link rel="canonical">`: on production, a full URL on a real host.

use std::sync::LazyLock;

use regex::bytes::Regex;

use super::seo_meta::{in_partials, read_layout, rendered_result, verdict, COMMENTS};
use super::{CheckResult, Context};
use crate::engine::go_to_lower;
use crate::engine::http::is_local_url;
use crate::engine::text::go_re;

const ID: &str = "canonical";
const TITLE: &str = "Canonical URL";

pub fn run(ctx: &Context) -> CheckResult {
    let production = ctx.production_url();
    if let Some(r) = rendered_result(ctx, ID, TITLE, |env, doc| {
        let href = doc.link_href("canonical");
        if href.is_empty() {
            return vec!["canonical".into()];
        }
        // Search engines index production under its canonical, so there it
        // has to be absolute and on a real host. Staging, and a production
        // URL that is itself local, are left alone.
        if env != "prod" || is_local_url(&production) {
            return Vec::new();
        }
        let lower = href.to_lowercase();
        if !lower.starts_with("http://") && !lower.starts_with("https://") {
            vec![format!(
                "canonical with an absolute URL (found {})",
                truncate(href, 60)
            )]
        } else if is_local_url(href) {
            vec![format!(
                "canonical that points at the live site (found {})",
                truncate(href, 60)
            )]
        } else {
            Vec::new()
        }
    }) {
        return r;
    }
    let layout = match read_layout(ctx, ID, TITLE, &[]) {
        Ok(layout) => layout,
        Err(r) => return *r,
    };
    if has_canonical(&layout.content) {
        return verdict(ID, TITLE, true, "Canonical URL configured", &[]);
    }
    if in_partials(ctx.root, PARTIALS, has_canonical) {
        return verdict(
            ID,
            TITLE,
            true,
            "Canonical URL configured (in partial)",
            &[],
        );
    }
    verdict(
        ID,
        TITLE,
        false,
        "No canonical URL tag found",
        suggestions(&ctx.config.stack),
    )
}

/// `s` cut to `max` bytes, its last three replaced by "...".
fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut out = super::seo_meta::per_byte_lossy(&s.as_bytes()[..max - 3]);
    out.push_str("...");
    out
}

static PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r#"(?i)<link[^>]+rel=["']canonical["'][^>]*>"#,
        r#"(?i)<link[^>]+href=["'][^"']+["'][^>]+rel=["']canonical["'][^>]*>"#,
        // Next.js metadata alternates.canonical.
        r"(?i)alternates\s*:\s*\{[^}]*canonical",
        r"(?i)<Helmet[^>]*>.*canonical.*</Helmet>",
        // Vue Meta.
        r#"(?i)link\s*:\s*\[[^\]]*rel:\s*["']canonical["']"#,
        r"(?i)useHead\s*\([^)]*canonical",
        // A Blade directive whose first argument names a canonical section,
        // stack or partial. @section('title', 'Our canonical guide') is a
        // page title.
        r#"(?i)@(?:include\w*|yield|stack|section|push|prepend|component)\s*\(\s*["'][^"'\s]*canonical[^"'\s]*["']|@canonical\b"#,
        r#"(?i)\{\{.*\.Permalink.*\}\}.*rel=["']canonical["']"#,
        // Astro.url alone is everywhere (nav highlighting); it counts only
        // in the same statement as a canonical.
        r"(?i)canonical[^\n]*Astro\.url|Astro\.url[^\n]*canonical|canonical\s*=",
    ]
    .into_iter()
    .map(go_re)
    .collect()
});

/// Whether `content`, outside comments, declares a canonical URL in any
/// template or framework idiom.
pub(super) fn has_canonical(content: &[u8]) -> bool {
    let content = COMMENTS.strip_code_comments(content);
    PATTERNS.iter().any(|re| re.is_match(&content))
        || template_expression_mentions(&content, "canonical")
}

static TEMPLATE_EXPRESSION: LazyLock<Regex> =
    LazyLock::new(|| go_re(r"\{\{.*?\}\}|\{%.*?%\}|<%.*?%>|<\?.*?\?>"));
static QUOTED: LazyLock<Regex> = LazyLock::new(|| go_re(r#""[^"\n]*"|'[^'\n]*'"#));

/// Whether a one-line template expression refers to `word` as code: an
/// identifier (`{{ seo.canonical }}`) or a quoted name with no spaces
/// (`"partials/_canonical"`). A sentence that contains the word is text.
fn template_expression_mentions(content: &[u8], word: &str) -> bool {
    TEMPLATE_EXPRESSION.find_iter(content).any(|expr| {
        let lower = go_to_lower(expr.as_bytes());
        if !lower.contains(word) {
            return false;
        }
        let bytes = lower.as_bytes();
        let unquoted = QUOTED.replace_all(bytes, &b""[..]);
        String::from_utf8_lossy(&unquoted).contains(word)
            || QUOTED.find_iter(bytes).any(|q| {
                let q = String::from_utf8_lossy(q.as_bytes());
                q.contains(word) && !q.contains([' ', '\t'])
            })
    })
}

const PARTIALS: &[&str] = &[
    "_includes/head.html",
    "_includes/seo.html",
    "partials/head.html",
    "partials/seo.html",
    "includes/head.html",
    "includes/seo.html",
    "app/views/layouts/_head.html.erb",
    "app/views/shared/_head.html.erb",
    "app/views/shared/_seo.html.erb",
    "resources/views/partials/head.blade.php",
    "resources/views/partials/seo.blade.php",
    "resources/views/layouts/partials/head.blade.php",
    "templates/_partials/head.twig",
    "templates/_partials/seo.twig",
    "templates/_head.twig",
    "templates/_seo.twig",
    "layouts/partials/head.html",
    "layouts/partials/seo.html",
    "themes/theme/layouts/partials/head.html",
    "_includes/head.html",
    "_includes/seo.html",
    "components/SEO.tsx",
    "components/SEO.jsx",
    "components/Seo.tsx",
    "components/Seo.jsx",
    "components/Head.tsx",
    "components/Head.jsx",
    "src/components/SEO.tsx",
    "src/components/SEO.jsx",
    "src/components/SEO.astro",
    "src/components/Head.astro",
    "src/layouts/SEO.astro",
];

fn suggestions(stack: &[u8]) -> &'static [&'static str] {
    match stack {
        b"next" => &[
            "Add canonical to metadata: alternates: { canonical: 'https://...' }",
            "Or set metadataBase in root layout.tsx",
        ],
        b"rails" => &["Add to layout: <%= tag.link rel: 'canonical', href: request.original_url %>"],
        b"laravel" => &["Add to layout: <link rel=\"canonical\" href=\"{{ url()->current() }}\">"],
        b"django" => {
            &["Add to template: <link rel=\"canonical\" href=\"{{ request.build_absolute_uri }}\">"]
        }
        b"craft" => &[
            "Add to layout: <link rel=\"canonical\" href=\"{{ craft.app.request.absoluteUrl }}\">",
            "Or use SEOmatic plugin for automatic canonical URLs",
        ],
        b"hugo" => &["Add to head: <link rel=\"canonical\" href=\"{{ .Permalink }}\">"],
        b"jekyll" => &["Add jekyll-seo-tag plugin or manual: <link rel=\"canonical\" href=\"{{ page.url | absolute_url }}\">"],
        b"gatsby" => &["Use gatsby-plugin-canonical-urls or add to SEO component"],
        b"astro" => &["Add to head: <link rel=\"canonical\" href={Astro.url}>"],
        b"vue" | b"nuxt" => &["Use useHead() with link: [{ rel: 'canonical', href: '...' }]"],
        b"react" => &["Use react-helmet: <Helmet><link rel=\"canonical\" href=\"...\" /></Helmet>"],
        _ => &["Add <link rel=\"canonical\" href=\"...\"> to your <head>"],
    }
}
