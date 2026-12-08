//! The declared-service check. Its steps run in order and the first hit
//! wins:
//!
//! 1. skip when preflight.yml does not declare the service
//! 2. pass when a root env file sets or documents one of its env names
//! 3. pass when the live homepage shows it
//! 4. when the code shows it: warn if a fetched homepage did not, else pass
//! 5. pass on an env name `launchkit init` declares it from, unless a
//!    fetched homepage did not show it
//! 6. warn: declared but nothing found
//!
//! Step 4 is one search of the project's manifests, layout files and
//! source, shared by every declared service in a scan.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::bytes::Regex;
use regex_syntax::ast::{self, Ast};

use super::catalog_services::{EnvPrefix, ServiceEntry};
use super::checks::{CheckResult, FileCoverage, Severity};
use super::config::PreflightConfig;
use super::fsutil::ReadError;
use super::page::Homepages;
use super::text::{go_re, trim_space, CommentRes};
use super::walk::{self, read_source_file, Policy, MAX_SOURCE_FILE_SIZE};
use super::{cancel, go_to_lower, GoString};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence {
    Live,
    Source,
    ConfiguredLocally,
    Documented,
}

impl Evidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Evidence::Live => "live",
            Evidence::Source => "source",
            Evidence::ConfiguredLocally => "configured_locally",
            Evidence::Documented => "documented",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveProbe {
    Observed,
    AbsentOnPage,
    Unavailable,
    NoUrl,
}

impl LiveProbe {
    pub fn as_str(self) -> &'static str {
        match self {
            LiveProbe::Observed => "observed",
            LiveProbe::AbsentOnPage => "absent_on_page",
            LiveProbe::Unavailable => "unavailable",
            LiveProbe::NoUrl => "no_url",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub result: CheckResult,
    pub evidence: Option<Evidence>,
    pub live_probe: Option<LiveProbe>,
}

/// Where the project shows a service wired up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub file: Vec<u8>,
    pub pattern: &'static str,
}

static COMMENTS: LazyLock<CommentRes> = LazyLock::new(CommentRes::new);

/// One scan's view of the declared services.
pub struct ServiceScan<'a> {
    root: &'a Path,
    config: &'a PreflightConfig,
    /// None when the scan fetched no homepage.
    homepages: Option<&'a Homepages>,
    entries: &'static [ServiceEntry],
    shared: OnceCell<Found>,
}

struct Found {
    matches: HashMap<&'static str, SearchMatch>,
    coverage: FileCoverage,
}

impl<'a> ServiceScan<'a> {
    pub fn new(
        root: &'a Path,
        config: &'a PreflightConfig,
        homepages: Option<&'a Homepages>,
        entries: &'static [ServiceEntry],
    ) -> Self {
        ServiceScan {
            root,
            config,
            homepages,
            entries,
            shared: OnceCell::new(),
        }
    }

    fn declared(&self, id: &str) -> bool {
        self.config
            .services
            .get(&GoString::from(id))
            .is_some_and(|s| s.declared)
    }

    /// Where the code shows `entry`, or the coverage of the search that
    /// found nothing. The first declared service to ask searches for every
    /// declared service at once; an undeclared one is searched for alone.
    pub fn code_match(&self, entry: &'static ServiceEntry) -> Result<SearchMatch, FileCoverage> {
        let alone;
        let found = if self.declared(entry.id) {
            self.shared.get_or_init(|| {
                let declared = self.entries.iter().filter(|e| self.declared(e.id));
                search(self.root, &self.config.stack, declared)
            })
        } else {
            alone = search(self.root, &self.config.stack, [entry]);
            &alone
        };
        found
            .matches
            .get(entry.id)
            .cloned()
            .ok_or_else(|| found.coverage.clone())
    }

    /// The check's result, with the search's file coverage attached when
    /// the search found nothing and the check did not pass.
    pub fn run(&self, entry: &'static ServiceEntry) -> Outcome {
        let mut missing = None;
        let mut out = self.check(entry, &mut missing);
        let r = &mut out.result;
        if let Some(coverage) = missing.filter(|_| !r.passed && !r.skipped) {
            if coverage.oversized + coverage.unreadable > 0 {
                r.message += &format!(
                    ". Source search incomplete: {} oversized, {} unreadable path(s); {} source file(s) inspected",
                    coverage.oversized, coverage.unreadable, coverage.scanned
                );
                if out.live_probe != Some(LiveProbe::AbsentOnPage) && out.evidence.is_none() {
                    r.inconclusive = true;
                }
            }
            r.file_coverage = Some(coverage);
        }
        out
    }

    fn check(&self, e: &'static ServiceEntry, missing: &mut Option<FileCoverage>) -> Outcome {
        if !self.declared(e.id) {
            let message = format!("{} not declared, skipping", e.title);
            let mut out = outcome(e, false, &message, None, None, &[]);
            out.result.severity = Severity::Info;
            out.result.skipped = true;
            return out;
        }
        if let Some(out) = self.env_pass(e, e.env) {
            return out;
        }

        let mut probe = None;
        let mut inspected = None;
        if let Some(live) = &e.live {
            let (found, page_read) = self.live_page_shows(live.patterns);
            probe = Some(self.live_probe(found, page_read));
            if found {
                return outcome(e, true, live.found, Some(Evidence::Live), probe, &[]);
            }
            inspected = page_read.then_some(live);
        }

        let source = Some(Evidence::Source);
        match (self.code_match(e), inspected) {
            (Ok(_), Some(live)) => {
                return outcome(
                    e,
                    false,
                    live.missing,
                    source,
                    probe,
                    live.missing_suggestions,
                )
            }
            (Ok(_), None) => return outcome(e, true, e.code_found, source, probe, &[]),
            (Err(coverage), _) => *missing = Some(coverage),
        }

        if inspected.is_none() {
            if let Some(mut out) = self.env_pass(e, e.signal_env) {
                out.live_probe = probe;
                return out;
            }
        }
        outcome(e, false, e.not_found, None, probe, e.not_found_suggestions)
    }

    /// envKeyPass: the strongest status any prefix gets from a root env
    /// file. A documented key passes as configured but unverified: in CI,
    /// .env.example is all there is.
    fn env_pass(&self, e: &ServiceEntry, prefixes: &[EnvPrefix]) -> Option<Outcome> {
        let mut best = (EnvKey::Missing, OsString::new());
        for prefix in prefixes {
            let (status, file) = env_key_lookup(self.root, prefix);
            if status > best.0 {
                best = (status, file);
            }
        }
        let file = per_byte_lossy(best.1.as_encoded_bytes());
        let (evidence, message) = match best.0 {
            EnvKey::Missing => return None,
            EnvKey::Documented => (
                Evidence::Documented,
                format!(
                    "{} key documented in {file} (no value set locally, so it is not verified)",
                    e.title
                ),
            ),
            EnvKey::Set => (
                Evidence::ConfiguredLocally,
                format!("{} key found in {file}", e.title),
            ),
        };
        Some(outcome(e, true, &message, Some(evidence), None, &[]))
    }

    /// Whether the homepage (production, else staging) matches a pattern,
    /// and whether a page was read at all. A site that did not answer, or
    /// answered with something other than a usable page, was not read: it
    /// says nothing about what the page holds.
    pub fn live_page_shows(&self, patterns: &[&str]) -> (bool, bool) {
        let urls = &self.config.urls;
        let Some(pages) = self.homepages else {
            return (false, false);
        };
        let (url, page) = if urls.production.is_empty() {
            (&urls.staging, &pages.staging)
        } else {
            (&urls.production, &pages.production)
        };
        if url.is_empty() || self.host_unreachable(url) || !page.fetch.attempted() {
            return (false, false);
        }
        if page.html.is_empty() {
            return (false, false);
        }
        let content = go_to_lower(COMMENTS.strip_source_comments(&page.html, false));
        let found = patterns
            .iter()
            .any(|p| go_re(p).is_match(content.as_bytes()));
        (found, true)
    }

    /// HostUnreachable: the prefetch of this URL's homepage got no answer.
    fn host_unreachable(&self, url: &[u8]) -> bool {
        let (Some(pages), urls) = (self.homepages, &self.config.urls) else {
            return false;
        };
        let base = url.strip_suffix(b"/").unwrap_or(url);
        [
            (&urls.staging, &pages.staging),
            (&urls.production, &pages.production),
        ]
        .into_iter()
        .find(|(u, _)| u.strip_suffix(b"/").unwrap_or(u) == base)
        .is_some_and(|(_, p)| p.fetch.attempted() && p.fetch.status == 0)
    }

    fn live_probe(&self, found: bool, page_read: bool) -> LiveProbe {
        let urls = &self.config.urls;
        if found {
            LiveProbe::Observed
        } else if page_read {
            LiveProbe::AbsentOnPage
        } else if !urls.production.is_empty() || !urls.staging.is_empty() {
            LiveProbe::Unavailable
        } else {
            LiveProbe::NoUrl
        }
    }
}

/// A pass is info, anything else a warning.
fn outcome(
    e: &ServiceEntry,
    passed: bool,
    message: &str,
    evidence: Option<Evidence>,
    live_probe: Option<LiveProbe>,
    suggestions: &[&str],
) -> Outcome {
    Outcome {
        result: CheckResult {
            id: e.id,
            title: e.title,
            passed,
            skipped: false,
            inconclusive: false,
            severity: if passed {
                Severity::Info
            } else {
                Severity::Warn
            },
            message: message.to_string(),
            file_coverage: None,
            finding_ids: Vec::new(),
            suggestions: suggestions.iter().map(|&s| s.into()).collect(),
        },
        evidence,
        live_probe,
    }
}

/// The text of `s` with U+FFFD for each byte that is not valid UTF-8.
fn per_byte_lossy(s: &[u8]) -> String {
    let mut out = String::new();
    for chunk in s.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    out
}

/// How far a project's env files establish a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum EnvKey {
    Missing,
    /// Named in an example file, or with an empty or placeholder value.
    Documented,
    /// A real env file assigns a meaningful value.
    Set,
}

const EXAMPLE_ENV_MARKERS: &[&str] = &["example", "sample", "template", "dist", "defaults"];

/// The strongest status any root env file gives a name `prefix` covers,
/// and the file that gave it.
fn env_key_lookup(root: &Path, prefix: &EnvPrefix) -> (EnvKey, OsString) {
    let (real, examples) = project_env_files(root);
    let mut best = (EnvKey::Missing, OsString::new());
    for name in real {
        match env_file_status(&root.join(&name), false, prefix) {
            EnvKey::Set => return (EnvKey::Set, name),
            EnvKey::Documented if best.0 == EnvKey::Missing => best = (EnvKey::Documented, name),
            _ => {}
        }
    }
    for name in examples {
        if best.0 == EnvKey::Missing
            && env_file_status(&root.join(&name), true, prefix) != EnvKey::Missing
        {
            best = (EnvKey::Documented, name);
        }
    }
    best
}

/// The regular files at the root named `.env` or `.env.*`, split into real
/// ones and examples, each in name order.
fn project_env_files(root: &Path) -> (Vec<OsString>, Vec<OsString>) {
    let Ok(dir) = fs::read_dir(root) else {
        return (Vec::new(), Vec::new());
    };
    let mut names: Vec<OsString> = dir
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name())
        .filter(|n| n == ".env" || n.as_encoded_bytes().starts_with(b".env."))
        .collect();
    names.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
    names.into_iter().partition(|n| {
        let lower = go_to_lower(n.as_encoded_bytes());
        !lower
            .split('.')
            .any(|part| EXAMPLE_ENV_MARKERS.contains(&part))
    })
}

/// One env file's status for `prefix`. In an example file every value is
/// a sample, so a matching name only documents the key.
fn env_file_status(path: &Path, example: bool, prefix: &EnvPrefix) -> EnvKey {
    let Ok(content) = read_source_file(path) else {
        return EnvKey::Missing;
    };
    let mut status = EnvKey::Missing;
    for line in content.split(|&b| b == b'\n') {
        let Some((name, value)) = env_assignment(line) else {
            continue;
        };
        let name = name.as_slice();
        if !name.starts_with(prefix.prefix.as_bytes())
            && !prefix.names.iter().any(|n| n.as_bytes() == name)
        {
            continue;
        }
        if !example && meaningful_env_value(value) {
            return EnvKey::Set;
        }
        status = EnvKey::Documented;
    }
    status
}

/// `NAME=value`, with `export`, framework public prefixes and quotes
/// removed. The name is uppercased.
fn env_assignment(line: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let line = trim_space(
        trim_space(line)
            .strip_prefix(b"export ")
            .unwrap_or(trim_space(line)),
    );
    if line.starts_with(b"#") {
        return None;
    }
    let eq = line.iter().position(|&b| b == b'=')?;
    let mut name = go_upper(trim_space(&line[..eq]));
    for p in ["NEXT_PUBLIC_", "VITE_", "REACT_APP_", "PUBLIC_"] {
        if let Some(rest) = name.strip_prefix(p.as_bytes()) {
            name = rest.to_vec();
        }
    }
    let mut value = trim_space(&line[eq + 1..]);
    match value.first() {
        Some(&q @ (b'"' | b'\'')) => {
            let end = value[1..].iter().position(|&b| b == q)?;
            value = &value[1..end + 1];
        }
        _ => {
            if let Some(i) = value.windows(2).position(|w| w == b" #") {
                value = trim_space(&value[..i]);
            }
        }
    }
    (!name.is_empty()).then_some((name, value))
}

/// Each character's simple uppercase, and U+FFFD for each byte that is not
/// valid UTF-8.
fn go_upper(s: &[u8]) -> Vec<u8> {
    if s.is_ascii() {
        return s.to_ascii_uppercase();
    }
    let mut out = String::new();
    for chunk in s.utf8_chunks() {
        for c in chunk.valid().chars() {
            let mut upper = c.to_uppercase();
            out.push(if upper.len() == 1 {
                upper.next().unwrap_or(c)
            } else {
                c
            });
        }
        out.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    out.into_bytes()
}

fn meaningful_env_value(value: &[u8]) -> bool {
    let lower = go_to_lower(trim_space(value));
    !lower.is_empty()
        && ![
            "your_",
            "your-",
            "placeholder",
            "changeme",
            "replace_me",
            "${",
        ]
        .iter()
        .any(|hint| lower.contains(hint))
}

/// A source pattern, with the lowercased literals one of which every match
/// must contain. A file with none of them cannot match, so most files are
/// ruled out without stripping their comments. No literals: never ruled out.
struct Pattern {
    source: &'static str,
    re: Regex,
    literals: Vec<String>,
}

impl Pattern {
    fn new(source: &'static str) -> Self {
        let literals = ast::parse::Parser::new()
            .parse(source)
            .ok()
            .and_then(|a| required_literals(&a))
            .unwrap_or_default();
        Pattern {
            source,
            re: go_re(source),
            literals,
        }
    }

    fn may_match(&self, lower: &str) -> bool {
        self.literals.is_empty() || self.literals.iter().any(|l| lower.contains(l.as_str()))
    }
}

/// Lowercased literals of which every match of `a` contains at least one,
/// or None when there is no such set.
fn required_literals(a: &Ast) -> Option<Vec<String>> {
    use ast::{RepetitionKind as K, RepetitionRange as R};
    match a {
        Ast::Literal(l) => literal_run(&l.c.to_string()),
        Ast::Group(g) => required_literals(&g.ast),
        Ast::Repetition(r) => match r.op.kind {
            K::OneOrMore => required_literals(&r.ast),
            K::Range(R::Exactly(n) | R::AtLeast(n) | R::Bounded(n, _)) if n >= 1 => {
                required_literals(&r.ast)
            }
            _ => None,
        },
        Ast::Alternation(alt) => {
            let mut lits = Vec::new();
            for sub in &alt.asts {
                lits.extend(required_literals(sub)?);
            }
            (!lits.is_empty()).then_some(lits)
        }
        Ast::Concat(c) => {
            // Adjacent characters form one literal. Any part's literals
            // will do; take the most selective (the longest shortest).
            let mut parts = Vec::new();
            let mut run = String::new();
            for sub in &c.asts {
                if let Ast::Literal(l) = sub {
                    run.push(l.c);
                    continue;
                }
                if !run.is_empty() {
                    parts.push(literal_run(&std::mem::take(&mut run)));
                }
                parts.push(required_literals(sub));
            }
            if !run.is_empty() {
                parts.push(literal_run(&run));
            }
            let mut best: Option<Vec<String>> = None;
            for found in parts.into_iter().flatten() {
                let n = found.iter().map(String::len).min().unwrap_or(0);
                if n > best
                    .as_ref()
                    .map_or(0, |b| b.iter().map(String::len).min().unwrap_or(0))
                {
                    best = Some(found);
                }
            }
            best
        }
        _ => None,
    }
}

/// A literal run, lowercased. Lowercasing a non-ASCII literal can change
/// its bytes differently from lowercasing the text around it, so only
/// ASCII is used.
fn literal_run(run: &str) -> Option<Vec<String>> {
    let lit = go_to_lower(run);
    (lit.is_ascii() && lit.len() >= 2).then(|| vec![lit])
}

/// One service's search: source patterns, matched against manifests'
/// dependency lists, layout files and source, and dependency names,
/// matched against manifests only.
struct Group {
    id: &'static str,
    patterns: Vec<Pattern>,
    deps: Vec<Regex>,
}

impl Group {
    fn new(e: &ServiceEntry) -> Self {
        Group {
            id: e.id,
            patterns: e.code.iter().map(|&p| Pattern::new(p)).collect(),
            deps: e
                .deps
                .iter()
                .map(|d| go_re(&format!("(?i){}", regex::escape(d))))
                .collect(),
        }
    }
}

/// The package manifests read for a service's library name. A declared
/// dependency means the integration is installed even when its credentials
/// live outside the repo.
const DEPENDENCY_MANIFESTS: &[&str] = &[
    "composer.json",
    "package.json",
    "Gemfile",
    "requirements.txt",
    "pyproject.toml",
    "Pipfile",
    "go.mod",
];

const SOURCE_EXTENSIONS: &[&str] = &[
    ".tsx",
    ".jsx",
    ".js",
    ".ts",
    ".mjs",
    ".cjs",
    ".php",
    ".twig",
    ".erb",
    ".haml",
    ".slim",
    ".ejs",
    ".pug",
    ".hbs",
    ".handlebars",
    ".mustache",
    ".njk",
    ".liquid",
    ".html",
    ".htm",
    ".vue",
    ".svelte",
    ".astro",
    ".py",
    ".rb",
    ".go",
    ".tmpl",
    ".gohtml",
    ".rs",
    ".java",
    ".kt",
    ".kts",
    ".cs",
    ".ex",
    ".exs",
];

/// Where each stack's page shell lives: where a script tag or provider
/// component goes. Searched first, including directories the walk skips
/// (dist/index.html).
const LAYOUT_FILES: &[(&str, &[&str])] = &[
    (
        "rails",
        &[
            "app/views/layouts/application.html.erb",
            "app/views/layouts/application.html.haml",
        ],
    ),
    (
        "laravel",
        &[
            "resources/views/layouts/app.blade.php",
            "resources/views/app.blade.php",
        ],
    ),
    (
        "django",
        &[
            "templates/base.html",
            "templates/layout.html",
            "templates/index.html",
        ],
    ),
    (
        "python",
        &[
            "templates/base.html",
            "templates/layout.html",
            "templates/index.html",
        ],
    ),
    (
        "go",
        &[
            "templates/base.html",
            "templates/layout.html",
            "views/base.html",
            "web/templates/base.html",
        ],
    ),
    ("rust", &["templates/base.html", "templates/layout.html"]),
    (
        "node",
        &[
            "views/layout.ejs",
            "views/layout.pug",
            "views/layout.hbs",
            "views/layouts/main.hbs",
            "views/layouts/main.handlebars",
        ],
    ),
    (
        "next",
        &[
            "app/layout.tsx",
            "app/layout.js",
            "pages/_app.tsx",
            "pages/_app.js",
            "pages/_document.tsx",
            "pages/_document.js",
            "src/app/layout.tsx",
        ],
    ),
    (
        "react",
        &[
            "src/App.tsx",
            "src/App.jsx",
            "src/App.js",
            "src/index.tsx",
            "src/index.jsx",
            "public/index.html",
        ],
    ),
    (
        "vue",
        &[
            "src/App.vue",
            "src/main.ts",
            "src/main.js",
            "index.html",
            "public/index.html",
        ],
    ),
    (
        "vite",
        &[
            "index.html",
            "src/App.tsx",
            "src/App.jsx",
            "src/App.vue",
            "src/App.svelte",
        ],
    ),
    (
        "svelte",
        &[
            "src/App.svelte",
            "src/routes/+layout.svelte",
            "src/app.html",
        ],
    ),
    (
        "angular",
        &[
            "src/index.html",
            "src/app/app.component.ts",
            "src/app/app.component.html",
        ],
    ),
    (
        "wordpress",
        &[
            "wp-content/themes/theme/header.php",
            "wp-content/themes/theme/functions.php",
            "header.php",
        ],
    ),
    (
        "craft",
        &[
            "templates/_layout.twig",
            "templates/_layout.html",
            "templates/_partials/head.twig",
        ],
    ),
    (
        "drupal",
        &[
            "themes/custom/theme/templates/html.html.twig",
            "web/themes/custom/theme/templates/html.html.twig",
        ],
    ),
    (
        "ghost",
        &["content/themes/casper/default.hbs", "default.hbs"],
    ),
    (
        "hugo",
        &[
            "layouts/_default/baseof.html",
            "themes/theme/layouts/_default/baseof.html",
            "layouts/partials/head.html",
        ],
    ),
    (
        "jekyll",
        &[
            "_layouts/default.html",
            "_includes/head.html",
            "_includes/header.html",
        ],
    ),
    (
        "gatsby",
        &[
            "src/components/layout.js",
            "src/components/layout.tsx",
            "src/html.js",
            "gatsby-browser.js",
        ],
    ),
    (
        "eleventy",
        &[
            "_includes/layout.njk",
            "_includes/base.njk",
            "_includes/layout.liquid",
            "src/_includes/layout.njk",
        ],
    ),
    (
        "astro",
        &[
            "src/layouts/Layout.astro",
            "src/layouts/BaseLayout.astro",
            "src/components/Head.astro",
        ],
    ),
    ("strapi", &["src/index.js", "config/server.js"]),
    ("sanity", &["sanity.config.ts", "sanity.config.js"]),
    ("contentful", &["src/templates/page.js", "src/App.js"]),
    (
        "prismic",
        &["src/components/Layout.js", "slicemachine.config.json"],
    ),
    (
        "php",
        &[
            "header.php",
            "includes/header.php",
            "partials/header.php",
            "templates/header.php",
            "inc/header.php",
        ],
    ),
    (
        "static",
        &["index.html", "public/index.html", "dist/index.html"],
    ),
];

fn layout_files(stack: &[u8]) -> &'static [&'static str] {
    LAYOUT_FILES
        .iter()
        .find(|(s, _)| s.as_bytes() == stack)
        .map_or(
            &["index.html", "public/index.html", "src/index.html"],
            |(_, f)| f,
        )
}

static MANIFEST_PROSE: LazyLock<Regex> = LazyLock::new(|| {
    go_re(r"(?m)^\s*(?:description|keywords|name|authors|maintainers|readme|classifiers)\s*=.*$")
});

/// The part of a manifest that names dependencies, never the prose that
/// describes the project. JSON manifests give one `"name": "version"` line
/// per dependency, then the package.json scripts; the rest come back with
/// comments stripped.
pub fn manifest_dependencies(name: &str, content: &[u8]) -> Vec<u8> {
    let sections: &[&str] = match name {
        "package.json" => &[
            "dependencies",
            "devDependencies",
            "peerDependencies",
            "optionalDependencies",
            "scripts",
        ],
        "composer.json" => &["require", "require-dev"],
        _ => {
            let text = COMMENTS.strip_comments(content);
            if name == "pyproject.toml" {
                return MANIFEST_PROSE.replace_all(&text, &b""[..]).into_owned();
            }
            return text;
        }
    };
    use serde_json::{value::RawValue, Map, Value};
    let text = per_byte_lossy(content);
    let Ok(doc) = serde_json::from_str::<std::collections::HashMap<String, Box<RawValue>>>(&text)
    else {
        return Vec::new();
    };
    let mut out = String::new();
    for &section in sections {
        let Some(Ok(entries)) = doc
            .get(section)
            .map(|raw| serde_json::from_str::<Map<String, Value>>(raw.get()))
        else {
            continue;
        };
        let mut names: Vec<&String> = entries.keys().collect();
        names.sort();
        for k in names {
            let value = entries[k].as_str().unwrap_or_default();
            if section == "scripts" {
                out += &format!("{value}\n");
            } else {
                out += &format!("\"{k}\": \"{value}\"\n");
            }
        }
    }
    out.into_bytes()
}

enum Read {
    Content(Vec<u8>),
    Missing,
    TooLarge,
    Failed,
}

fn read(path: &Path) -> Read {
    match read_source_file(path) {
        Ok(c) => Read::Content(c),
        Err(ReadError::NotFound) => Read::Missing,
        Err(ReadError::Failed(why))
            if why.ends_with(&format!(
                "file exceeds read limit ({MAX_SOURCE_FILE_SIZE} bytes)"
            )) =>
        {
            Read::TooLarge
        }
        Err(_) => Read::Failed,
    }
}

/// One pass over the project for every group, recording the first match
/// of each.
struct Search<'a> {
    policy: Policy<'a>,
    groups: Vec<Group>,
    found: HashMap<&'static str, SearchMatch>,
    coverage: FileCoverage,
    /// Manifests and layout files already counted, which the walk may
    /// reach again.
    probed: HashSet<PathBuf>,
}

fn search<'e>(
    root: &Path,
    stack: &[u8],
    entries: impl IntoIterator<Item = &'e ServiceEntry>,
) -> Found {
    let mut groups: Vec<Group> = entries.into_iter().map(Group::new).collect();
    groups.sort_by_key(|g| g.id);
    let mut s = Search {
        policy: Policy {
            root,
            tracked: None,
        },
        groups,
        found: HashMap::new(),
        coverage: FileCoverage {
            size_limit: MAX_SOURCE_FILE_SIZE as usize,
            ..Default::default()
        },
        probed: HashSet::new(),
    };
    if !s.groups.is_empty() {
        s.run(stack);
    }
    Found {
        matches: s.found,
        coverage: s.coverage,
    }
}

impl Search<'_> {
    fn done(&self) -> bool {
        self.found.len() == self.groups.len()
    }

    fn run(&mut self, stack: &[u8]) {
        let root = self.policy.root;
        for name in DEPENDENCY_MANIFESTS {
            let Some(content) = self.read(&root.join(name), true) else {
                continue;
            };
            let deps = manifest_dependencies(name, &content);
            for g in &self.groups {
                if self.found.contains_key(g.id) {
                    continue;
                }
                if g.patterns.iter().any(|p| p.re.is_match(&deps))
                    || g.deps.iter().any(|d| d.is_match(&deps))
                {
                    let m = SearchMatch {
                        file: name.as_bytes().to_vec(),
                        pattern: "dependency manifest",
                    };
                    self.found.insert(g.id, m);
                }
            }
        }
        for file in layout_files(stack) {
            if self.done() {
                return;
            }
            let path = root.join(file);
            if let Some(content) = self.read(&path, true) {
                self.match_file(&path, &content);
            }
        }
        self.policy.tracked = walk::load_tracked(root);
        self.walk();
    }

    /// Reads a project file and counts it. An optional file (a manifest or
    /// layout) that does not exist is not counted, and each path is
    /// counted once however often it is read.
    fn read(&mut self, path: &Path, optional: bool) -> Option<Vec<u8>> {
        let got = read(path);
        if optional && matches!(got, Read::Missing) {
            return None;
        }
        if self.probed.contains(path) {
            return match got {
                Read::Content(c) => Some(c),
                _ => None,
            };
        }
        if optional {
            self.probed.insert(path.to_path_buf());
        }
        let reason = match got {
            Read::Content(c) => {
                self.coverage.scanned += 1;
                return Some(c);
            }
            Read::TooLarge => {
                self.coverage.oversized += 1;
                "over file size limit"
            }
            Read::Missing | Read::Failed => {
                self.coverage.unreadable += 1;
                "read failed"
            }
        };
        let rel = self.policy.rel(path);
        self.coverage.example(&rel, reason);
        None
    }

    fn match_file(&mut self, path: &Path, content: &[u8]) {
        let lower = go_to_lower(content);
        let mut stripped = None;
        for g in &self.groups {
            if self.found.contains_key(g.id) {
                continue;
            }
            for p in &g.patterns {
                if !p.may_match(&lower) {
                    continue;
                }
                let text =
                    stripped.get_or_insert_with(|| COMMENTS.strip_source_comments(content, true));
                if p.re.is_match(text) {
                    let m = SearchMatch {
                        file: self.policy.rel(path),
                        pattern: p.source,
                    };
                    self.found.insert(g.id, m);
                    break;
                }
            }
        }
    }

    fn unreadable(&mut self, path: &Path) {
        self.coverage.unreadable += 1;
        let rel = self.policy.rel(path);
        self.coverage.example(&rel, "unreadable path");
    }

    /// The directory's entries in byte order of their names, with whether
    /// each is a directory (symlinks are not followed), or None when it
    /// cannot be listed.
    fn list(&mut self, dir: &Path) -> Option<std::vec::IntoIter<(PathBuf, bool)>> {
        let listed: Result<Vec<_>, _> = fs::read_dir(dir).and_then(|rd| rd.collect());
        let Ok(mut entries) = listed else {
            self.unreadable(dir);
            return None;
        };
        entries.sort_by(|a, b| {
            a.file_name()
                .as_encoded_bytes()
                .cmp(b.file_name().as_encoded_bytes())
        });
        let entries: Vec<_> = entries
            .into_iter()
            .map(|e| (e.path(), e.file_type().is_ok_and(|t| t.is_dir())))
            .collect();
        Some(entries.into_iter())
    }

    /// filepath.WalkDir order (depth first, names in byte order), without
    /// recursion so a deep tree cannot exhaust the stack. Stops when every
    /// group has matched or the scan is cancelled.
    fn walk(&mut self) {
        let root = self.policy.root;
        let mut stack = match fs::symlink_metadata(root) {
            Err(_) => return self.unreadable(root),
            Ok(m) if m.is_dir() => self.list(root).into_iter().collect::<Vec<_>>(),
            Ok(_) => vec![vec![(root.to_path_buf(), false)].into_iter()],
        };
        while let Some(top) = stack.last_mut() {
            let Some((path, is_dir)) = top.next() else {
                stack.pop();
                continue;
            };
            if cancel::requested() {
                return;
            }
            if is_dir {
                if !self.policy.skip_search_dir(&path) {
                    stack.extend(self.list(&path));
                }
                continue;
            }
            let name = path.file_name().map_or(&b""[..], |n| n.as_encoded_bytes());
            let ext = name
                .iter()
                .rposition(|&b| b == b'.')
                .map_or(&b""[..], |i| &name[i..]);
            if !SOURCE_EXTENSIONS.iter().any(|e| e.as_bytes() == ext)
                || self.policy.skip_file(&path)
            {
                continue;
            }
            if let Some(content) = self.read(&path, false) {
                self.match_file(&path, &content);
                if self.done() {
                    return;
                }
            }
        }
    }
}
