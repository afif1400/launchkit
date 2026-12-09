//! A `lang` attribute on the page's `<html>` element.

use std::sync::LazyLock;

use regex::bytes::Regex;

use super::seo_meta::{in_includes, in_partials, read_layout, rendered_result, verdict, COMMENTS};
use super::{CheckResult, Context};
use crate::engine::text::go_re;

const ID: &str = "lang";
const TITLE: &str = "HTML lang attribute";

pub fn run(ctx: &Context) -> CheckResult {
    if let Some(r) = rendered_result(ctx, ID, TITLE, |_, doc| {
        if doc.html_lang.is_empty() {
            vec!["lang".into()]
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
    if has_lang(&layout.content) {
        return verdict(ID, TITLE, true, "HTML lang attribute set", &[]);
    }
    if in_includes(ctx, &layout.content, has_lang) {
        return verdict(
            ID,
            TITLE,
            true,
            "HTML lang attribute set (in included template)",
            &[],
        );
    }
    if in_partials(ctx.root, PARTIALS, has_lang) {
        return verdict(ID, TITLE, true, "HTML lang attribute set (in partial)", &[]);
    }
    verdict(
        ID,
        TITLE,
        false,
        "No lang attribute on <html> tag",
        suggestions(&ctx.config.stack),
    )
}

/// A lang that is its own attribute on `<html>`, static or templated;
/// hreflang and data-lang are something else.
static HTML_LANG: LazyLock<Regex> =
    LazyLock::new(|| go_re(r#"(?i)<html\b[^>]*[\s"']lang\s*=\s*(?:["'][^"'\s]|\{)"#));
/// The document language as an object key: Nuxt's `htmlAttrs: { lang:
/// 'en' }`, a head() config. An attribute anywhere but `<html>` belongs to
/// another element (`<style lang="scss">`).
static LANG_KEY: LazyLock<Regex> =
    LazyLock::new(|| go_re(r#"(?im)(?:^|[\s{,(])lang\s*:\s*["'][a-z]{2}"#));

pub(super) fn has_lang(content: &[u8]) -> bool {
    let content = COMMENTS.strip_code_comments(content);
    HTML_LANG.is_match(&content) || LANG_KEY.is_match(&content)
}

/// Layouts that commonly hold the `<html>` tag.
const PARTIALS: &[&str] = &[
    "index.html",
    "app/views/layouts/application.html.erb",
    "resources/views/layouts/app.blade.php",
    "resources/views/app.blade.php",
    "templates/_layout.twig",
    "templates/_layouts/base.twig",
    "layouts/_default/baseof.html",
    "themes/theme/layouts/_default/baseof.html",
    "_layouts/default.html",
    "app/layout.tsx",
    "app/layout.jsx",
    "src/app/layout.tsx",
    "src/app/layout.jsx",
    "pages/_document.tsx",
    "pages/_document.jsx",
    "src/pages/_document.tsx",
    "src/pages/_document.jsx",
    "src/layouts/Layout.astro",
    "src/layouts/BaseLayout.astro",
    "_includes/layout.njk",
    "_includes/base.njk",
    "src/components/layout.js",
    "src/components/layout.tsx",
];

fn suggestions(stack: &[u8]) -> &'static [&'static str] {
    match stack {
        b"next" => &["Add lang to RootLayout: <html lang=\"en\">"],
        b"rails" => &[
            "Add to application.html.erb: <html lang=\"en\">",
            "Or dynamically: <html lang=\"<%= I18n.locale %>\">",
        ],
        b"laravel" => &["Add to layout: <html lang=\"{{ str_replace('_', '-', app()->getLocale()) }}\">"],
        b"django" => &["Add to base template: <html lang=\"{{ LANGUAGE_CODE }}\">"],
        b"craft" => &["Add to layout: <html lang=\"{{ craft.app.language }}\">"],
        b"hugo" => &["Add to baseof.html: <html lang=\"{{ .Site.Language.Lang }}\">"],
        b"jekyll" => &["Add to default layout: <html lang=\"{{ page.lang | default: site.lang | default: 'en' }}\">"],
        b"astro" => &["Add to Layout: <html lang=\"en\"> or use Astro.currentLocale"],
        _ => &[
            "Add lang attribute: <html lang=\"en\">",
            "Use appropriate language code (en, es, fr, de, etc.)",
        ],
    }
}
