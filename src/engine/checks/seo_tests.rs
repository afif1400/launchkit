use super::canonical::{self, has_canonical};
use super::error_pages_tests::{suggestions, summary, Project};
use super::lang::{self, has_lang};
use super::og_twitter::{self, image_size, meta_content, resolve_image_url, OG_IMAGE_CONTENT};
use super::seo_meta::{self, alternate_patterns, next_metadata, COMMENTS};
use super::structured_data::{self, has_structured_data};
use super::viewport::{self, has_viewport};
use super::{CheckResult, Context, Severity, Site, SITES};
use crate::engine::http::tests::serve;
use crate::engine::http::{Client, TIMEOUT};
use crate::engine::page::{Homepages, Page, PageFetch, ProbeCache};
use crate::engine::walk::Tracked;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

type Run = fn(&Context) -> CheckResult;

/// A project whose configured sites already served these homepages. Each
/// test passes its own URLs: the scan keeps one site per URL pair.
fn deployed(
    project: Project,
    production: (&str, &str),
    staging: (&str, &str),
    exempt: &[String],
) -> Project {
    let page = |(url, html): (&str, &str)| Page {
        html: html.into(),
        fetch: PageFetch {
            url: if url.is_empty() {
                String::new()
            } else {
                format!("{url}/")
            },
            status: if html.is_empty() { 0 } else { 200 },
            ..PageFetch::default()
        },
    };
    let mut project = project;
    project.config.urls.production = production.0.into();
    project.config.urls.staging = staging.0.into();
    let site = Site {
        client: Client::new(TIMEOUT, exempt),
        public: Client::new(TIMEOUT, &[]),
        local: Vec::new(),
        homepages: Homepages {
            staging: page(staging),
            production: page(production),
        },
        probes: ProbeCache::default(),
    };
    let cell = Arc::new(OnceLock::new());
    let _ = cell.set(Arc::new(site));
    SITES
        .lock()
        .unwrap()
        .insert((staging.0.into(), production.0.into()), cell);
    project
}

fn none(stack: &str) -> Project {
    Project::new(stack, &[])
}

/// A header-only PNG of the given size: what the size reader needs.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut ihdr = b"IHDR".to_vec();
    ihdr.extend(width.to_be_bytes());
    ihdr.extend(height.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]);
    let mut crc = flate2::Crc::new();
    crc.update(&ihdr);
    let mut out = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0d".to_vec();
    out.extend(&ihdr);
    out.extend(crc.sum().to_be_bytes());
    out
}

/// A host serving `body` as image/png on every path, counting requests.
fn image_host(status: &'static str, body: Vec<u8>) -> (String, Arc<AtomicUsize>) {
    let requests = Arc::new(AtomicUsize::new(0));
    let counted = requests.clone();
    let addr = serve(move |_, s| {
        counted.fetch_add(1, Ordering::SeqCst);
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = s.write_all(head.as_bytes());
        let _ = s.write_all(&body);
    });
    (format!("http://{addr}"), requests)
}

#[test]
fn next_metadata_keys_count_at_the_top_level_of_the_object_only() {
    let cases = [
        ("export const metadata = { title: \"Acme Store\", description: \"Things worth buying.\" };", true, true),
        ("export const metadata: Metadata = {\n  title: 'Acme',\n  description: site.description,\n};", true, true),
        ("export const metadata = {\n  title: { default: 'Acme', template: '%s | Acme' },\n};", true, false),
        ("export const metadata = { openGraph: { title: \"Acme\", description: \"x\" } };", false, false),
        ("export const metadata = { \"title\": \"Acme\", \"description\": \"x\" };", true, true),
        ("export const metadata = { title: \"a { b\", description: \"c\" };", true, true),
        ("export const metadata = { title: \"Acme\", description: , };", true, false),
    ];
    for (src, title, description) in cases {
        assert_eq!(next_metadata(src.as_bytes(), "title"), title, "{src}");
        assert_eq!(
            next_metadata(src.as_bytes(), "description"),
            description,
            "{src}"
        );
    }
}

#[test]
fn a_tooltip_or_a_sentence_is_not_a_page_title() {
    for src in [
        r#"<a href="/" title="Home">x</a>"#,
        r#"const blurb = "The title: a story about widgets""#,
    ] {
        assert!(!alternate_patterns(src.as_bytes(), "title"), "{src}");
    }
    for src in [
        r#"<Seo title="Pricing" />"#,
        r#"useHead({ title: "Docs" })"#,
        r#"export const meta = { title: "Home" }"#,
        r#"{"title": "Home"}"#,
    ] {
        assert!(alternate_patterns(src.as_bytes(), "title"), "{src}");
    }
}

#[test]
fn a_canonical_link_counts_in_any_attribute_order_and_never_in_a_comment() {
    let cases = [
        (r#"<link rel="canonical" href="https://example.com/page">"#, true),
        (r#"<link href="https://example.com/page" rel="canonical">"#, true),
        (r#"<link rel="canonical" href="http://example.com/page">"#, true),
        (r#"<link rel="canonical" href="//example.com/page">"#, true),
        (r#"<link rel="canonical" href="/page">"#, true),
        (r#"<head><title>x</title><link rel="canonical" href="https://example.com/"><meta charset="utf-8"></head>"#, true),
        ("<head>\n  <link rel=\"canonical\" href=\"https://example.com/\">\n  <meta charset=\"utf-8\">\n</head>", true),
        ("<link rel='canonical' href='https://example.com/page'>", true),
        (r#"<head><title>x</title><meta charset="utf-8"></head>"#, false),
        (r#"<head><!-- <link rel="canonical" href="https://example.com/"> --></head>"#, false),
        ("export const metadata = { metadataBase: new URL('https://x.com'), title: 'x' }", false),
        ("---\nconst path = Astro.url.pathname\n---\n<html><head><title>x</title></head></html>", false),
        ("export const metadata = { alternates: { canonical: '/' } }", true),
        ("---\nconst canonicalURL = new URL(Astro.url.pathname, Astro.site)\n---\n<link rel=\"canonical\" href={canonicalURL} />", true),
    ];
    for (src, want) in cases {
        assert_eq!(has_canonical(src.as_bytes()), want, "{src}");
    }
}

#[test]
fn source_heuristics_do_not_pass_on_unrelated_text() {
    let lang_no = [
        r#"<html><head><style lang="scss">a{}</style></head></html>"#,
        r#"<template><div/></template><script lang="ts">export default {}</script>"#,
        r#"<html><link rel="alternate" hreflang="en" href="/en"></html>"#,
        r#"<html data-lang="en"></html>"#,
        r#"<!-- <html lang="en"> --><html>"#,
    ];
    let lang_yes = [
        r#"<html lang="en">"#,
        r#"<html class="x" lang='en-GB'>"#,
        r#"<html lang={locale}>"#,
        r#"<html lang="{{ app()->getLocale() }}">"#,
        r#"<html lang="<%= I18n.locale %>">"#,
        r#"<Html lang="en">"#,
        "htmlAttrs: { lang: 'en' }",
        r#"<html dir="ltr" lang="{{ .Site.Language.Lang }}">"#,
        r#"export default function RootLayout({children}){ return <html lang="en">{children}</html> }"#,
    ];
    let canonical_no = [
        r#"<base href="{{ .Site.BaseURL }}">"#,
        "@section('title', 'Our canonical guide')",
        r#"{{ "Read our canonical guide to widgets" }}"#,
        r#"<%= t("The canonical way to do it") %>"#,
        r#"<!-- <link rel="canonical" href="x"> -->"#,
    ];
    let canonical_yes = [
        r#"<link rel="canonical" href="{{ .Permalink }}">"#,
        r#"<link href="https://example.com/" rel="canonical">"#,
        "{{ seomatic.link.get('canonical') }}",
        r#"{% include "partials/_canonical.twig" %}"#,
        "<%= canonical_tag %>",
        "<?php echo get_canonical_url(); ?>",
        "@yield('canonical')",
        "@include('partials.canonical')",
        "{{ $canonical }}",
        "{% block canonical %}{% endblock %}",
        r#"alternates: { canonical: "/" }"#,
    ];
    let schema_no = [
        r#"<%= render "admin/schema_browser" %>"#,
        r#"{% include "docs/schema-migrations.html" %}"#,
        "import { makeExecutableSchema } from '@graphql-tools/schema'\nconst schema = makeExecutableSchema({ typeDefs, resolvers })\n",
        "const schema = stitchSchemas({ subschemas })\nexport { schema } from './graphql'\n",
        "<html><head><title>x</title></head><body>hi</body></html>",
        r#"<!-- <script type="application/ld+json">{"@type":"Org"}</script> -->"#,
    ];
    let schema_yes = [
        r#"<%= render "shared/schema" %>"#,
        r#"<%= render partial: "layouts/structured_data" %>"#,
        r#"{{ partial "schema.html" . }}"#,
        r#"{% include "seo/_json-ld.twig" %}"#,
        r#"{% include "schema-organization.html" %}"#,
        r#"<script type="application/ld+json">{}</script>"#,
        r#"{"@context":"https://schema.org","@type":"WebSite"}"#,
        r#"<script class="yoast-schema-graph">{"x":1}</script>"#,
        r#"{"@graph": [{"@type":"Article"}]}"#,
        "add_filter('rank_math/json_ld', 'x');",
    ];
    type Detector = fn(&[u8]) -> bool;
    let cases: [(Detector, &[&str], bool); 6] = [
        (has_lang, &lang_no, false),
        (has_lang, &lang_yes, true),
        (has_canonical, &canonical_no, false),
        (has_canonical, &canonical_yes, true),
        (has_structured_data, &schema_no, false),
        (has_structured_data, &schema_yes, true),
    ];
    for (has, sources, want) in cases {
        for src in sources {
            assert_eq!(has(src.as_bytes()), want, "{src}");
        }
    }
}

#[test]
fn a_viewport_tag_counts_in_either_attribute_order_or_as_a_next_export() {
    let cases = [
        (
            r#"<meta name="viewport" content="width=device-width">"#,
            true,
        ),
        (
            r#"<meta content="width=device-width" name="viewport">"#,
            true,
        ),
        ("export const viewport = { width: 'device-width' }", true),
        (
            "<Helmet><meta name=\"viewport\" content=\"x\"/></Helmet>",
            true,
        ),
        ("meta: [{ name: 'viewport', content: 'x' }]", true),
        ("<!-- <meta name=\"viewport\" content=\"x\"> -->", false),
        ("<meta charset=\"utf-8\">", false),
    ];
    for (src, want) in cases {
        assert_eq!(has_viewport(src.as_bytes()), want, "{src}");
    }
}

#[test]
fn meta_framework_layouts_are_read_even_when_the_stack_was_missed() {
    let cases = [
        ("svelte", &[("src/app.html", "<html>")][..], "src/app.html"),
        ("remix", &[("app/root.tsx", "x")], "app/root.tsx"),
        ("remix", &[("app/root.jsx", "x")], "app/root.jsx"),
        (
            "nuxt",
            &[("app.vue", "<template/>"), ("nuxt.config.ts", "x")],
            "app.vue",
        ),
        (
            "nuxt",
            &[("nuxt.config.ts", "export default {}")],
            "nuxt.config.ts",
        ),
        ("vite", &[("app/root.tsx", "x")], "app/root.tsx"),
        ("vite", &[("src/app.html", "x")], "src/app.html"),
    ];
    for (stack, files, layout) in cases {
        let r = Project::new(stack, files).run(seo_meta::run);
        assert_eq!(
            r.message, "Missing SEO metadata: title, description, og:title, og:description",
            "{stack} {layout}"
        );
        let project = Project::new(stack, files);
        let ctx = Context {
            root: project.dir.path(),
            config: &project.config,
            tracked: Tracked::default(),
        };
        assert_eq!(
            seo_meta::layout_file(&ctx).as_deref(),
            Some(layout.as_bytes()),
            "{stack}"
        );
    }
}

#[test]
fn no_layout_skips_and_an_unreadable_one_says_which() {
    let checks: [(Run, &str); 5] = [
        (seo_meta::run, "seo_meta"),
        (canonical::run, "canonical"),
        (og_twitter::run, "og_twitter"),
        (viewport::run, "viewport"),
        (lang::run, "lang"),
    ];
    for (run, id) in checks {
        let r = none("static").run(run);
        assert_eq!(
            (r.skipped, summary(&r)),
            (
                true,
                (
                    false,
                    false,
                    Severity::Info,
                    "No layout file found, skipping"
                )
            ),
            "{id}"
        );
        let r = none("static").main_layout("../outside.html").run(run);
        assert_eq!(
            summary(&r),
            (
                false,
                false,
                Severity::Warn,
                "Could not read layout file: ../outside.html"
            ),
            "{id}"
        );
    }
    let r = none("static")
        .main_layout("missing.html")
        .run(seo_meta::run);
    assert_eq!(
        suggestions(&r),
        ["Check that the mainLayout path is correct in preflight.yml"]
    );
}

#[test]
fn nuxt_writes_its_own_viewport() {
    let files = [
        ("app.vue", "<template><NuxtPage /></template>"),
        ("nuxt.config.ts", "export default defineNuxtConfig({})"),
    ];
    let r = Project::new("nuxt", &files).run(viewport::run);
    assert_eq!(
        summary(&r),
        (true, false, Severity::Info, "Viewport meta tag configured")
    );
}

#[test]
fn only_root_route_metadata_counts_for_the_whole_site() {
    let layout = (
        "app/layout.tsx",
        "export default function RootLayout({children}){ return <html><body>{children}</body></html> }\n",
    );
    let nested = Project::new(
        "next",
        &[
            layout,
            (
                "app/blog/page.tsx",
                "// export const metadata = { title: 'old' }\nexport const metadata = { title: 'Blog only' }\n",
            ),
        ],
    );
    assert_eq!(
        nested.run(seo_meta::run).message,
        "Missing SEO metadata: title, description, og:title, og:description"
    );
    assert_eq!(
        nested.run(og_twitter::run).message,
        "Missing: og:image, og:type, og:url, twitter:card, twitter:image"
    );

    let group = Project::new(
        "next",
        &[
            layout,
            (
                "app/(marketing)/layout.tsx",
                "import { site } from \"@/site\"\nexport const metadata: Metadata = {\n  title: { default: site.name, template: \"%s | Site\" },\n  description: site.description,\n  openGraph: { title: site.name, description: site.description, images: [site.og], url: site.url, type: \"website\" },\n  twitter: { card: \"summary_large_image\", images: [site.og] },\n}\n",
            ),
        ],
    );
    assert_eq!(
        summary(&group.run(seo_meta::run)),
        (
            true,
            false,
            Severity::Info,
            "All required SEO metadata present"
        )
    );
    assert_eq!(
        summary(&group.run(og_twitter::run)),
        (
            true,
            false,
            Severity::Info,
            "OG and Twitter card metadata configured"
        )
    );

    let generated = Project::new(
        "next",
        &[(
            "app/layout.tsx",
            "export async function generateMetadata(){return {}}\nexport const metadata = { title: 'x', openGraph: { images: ['/x.png'] } }\n",
        )],
    );
    assert!(!generated.run(seo_meta::run).passed);
    assert!(!generated.run(og_twitter::run).passed);
}

#[test]
fn the_deployed_page_overrides_what_the_source_says() {
    let source = Project::new(
        "static",
        &[(
            "index.html",
            r#"<title>Test</title><meta name="description" content="d"><meta property="og:title" content="t"><meta property="og:description" content="d"><link rel="canonical" href="https://example.com/"><html lang="en"><meta name="viewport" content="width=device-width"><script type="application/ld+json">{}</script>"#,
        )],
    );
    let project = deployed(
        source,
        (
            "https://deployed-overrides.example",
            "<html><body>Missing metadata</body></html>",
        ),
        ("", ""),
        &[],
    );
    let checks: [(Run, &str); 6] = [
        (
            seo_meta::run,
            "prod missing: title, description, og:title, og:description",
        ),
        (canonical::run, "prod missing: canonical"),
        (lang::run, "prod missing: lang"),
        (viewport::run, "prod missing: viewport"),
        (structured_data::run, "prod missing: structured data"),
        (
            og_twitter::run,
            "prod missing: og:image, og:url, og:type, twitter:card, twitter:image",
        ),
    ];
    for (run, message) in checks {
        assert_eq!(
            summary(&project.run(run)),
            (false, false, Severity::Warn, message)
        );
    }
}

#[test]
fn a_production_canonical_must_be_absolute_and_on_a_real_host() {
    let cases = [
        ("https://example.com/", "prod: ✓"),
        ("https://www.example.com/page", "prod: ✓"),
        (
            "http://localhost:3000/",
            "prod missing: canonical that points at the live site (found http://localhost:3000/)",
        ),
        (
            "http://127.0.0.1:8080/",
            "prod missing: canonical that points at the live site (found http://127.0.0.1:8080/)",
        ),
        (
            "/page",
            "prod missing: canonical with an absolute URL (found /page)",
        ),
        ("", "prod missing: canonical"),
    ];
    for (i, (href, message)) in cases.into_iter().enumerate() {
        let html = format!(r#"<head><link rel="canonical" href="{href}"></head>"#);
        let url = format!("https://canonical-{i}.example");
        let r = deployed(none("static"), (&url, &html), ("", ""), &[]).run(canonical::run);
        assert_eq!(r.message, message);
    }
    let staging = deployed(
        none("static"),
        ("", ""),
        (
            "http://localhost:3999",
            r#"<link rel="canonical" href="http://localhost:3999/">"#,
        ),
        &[],
    );
    assert_eq!(
        summary(&staging.run(canonical::run)),
        (true, false, Severity::Info, "staging: ✓")
    );
}

#[test]
fn a_tag_in_an_unscanned_partial_passes_from_the_rendered_page_only() {
    let files = [(
        "templates/_layout.twig",
        "{% extends \"_partials/header.twig\" %}\n{% block content %}<h1>Hi</h1>{% endblock %}",
    )];
    let rendered = r#"<!doctype html><html lang="en"><head><meta name="viewport" content="width=device-width, initial-scale=1.0"></head><body></body></html>"#;
    let both = deployed(
        Project::new("craft", &files),
        ("https://partial-prod.example", rendered),
        ("https://partial-staging.example", rendered),
        &[],
    );
    assert_eq!(both.run(viewport::run).message, "prod: ✓; staging: ✓");
    assert_eq!(both.run(lang::run).message, "prod: ✓; staging: ✓");
    let offline = Project::new("craft", &files);
    assert_eq!(
        (
            summary(&offline.run(lang::run)),
            suggestions(&offline.run(lang::run))
        ),
        (
            (
                false,
                false,
                Severity::Warn,
                "No lang attribute on <html> tag"
            ),
            vec!["Add to layout: <html lang=\"{{ craft.app.language }}\">"]
        )
    );
    assert_eq!(
        offline.run(viewport::run).message,
        "No viewport meta tag found"
    );
    let included = Project::new(
        "craft",
        &[
            files[0],
            ("templates/_partials/header.twig", "<html lang=\"en\">"),
        ],
    );
    assert_eq!(
        included.run(lang::run).message,
        "HTML lang attribute set (in included template)"
    );
}

#[test]
fn structured_data_comes_from_the_page_then_partials_then_the_source() {
    let partial = [(
        "templates/_partials/head.twig",
        "{{ craft.seomatic.jsonLd }}",
    )];
    let ld = r#"<!doctype html><html><head><script type="application/ld+json">{"@context":"https://schema.org","@type":"WebSite"}</script></head><body></body></html>"#;
    let online = deployed(
        Project::new("craft", &partial),
        ("https://ld-prod.example", ld),
        ("https://ld-staging.example", "<html></html>"),
        &[],
    );
    assert_eq!(
        summary(&online.run(structured_data::run)),
        (
            true,
            false,
            Severity::Info,
            "prod: ✓; staging missing: structured data"
        )
    );
    assert_eq!(
        Project::new("craft", &partial)
            .run(structured_data::run)
            .message,
        "Schema.org structured data found (in partial)"
    );
    let source = Project::new(
        "next",
        &[(
            "src/pages/about.tsx",
            r#"const ld = { "@context": "https://schema.org" }"#,
        )],
    );
    assert_eq!(
        source.run(structured_data::run).message,
        "Schema.org structured data found"
    );
    let r = Project::new("hugo", &[("src/x.js", "// \"@type\": \"Organization\"")])
        .run(structured_data::run);
    assert_eq!(
        (summary(&r), suggestions(&r)),
        (
            (false, false, Severity::Warn, "No structured data found"),
            vec!["Create layouts/partials/schema.html with JSON-LD"]
        )
    );
}

/// The verbose human report of one result, without colour.
fn verbose_report(r: CheckResult) -> String {
    crate::engine::human::render(&"fixture".into(), &[r], &[], true, false)
}

#[test]
fn the_verbose_report_says_where_structured_data_was_found() {
    let ld = "{{ craft.seomatic.jsonLd }}";
    let partial = Project::new("craft", &[("templates/_partials/head.twig", ld)]);
    assert_eq!(
        verbose_report(partial.run(structured_data::run)),
        "\n ✈  Preflight Scan Results\n   Project: fixture\n\n  🔍  SEO        Structured data (JSON-LD)                     ✓ OK\n                    │  Found in: templates/_partials/head.twig\n\n  ────────────────────────────────────────────────────────\n\n  ✓ Passed:  1\n\n  ✓ Ready for launch!\n\n"
    );
    let layout = Project::new("static", &[("site/head.html", ld)]).main_layout("site/head.html");
    let source = Project::new(
        "next",
        &[(
            "src/pages/about.tsx",
            r#"const ld = { "@context": "https://schema.org" }"#,
        )],
    );
    let missing = Project::new("static", &[]);
    assert_eq!(
        texts(&layout.run(structured_data::run).details),
        ["Found in: site/head.html"]
    );
    assert_eq!(
        texts(&source.run(structured_data::run).details),
        ["Found in: src/pages/about.tsx"]
    );
    assert!(missing.run(structured_data::run).details.is_empty());
}

#[test]
fn image_urls_resolve_the_way_a_browser_resolves_them() {
    let cases = [
        (
            "//cdn.example.com/a.png",
            "https://example.com",
            "https://cdn.example.com/a.png",
        ),
        (
            "  https://cdn.example.com/a.png \n",
            "https://example.com",
            "https://cdn.example.com/a.png",
        ),
        (
            " /img/a.png ",
            "https://example.com/",
            "https://example.com/img/a.png",
        ),
        (
            "img/a.png",
            "https://example.com",
            "https://example.com/img/a.png",
        ),
        ("/a.png", "example.com", "https://example.com/a.png"),
        (
            "HTTPS://CDN.example.com/a.png",
            "https://example.com",
            "HTTPS://CDN.example.com/a.png",
        ),
        ("data:image/png;base64,AAAA", "https://example.com", ""),
        ("", "https://example.com", ""),
        ("/a.png", "", ""),
    ];
    for (raw, base, want) in cases {
        assert_eq!(resolve_image_url(raw, base), want, "{raw} {base}");
    }
}

#[test]
fn a_meta_tag_s_image_url_survives_comment_stripping() {
    let cases = [
        (r#"<meta property="og:image" content="https://cdn.example.com/og.png">"#, "https://cdn.example.com/og.png"),
        (r#"<meta property="og:image" content="http://cdn.example.com/og.png">"#, "http://cdn.example.com/og.png"),
        (r#"<meta property="og:image" content="/og.png">"#, "/og.png"),
        ("<head>\n  <meta property=\"og:image\" content=\"https://x.com/o.png\">\n  <meta name=\"twitter:card\" content=\"summary\">\n</head>", "https://x.com/o.png"),
    ];
    for (html, want) in cases {
        let stripped = COMMENTS.strip_comments(html.as_bytes());
        assert_eq!(meta_content(&stripped, &OG_IMAGE_CONTENT), want);
    }
    let twitter = COMMENTS
        .strip_comments(br#"<meta name="twitter:image" content="//cdn.example.com/t.png">"#);
    assert_eq!(
        meta_content(&twitter, &og_twitter::TWITTER_IMAGE_CONTENT),
        "//cdn.example.com/t.png"
    );
}

#[test]
fn rendered_images_are_measured_once_each_with_some_tolerance() {
    let head = |base: &str, twitter: bool| {
        let t = if twitter {
            format!(r#"<meta name="twitter:image" content="{base}/og.png">"#)
        } else {
            String::new()
        };
        format!(
            r#"<html><head><meta property="og:image" content=" {base}/og.png "><meta property="og:url" content="https://example.com/"><meta property="og:type" content="website"><meta name="twitter:card" content="summary_large_image">{t}</head></html>"#
        )
    };
    let cases = [
        ((1200, 628), true, "200 OK", (true, false, "prod: ✓"), &["og:image dimensions: 1200x628", "twitter:image dimensions: 1200x628"][..]),
        ((1200, 630), false, "200 OK", (true, false, "prod: ✓"), &["og:image dimensions: 1200x630"]),
        ((800, 418), true, "200 OK", (false, false, "prod: ✓; og:image below recommended (800x418, recommended 1200x630); twitter:image below recommended (800x418, recommended 1200x600)"), &["og:image dimensions: 800x418", "twitter:image dimensions: 800x418"]),
        ((100, 50), false, "200 OK", (false, false, "prod: ✓; og:image too small (100x50, min 200x200)"), &["og:image dimensions: 100x50"]),
        ((1200, 630), true, "404 Not Found", (false, true, "prod: ✓; og:image could not be verified; twitter:image could not be verified"), &[]),
    ];
    for (i, ((w, h), twitter, status, (passed, inconclusive, message), details)) in
        cases.into_iter().enumerate()
    {
        let (base, requests) = image_host(status, png(w, h));
        let addr = base.trim_start_matches("http://").to_string();
        let url = format!("https://og-{i}.example");
        let r = deployed(
            none("static"),
            (&url, &head(&base, twitter)),
            ("", ""),
            &[addr],
        )
        .run(og_twitter::run);
        assert_eq!(
            (r.passed, r.inconclusive, r.message.as_str()),
            (passed, inconclusive, message)
        );
        assert_eq!(texts(&r.details), details);
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn local_social_images_stand_in_for_the_tags_and_are_measured() {
    let layout = (
        "index.html",
        r#"<meta property="og:url" content="/"><meta property="og:type" content="website"><meta name="twitter:card" content="summary">"#,
    );
    let project = Project::new("static", &[layout]);
    let og = project.dir.path().join("public/og.png");
    std::fs::create_dir_all(og.parent().unwrap()).unwrap();
    std::fs::write(&og, png(100, 50)).unwrap();
    let nested = project.dir.path().join("app/(site)/twitter-image.png");
    std::fs::create_dir_all(nested.parent().unwrap()).unwrap();
    std::fs::write(&nested, png(1200, 600)).unwrap();
    let r = project.run(og_twitter::run);
    assert_eq!(
        (summary(&r), suggestions(&r)),
        (
            (
                false,
                false,
                Severity::Warn,
                "og:image too small (100x50, min 200x200)"
            ),
            vec!["Use 1200x630 for OG images, 1200x600 for Twitter"]
        )
    );
    assert_eq!(
        verbose_report(r),
        "\n ✈  Preflight Scan Results\n   Project: fixture\n\n  📱  SOCIAL     OG & Twitter cards configured                 ⚠ WARN\n                    └─ og:image too small (100x50, min 200x200)\n                       • Use 1200x630 for OG images, 1200x600 for Twitter\n                    │  og:image dimensions: 100x50\n                    │  twitter:image dimensions: 1200x600\n\n  ────────────────────────────────────────────────────────\n\n  ✓ Passed:  0    ⚠ Warnings: 1\n\n  ⚠ Review warnings before launch\n\n"
    );
}

#[test]
fn an_image_url_that_cannot_be_fetched_says_why_in_the_details() {
    let layout = r#"<meta property="og:image" content="http://127.0.0.1:9/og.png"><meta property="og:url" content="/"><meta property="og:type" content="website"><meta name="twitter:card" content="summary">"#;
    let r = Project::new("static", &[("index.html", layout)]).run(og_twitter::run);
    assert_eq!(
        (r.passed, texts(&r.details)),
        (
            false,
            vec!["og:image fetch error: fetch http://127.0.0.1:9/og.png: Get \"http://127.0.0.1:9/og.png\": refusing to connect to private or loopback address: 127.0.0.1"]
        )
    );
}

fn texts(details: &[crate::engine::GoString]) -> Vec<&str> {
    details.iter().map(|d| d.as_str().unwrap()).collect()
}

fn riff(chunks: &[u8]) -> Vec<u8> {
    let mut out = b"RIFF".to_vec();
    out.extend((chunks.len() as u32 + 4).to_le_bytes());
    out.extend(b"WEBP");
    out.extend(chunks);
    out
}

#[test]
fn image_headers_give_their_size_and_malformed_ones_none() {
    let vp8 = riff(b"VP8 \x0a\x00\x00\x00\x10\x02\x00\x9d\x01\x2a\xb0\x04\x76\x02");
    let vp8l = riff(b"VP8L\x05\x00\x00\x00\x2f\xaf\x44\x9d\x00\x00");
    let vp8x = riff(b"VP8X\x0a\x00\x00\x00\x10\x00\x00\x00\xaf\x04\x00\x75\x02\x00");
    let mut alpha_first = b"VP8Q\x00\x00\x00\x00ALPH\x02\x00\x00\x00\x00\x00".to_vec();
    alpha_first.extend(&vp8[12..]);
    let alpha_first = riff(&alpha_first);
    let mut overstated = vp8.clone();
    overstated[16..19].copy_from_slice(&[0xff, 0xff, 0xff]);
    let jfif = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xff\xc0\x00\x11\x08\x02\x76\x04\xb0\x03\x01\x22\x00\x02\x11\x01\x03\x11\x01".to_vec();
    let exif_sof =
        b"\xff\xd8\xff\xe1\x00\x04ab\xff\xc0\x00\x0b\x08\x00\x32\x00\x64\x01\x01\x11\x00".to_vec();
    let mut exif_scan = exif_sof.clone();
    exif_scan.extend(b"\xff\xda\x00\x08");
    let mut paletted = png(10, 20);
    paletted[25] = 3;
    let mut crc = flate2::Crc::new();
    crc.update(&paletted[12..29]);
    paletted[29..33].copy_from_slice(&crc.sum().to_be_bytes());
    let mut bad_crc = png(10, 20);
    bad_crc[30] ^= 1;
    type Size = Option<(i64, i64)>;
    let cases: [(&[u8], Size); 15] = [
        (&png(1200, 630), Some((1200, 630))),
        (&bad_crc, None),
        (&paletted, None),
        (&png(0, 5), None),
        (b"GIF89a\x58\x02\x2c\x01\x00\x00\x00", Some((600, 300))),
        (b"GIF89a\x58\x02\x2c\x01\x80\x00\x00\x00", None),
        (&jfif, Some((1200, 630))),
        (&exif_sof, None),
        (&exif_scan, Some((100, 50))),
        (&vp8, Some((1200, 630))),
        (&vp8l, Some((1200, 630))),
        (&vp8x, Some((1200, 630))),
        (&overstated, None),
        (&alpha_first, None),
        (&vp8[..20], None),
    ];
    for (i, (data, want)) in cases.into_iter().enumerate() {
        assert_eq!(image_size(data), want, "case {i}");
    }
    assert_eq!(image_size(&vp8[..16]), None);
}
