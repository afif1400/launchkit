use super::index_now::{key_in_source, probe, run, Probe};
use super::{CheckResult, Context, Severity, Site};
use crate::engine::config::{IndexNowConfig, OptIn, PreflightConfig};
use crate::engine::http::tests::{reply, serve};
use crate::engine::http::{Client, TIMEOUT};
use crate::engine::page::{Homepages, ProbeCache};
use crate::engine::services::{Evidence, LiveProbe};
use tempfile::TempDir;

const KEY: &str = "0123456789abcdef0123456789abcdef";

struct Project {
    dir: TempDir,
    config: PreflightConfig,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Project {
        let dir = tempfile::tempdir().unwrap();
        for (rel, body) in files {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        let mut config = PreflightConfig {
            stack: "rails".into(),
            ..PreflightConfig::default()
        };
        config.checks.index_now = OptIn::Enabled(IndexNowConfig { key: KEY.into() });
        Project { dir, config }
    }

    fn key(mut self, key: &str) -> Project {
        self.config.checks.index_now = OptIn::Enabled(IndexNowConfig { key: key.into() });
        self
    }

    fn staging(mut self, url: &str) -> Project {
        self.config.urls.staging = url.into();
        self
    }

    fn production(mut self, url: &str) -> Project {
        self.config.urls.production = url.into();
        self
    }

    fn run(&self) -> CheckResult {
        run(&Context {
            root: self.dir.path(),
            config: &self.config,
            tracked: Default::default(),
        })
    }
}

/// Answers `key_path` with `body` and every other path with 404.
fn key_server(key_path: &str, body: &'static str) -> String {
    let key_path = key_path.to_string();
    let addr = serve(move |path, s| {
        if path == key_path {
            reply(s, "200 OK", "Content-Type: text/plain\r\n", body)
        } else {
            reply(s, "404 Not Found", "", "404 page not found\n")
        }
    });
    format!("http://{addr}")
}

fn status_server(status: &'static str, headers: &'static str, body: &'static str) -> String {
    format!(
        "http://{}",
        serve(move |_, s| reply(s, status, headers, body))
    )
}

/// A host that closes every connection without answering.
fn dead_server() -> String {
    format!("http://{}", serve(|_, _| {}))
}

type Outcome = (
    bool,
    bool,
    Severity,
    String,
    Option<LiveProbe>,
    Option<Evidence>,
);

fn outcome(r: CheckResult) -> Outcome {
    (
        r.passed,
        r.inconclusive,
        r.severity,
        r.message,
        r.live_probe,
        r.evidence_level,
    )
}

const JOB: (&str, &str) = ("app/jobs/index_now_job.rb", "class IndexNowJob; end\n");

#[test]
fn the_deployed_key_file_decides_over_source() {
    let not_found = key_server("/nothing", "");
    let r = Project::new(&[JOB]).production(&not_found).run();
    assert_eq!(
        outcome(r.clone()),
        (
            false,
            false,
            Severity::Warn,
            format!("IndexNow key file not served at {not_found}/{KEY}.txt (HTTP 404)"),
            Some(LiveProbe::KeyNotServed),
            Some(Evidence::Live)
        )
    );
    assert_eq!(
        suggestions(&r),
        [
            format!("Serve /{KEY}.txt containing: {KEY}"),
            "If the key file is in the repo, deploy it".into()
        ]
    );

    let on_disk = format!("public/{KEY}.txt");
    let r = Project::new(&[(&on_disk, KEY)])
        .production(&not_found)
        .run();
    assert_eq!(
        r.message,
        format!("IndexNow key file not served at {not_found}/{KEY}.txt (HTTP 404)")
    );

    let serving = key_server(
        &format!("/{KEY}.txt"),
        "\u{feff} 0123456789abcdef0123456789abcdef\n",
    );
    assert_eq!(
        outcome(Project::new(&[]).production(&serving).run()),
        (
            true,
            false,
            Severity::Info,
            format!("IndexNow key file served at {serving}/{KEY}.txt"),
            Some(LiveProbe::Observed),
            Some(Evidence::Live)
        )
    );
}

#[test]
fn a_host_that_does_not_answer_leaves_it_to_source() {
    let blocked = status_server("403 Forbidden", "", "");
    assert_eq!(
        outcome(Project::new(&[JOB]).production(&blocked).run()),
        (
            true,
            false,
            Severity::Info,
            "IndexNow served dynamically via app/jobs/index_now_job.rb".into(),
            Some(LiveProbe::Unavailable),
            Some(Evidence::Source)
        )
    );
    assert_eq!(
        outcome(Project::new(&[JOB]).run()),
        (
            true,
            false,
            Severity::Info,
            "IndexNow served dynamically via app/jobs/index_now_job.rb".into(),
            Some(LiveProbe::NoUrl),
            Some(Evidence::Source)
        )
    );
}

#[test]
fn a_host_that_does_not_answer_is_inconclusive_without_source() {
    let blocked = status_server(
        "403 Forbidden",
        "Content-Type: text/html\r\n",
        "<html><body>Attention required</body></html>",
    );
    let failing = status_server("503 Service Unavailable", "", "");
    let dead = dead_server();
    for (url, reason) in [
        (&blocked, "prod: blocked (HTTP 403)"),
        (&failing, "prod: server error (HTTP 503)"),
        (&dead, "prod: unreachable"),
    ] {
        let r = Project::new(&[]).production(url).run();
        assert_eq!(
            outcome(r),
            (
                false,
                true,
                Severity::Warn,
                format!(
                    "Could not verify the IndexNow key file: {reason}, and not found in source"
                ),
                Some(LiveProbe::Unavailable),
                None
            ),
            "{url}"
        );
    }
}

#[test]
fn a_bot_challenge_is_inconclusive() {
    let challenge = status_server("200 OK", "cf-mitigated: challenge\r\n", "<html></html>");
    assert_eq!(
        outcome(Project::new(&[JOB]).production(&challenge).run()),
        (
            false,
            true,
            Severity::Warn,
            format!(
                "A bot challenge prevented verification of the IndexNow key at {challenge}/{KEY}.txt"
            ),
            Some(LiveProbe::Unavailable),
            None
        )
    );
}

#[test]
fn a_page_that_is_not_the_key_is_a_miss() {
    let wrong = status_server("200 OK", "", "fedcba9876543210fedcba9876543210");
    assert_eq!(
        Project::new(&[]).production(&wrong).run().message,
        format!("IndexNow key file not served at {wrong}/{KEY}.txt (HTTP 200)")
    );
}

#[test]
fn the_key_is_one_escaped_path_segment() {
    let site = key_server("/a%20b%3Fc%2Fd%23e.txt", "a b?c/d#e");
    let r = Project::new(&[]).key("a b?c/d#e").production(&site).run();
    assert_eq!(
        r.message,
        format!("IndexNow key file served at {site}/a%20b%3Fc%2Fd%23e.txt")
    );
}

#[test]
fn an_env_key_needs_a_value() {
    for (body, pass) in [
        ("INDEXNOW_KEY=\n", false),
        ("INDEXNOW_KEY=\"\"\nOTHER=1\n", false),
        ("# INDEXNOW_KEY=abc\n", false),
        (&format!("INDEXNOW_KEY={KEY}\n"), true),
        (&format!("export INDEXNOW_KEY='{KEY}'\n"), true),
    ] {
        let r = Project::new(&[(".env.example", body)]).run();
        assert_eq!(r.passed, pass, "{body:?}: {}", r.message);
        if pass {
            assert_eq!(
                r.message,
                "IndexNow key configured via environment variable in .env.example"
            );
        }
    }
}

#[test]
fn only_live_code_with_the_key_counts_in_source() {
    let key = "23a74777e94982ce283db6a0ee3ad917";
    let dir = tempfile::tempdir().unwrap();
    let write = |rel: &str, body: &str| {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    };
    write(
        "internal/web/catalog.go",
        "package web\nvar checks = []string{\"IndexNow\"}\n",
    );
    write(
        "internal/web/old.go",
        &format!("package web\n// mux.HandleFunc(\"GET /{key}.txt\", h)\n"),
    );
    write("lib/old.rb", &format!("# KEY = \"{key}\"\n"));
    write("src/vendor/x.go", &format!("const k = \"{key}\"\n"));
    assert_eq!(key_in_source(dir.path(), key.as_bytes()), None);

    write(
        "internal/web/handlers.go",
        &format!("package web\nconst indexNowKey = \"{key}\"\n"),
    );
    assert_eq!(
        key_in_source(dir.path(), key.as_bytes()),
        Some("internal/web/handlers.go".into())
    );
}

#[test]
fn a_phoenix_service_names_its_app_directory() {
    let r = Project::new(&[(
        "lib/myapp_web/services/index_now.ex",
        "defmodule X do\nend\n",
    )])
    .key("abc123")
    .run();
    assert_eq!(
        r.message,
        "IndexNow served dynamically via lib/myapp_web/services/index_now.ex"
    );
}

#[test]
fn dependencies_count_by_package_name() {
    for (file, body, pass) in [
        (
            "composer.json",
            r#"{"description": "we do not use indexnow", "require": {}}"#,
            false,
        ),
        (
            "composer.json",
            r#"{"require": {"vendor/craft-indexnow": "^1"}}"#,
            true,
        ),
        (
            "package.json",
            r#"{"description": "indexnow someday"}"#,
            false,
        ),
        (
            "package.json",
            r#"{"dependencies": {"indexnow-js": "1.0.0"}}"#,
            true,
        ),
        (
            "config/routes.rb",
            "# get 'indexnow', to: 'seo#key'\n",
            false,
        ),
        ("config/routes.rb", "get 'indexnow', to: 'seo#key'\n", true),
    ] {
        let r = Project::new(&[(file, body)]).run();
        assert_eq!(r.passed, pass, "{file} {body:?}: {}", r.message);
    }
}

#[test]
fn a_key_file_on_disk_passes_offline() {
    let r = Project::new(&[(
        &format!("static/.well-known/{KEY}.txt"),
        &format!(" {KEY}\n"),
    )])
    .run();
    assert_eq!(
        r.message,
        format!("IndexNow key file found at static/.well-known/{KEY}.txt")
    );

    let other = "fedcba9876543210fedcba9876543210";
    let r = Project::new(&[(&format!("dist/{other}.txt"), other)]).run();
    assert_eq!(
        r.message,
        format!(
            "IndexNow key file found at dist/{other}.txt (update launchkit.yml key to: {other})"
        )
    );

    let r = Project::new(&[(&format!("public/{other}.txt"), "not the key")]).run();
    assert_eq!(r.message, "IndexNow key file not found");
}

/// Known difference index-now-probes-exempt-only-the-local-site.
#[test]
fn a_public_base_cannot_redirect_the_key_probe_to_the_local_site() {
    let local = serve(|path, s| match path {
        "/0123456789abcdef0123456789abcdef.txt" => reply(s, "200 OK", "", KEY),
        _ => reply(s, "404 Not Found", "", ""),
    });
    let public = serve(move |path, s| {
        reply(
            s,
            "302 Found",
            &format!("Location: http://{local}{path}\r\n"),
            "",
        )
    });
    let project = Project::new(&[])
        .staging(&format!("http://{public}"))
        .production(&format!("http://{local}"));
    let ctx = Context {
        root: project.dir.path(),
        config: &project.config,
        tracked: Default::default(),
    };
    // The public client may reach the redirecting host, standing in for a
    // host on the internet; only the scan client may reach the local site.
    let site = Site {
        client: Client::new(TIMEOUT, &[local.to_string(), public.to_string()]),
        public: Client::new(TIMEOUT, &[public.to_string()]),
        local: vec![format!("http://{local}")],
        homepages: Homepages::default(),
        probes: ProbeCache::default(),
    };
    assert_eq!(
        probe(&ctx, &site, KEY.as_bytes()),
        Probe::Served(format!("http://{local}/{KEY}.txt"))
    );
}

/// Known difference index-now-key-outside-project.
#[test]
fn a_key_that_leaves_the_project_reads_nothing_outside_it() {
    let outer = tempfile::tempdir().unwrap();
    std::fs::write(outer.path().join("secret.txt"), "../secret").unwrap();
    std::fs::create_dir(outer.path().join("project")).unwrap();
    let mut config = PreflightConfig::default();
    config.checks.index_now = OptIn::Enabled(IndexNowConfig {
        key: "../secret".into(),
    });
    let r = run(&Context {
        root: &outer.path().join("project"),
        config: &config,
        tracked: Default::default(),
    });
    assert_eq!(r.message, "IndexNow key file not found");
}

/// Known difference index-now-key-bytes-not-utf8.
#[test]
fn a_key_that_is_not_utf8_names_no_file() {
    let mut project = Project::new(&[]);
    project.config.checks.index_now = OptIn::Enabled(IndexNowConfig {
        key: b"\xffab".to_vec().into(),
    });
    let r = project.run();
    assert_eq!(r.message, "IndexNow key file not found");
    assert_eq!(
        suggestions(&r)[0],
        "Create \u{fffd}ab.txt in your web root containing: \u{fffd}ab"
    );
}

#[test]
fn without_a_key_or_a_file_it_says_so() {
    let r = Project::new(&[]).key("").run();
    assert_eq!(
        outcome(r.clone()),
        (
            false,
            false,
            Severity::Warn,
            "IndexNow enabled but no key file found".into(),
            Some(LiveProbe::NoUrl),
            None
        )
    );
    let site = key_server("/x", "");
    let r = Project::new(&[]).key("").production(&site).run();
    assert_eq!(r.live_probe, Some(LiveProbe::NoKey));
}

#[test]
fn not_enabled_is_skipped() {
    let mut project = Project::new(&[]);
    project.config.checks.index_now = OptIn::Disabled(IndexNowConfig { key: KEY.into() });
    let r = project.run();
    assert_eq!(
        (r.skipped, r.severity, r.message.as_str(), r.live_probe),
        (true, Severity::Info, "IndexNow check not enabled", None)
    );
}

fn suggestions(r: &CheckResult) -> Vec<String> {
    r.suggestions
        .iter()
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}
