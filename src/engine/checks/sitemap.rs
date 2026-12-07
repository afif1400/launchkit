//! sitemap.xml: the shared well-known file check, and the routes, plugins,
//! packages and frameworks that generate one.

use std::ffi::OsString;
use std::fmt;
use std::path::Path;
use std::sync::LazyLock;

use regex::bytes::Regex;
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;
use serde_json::Value;

use super::wellknown::{find_in_tree, first_existing, monorepo_next_file, SITEMAP};
use super::{CheckResult, Context};
use crate::engine::go_trim_space;
use crate::engine::text::{contains, go_lower, go_re, CommentRes};
use crate::engine::walk::read_source_file;

pub fn run(ctx: &Context) -> CheckResult {
    SITEMAP.check(ctx, || from_source(ctx))
}

const ROUTES: &[&str] = &[
    // Next.js App Router
    "app/sitemap.ts",
    "app/sitemap.tsx",
    "app/sitemap.js",
    "app/sitemap.jsx",
    "app/sitemap.xml/route.ts",
    "app/sitemap.xml/route.tsx",
    "app/sitemap.xml/route.js",
    "app/sitemap.xml/route.jsx",
    "src/app/sitemap.ts",
    "src/app/sitemap.tsx",
    "src/app/sitemap.js",
    "src/app/sitemap.jsx",
    "src/app/sitemap.xml/route.ts",
    "src/app/sitemap.xml/route.tsx",
    "src/app/sitemap.xml/route.js",
    "src/app/sitemap.xml/route.jsx",
    // SvelteKit
    "src/routes/sitemap.xml/+server.ts",
    "src/routes/sitemap.xml/+server.js",
    // Nuxt
    "server/routes/sitemap.xml.ts",
    "server/routes/sitemap.xml.js",
    "server/routes/sitemap.xml.get.ts",
    "server/routes/sitemap.xml.get.js",
    // Remix
    "app/routes/sitemap[.]xml.ts",
    "app/routes/sitemap[.]xml.tsx",
    "app/routes/sitemap.xml.ts",
    "app/routes/sitemap.xml.tsx",
    // Angular (universal/SSR)
    "src/assets/sitemap.xml",
    // Eleventy
    "src/sitemap.njk",
    "src/sitemap.liquid",
    "sitemap.njk",
    "sitemap.liquid",
    "src/sitemap.11ty.js",
    "sitemap.11ty.js",
];

const BACKEND_ROUTES: &[&str] = &[
    // Ruby on Rails
    "app/controllers/sitemap_controller.rb",
    "app/controllers/sitemaps_controller.rb",
    "config/sitemap.rb",
    // Laravel
    "app/Http/Controllers/SitemapController.php",
    "routes/sitemap.php",
    // PHP in common web roots
    "sitemap.php",
    "web/sitemap.php",
    "public/sitemap.php",
    "public_html/sitemap.php",
    "www/sitemap.php",
    "htdocs/sitemap.php",
    // Django
    "sitemaps.py",
    // Phoenix
    "lib/*/controllers/sitemap_controller.ex",
    // net/http handlers
    "handlers/sitemap.go",
    "internal/handlers/sitemap.go",
    "pkg/handlers/sitemap.go",
    "cmd/server/sitemap.go",
    // Rust (Actix, Axum)
    "src/routes/sitemap.rs",
    "src/handlers/sitemap.rs",
    // Node.js/Express
    "routes/sitemap.js",
    "routes/sitemap.ts",
    "src/routes/sitemap.js",
    "src/routes/sitemap.ts",
    // ASP.NET
    "Controllers/SitemapController.cs",
];

const SITEMAP_FILES: [&str; 4] = ["sitemap.ts", "sitemap.tsx", "sitemap.js", "sitemap.jsx"];

/// A route file named for the sitemap URL it serves: sitemap.xml.js,
/// sitemap-index.xml.ts, Remix's sitemap[.]xml.tsx.
static ENDPOINT: LazyLock<Regex> =
    LazyLock::new(|| go_re(r"^sitemap[\w-]*(?:\.|\[\.\])xml\.(?:[cm]?[jt]sx?|astro)$"));

/// Where a generator is found, each with the message the check passes on,
/// in the order they are looked for after the route files.
enum Evidence {
    /// A directory that exists.
    Dir(&'static str, &'static str),
    /// A config or source file that mentions the text outside comments.
    Mentions(&'static str, &'static str, &'static str),
    /// A manifest declaring a package whose name mentions "sitemap".
    Dependency(&'static str, &'static str),
}

const VIEW_DIRS: [&str; 3] = [
    "app/views/sitemap",
    "app/views/sitemaps",
    "resources/views/sitemap",
];

fn from_source(ctx: &Context) -> CheckResult {
    match generator(ctx) {
        Some(message) => SITEMAP.pass(message),
        None => SITEMAP.result(
            false,
            "sitemap.xml not found".into(),
            &[
                "Add sitemap.xml to public/ directory",
                "Consider using next-sitemap or similar generator",
            ],
        ),
    }
}

fn generator(ctx: &Context) -> Option<String> {
    let root = ctx.root;
    let via = |path: &str| format!("sitemap.xml generated via {path}");
    if let Some(path) = first_existing(root, ROUTES) {
        return Some(via(path));
    }
    if let Some(path) = monorepo_next_file(root, &SITEMAP_FILES) {
        return Some(via(&path));
    }
    // Route groups such as app/(marketing)/sitemap.ts, Pages Router and
    // Astro endpoints, and SvelteKit's src/routes/(group)/sitemap.xml/+server.ts.
    let walked = find_in_tree(
        root,
        &[
            "app",
            "src/app",
            "pages",
            "src/pages",
            "src/routes",
            "server/routes",
        ],
        |name, parent| {
            SITEMAP_FILES.contains(&name)
                || ENDPOINT.is_match(name.as_bytes())
                || (matches!(parent, "sitemap.xml" | "sitemap")
                    && (name.starts_with("route.") || name.starts_with("+server.")))
        },
    );
    if let Some(path) = walked {
        return Some(via(&path));
    }
    if let Some(path) = BACKEND_ROUTES
        .iter()
        .find_map(|pattern| find_project_path(root, pattern))
    {
        return Some(via(&path));
    }
    if VIEW_DIRS.iter().any(|dir| is_dir(&root.join(dir))) {
        return Some("sitemap.xml generated via view templates".into());
    }
    let hugo_configs: &[&str] = if ctx.config.stack == "hugo" {
        &[
            "hugo.toml",
            "hugo.yaml",
            "hugo.json",
            "config.toml",
            "config.yaml",
        ]
    } else {
        &["hugo.toml", "hugo.yaml", "hugo.json"]
    };
    let composer = read_source_file(&root.join("composer.json")).ok();
    let evidence = [
        Evidence::Mentions(
            "urls.py",
            "sitemap",
            "sitemap.xml configured in Django urls",
        ),
        Evidence::Mentions(
            "config/urls.py",
            "sitemap",
            "sitemap.xml configured in Django urls",
        ),
        Evidence::Mentions(
            "project/urls.py",
            "sitemap",
            "sitemap.xml configured in Django urls",
        ),
        Evidence::Dependency(
            "package.json",
            "Sitemap generation configured via npm package",
        ),
        Evidence::Dependency("Gemfile", "Sitemap generation configured via Ruby gem"),
        Evidence::Dependency(
            "composer.json",
            "Sitemap generation configured via Composer package",
        ),
        Evidence::Dependency(
            "requirements.txt",
            "Sitemap generation configured via Python package",
        ),
        Evidence::Dir(
            "wp-content/plugins/wordpress-seo",
            "sitemap.xml generated via WordPress SEO plugin",
        ),
        Evidence::Dir(
            "wp-content/plugins/all-in-one-seo-pack",
            "sitemap.xml generated via WordPress SEO plugin",
        ),
        Evidence::Dir(
            "wp-content/plugins/seo-by-rank-math",
            "sitemap.xml generated via WordPress SEO plugin",
        ),
        Evidence::Dir(
            "wp-content/plugins/google-sitemap-generator",
            "sitemap.xml generated via WordPress SEO plugin",
        ),
    ];
    if let Some(message) = first_evidence(root, &evidence) {
        return Some(message);
    }
    let craft_plugins = [
        "nystudio107/craft-seomatic",
        "ether/seo",
        "doublesecretagency/craft-sitemap",
    ];
    if composer.is_some_and(|c| craft_plugins.iter().any(|p| contains(&c, p.as_bytes()))) {
        return Some("sitemap.xml generated via Craft CMS SEO plugin".into());
    }
    if first_existing(root, &["config/seomatic.php", "config/sitemap.php"]).is_some() {
        return Some("sitemap.xml configured via Craft CMS".into());
    }
    // hugo.toml is unambiguous; config.toml and config.yaml are every other
    // tool's config too, so those count only when the stack is Hugo.
    if first_existing(root, hugo_configs).is_some() {
        return Some("sitemap.xml generated by Hugo (built-in)".into());
    }
    let evidence = [
        Evidence::Mentions(
            "_config.yml",
            "jekyll-sitemap",
            "sitemap.xml generated via jekyll-sitemap plugin",
        ),
        Evidence::Mentions(
            "gatsby-config.js",
            "gatsby-plugin-sitemap",
            "sitemap.xml generated via gatsby-plugin-sitemap",
        ),
        Evidence::Mentions(
            "astro.config.mjs",
            "sitemap",
            "sitemap.xml generated via Astro sitemap integration",
        ),
        Evidence::Mentions(
            "astro.config.ts",
            "sitemap",
            "sitemap.xml generated via Astro sitemap integration",
        ),
        Evidence::Mentions(
            "astro.config.js",
            "sitemap",
            "sitemap.xml generated via Astro sitemap integration",
        ),
        Evidence::Mentions(
            "nuxt.config.ts",
            "sitemap",
            "sitemap.xml generated via Nuxt sitemap module",
        ),
        Evidence::Mentions(
            "nuxt.config.js",
            "sitemap",
            "sitemap.xml generated via Nuxt sitemap module",
        ),
        Evidence::Mentions(
            "svelte.config.js",
            "sitemap",
            "sitemap.xml configured via SvelteKit",
        ),
        Evidence::Mentions(
            ".eleventy.js",
            "sitemap",
            "sitemap.xml configured via Eleventy",
        ),
        Evidence::Mentions(
            "eleventy.config.js",
            "sitemap",
            "sitemap.xml configured via Eleventy",
        ),
        Evidence::Mentions(
            "eleventy.config.cjs",
            "sitemap",
            "sitemap.xml configured via Eleventy",
        ),
        Evidence::Mentions(
            "eleventy.config.mjs",
            "sitemap",
            "sitemap.xml configured via Eleventy",
        ),
        Evidence::Dir(
            "content/themes",
            "sitemap.xml generated by Ghost (built-in)",
        ),
        Evidence::Dir(
            "modules/contrib/simple_sitemap",
            "sitemap.xml generated via Drupal Simple Sitemap module",
        ),
    ];
    first_evidence(root, &evidence)
}

fn first_evidence(root: &Path, evidence: &[Evidence]) -> Option<String> {
    evidence.iter().find_map(|e| {
        let (found, message) = match *e {
            Evidence::Dir(dir, message) => (is_dir(&root.join(dir)), message),
            Evidence::Mentions(file, text, message) => (config_mentions(root, file, text), message),
            Evidence::Dependency(file, message) => {
                (has_dependency_mentioning(root, file, &["sitemap"]), message)
            }
        };
        found.then(|| message.to_string())
    })
}

fn is_dir(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_dir())
}

/// The project-relative path `pattern` names when it exists. A `*` segment
/// stands for any one directory entry, such as the app name in Phoenix's
/// lib/<app>_web/controllers/; the path reported is the one found.
pub fn find_project_path(root: &Path, pattern: &str) -> Option<String> {
    let Some(first) = pattern.split('/').position(|s| s == "*") else {
        return root.join(pattern).exists().then(|| pattern.to_string());
    };
    let segments: Vec<&str> = pattern.split('/').collect();
    let prefix = segments[..first].join("/");
    let mut found = vec![(root.join(&prefix), prefix)];
    for segment in &segments[first..] {
        let mut next = Vec::new();
        for (dir, rel) in found {
            if !is_dir(&dir) {
                continue;
            }
            for name in entry_names(&dir).unwrap_or_default() {
                let shown = String::from_utf8_lossy(name.as_encoded_bytes()).into_owned();
                if *segment == "*" || shown == *segment {
                    next.push((dir.join(&name), format!("{rel}/{shown}")));
                }
            }
        }
        found = next;
    }
    found
        .into_iter()
        .find(|(path, _)| path.exists())
        .map(|(_, rel)| rel)
}

/// Every entry name in `dir`, sorted, or None when it cannot be listed.
fn entry_names(dir: &Path) -> Option<Vec<OsString>> {
    let entries = std::fs::read_dir(dir)
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let mut names: Vec<_> = entries.iter().map(|e| e.file_name()).collect();
    names.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
    Some(names)
}

static COMMENTS: LazyLock<CommentRes> = LazyLock::new(CommentRes::new);
static HASH_LINE_COMMENT: LazyLock<Regex> = LazyLock::new(|| go_re(r"(?m)^\s*#[^{].*$"));

/// Code without its JS, HTML, template and hash-line comments.
fn strip_comments(content: &[u8]) -> Vec<u8> {
    let code = COMMENTS.strip_code_comments(content);
    HASH_LINE_COMMENT.replace_all(&code, &b""[..]).into_owned()
}

/// Whether the file mentions `text` outside comments, so a commented-out
/// module line or a TODO does not count.
pub fn config_mentions(root: &Path, file: &str, text: &str) -> bool {
    read_source_file(&root.join(file))
        .is_ok_and(|content| contains(&go_lower(&strip_comments(&content)), text.as_bytes()))
}

/// Whether the manifest declares a dependency whose name contains any of
/// `parts`, ignoring case. The name, not the whole file, so a description
/// or a TODO cannot count.
pub fn has_dependency_mentioning(root: &Path, file: &str, parts: &[&str]) -> bool {
    dependency_names(&root.join(file)).iter().any(|name| {
        let lower = go_lower(name);
        parts.iter().any(|p| contains(&lower, p.as_bytes()))
    })
}

static GEM_LINE: LazyLock<Regex> = LazyLock::new(|| go_re(r#"(?m)^\s*gem\s+['"]([^'"]+)['"]"#));

/// The dependency names a manifest declares: package.json's dependency
/// blocks, composer.json's require and require-dev, Gemfile gem lines and
/// requirements.txt. Nothing for any other file.
fn dependency_names(path: &Path) -> Vec<Vec<u8>> {
    let Ok(content) = read_source_file(path) else {
        return Vec::new();
    };
    let fields: &[&str] = match path.file_name().and_then(|n| n.to_str()) {
        Some("package.json") => &[
            "dependencies",
            "devdependencies",
            "peerdependencies",
            "optionaldependencies",
        ],
        Some("composer.json") => &["require", "require-dev"],
        Some("Gemfile") => {
            return GEM_LINE
                .captures_iter(&strip_comments(&content))
                .map(|c| c[1].to_vec())
                .collect()
        }
        Some("requirements.txt") => {
            return content
                .split(|&b| b == b'\n')
                .map(go_trim_space)
                .filter(|l| !l.is_empty() && !l.starts_with(b"#") && !l.starts_with(b"-"))
                .map(|l| {
                    // The name ends at the first version, extras, marker or URL token.
                    let end = l.iter().position(|b| b"=<>~![; @".contains(b));
                    l[..end.unwrap_or(l.len())].to_vec()
                })
                .filter(|name| !name.is_empty())
                .collect();
        }
        _ => return Vec::new(),
    };
    manifest_keys(&content, fields)
}

/// The keys of the named top-level objects, matched the way a JSON field
/// name is: ignoring case. A later null clears what an earlier object
/// gave, and a value of any other type makes the manifest unreadable.
fn manifest_keys(content: &[u8], fields: &[&str]) -> Vec<Vec<u8>> {
    let text = String::from_utf8_lossy(content);
    let Ok(Members(members)) = serde_json::from_str::<Members>(&text) else {
        return Vec::new();
    };
    let mut blocks: Vec<Vec<Vec<u8>>> = vec![Vec::new(); fields.len()];
    for (key, raw) in members {
        let Some(field) = fields.iter().position(|f| fold(f) == fold(&key)) else {
            continue;
        };
        match serde_json::from_str(raw.get()) {
            Ok(Value::Object(map)) => {
                blocks[field].extend(map.keys().map(|k| k.as_bytes().to_vec()))
            }
            Ok(Value::Null) => blocks[field].clear(),
            _ => return Vec::new(),
        }
    }
    blocks.concat()
}

/// A JSON field name folded for case-insensitive matching, where the long
/// s and the Kelvin sign fold to s and k.
fn fold(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '\u{17f}' => 's',
            '\u{212a}' => 'k',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

/// A JSON object's members in document order, repeated keys kept.
struct Members(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Members {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MembersVisitor;
        impl<'de> Visitor<'de> for MembersVisitor {
            type Value = Members;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Members, A::Error> {
                let mut members = Vec::new();
                while let Some(member) = map.next_entry()? {
                    members.push(member);
                }
                Ok(Members(members))
            }
        }
        deserializer.deserialize_map(MembersVisitor)
    }
}
