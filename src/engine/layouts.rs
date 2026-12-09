//! Where a project keeps the file that holds its site's `<head>`. Finding
//! one is what turns the SEO checks on when preflight.yml does not.

use std::ffi::OsString;
use std::fs;
use std::path::Path;

/// Each stack's layout locations, tried before the shared ones. A `*`
/// component stands for a directory named after the project (the active
/// theme); the first match in sorted order is used.
const STACK_LAYOUTS: &[(&str, &[&str])] = &[
    (
        "rails",
        &[
            "app/views/layouts/application.html.erb",
            "app/views/layouts/base.html.erb",
        ],
    ),
    (
        "next",
        &[
            "app/layout.tsx",
            "app/layout.js",
            "app/layout.jsx",
            "src/app/layout.tsx",
            "src/app/layout.js",
            "src/app/layout.jsx",
            "pages/_document.tsx",
            "pages/_document.js",
            "pages/_app.tsx",
            "pages/_app.js",
            "src/pages/_document.tsx",
            "src/pages/_document.js",
            "src/pages/_app.tsx",
            "src/pages/_app.js",
        ],
    ),
    (
        "node",
        &["views/layout.ejs", "views/layout.pug", "views/layout.hbs"],
    ),
    (
        "react",
        &["index.html", "public/index.html", "src/index.html"],
    ),
    ("vite", &["index.html", "src/index.html"]),
    ("vue", &["index.html", "public/index.html", "src/App.vue"]),
    ("svelte", &["src/app.html", "index.html"]),
    ("angular", &["src/index.html"]),
    ("remix", &["app/root.tsx", "app/root.jsx"]),
    (
        "nuxt",
        &[
            "app.vue",
            "app/app.vue",
            "layouts/default.vue",
            "nuxt.config.ts",
            "nuxt.config.js",
        ],
    ),
    (
        "laravel",
        &[
            "resources/views/layouts/app.blade.php",
            "resources/views/layouts/main.blade.php",
            "resources/views/layout.blade.php",
        ],
    ),
    ("django", &["templates/base.html", "templates/layout.html"]),
    ("static", &["index.html"]),
    ("wordpress", &["wp-content/themes/*/header.php"]),
    (
        "craft",
        &[
            "templates/_layout.twig",
            "templates/_layout.html",
            "templates/_layouts/main.twig",
            "templates/_layouts/base.twig",
        ],
    ),
    (
        "drupal",
        &[
            "web/themes/custom/*/templates/html.html.twig",
            "web/themes/custom/*/templates/layout/html.html.twig",
            "themes/custom/*/templates/html.html.twig",
            "themes/custom/*/templates/layout/html.html.twig",
        ],
    ),
    ("ghost", &["content/themes/*/default.hbs"]),
    (
        "hugo",
        &[
            "layouts/_default/baseof.html",
            "themes/*/layouts/_default/baseof.html",
        ],
    ),
    (
        "jekyll",
        &[
            "_layouts/default.html",
            "_layouts/base.html",
            "_includes/head.html",
        ],
    ),
    (
        "gatsby",
        &[
            "src/components/layout.js",
            "src/components/layout.tsx",
            "src/components/Layout.js",
            "src/templates/page.js",
        ],
    ),
    (
        "eleventy",
        &[
            "_includes/layout.njk",
            "_includes/base.njk",
            "_includes/layout.liquid",
        ],
    ),
    (
        "astro",
        &[
            "src/layouts/Layout.astro",
            "src/layouts/BaseLayout.astro",
            "src/layouts/Base.astro",
        ],
    ),
];

/// Conventions that hold whatever the stack was detected as: a config saved
/// before 0.25 may say `stack: vite` for a SvelteKit or Remix project.
const FALLBACK_LAYOUTS: &[&str] = &[
    "partials/header.php",
    "includes/header.php",
    "inc/header.php",
    "templates/header.php",
    "views/partials/header.php",
    "views/includes/header.php",
    "app/views/header.php",
    "resources/views/partials/header.php",
    "public/index.php",
    "index.php",
    "index.html",
    "public/index.html",
    "src/index.html",
    "views/layout.ejs",
    "views/layout.pug",
    "views/layout.hbs",
    "views/layouts/main.hbs",
    "views/layouts/main.ejs",
    "src/App.tsx",
    "src/App.jsx",
    "src/App.js",
    "src/App.vue",
    "src/App.svelte",
    "src/app.html",
    "app/root.tsx",
    "app/root.jsx",
    "src/main.tsx",
    "src/main.jsx",
    "src/main.js",
    "app/layout.tsx",
    "app/layout.jsx",
    "app/layout.js",
    "src/app/layout.tsx",
    "src/app/layout.js",
    "pages/_app.tsx",
    "pages/_app.jsx",
    "pages/_app.js",
    "pages/_document.tsx",
    "pages/_document.jsx",
    "pages/_document.js",
    "templates/base.twig",
    "templates/_layout.twig",
    "templates/layout.twig",
    "templates/base.html.twig",
    "resources/views/layouts/app.blade.php",
    "resources/views/layout.blade.php",
    "resources/views/layouts/main.blade.php",
    "app/views/layouts/application.html.erb",
    "templates/base.html",
    "templates/layout.html",
    "views/base.html",
    "views/layout.html",
    "_layouts/default.html",
    "_includes/head.html",
    "layouts/_default/baseof.html",
    "src/layouts/Layout.astro",
    "_includes/layout.njk",
];

/// The directories whose children are separate apps, where stack detection
/// also looks.
const MONOREPO_ROOTS: [&str; 3] = ["apps", "packages", "services"];

/// The slash-separated project path of the file most likely to hold the
/// site's `<head>`, or None. The stack's own locations are tried at the
/// root, then inside each monorepo app, then the shared conventions at the
/// root.
pub fn find_main_layout(root: &Path, stack: &[u8]) -> Option<String> {
    let own = STACK_LAYOUTS
        .iter()
        .find(|(s, _)| s.as_bytes() == stack)
        .map_or(&[][..], |(_, layouts)| layouts);
    if let Some(found) = first_existing(root, "", own) {
        return Some(found);
    }
    for mono in MONOREPO_ROOTS {
        for app in sorted_names(&root.join(mono), true) {
            let prefix = format!("{mono}/{}", app.to_string_lossy());
            if let Some(found) = first_existing(root, &prefix, own) {
                return Some(found);
            }
        }
    }
    first_existing(root, "", FALLBACK_LAYOUTS)
}

/// The first of `candidates` under `root/prefix` that exists and is not a
/// directory, as a path relative to `root`.
fn first_existing(root: &Path, prefix: &str, candidates: &[&str]) -> Option<String> {
    candidates.iter().find_map(|candidate| {
        let rel = if prefix.is_empty() {
            candidate.to_string()
        } else {
            format!("{prefix}/{candidate}")
        };
        match rel.split_once("/*/") {
            None => is_file(&root.join(&rel)).then_some(rel),
            Some((dir, rest)) => first_glob_match(root, dir, rest),
        }
    })
}

/// `dir/*/rest` the way filepath.Glob expands it: every entry of `dir`,
/// then each component of `rest` matched by exact name in the directory
/// above it. The first match in sorted order that is not a directory wins.
fn first_glob_match(root: &Path, dir: &str, rest: &str) -> Option<String> {
    let mut matches: Vec<String> = sorted_names(&root.join(dir), false)
        .into_iter()
        .filter_map(|name| {
            let mut path = root.join(dir).join(&name);
            for part in rest.split('/') {
                let listed = is_dir(&path)
                    && fs::read_dir(&path).is_ok_and(|mut entries| {
                        entries.any(|e| e.is_ok_and(|e| e.file_name() == part))
                    });
                if !listed {
                    return None;
                }
                path.push(part);
            }
            Some(format!("{dir}/{}/{rest}", name.to_string_lossy()))
        })
        .collect();
    matches.sort();
    matches.into_iter().find(|rel| is_file(&root.join(rel)))
}

/// The names in `dir`, sorted, or none when it cannot be read. With
/// `dirs_only`, only entries that are themselves directories (a symlink is
/// not).
fn sorted_names(dir: &Path, dirs_only: bool) -> Vec<OsString> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<OsString> = entries
        .flatten()
        .filter(|e| !dirs_only || e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name())
        .collect();
    names.sort();
    names
}

fn is_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| !m.is_dir())
}

fn is_dir(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_dir())
}

#[cfg(test)]
#[path = "layouts_tests.rs"]
mod tests;
