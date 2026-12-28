use super::robots_txt::{production_indexing, robots_blocks_everything};
use super::sitemap::find_project_path;
use super::wellknown::{ads_txt, humans_txt};
use super::wellknown::{
    parent_base_urls, valid_ads_txt, valid_llms_txt, valid_plain_text, valid_robots_txt,
    valid_sitemap, Answer, Live, LiveFile, ADS_TXT, LLMS_TXT, ROBOTS_TXT, SITEMAP,
};
use super::{llms_txt, robots_txt, sitemap, CheckResult, Context, Severity, Site};
use crate::engine::config::{AdsTxtConfig, HumansTxtConfig, LaunchkitConfig, OptIn};
use crate::engine::http::tests::{reply, serve};
use crate::engine::http::{Client, TIMEOUT};
use crate::engine::page::{Homepages, Page, PageFetch, ProbeCache};
use crate::engine::walk::Tracked;
use std::io::Write;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use ureq::http::{HeaderMap, HeaderValue};

const GOOD_ROBOTS: &str = "User-agent: *\nAllow: /\nSitemap: https://example.com/sitemap.xml\n";
const GOOD_SITEMAP: &str = r#"<?xml version="1.0"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9"><url><loc>https://example.com/</loc></url></urlset>"#;
const GOOD_LLMS: &str = "# Example\n\n> A site.\n\n- [Docs](https://example.com/docs)\n";
const HUMANS: &str = "/* TEAM */\nDeveloper: Someone\n";

type Run = fn(&Context) -> CheckResult;
const CORE: [(&str, Run); 3] = [
    ("robots_txt", robots_txt::run),
    ("sitemap", sitemap::run),
    ("llms_txt", llms_txt::run),
];
const ALL: [(&str, Run); 5] = [
    ("robots_txt", robots_txt::run),
    ("sitemap", sitemap::run),
    ("llms_txt", llms_txt::run),
    ("ads_txt", ads_txt),
    ("humans_txt", humans_txt),
];

struct Project {
    dir: TempDir,
    config: LaunchkitConfig,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Project {
        let dir = tempfile::tempdir().unwrap();
        for (rel, body) in files {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        let mut config = LaunchkitConfig {
            stack: "unknown".into(),
            ..LaunchkitConfig::default()
        };
        config.checks.ads_txt = OptIn::Enabled(AdsTxtConfig);
        config.checks.humans_txt = OptIn::Enabled(HumansTxtConfig);
        Project { dir, config }
    }

    fn production(mut self, url: &str) -> Project {
        self.config.urls.production = url.into();
        self
    }

    fn staging(mut self, url: &str) -> Project {
        self.config.urls.staging = url.into();
        self
    }

    fn stack(mut self, stack: &str) -> Project {
        self.config.stack = stack.into();
        self
    }

    fn ctx(&self) -> Context<'_> {
        Context {
            root: self.dir.path(),
            config: &self.config,
            tracked: Tracked::default(),
        }
    }

    fn run(&self, run: Run) -> CheckResult {
        run(&self.ctx())
    }
}

/// Serves `files` as (path, content type, body) and a plain 404 for
/// anything else.
fn files_server(files: &[(&str, &str, &str)]) -> String {
    let files: Vec<(String, String, String)> = files
        .iter()
        .map(|(p, t, b)| (p.to_string(), t.to_string(), b.to_string()))
        .collect();
    url(serve(move |path, s| {
        match files.iter().find(|(p, _, _)| p == path) {
            Some((_, kind, body)) => reply(s, "200 OK", &format!("Content-Type: {kind}\r\n"), body),
            None => reply(
                s,
                "404 Not Found",
                "Content-Type: text/plain\r\n",
                "404 page not found\n",
            ),
        }
    }))
}

fn status_server(status: &'static str) -> String {
    url(serve(move |_, s| {
        reply(s, status, "Content-Type: text/html\r\n", "<html>no</html>")
    }))
}

/// A host that closes every connection without answering. It keeps its
/// port, so a server another test starts cannot take it over.
fn dead_server() -> String {
    url(serve(|_, _| {}))
}

fn url(addr: SocketAddr) -> String {
    format!("http://{addr}")
}

fn summary(r: &CheckResult) -> (bool, bool, Severity, &str) {
    (r.passed, r.inconclusive, r.severity, r.message.as_str())
}

#[test]
fn a_200_that_is_not_the_file_is_a_miss() {
    let bodies = [
        ("text/plain", "Not Found"),
        ("application/json", r#"{"error":"not found"}"#),
        (
            "application/octet-stream",
            "<!-- build 42 -->\n<!doctype html><html><body>App</body></html>",
        ),
        (
            "text/plain",
            "\u{feff}<!DOCTYPE html><html><body>App</body></html>",
        ),
        ("text/html; charset=utf-8", "<html><body>App</body></html>"),
        ("text/plain", "  \n "),
        ("text/plain", "ok"),
        ("text/plain", "Error: no such file"),
        ("application/octet-stream", r#"{"status":404}"#),
    ];
    for (kind, body) in bodies {
        let site = files_server(&[
            ("/robots.txt", kind, body),
            ("/sitemap.xml", kind, body),
            ("/llms.txt", kind, body),
            ("/", "text/html", "<html></html>"),
        ]);
        let project = Project::new(&[]).production(&site);
        for (id, run) in CORE {
            let r = project.run(run);
            let name = r.title;
            assert_eq!(
                summary(&r),
                (
                    false,
                    false,
                    Severity::Warn,
                    format!("{name} not found").as_str()
                ),
                "{id} with {body:?}"
            );
        }
    }
}

#[test]
fn every_file_served_live_passes() {
    let site = files_server(&[
        (
            "/robots.txt",
            "text/plain",
            &format!("\u{feff}{GOOD_ROBOTS}"),
        ),
        (
            "/sitemap-index.xml",
            "application/xml",
            r#"<sitemapindex xmlns="http://www.sitemaps.org/schemas/sitemap/0.9"></sitemapindex>"#,
        ),
        ("/llms.txt", "text/plain; charset=utf-8", GOOD_LLMS),
        (
            "/ads.txt",
            "text/plain",
            "google.com, pub-0000000000000000, DIRECT, f08c47fec0942fa0\n",
        ),
        ("/humans.txt", "text/plain", HUMANS),
        ("/", "text/html", "<html></html>"),
    ]);
    let project = Project::new(&[]).production(&site);
    let served = |path: &str| format!("{} served at {site}{path}", &path[1..]);
    let messages: Vec<_> = ALL
        .iter()
        .map(|(_, run)| project.run(*run).message)
        .collect();
    assert_eq!(
        messages,
        [
            served("/robots.txt"),
            format!("sitemap.xml served at {site}/sitemap-index.xml"),
            served("/llms.txt"),
            served("/ads.txt"),
            served("/humans.txt"),
        ]
    );
}

#[test]
fn a_host_that_refuses_the_scan_is_inconclusive_for_ads_and_humans() {
    let project = Project::new(&[]).production(&status_server("403 Forbidden"));
    for (run, name) in [(ads_txt as Run, "ads.txt"), (humans_txt, "humans.txt")] {
        let r = project.run(run);
        assert_eq!(
            summary(&r),
            (
                false,
                true,
                Severity::Warn,
                format!(
                    "Could not verify {name}: prod: blocked (HTTP 403), and not found in source"
                )
                .as_str()
            )
        );
        assert_eq!(
            r.suggestions,
            ["Run the scan again once the site answers, or from a network the site does not block"]
        );
    }
}

#[test]
fn a_static_file_the_site_does_not_serve_is_the_finding() {
    let site = files_server(&[("/", "text/html", "<html></html>")]);
    let project = Project::new(&[
        ("dist/robots.txt", GOOD_ROBOTS),
        ("public/sitemap.xml", GOOD_SITEMAP),
    ])
    .production(&site);
    let r = project.run(robots_txt::run);
    let message = format!(
        "robots.txt found at dist/robots.txt but not served at {site}/robots.txt (HTTP 404)"
    );
    assert_eq!(
        summary(&r),
        (false, false, Severity::Warn, message.as_str())
    );
    assert_eq!(
        r.suggestions,
        ["Deploy the file, or check that the web server serves that directory at the site root"]
    );
    let message = format!(
        "sitemap.xml found at public/sitemap.xml but not served at {site}/sitemap.xml (HTTP 404)"
    );
    assert_eq!(project.run(sitemap::run).message, message);
}

#[test]
fn a_static_file_passes_offline_on_a_blocked_host_and_when_served() {
    let files = [("public/robots.txt", GOOD_ROBOTS)];
    let found = (
        true,
        false,
        Severity::Info,
        "robots.txt found at public/robots.txt",
    );
    assert_eq!(summary(&Project::new(&files).run(robots_txt::run)), found);
    let blocked = Project::new(&files).production(&status_server("403 Forbidden"));
    assert_eq!(summary(&blocked.run(robots_txt::run)), found);
    let site = files_server(&[
        ("/robots.txt", "text/plain", GOOD_ROBOTS),
        ("/", "text/html", "<html></html>"),
    ]);
    let served = Project::new(&files).production(&site);
    assert_eq!(summary(&served.run(robots_txt::run)), found);
}

#[test]
fn generating_source_passes_without_a_probe_hit() {
    let site = files_server(&[("/", "text/html", "<html></html>")]);
    let project = Project::new(&[(
        "app/robots.ts",
        "export default function robots() { return { rules: [] } }",
    )])
    .production(&site);
    let r = project.run(robots_txt::run);
    assert_eq!(
        summary(&r),
        (
            true,
            false,
            Severity::Info,
            "robots.txt generated via app/robots.ts"
        )
    );
}

#[test]
fn a_static_file_must_be_that_kind_of_file() {
    let project = Project::new(&[
        (
            "dist/sitemap.xml",
            "<!doctype html><html><body>Not a sitemap</body></html>",
        ),
        ("dist/robots.txt", "<html><body>404</body></html>"),
    ]);
    assert_eq!(
        project.run(sitemap::run).message,
        "sitemap.xml not found (dist/sitemap.xml exists but is not a sitemap.xml file)"
    );
    let r = project.run(robots_txt::run);
    assert_eq!(
        summary(&r),
        (
            false,
            false,
            Severity::Warn,
            "robots.txt not found (dist/robots.txt exists but is not a robots.txt file)"
        )
    );
    assert_eq!(
        r.suggestions,
        [
            "Add robots.txt to public/ directory",
            "Include Sitemap directive pointing to sitemap.xml"
        ]
    );
}

#[test]
fn the_first_valid_copy_wins_and_the_first_rejected_one_is_named() {
    let project = Project::new(&[
        ("public/robots.txt", "Not Found"),
        ("static/robots.txt", "{}"),
        ("apps/web/public/.well-known/robots.txt", GOOD_ROBOTS),
        ("apps/a/static/llms.txt", GOOD_LLMS),
        ("public/.well-known/llms.txt", "Not Found"),
    ]);
    assert_eq!(
        ROBOTS_TXT.find_static(project.dir.path()),
        (
            Some("apps/web/public/.well-known/robots.txt".into()),
            Some("public/robots.txt".into())
        )
    );
    assert_eq!(
        LLMS_TXT.find_static(project.dir.path()),
        (
            Some("apps/a/static/llms.txt".into()),
            Some("public/.well-known/llms.txt".into())
        )
    );
}

type Validator = fn(&[u8]) -> bool;

#[test]
fn validators_tell_each_file_from_an_error_page() {
    let valid: [(Validator, &str); 10] = [
        (valid_robots_txt, "User-agent: *\nDisallow:\n"),
        (valid_robots_txt, "# nothing to block\n"),
        (valid_robots_txt, "sitemap: https://example.com/sitemap.xml"),
        (valid_sitemap, GOOD_SITEMAP),
        (
            valid_sitemap,
            r#"<rss version="2.0"><channel></channel></rss>"#,
        ),
        (valid_llms_txt, GOOD_LLMS),
        (valid_ads_txt, "# ads.txt\ngoogle.com, pub-1, DIRECT\n"),
        (valid_ads_txt, "contact=ads@example.com\n"),
        (valid_ads_txt, "# no authorized sellers\n"),
        (valid_plain_text, "/* TEAM */\nSomeone\n"),
    ];
    for (valid, body) in valid {
        assert!(valid(body.as_bytes()), "{body:?} should be valid");
    }
    assert!(valid_sitemap(b"\x1f\x8b\x08\x00binary"));
    let invalid: [(Validator, &str); 10] = [
        (valid_robots_txt, "Not Found"),
        (valid_robots_txt, r#"{"error":"not found"}"#),
        (valid_sitemap, "Not Found"),
        (valid_sitemap, "<html><body></body></html>"),
        (valid_llms_txt, "Not Found"),
        (valid_llms_txt, r#"{"error":"not found"}"#),
        (valid_llms_txt, "<p>hi</p>"),
        (valid_ads_txt, "Not Found"),
        (valid_ads_txt, "just some words"),
        (valid_plain_text, "404 page not found"),
    ];
    for (valid, body) in invalid {
        assert!(!valid(body.as_bytes()), "{body:?} should be rejected");
    }
}

#[test]
fn json_is_not_plain_text_up_to_ten_thousand_levels_deep() {
    let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let cases = [
        (nested(10_000), false),
        (nested(10_001), true),
        (r#"{"aé": [1, -2.5e3, true, null, "\x"]}"#.into(), true),
        (r#"{"aé": [1, -2.5e3, true, null, "x"]}"#.into(), false),
        ("01".into(), true),
        ("-0.5E+2".into(), false),
        (r#""\ud800""#.into(), false),
        ("{\"a\" 1}".into(), true),
        ("[1,]".into(), true),
        ("\"tab\there\"".into(), true),
        ("nul".into(), true),
    ];
    for (body, plain) in cases {
        assert_eq!(valid_plain_text(body.as_bytes()), plain, "{body:.40}");
    }
    assert!(!valid_plain_text(b"\"\xff\xfe raw bytes in a string\""));
}

#[test]
fn production_that_refuses_indexing_fails_robots() {
    let homepage = |html: &str, header: Option<&str>| {
        let mut headers = HeaderMap::new();
        if let Some(value) = header {
            headers.insert("x-robots-tag", HeaderValue::from_str(value).unwrap());
        }
        Page {
            html: html.into(),
            fetch: PageFetch {
                url: "https://example.com/".into(),
                status: 200,
                headers,
            },
        }
    };
    let pass = || ROBOTS_TXT.pass("robots.txt served at https://example.com/robots.txt".into());
    let live = |body: &str| LiveFile {
        state: Live::Served("https://example.com/robots.txt".into()),
        production: Some(("https://example.com/robots.txt".into(), body.into())),
    };
    let none = LiveFile {
        state: Live::NoSite,
        production: None,
    };

    let r = production_indexing(
        pass(),
        &live("User-agent: *\nDisallow: /\n"),
        &homepage("<html></html>", None),
    );
    assert_eq!(
        summary(&r),
        (
            false,
            false,
            Severity::Warn,
            "Robots.txt at https://example.com/robots.txt tells all crawlers to stay out (Disallow: / for User-agent: *)"
        )
    );
    assert_eq!(
        r.suggestions,
        ["Remove the Disallow: / rule from production's robots.txt"]
    );

    let meta = homepage(
        r#"<html><head><META NAME="Robots" CONTENT="NOINDEX, nofollow"></head></html>"#,
        None,
    );
    let r = production_indexing(pass(), &live(GOOD_ROBOTS), &meta);
    assert_eq!(
        r.message,
        "The production homepage is marked noindex (meta robots)"
    );

    let header = homepage("<html></html>", Some("googlebot: noindex"));
    let r = production_indexing(pass(), &live(GOOD_ROBOTS), &header);
    assert_eq!(
        r.message,
        "The production homepage is marked noindex (X-Robots-Tag header)"
    );

    let settings = homepage(
        "<html></html>",
        Some("max-image-preview:none, max-snippet:-1"),
    );
    assert!(production_indexing(pass(), &live(GOOD_ROBOTS), &settings).passed);

    let googlebot = homepage(r#"<meta name="googlebot" content="none">"#, None);
    let missing = ROBOTS_TXT.result(false, "robots.txt not found".into(), &["Add it"]);
    let r = production_indexing(missing, &none, &googlebot);
    assert_eq!(
        r.message,
        "robots.txt not found; the production homepage is marked noindex (meta googlebot)"
    );
    assert_eq!(
        r.suggestions,
        [
            "Add it",
            "Remove noindex from production so search engines can index the site"
        ]
    );
}

#[test]
fn a_local_or_missing_production_url_is_left_alone() {
    let site = url(serve(|path, s| match path {
        "/robots.txt" => reply(
            s,
            "200 OK",
            "Content-Type: text/plain\r\n",
            "User-agent: *\nDisallow: /\n",
        ),
        _ => reply(
            s,
            "200 OK",
            "Content-Type: text/html\r\nX-Robots-Tag: noindex\r\n",
            r#"<meta name="robots" content="noindex">"#,
        ),
    }));
    let served = format!("robots.txt served at {site}/robots.txt");
    let local = Project::new(&[]).production(&site);
    assert_eq!(
        summary(&local.run(robots_txt::run)),
        (true, false, Severity::Info, served.as_str())
    );
    let staging = Project::new(&[]).staging(&site);
    assert_eq!(
        summary(&staging.run(robots_txt::run)),
        (true, false, Severity::Info, served.as_str())
    );
}

#[test]
fn robots_that_block_every_crawler() {
    let blocks = [
        "User-agent: *\nDisallow: /\n",
        "user-agent: *\r\ndisallow: /  # staging\r\n",
        "User-agent: Googlebot\nUser-agent: *\nDisallow: /\n",
        "User-agent: Bingbot\nDisallow:\n\nUser-agent: *\nDisallow: /\n",
        "\u{feff}User-agent: *\nDisallow: /\n",
    ];
    for body in blocks {
        assert!(robots_blocks_everything(body.as_bytes()), "{body:?}");
    }
    let open = [
        "User-agent: *\nDisallow:\n",
        "User-agent: *\nDisallow: /admin\n",
        "User-agent: *\nDisallow: /\nAllow: /public\n",
        "User-agent: GPTBot\nDisallow: /\n\nUser-agent: *\nAllow: /\n",
        "# Disallow: /\nUser-agent: *\nAllow: /\n",
        "Disallow: /\nUser-agent: *\n",
    ];
    for body in open {
        assert!(!robots_blocks_everything(body.as_bytes()), "{body:?}");
    }
}

#[test]
fn a_text_file_next_to_a_varying_html_catch_all_is_served() {
    let n = Arc::new(AtomicUsize::new(0));
    let site = url(serve(move |path, s| match path {
        "/llms.txt" => reply(s, "200 OK", "Content-Type: text/plain\r\n", GOOD_LLMS),
        "/humans.txt" => reply(s, "200 OK", "Content-Type: text/plain\r\n", HUMANS),
        _ => {
            let k = n.fetch_add(1, Ordering::SeqCst);
            let body = format!("<!doctype html><html><body><p>request {k}</p></body></html>");
            reply(
                s,
                "200 OK",
                "Content-Type: text/html; charset=UTF-8\r\n",
                &body,
            )
        }
    }));
    let project = Project::new(&[]).production(&site);
    let shell = project
        .ctx()
        .site()
        .probes
        .catch_all(&project.ctx().site().client, &site);
    assert!(shell.unstable && shell.html, "{shell:?}");
    assert_eq!(
        project.run(llms_txt::run).message,
        format!("llms.txt served at {site}/llms.txt")
    );
    assert_eq!(
        project.run(humans_txt).message,
        format!("humans.txt served at {site}/humans.txt")
    );
}

#[test]
fn a_varying_text_catch_all_is_not_a_file() {
    let n = Arc::new(AtomicUsize::new(0));
    let site = url(serve(move |_, s| {
        let k = n.fetch_add(1, Ordering::SeqCst);
        let body = format!("# Page {k}\n\n> Generated for everything\n");
        reply(s, "200 OK", "Content-Type: text/plain\r\n", &body)
    }));
    let project = Project::new(&[]).production(&site);
    assert_eq!(project.run(llms_txt::run).message, "llms.txt not found");
    assert_eq!(project.run(humans_txt).message, "humans.txt not found");
}

#[test]
fn a_stable_text_catch_all_is_not_an_llms_txt() {
    let site = url(serve(|_, s| {
        reply(
            s,
            "200 OK",
            "Content-Type: text/plain\r\n",
            "# Shell\n\nThe same answer for every path.\n",
        )
    }));
    let project = Project::new(&[]).production(&site);
    assert_eq!(project.run(llms_txt::run).message, "llms.txt not found");
}

#[test]
fn sitemap_endpoints_outside_the_app_router() {
    let cases = [
        ("pages/sitemap.xml.js", true),
        ("src/pages/sitemap.xml.tsx", true),
        ("src/pages/sitemap.xml.ts", true),
        ("src/pages/sitemap-index.xml.js", true),
        ("src/routes/sitemap.xml/+server.js", true),
        ("src/routes/(marketing)/sitemap.xml/+server.ts", true),
        ("app/routes/(seo)/sitemap[.]xml.tsx", true),
        ("pages/about.js", false),
        ("src/pages/components/SitemapLink.tsx", false),
        ("src/routes/api/+server.ts", false),
    ];
    for (file, pass) in cases {
        let r = Project::new(&[(file, "export {}\n")]).run(sitemap::run);
        let want = if pass {
            format!("sitemap.xml generated via {file}")
        } else {
            "sitemap.xml not found".into()
        };
        assert_eq!((r.passed, r.message), (pass, want), "{file}");
    }
}

#[test]
fn the_tree_walk_takes_the_first_match_in_name_order_and_skips_dependencies() {
    let project = Project::new(&[
        ("app/b/robots.ts", "x"),
        ("app/a/z/robots.js", "x"),
        ("app/a/robots.txt/route.ts", "x"),
        ("app/node_modules/robots.ts", "x"),
        ("src/app/.git/llms/route.ts", "x"),
        ("src/app/LLMS/Route.TS", "x"),
    ]);
    assert_eq!(
        project.run(robots_txt::run).message,
        "robots.txt generated via app/a/robots.txt/route.ts"
    );
    assert_eq!(
        project.run(llms_txt::run).message,
        "llms.txt generated via src/app/LLMS/Route.TS"
    );
}

#[test]
fn staging_that_lacks_the_file_falls_through_to_production() {
    let staging = url(serve(|_, s| {
        reply(
            s,
            "404 Not Found",
            "Content-Type: text/plain\r\n",
            "not found",
        )
    }));
    let html_404 = |s: &mut std::net::TcpStream| {
        reply(
            s,
            "404 Not Found",
            "Content-Type: text/html\r\n",
            "<!doctype html><html><body>Custom 404</body></html>",
        )
    };
    let production = url(serve(move |path, s| match path {
        "/sitemap.xml" => reply(
            s,
            "200 OK",
            "Content-Type: application/xml\r\n",
            "<urlset></urlset>",
        ),
        "/robots.txt" => reply(
            s,
            "200 OK",
            "Content-Type: text/plain\r\n",
            "User-agent: *\n",
        ),
        _ => html_404(s),
    }));
    let project = Project::new(&[]).staging(&staging).production(&production);
    assert_eq!(
        project.run(sitemap::run).message,
        format!("sitemap.xml served at {production}/sitemap.xml")
    );
    assert_eq!(
        project.run(robots_txt::run).message,
        format!("robots.txt served at {production}/robots.txt")
    );
}

#[test]
fn parent_domains_stop_at_the_registrable_domain() {
    let cases: [(&str, &[&str]); 13] = [
        ("https://app.example.com", &["https://example.com"]),
        ("https://www.example.com", &["https://example.com"]),
        ("https://example.com", &[]),
        (
            "https://a.b.example.com",
            &["https://b.example.com", "https://example.com"],
        ),
        ("https://app.example.co.uk", &["https://example.co.uk"]),
        ("https://example.co.uk", &[]),
        ("https://shop.example.com.au", &["https://example.com.au"]),
        ("http://192.168.1.5:3000", &[]),
        ("http://127.0.0.1:8080", &[]),
        ("http://[::1]:8080", &[]),
        ("https://localhost:3000", &[]),
        ("", &[]),
        ("//app.example.com", &["https://example.com"]),
    ];
    for (input, want) in cases {
        assert_eq!(parent_base_urls(input), want, "{input}");
    }
}

#[test]
fn one_request_for_a_file_judges_the_body_not_the_status() {
    let serve_one = |status: &'static str, kind: &'static str, body: &'static str| {
        url(serve(move |_, s| {
            reply(s, status, &format!("Content-Type: {kind}\r\n"), body)
        }))
    };
    let fetch = |file: &super::wellknown::WellKnownFile, base: &str, path: &str| {
        let project = Project::new(&[]).production(base);
        let ctx = project.ctx();
        let site = ctx.site();
        match file.fetch(&ctx, &site, Instant::now() + TIMEOUT, base, path) {
            Answer::Served { url, .. } => Ok(url),
            Answer::Miss(note) | Answer::Unusable(note) => Err(note),
        }
    };
    let robots = serve_one("200 OK", "text/plain", "User-agent: *\nDisallow:\n");
    assert_eq!(
        fetch(&ROBOTS_TXT, &robots, "/robots.txt"),
        Ok(format!("{robots}/robots.txt"))
    );
    let xml = serve_one("200 OK", "application/xml", "<urlset></urlset>");
    assert_eq!(
        fetch(&SITEMAP, &xml, "/sitemap.xml"),
        Ok(format!("{xml}/sitemap.xml"))
    );
    let shell = serve_one("200 OK", "text/html", "<html><body>SPA shell</body></html>");
    assert_eq!(
        fetch(&ROBOTS_TXT, &shell, "/robots.txt"),
        Err(format!(
            "{shell}/robots.txt (answered, but not with a robots.txt file)"
        ))
    );
    let doctype = serve_one(
        "200 OK",
        "text/plain",
        "<!DOCTYPE html>\n<html><body>x</body></html>",
    );
    assert!(fetch(&ROBOTS_TXT, &doctype, "/robots.txt").is_err());
    let blank = serve_one("200 OK", "text/plain", "   \n  ");
    assert!(fetch(&ROBOTS_TXT, &blank, "/robots.txt").is_err());
    let missing = serve_one("404 Not Found", "text/plain", "not found");
    assert_eq!(
        fetch(&ROBOTS_TXT, &missing, "/robots.txt"),
        Err(format!("{missing}/robots.txt (HTTP 404)"))
    );
    let failing = serve_one("502 Bad Gateway", "text/plain", "");
    assert_eq!(
        fetch(&ROBOTS_TXT, &failing, "/robots.txt"),
        Err("server error (HTTP 502)".into())
    );
    assert_eq!(
        fetch(&ROBOTS_TXT, "", "/robots.txt"),
        Err("unreachable".into())
    );
    let ads = serve_one("200 OK", "text/plain", "ok");
    assert_eq!(
        fetch(&ADS_TXT, &format!("{ads}/"), "/ads.txt").unwrap_err(),
        format!("{ads}/ads.txt (answered, but not with a ads.txt file)")
    );
}

#[test]
fn a_body_past_the_response_cap_is_judged_on_what_was_read() {
    let big = format!("User-agent: *\n{}", "#".repeat(6 << 20));
    let site = url(serve(move |_, s| {
        reply(s, "200 OK", "Content-Type: text/plain\r\n", &big)
    }));
    let r = Project::new(&[]).production(&site).run(robots_txt::run);
    assert_eq!(r.message, format!("robots.txt served at {site}/robots.txt"));
}

#[test]
fn probes_go_staging_first_once_per_host_skipping_hosts_found_down() {
    let up = files_server(&[("/", "text/html", "<html></html>")]);
    let other = files_server(&[("/", "text/html", "<html></html>")]);
    let down = dead_server();
    let bases = |staging: &str, production: &str| {
        let project = Project::new(&[]).staging(staging).production(production);
        let ctx = project.ctx();
        ctx.probe_base_urls(&ctx.site())
    };
    assert_eq!(
        bases(&format!("{up}/"), &other),
        [up.clone(), other.clone()]
    );
    assert_eq!(bases("", &up), [up.as_str()]);
    assert_eq!(bases("", ""), Vec::<String>::new());
    assert_eq!(bases(&up, &format!("{up}/")), [up.as_str()]);
    assert_eq!(bases(&down, &up), [up.as_str()]);
}

#[test]
fn a_star_segment_finds_the_real_path() {
    let project = Project::new(&[
        ("lib/myapp_web/controllers/sitemap_controller.ex", "x"),
        ("handlers/sitemap.go", "x"),
        ("lib/a.ex", "x"),
    ]);
    let root = project.dir.path();
    let find = |pattern| find_project_path(root, pattern);
    assert_eq!(
        find("handlers/sitemap.go"),
        Some("handlers/sitemap.go".into())
    );
    assert_eq!(find("handlers/nope.go"), None);
    assert_eq!(
        find("lib/*/controllers/sitemap_controller.ex"),
        Some("lib/myapp_web/controllers/sitemap_controller.ex".into())
    );
    assert_eq!(find("lib/*/services/nothing.ex"), None);
    assert_eq!(find("lib/*/sitemap_controller.ex"), None);
    let r = Project::new(&[(
        "lib/myapp_web/controllers/sitemap_controller.ex",
        "defmodule X do\nend\n",
    )])
    .stack("elixir")
    .run(sitemap::run);
    assert_eq!(
        (r.passed, r.message.as_str()),
        (
            true,
            "sitemap.xml generated via lib/myapp_web/controllers/sitemap_controller.ex"
        )
    );
}

#[test]
fn sitemap_dependencies_count_by_package_name() {
    let cases: [(&str, &str, &str, Option<&str>); 18] = [
        ("go", "config.yaml", "server:\n  port: 8080\n", None),
        (
            "hugo",
            "config.yaml",
            "baseURL: https://x\n",
            Some("sitemap.xml generated by Hugo (built-in)"),
        ),
        (
            "unknown",
            "hugo.toml",
            "baseURL = 'x'\n",
            Some("sitemap.xml generated by Hugo (built-in)"),
        ),
        (
            "node",
            "package.json",
            r#"{"description": "TODO: add a sitemap", "dependencies": {}}"#,
            None,
        ),
        (
            "next",
            "package.json",
            r#"{"devDependencies": {"next-sitemap": "^4"}}"#,
            Some("Sitemap generation configured via npm package"),
        ),
        (
            "node",
            "package.json",
            r#"{"dependencies": {"@nuxtjs/sitemap": "^5"}}"#,
            Some("Sitemap generation configured via npm package"),
        ),
        (
            "node",
            "package.json",
            r#"{"DevDependencies": {"Next-Sitemap": "^4"}}"#,
            Some("Sitemap generation configured via npm package"),
        ),
        (
            "node",
            "package.json",
            r#"{"dependencies": {"next-sitemap": "^4"}, "dependencies": null}"#,
            None,
        ),
        (
            "node",
            "package.json",
            r#"{"dependencies": {"next-sitemap": "^4"}, "devDependencies": []}"#,
            None,
        ),
        (
            "node",
            "package.json",
            r#"{"version": 1e400, "dependencies": {"next-sitemap": "^4"}}"#,
            Some("Sitemap generation configured via npm package"),
        ),
        (
            "rails",
            "Gemfile",
            "# gem 'sitemap_generator'\ngem 'rails'\n",
            None,
        ),
        (
            "rails",
            "Gemfile",
            "gem 'rails'\ngem \"sitemap_generator\"\n",
            Some("Sitemap generation configured via Ruby gem"),
        ),
        (
            "laravel",
            "composer.json",
            r#"{"description": "sitemap coming soon", "require": {}}"#,
            None,
        ),
        (
            "laravel",
            "composer.json",
            r#"{"require": {"spatie/laravel-sitemap": "^7"}}"#,
            Some("Sitemap generation configured via Composer package"),
        ),
        (
            "django",
            "requirements.txt",
            "# sitemap later\ndjango==5.0\n",
            None,
        ),
        (
            "django",
            "requirements.txt",
            "django==5.0\ndjango-sitemap>=1.0\n",
            Some("Sitemap generation configured via Python package"),
        ),
        (
            "nuxt",
            "nuxt.config.ts",
            "export default {\n  // modules: ['@nuxtjs/sitemap'],\n}\n",
            None,
        ),
        (
            "nuxt",
            "nuxt.config.ts",
            "export default { modules: ['@nuxtjs/sitemap'] }\n",
            Some("sitemap.xml generated via Nuxt sitemap module"),
        ),
    ];
    for (stack, file, body, want) in cases {
        let r = Project::new(&[(file, body)]).stack(stack).run(sitemap::run);
        assert_eq!(
            (r.passed, r.message.as_str()),
            (want.is_some(), want.unwrap_or("sitemap.xml not found")),
            "{stack} {file} {body}"
        );
    }
}

#[test]
fn a_host_that_does_not_answer_is_inconclusive_and_names_why() {
    let blocked = url(serve(|_, s| {
        reply(
            s,
            "403 Forbidden",
            "Content-Type: text/html\r\n",
            "<html><body>Attention required</body></html>",
        )
    }));
    let failing = url(serve(|_, s| reply(s, "503 Service Unavailable", "", "")));
    for (site, why) in [
        (blocked, "prod: blocked (HTTP 403)"),
        (failing, "prod: server error (HTTP 503)"),
        (dead_server(), "prod: unreachable"),
    ] {
        let project = Project::new(&[]).production(&site);
        for (id, run) in ALL {
            let r = project.run(run);
            let want = format!(
                "Could not verify {}: {why}, and not found in source",
                r.title
            );
            assert_eq!(
                summary(&r),
                (false, true, Severity::Warn, want.as_str()),
                "{id}"
            );
        }
    }
}

#[test]
fn a_host_that_answers_still_reports_misses() {
    let site = url(serve(|_, s| {
        reply(
            s,
            "404 Not Found",
            "Content-Type: text/plain\r\n",
            "not found",
        )
    }));
    let project = Project::new(&[]).production(&site);
    for (id, run) in ALL {
        let r = project.run(run);
        assert_eq!(
            (r.passed, r.inconclusive),
            (false, false),
            "{id}: {}",
            r.message
        );
    }
}

#[test]
fn ads_and_humans_are_skipped_unless_enabled() {
    let mut project = Project::new(&[("public/ads.txt", "a, b, c\n")]);
    project.config.checks.ads_txt = OptIn::Disabled(AdsTxtConfig);
    project.config.checks.humans_txt = OptIn::Absent;
    for (run, name) in [(ads_txt as Run, "ads.txt"), (humans_txt, "humans.txt")] {
        let r = project.run(run);
        assert_eq!(
            (r.skipped, summary(&r)),
            (
                true,
                (
                    false,
                    false,
                    Severity::Info,
                    format!("{name} check not enabled").as_str()
                )
            )
        );
    }
}

#[test]
fn source_detection_ignores_what_it_cannot_read() {
    let project = Project::new(&[("public/robots.txt", "User-agent: *\n")]);
    #[cfg(unix)]
    {
        let root: &std::path::Path = project.dir.path();
        std::fs::create_dir_all(root.join("static")).unwrap();
        std::os::unix::fs::symlink("../public/robots.txt", root.join("static/sitemap.xml"))
            .unwrap();
        assert_eq!(SITEMAP.find_static(root), (None, None));
    }
    assert_eq!(
        project.run(robots_txt::run).message,
        "robots.txt found at public/robots.txt"
    );
}

#[test]
fn a_host_that_stalls_every_path_costs_one_timeout() {
    let site = url(serve(|path, s| {
        if path == "/" {
            return reply(s, "200 OK", "Content-Type: text/html\r\n", "<html></html>");
        }
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\n");
        for _ in 0..40 {
            if s.write_all(b"U").is_err() {
                return;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }));
    let project = Project::new(&[]).production(&site);
    let started = Instant::now();
    let r = project.run(sitemap::run);
    let took = started.elapsed();
    assert_eq!(
        summary(&r),
        (
            false,
            true,
            Severity::Warn,
            "Could not verify sitemap.xml: prod: unreachable, and not found in source"
        )
    );
    assert!(took < TIMEOUT + Duration::from_secs(5), "took {took:?}");
}

#[test]
fn a_public_base_cannot_redirect_a_probe_to_the_local_site() {
    let local = serve(|_, s| reply(s, "200 OK", "Content-Type: text/plain\r\n", GOOD_ROBOTS));
    let target = url(local);
    let public =
        serve(move |path, s| reply(s, "302 Found", &format!("Location: {target}{path}\r\n"), ""));
    let (local_addr, public_addr) = (local.to_string(), public.to_string());
    let project = Project::new(&[]).production(&url(local));
    let ctx = project.ctx();
    // The public client may reach the redirecting host, standing in for a
    // host on the internet; only the scan client may reach the local site.
    let site = Site {
        client: Client::new(TIMEOUT, &[local_addr, public_addr.clone()]),
        public: Client::new(TIMEOUT, &[public_addr]),
        local: vec![url(local)],
        homepages: Homepages::default(),
        probes: ProbeCache::default(),
    };
    let fetch = |base: &str| match ROBOTS_TXT.fetch(
        &ctx,
        &site,
        Instant::now() + TIMEOUT,
        base,
        "/robots.txt",
    ) {
        Answer::Served { url, .. } => Ok(url),
        Answer::Miss(note) | Answer::Unusable(note) => Err(note),
    };
    assert_eq!(fetch(&url(public)), Err("unreachable".to_string()));
    assert_eq!(fetch(&url(local)), Ok(format!("{}/robots.txt", url(local))));
}

#[test]
fn a_host_that_never_answers_costs_each_check_one_timeout() {
    let runs: Vec<_> = ALL
        .into_iter()
        .map(|(id, run)| {
            thread::spawn(move || {
                let site = url(serve(|path, s| match path {
                    "/" => reply(s, "200 OK", "Content-Type: text/html\r\n", "<html></html>"),
                    "/llms.txt" => {
                        thread::sleep(Duration::from_secs(3));
                        reply(s, "200 OK", "Content-Type: text/plain\r\n", GOOD_LLMS);
                    }
                    _ => thread::sleep(Duration::from_secs(60)),
                }));
                let project = Project::new(&[]).production(&site);
                let started = Instant::now();
                let r = project.run(run);
                (id, r.message, started.elapsed())
            })
        })
        .collect();
    for handle in runs {
        let (id, message, took) = handle.join().unwrap();
        assert!(
            took > Duration::from_secs(9) && took < Duration::from_secs(12),
            "{id} took {took:?}: {message}"
        );
    }
}
