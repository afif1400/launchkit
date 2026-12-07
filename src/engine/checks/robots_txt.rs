//! robots.txt: the shared well-known file check, the routes and files that
//! generate one, and whether production can be indexed at all.

use super::wellknown::{find_in_tree, first_existing, monorepo_next_file, LiveFile, ROBOTS_TXT};
use super::{CheckResult, Context, Severity};
use crate::engine::html::parse_rendered_html;
use crate::engine::http::is_local_url;
use crate::engine::page::Page;
use crate::engine::{go_to_lower, go_trim_space};

pub fn run(ctx: &Context) -> CheckResult {
    let (static_copy, rejected) = ROBOTS_TXT.find_static(ctx.root);
    let live = ROBOTS_TXT.probe(ctx);
    let result = ROBOTS_TXT.combine(static_copy, rejected, &live, || from_source(ctx));
    let production = ctx.production_url();
    if production.is_empty() || is_local_url(&production) {
        return result;
    }
    production_indexing(result, &live, &ctx.site().homepages.production)
}

const ROUTES: &[&str] = &[
    // Next.js App Router
    "app/robots.ts",
    "app/robots.tsx",
    "app/robots.js",
    "app/robots.jsx",
    "src/app/robots.ts",
    "src/app/robots.tsx",
    "src/app/robots.js",
    "src/app/robots.jsx",
    // SvelteKit
    "src/routes/robots.txt/+server.ts",
    "src/routes/robots.txt/+server.js",
    // Nuxt
    "server/routes/robots.txt.ts",
    "server/routes/robots.txt.js",
    "server/routes/robots.txt.get.ts",
    "server/routes/robots.txt.get.js",
    // Remix
    "app/routes/robots[.]txt.ts",
    "app/routes/robots[.]txt.tsx",
    "app/routes/robots.txt.ts",
    "app/routes/robots.txt.tsx",
    // Angular
    "src/assets/robots.txt",
    // Eleventy
    "src/robots.txt.njk",
    "src/robots.txt.liquid",
    "robots.txt.njk",
    "robots.txt.liquid",
];

const ROBOTS_FILES: [&str; 4] = ["robots.ts", "robots.tsx", "robots.js", "robots.jsx"];

fn from_source(ctx: &Context) -> CheckResult {
    let generated = first_existing(ctx.root, ROUTES)
        .map(str::to_string)
        .or_else(|| monorepo_next_file(ctx.root, &ROBOTS_FILES))
        .or_else(|| {
            // Route groups such as app/(marketing)/robots.ts, and a route
            // handler in a robots.txt/ or robots/ directory.
            find_in_tree(
                ctx.root,
                &["app", "src/app", "pages/api", "src/routes", "server/routes"],
                |name, parent| {
                    ROBOTS_FILES.contains(&name)
                        || (matches!(parent, "robots.txt" | "robots") && name.starts_with("route."))
                },
            )
        });
    match generated {
        Some(path) => ROBOTS_TXT.pass(format!("robots.txt generated via {path}")),
        None => ROBOTS_TXT.result(
            false,
            "robots.txt not found".into(),
            &[
                "Add robots.txt to public/ directory",
                "Include Sitemap directive pointing to sitemap.xml",
            ],
        ),
    }
}

/// Adds what the result has to say about production refusing to be
/// indexed: a robots.txt telling every crawler to stay out, or a noindex
/// homepage. That is the staging setting shipped. Staging is supposed to
/// keep crawlers out, so only production counts.
pub fn production_indexing(
    mut result: CheckResult,
    live: &LiveFile,
    homepage: &Page,
) -> CheckResult {
    let (mut problems, mut fixes) = (Vec::new(), Vec::new());
    if let Some((url, body)) = &live.production {
        if !body.is_empty() && robots_blocks_everything(body) {
            problems.push(format!(
                "robots.txt at {url} tells all crawlers to stay out (Disallow: / for User-agent: *)"
            ));
            fixes.push("Remove the Disallow: / rule from production's robots.txt");
        }
    }
    if let Some(how) = production_noindex(homepage) {
        problems.push(format!("the production homepage is marked noindex ({how})"));
        fixes.push("Remove noindex from production so search engines can index the site");
    }
    if problems.is_empty() {
        return result;
    }
    let fixes = fixes.into_iter().map(Into::into);
    if result.passed {
        let message = problems.join("; ");
        result.passed = false;
        result.severity = Severity::Warn;
        result.message = message[..1].to_uppercase() + &message[1..];
        result.suggestions = fixes.collect();
        return result;
    }
    result.message += &format!("; {}", problems.join("; "));
    result.suggestions.extend(fixes);
    result
}

/// Whether a group for every crawler (User-agent: *) disallows the whole
/// site and allows nothing back.
pub fn robots_blocks_everything(body: &[u8]) -> bool {
    #[derive(Default)]
    struct Group {
        agents: Vec<String>,
        disallow_all: bool,
        allow: bool,
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut in_rules = false;
    let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body);
    for line in body.split(|&b| b == b'\n') {
        let line = line.split(|&b| b == b'#').next().unwrap_or_default();
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            continue;
        };
        let key = go_to_lower(go_trim_space(&line[..colon]));
        let value = go_trim_space(&line[colon + 1..]);
        match key.as_str() {
            "user-agent" => {
                // Consecutive User-agent lines share one group; one after
                // rules starts the next.
                if groups.is_empty() || in_rules {
                    groups.push(Group::default());
                    in_rules = false;
                }
                if let Some(group) = groups.last_mut() {
                    group.agents.push(go_to_lower(value));
                }
            }
            "disallow" => {
                in_rules = true;
                if let Some(group) = groups.last_mut() {
                    group.disallow_all |= value == b"/";
                }
            }
            "allow" => {
                in_rules = true;
                if let Some(group) = groups.last_mut() {
                    group.allow |= !value.is_empty();
                }
            }
            _ => {}
        }
    }
    groups
        .iter()
        .any(|g| g.disallow_all && !g.allow && g.agents.iter().any(|a| a == "*"))
}

/// How the production homepage tells search engines not to index it.
fn production_noindex(homepage: &Page) -> Option<&'static str> {
    let headers = &homepage.fetch.headers;
    if headers
        .get_all("x-robots-tag")
        .iter()
        .any(|v| robots_value_noindex(&String::from_utf8_lossy(v.as_bytes())))
    {
        return Some("X-Robots-Tag header");
    }
    if go_trim_space(&homepage.html).is_empty() {
        return None;
    }
    let doc = parse_rendered_html(&homepage.html);
    ["robots", "googlebot"]
        .into_iter()
        .find(|name| {
            doc.meta_name
                .get(*name)
                .is_some_and(|v| robots_value_noindex(v))
        })
        .map(|name| {
            if name == "robots" {
                "meta robots"
            } else {
                "meta googlebot"
            }
        })
}

/// Whether a robots meta or header value carries noindex, or "none", which
/// is noindex and nofollow together. "googlebot: noindex" scopes a
/// directive to one crawler and is unwrapped; "max-image-preview:none" is a
/// setting whose value happens to be "none" and is not.
pub fn robots_value_noindex(value: &str) -> bool {
    go_to_lower(value).split(',').any(|part| {
        let mut part = part.trim();
        if let Some((name, rest)) = part.split_once(':') {
            let name = name.trim();
            if name.starts_with("max-") || name == "unavailable_after" {
                return false;
            }
            part = rest.trim();
        }
        part == "noindex" || part == "none"
    })
}
