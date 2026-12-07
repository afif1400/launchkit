//! llms.txt: the shared well-known file check and the routes that generate
//! one.

use super::wellknown::{find_in_tree, first_existing, monorepo_next_file, LLMS_TXT};
use super::{CheckResult, Context};

pub fn run(ctx: &Context) -> CheckResult {
    LLMS_TXT.check(ctx, || from_source(ctx))
}

const ROUTES: &[&str] = &[
    // Next.js App Router
    "app/llms.txt/route.ts",
    "app/llms.txt/route.tsx",
    "app/llms.txt/route.js",
    "app/llms.txt/route.jsx",
    "app/.well-known/llms.txt/route.ts",
    "app/.well-known/llms.txt/route.tsx",
    "src/app/llms.txt/route.ts",
    "src/app/llms.txt/route.tsx",
    "src/app/llms.txt/route.js",
    "src/app/llms.txt/route.jsx",
    "src/app/.well-known/llms.txt/route.ts",
    "src/app/.well-known/llms.txt/route.tsx",
    // SvelteKit
    "src/routes/llms.txt/+server.ts",
    "src/routes/llms.txt/+server.js",
    "src/routes/.well-known/llms.txt/+server.ts",
    "src/routes/.well-known/llms.txt/+server.js",
    // Nuxt
    "server/routes/llms.txt.ts",
    "server/routes/llms.txt.js",
    "server/routes/llms.txt.get.ts",
    "server/routes/llms.txt.get.js",
    // Remix
    "app/routes/llms[.]txt.ts",
    "app/routes/llms[.]txt.tsx",
    "app/routes/llms.txt.ts",
    "app/routes/llms.txt.tsx",
    // Angular
    "src/assets/llms.txt",
    // Eleventy
    "src/llms.txt.njk",
    "src/llms.txt.liquid",
    "llms.txt.njk",
    "llms.txt.liquid",
];

const BACKEND_ROUTES: &[&str] = &[
    // Ruby on Rails
    "app/controllers/llms_controller.rb",
    // Laravel
    "app/Http/Controllers/LlmsController.php",
    "routes/llms.php",
    // net/http handlers
    "handlers/llms.go",
    "internal/handlers/llms.go",
    // Rust
    "src/routes/llms.rs",
    "src/handlers/llms.rs",
    // Node.js/Express
    "routes/llms.js",
    "routes/llms.ts",
    "src/routes/llms.js",
    "src/routes/llms.ts",
];

fn from_source(ctx: &Context) -> CheckResult {
    let generated = first_existing(ctx.root, ROUTES)
        .map(str::to_string)
        .or_else(|| {
            monorepo_next_file(
                ctx.root,
                &[
                    "llms.txt/route.ts",
                    "llms.txt/route.tsx",
                    "llms.txt/route.js",
                    "llms.txt/route.jsx",
                ],
            )
        })
        .or_else(|| first_existing(ctx.root, BACKEND_ROUTES).map(str::to_string))
        .or_else(|| {
            // A route handler in an llms.txt/ or llms/ directory anywhere
            // under the route roots.
            find_in_tree(
                ctx.root,
                &["app", "src/app", "pages/api", "src/routes", "server/routes"],
                |name, parent| {
                    (matches!(parent, "llms.txt" | "llms") && name.starts_with("route."))
                        || (parent == "llms.txt" && name.starts_with("+server."))
                },
            )
        });
    match generated {
        Some(path) => LLMS_TXT.pass(format!("llms.txt generated via {path}")),
        None => LLMS_TXT.result(
            false,
            "llms.txt not found".into(),
            &[
                "Add llms.txt to help AI understand your site",
                "See https://llmstxt.org for specification",
            ],
        ),
    }
}
