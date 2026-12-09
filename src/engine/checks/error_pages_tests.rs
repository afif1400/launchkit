use super::error_pages::{self, html_404, is_stock_error_page};
use super::{favicon, legal_pages, CheckResult, Context, Severity, Site};
use crate::engine::config::{DefaultOn, PreflightConfig, SeoMetaConfig};
use crate::engine::http::tests::{reply, serve};
use crate::engine::http::{Client, TIMEOUT};
use crate::engine::page::{Homepages, ProbeCache};
use crate::engine::walk::Tracked;
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// A project's files as (relative path, contents).
pub(super) type Files = &'static [(&'static str, &'static str)];

pub(super) struct Project {
    pub dir: TempDir,
    pub config: PreflightConfig,
}

impl Project {
    pub fn new(stack: &str, files: &[(&str, &str)]) -> Project {
        let dir = tempfile::tempdir().unwrap();
        for (rel, body) in files {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        let config = PreflightConfig {
            stack: stack.into(),
            ..PreflightConfig::default()
        };
        Project { dir, config }
    }

    pub fn production(mut self, url: &str) -> Project {
        self.config.urls.production = url.into();
        self
    }

    pub fn main_layout(mut self, rel: &str) -> Project {
        self.config.checks.seo_meta = DefaultOn::Enabled(SeoMetaConfig {
            main_layout: rel.into(),
        });
        self
    }

    pub fn run(&self, run: fn(&Context) -> CheckResult) -> CheckResult {
        run(&Context {
            root: self.dir.path(),
            config: &self.config,
            tracked: Tracked::default(),
        })
    }
}

pub(super) fn url(addr: SocketAddr) -> String {
    format!("http://{addr}")
}

/// A site that serves `pages` as (path, status line, content type, body)
/// and a plain-text 404 for anything else.
pub(super) fn site(pages: &[(&str, &str, &str, &str)]) -> String {
    let pages: Vec<(String, String, String, String)> = pages
        .iter()
        .map(|(p, s, t, b)| (p.to_string(), s.to_string(), t.to_string(), b.to_string()))
        .collect();
    url(serve(move |path, s| {
        match pages.iter().find(|(p, ..)| p == path) {
            Some((_, status, kind, body)) => {
                reply(s, status, &format!("Content-Type: {kind}\r\n"), body)
            }
            None => reply(
                s,
                "404 Not Found",
                "Content-Type: text/plain\r\n",
                "404 page not found\n",
            ),
        }
    }))
}

/// A host that closes every connection without answering. It keeps its
/// port, so a server another test starts cannot take it over.
pub(super) fn dead_site() -> String {
    url(serve(|_, _| {}))
}

pub(super) fn summary(r: &CheckResult) -> (bool, bool, Severity, &str) {
    (r.passed, r.inconclusive, r.severity, r.message.as_str())
}

pub(super) fn suggestions(r: &CheckResult) -> Vec<&str> {
    r.suggestions.iter().map(|s| s.as_str().unwrap()).collect()
}

fn every_path_404(body: &'static str) -> String {
    url(serve(move |_, s| {
        reply(s, "404 Not Found", "Content-Type: text/html\r\n", body)
    }))
}

const NGINX: &str = "<html>\r\n<head><title>404 Not Found</title></head>\r\n<body>\r\n<center><h1>404 Not Found</h1></center>\r\n<hr><center>nginx</center>\r\n</body>\r\n</html>";
const APACHE: &str = "<!DOCTYPE HTML PUBLIC \"-//IETF//DTD HTML 2.0//EN\"><html><head><title>404 Not Found</title></head><body><h1>Not Found</h1><p>The requested URL was not found on this server.</p><hr><address>Apache/2.4.58 Server at x Port 80</address></body></html>";
const BARE: &str =
    "<html><head><title>404 Not Found</title></head><body><h1>404 Not Found</h1></body></html>";
const CUSTOM: &str = "<!doctype html><html><body><nav>Acme</nav><h1>We lost that page</h1><a href=\"/\">Home</a></body></html>";

#[test]
fn a_server_default_404_is_not_a_custom_page() {
    for body in [NGINX, APACHE, BARE] {
        let r = Project::new("static", &[])
            .production(&every_path_404(body))
            .run(error_pages::run);
        assert_eq!(
            (summary(&r), suggestions(&r)),
            (
                (false, false, Severity::Warn, "No custom 404 page found"),
                vec!["Add a custom 404.html page"]
            ),
            "{body}"
        );
    }
    for body in [NGINX, APACHE, BARE] {
        assert!(is_stock_error_page(body.to_lowercase().as_bytes()));
    }
    assert!(!is_stock_error_page(CUSTOM.to_lowercase().as_bytes()));
}

#[test]
fn a_site_that_renders_its_own_404_has_one() {
    let r = Project::new("unknown", &[])
        .production(&every_path_404(CUSTOM))
        .run(error_pages::run);
    assert_eq!(
        summary(&r),
        (
            true,
            false,
            Severity::Info,
            "404 page found (served dynamically (HTTP 404)), 500 page not found"
        )
    );
}

#[test]
fn each_stack_has_its_own_error_page_conventions() {
    let cases: [(&str, Files, &str); 6] = [
        (
            "remix",
            &[("app/routes/$.tsx", "x")],
            "404 page found (app/routes/$.tsx), 500 page not found",
        ),
        (
            "nuxt",
            &[("error.vue", "x")],
            "Custom error pages configured",
        ),
        (
            "svelte",
            &[("src/routes/+error.svelte", "x")],
            "Custom error pages configured",
        ),
        (
            "laravel",
            &[("resources/views/errors/404.blade.php", "x")],
            "404 page found (resources/views/errors/404.blade.php), 500 page not found",
        ),
        (
            "unknown",
            &[("web/errors/404.twig", "x"), ("build/500.erb", "x")],
            "Custom error pages configured",
        ),
        (
            "next",
            &[("apps/web/src/app/not-found.tsx", "x")],
            "404 page found (apps/web/src/app/not-found.tsx), 500 page not found",
        ),
    ];
    for (stack, files, want) in cases {
        let r = Project::new(stack, files).run(error_pages::run);
        assert_eq!(summary(&r), (true, false, Severity::Info, want), "{stack}");
    }
    let missing = |stack| suggestions(&Project::new(stack, &[]).run(error_pages::run)).join("\n");
    assert_eq!(
        missing("remix"),
        "Create app/routes/$.tsx to catch unknown URLs\nExport an ErrorBoundary from app/root.tsx for server errors"
    );
    assert_eq!(
        missing("nuxt"),
        "Create error.vue in the project root (it handles 404 and 500)"
    );
    assert_eq!(missing("svelte"), "Create src/routes/+error.svelte");
    assert_eq!(
        Project::new("static", &[("apps/web/src/pages/404.jsx", "x")])
            .run(error_pages::run)
            .message,
        "No custom 404 page found"
    );
}

type Run = fn(&Context) -> CheckResult;
const SITE_CHECKS: [(&str, Run); 3] = [
    ("error_pages", error_pages::run),
    ("favicon", favicon::run),
    ("legal_pages", legal_pages::run),
];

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
        (dead_site(), "prod: unreachable"),
    ] {
        let project = Project::new("unknown", &[]).production(&site);
        let want = [
            format!("Could not verify a custom 404 page: {why}, and none found in source"),
            format!("Could not verify favicon, apple-touch-icon, web manifest: {why}, and not found in source"),
            format!("Could not verify privacy policy, terms of service on the deployed site ({why}), and not found in source"),
        ];
        for ((id, run), want) in SITE_CHECKS.into_iter().zip(want) {
            let r = project.run(run);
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
    let project = Project::new("unknown", &[]).production(&site(&[]));
    for ((id, run), want) in SITE_CHECKS.into_iter().zip([
        "No custom 404 page found",
        "Missing: favicon, apple-touch-icon, web manifest",
        "Missing: privacy policy, terms of service",
    ]) {
        let r = project.run(run);
        assert_eq!(summary(&r), (false, false, Severity::Warn, want), "{id}");
    }
}

/// A host whose homepage answers and whose every other path sends a head
/// with `status` and then one byte of body a second.
pub(super) fn stalling_site(status: &'static str) -> String {
    url(serve(move |path, s: &mut TcpStream| {
        if path == "/" {
            return reply(s, "200 OK", "Content-Type: text/html\r\n", "<html></html>");
        }
        let head = format!("HTTP/1.1 {status}\r\nContent-Type: text/html\r\n\r\n<html>");
        let _ = s.write_all(head.as_bytes());
        for _ in 0..60 {
            if s.write_all(b"x").is_err() {
                return;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }))
}

#[test]
fn a_host_that_stalls_every_path_costs_each_check_one_timeout() {
    let cases = [
        (
            error_pages::run as Run,
            "404 Not Found",
            "Could not verify a custom 404 page: prod: unreachable, and none found in source",
        ),
        (
            legal_pages::run,
            "200 OK",
            "Could not verify privacy policy, terms of service on the deployed site (blocked or no conclusive answer), and not found in source",
        ),
    ];
    let runs: Vec<_> = cases
        .into_iter()
        .map(|(run, status, want)| {
            thread::spawn(move || {
                let project = Project::new("unknown", &[]).production(&stalling_site(status));
                let started = Instant::now();
                let r = project.run(run);
                (r, want, started.elapsed())
            })
        })
        .collect();
    for handle in runs {
        let (r, want, took) = handle.join().unwrap();
        assert_eq!(summary(&r), (false, true, Severity::Warn, want));
        assert!(took < TIMEOUT + Duration::from_secs(4), "took {took:?}");
    }
}

#[test]
fn a_public_base_cannot_redirect_the_404_probe_to_the_local_site() {
    let local = serve(|_, s| reply(s, "404 Not Found", "Content-Type: text/html\r\n", CUSTOM));
    let target = url(local);
    let public =
        serve(move |path, s| reply(s, "302 Found", &format!("Location: {target}{path}\r\n"), ""));
    let (local_addr, public_addr) = (local.to_string(), public.to_string());
    // The public client may reach the redirecting host, standing in for a
    // host on the internet; only the scan client may reach the local site.
    let site = Site {
        client: Client::new(TIMEOUT, &[local_addr, public_addr.clone()]),
        public: Client::new(TIMEOUT, &[public_addr]),
        local: vec![url(local)],
        homepages: Homepages::default(),
        probes: ProbeCache::default(),
    };
    assert_eq!(html_404(&site, &url(public)), Err("unreachable".into()));
    assert_eq!(html_404(&site, &url(local)), Ok(true));
}
