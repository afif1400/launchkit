//! Schema.org structured data: JSON-LD on the rendered homepage, else in
//! the layout, a schema partial or anywhere in the source.

use std::sync::LazyLock;

use regex::bytes::Regex;

use super::favicon::{main_layout, read_project_file};
use super::seo_meta::{rendered_result, verdict, COMMENTS};
use super::{CheckResult, Context};
use crate::engine::services::{ServiceEntry, ServiceScan, Shape};
use crate::engine::text::go_re;
use crate::engine::walk::read_source_file;

const ID: &str = "structured_data";
const TITLE: &str = "Structured data (JSON-LD)";

const FOUND: &str = "Schema.org structured data found";

pub fn run(ctx: &Context) -> CheckResult {
    if let Some(r) = rendered_result(ctx, ID, TITLE, |_, doc| {
        if doc.has_json_ld {
            Vec::new()
        } else {
            vec!["structured data".into()]
        }
    }) {
        return r;
    }
    let found = |message: &str, file: &[u8]| CheckResult {
        details: vec![[b"Found in: ", file].concat().into()],
        ..verdict(ID, TITLE, true, message, &[])
    };
    let layout = main_layout(ctx);
    if !layout.is_empty()
        && read_project_file(ctx.root, layout).is_some_and(|c| has_structured_data(&c))
    {
        return found(FOUND, layout);
    }
    if let Some(partial) = PARTIALS
        .iter()
        .find(|rel| read_source_file(&ctx.root.join(rel)).is_ok_and(|c| has_structured_data(&c)))
    {
        return found(&format!("{FOUND} (in partial)"), partial.as_bytes());
    }
    if let Ok(m) =
        ServiceScan::new(ctx.root, ctx.config, &ctx.tracked, None, &[]).code_match(&SOURCE_SEARCH)
    {
        return found(FOUND, &m.file);
    }
    verdict(
        ID,
        TITLE,
        false,
        "No structured data found",
        suggestions(&ctx.config.stack),
    )
}

/// The project-wide search: manifests, the stack's layout files, then
/// every source file.
static SOURCE_SEARCH: ServiceEntry = ServiceEntry {
    id: ID,
    title: TITLE,
    shape: Shape::CodeFirst,
    env: &[],
    live: None,
    code: &[
        r#"<script[^>]+type=["']application/ld\+json["']"#,
        r#"["']@context["']\s*:\s*["']https?://schema\.org"#,
        r#"["']@type["']\s*:\s*["'](Organization|WebSite|Article|Product|LocalBusiness|SoftwareApplication)"#,
    ],
    deps: &[],
    signal_env: &[],
    code_found: "",
    not_found: "",
    not_found_suggestions: &[],
};

static PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r#"(?i)<script[^>]+type=["']application/ld\+json["'][^>]*>"#,
        r#"(?i)["']@context["']\s*:\s*["']https?://schema\.org"#,
        // Next.js and React JSON-LD variables and packages.
        r#"(?i)jsonLd\s*[=:{]|json_ld\s*[=:{]|from\s+["'].*json-ld|import.*JsonLd"#,
        // Craft's SEOmatic.
        r"(?i)seomatic\..*jsonLd|craft\.seomatic",
        // Yoast marks its block yoast-schema-graph and both Yoast and
        // RankMath emit an "@graph" array. `schema.*graph` also caught
        // ordinary GraphQL setup.
        r#"(?i)wpseo|rank_math|yoast-schema-graph|["']@graph["']\s*:"#,
        // Rails' structured_data helper or the schema.org gem.
        r"(?i)structured_data\s*do|json_ld_tag",
        // A partial named for the schema markup (Rails render, Hugo partial,
        // Jekyll and Twig include): the template's own name has to be the
        // schema one, so "admin/schema_browser" is not.
        r#"(?i)\b(?:render|partial|include)\b\s*\(?\s*(?:partial:\s*)?["'](?:[^"']*/)?_?(?:schema|structured[_-]?data|json[_-]?ld)(?:[_.-]?(?:org|organization|markup|data|website|article|product|person|breadcrumbs?|faq|local[_-]?business))?(?:\.[\w.]+)?["']"#,
        r#"(?i)["']@type["']\s*:\s*["'](Organization|WebSite|Article|Product|LocalBusiness|Person|BreadcrumbList|FAQPage|HowTo|Event|Recipe|Review)["']"#,
    ]
    .into_iter()
    .map(go_re)
    .collect()
});

pub(super) fn has_structured_data(content: &[u8]) -> bool {
    let content = COMMENTS.strip_comments(content);
    PATTERNS.iter().any(|re| re.is_match(&content))
}

/// Partials that commonly hold the schema markup.
const PARTIALS: &[&str] = &[
    "_includes/schema.html",
    "_includes/structured-data.html",
    "_includes/json-ld.html",
    "_includes/head.html",
    "partials/schema.html",
    "partials/structured-data.html",
    "partials/head.html",
    "app/views/layouts/_head.html.erb",
    "app/views/layouts/_schema.html.erb",
    "app/views/shared/_head.html.erb",
    "app/views/shared/_schema.html.erb",
    "resources/views/partials/head.blade.php",
    "resources/views/partials/schema.blade.php",
    "resources/views/layouts/partials/head.blade.php",
    "templates/_partials/header.twig",
    "templates/_partials/head.twig",
    "templates/_partials/schema.twig",
    "templates/_partials/json-ld.twig",
    "templates/_header.twig",
    "templates/_head.twig",
    "templates/_schema.twig",
    "layouts/partials/head.html",
    "layouts/partials/schema.html",
    "themes/theme/layouts/partials/head.html",
    "themes/theme/layouts/partials/schema.html",
    "components/Schema.tsx",
    "components/JsonLd.tsx",
    "components/StructuredData.tsx",
    "components/Head.tsx",
    "src/components/Schema.tsx",
    "src/components/JsonLd.tsx",
    "src/components/StructuredData.tsx",
    "src/components/Head.tsx",
    "src/components/Schema.astro",
    "src/components/JsonLd.astro",
    "src/components/Head.astro",
    "src/lib/structured-data.ts",
    "src/lib/structured-data.tsx",
    "src/lib/json-ld.ts",
    "src/lib/json-ld.tsx",
    "lib/structured-data.ts",
    "lib/structured-data.tsx",
    "lib/json-ld.ts",
    "lib/json-ld.tsx",
];

fn suggestions(stack: &[u8]) -> &'static [&'static str] {
    match stack {
        b"next" => &[
            "Add JSON-LD script in layout: <script type=\"application/ld+json\">{...}</script>",
            "Or use next-seo package for structured data",
        ],
        b"rails" => &["Use json_ld_helper gem or add JSON-LD manually to layout"],
        b"laravel" => &["Use spatie/schema-org package or add JSON-LD to layout"],
        b"craft" => &[
            "Use SEOmatic plugin: {{ seomatic.jsonLd.render() }}",
            "Or add JSON-LD manually to templates",
        ],
        b"wordpress" => &["Use Yoast SEO or RankMath plugin for automatic schema"],
        b"hugo" => &["Create layouts/partials/schema.html with JSON-LD"],
        b"jekyll" => &["Use jekyll-seo-tag plugin or create _includes/schema.html"],
        b"gatsby" => &["Use gatsby-plugin-schema-org or add JSON-LD to SEO component"],
        b"astro" => &["Add JSON-LD script in BaseLayout or use @astrolib/seo"],
        _ => &["Add <script type=\"application/ld+json\">{\"@context\":\"https://schema.org\",...}</script>"],
    }
}
