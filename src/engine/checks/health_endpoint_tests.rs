use super::error_pages_tests::{dead_site, site, suggestions, url, Project};
use super::health_endpoint;
use super::{CheckResult, Severity};
use crate::engine::config::{DefaultOn, HealthEndpointConfig};
use crate::engine::http::tests::{reply, serve};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

fn verdict(r: &CheckResult) -> (bool, bool, Severity, &str) {
    (r.passed, r.inconclusive, r.severity, r.message.as_str())
}

fn check(production: &str) -> CheckResult {
    Project::new("unknown", &[])
        .production(production)
        .run(health_endpoint::run)
}

fn with_path(
    production: &str,
    block: fn(HealthEndpointConfig) -> DefaultOn<HealthEndpointConfig>,
    path: &str,
) -> CheckResult {
    let mut p = Project::new("unknown", &[]).production(production);
    p.config.checks.health_endpoint = block(HealthEndpointConfig { path: path.into() });
    p.run(health_endpoint::run)
}

/// A single-page app's host: 200 with its shell for every path but `routes`.
fn spa(routes: &'static [(&'static str, &'static str)]) -> String {
    url(serve(move |path, s| {
        let body = routes
            .iter()
            .find(|(p, _)| *p == path)
            .map_or("<!doctype html><div id=root></div>", |(_, b)| b);
        reply(s, "200 OK", "Content-Type: text/html\r\n", body)
    }))
}

#[test]
fn a_catch_all_shell_is_not_a_health_endpoint() {
    let base = spa(&[]);
    assert_eq!(
        verdict(&check(&base)),
        (
            true,
            false,
            Severity::Info,
            format!("Site reachable at {base}/ (200)").as_str()
        )
    );
    let base = spa(&[("/health", "{\"status\":\"ok\"}")]);
    assert_eq!(
        check(&base).message,
        format!("Health endpoint at {base}/health returned 200")
    );
}

#[test]
fn a_shell_that_varies_or_echoes_the_path_is_not_evidence() {
    let n = Arc::new(AtomicUsize::new(0));
    let varying = url(serve(move |_, s| {
        let body = format!(
            "<!doctype html><p>request {}</p>",
            n.fetch_add(1, Ordering::SeqCst)
        );
        reply(s, "200 OK", "", &body)
    }));
    assert_eq!(
        check(&varying).message,
        format!("Site reachable at {varying}/ (200)")
    );

    let echo = url(serve(|path, s| {
        let body = format!("<!doctype html><html><head><link rel=\"canonical\" href=\"https://example.com{path}\"></head></html>");
        reply(s, "200 OK", "", &body)
    }));
    assert_eq!(
        check(&echo).message,
        format!("Site reachable at {echo}/ (200)")
    );

    let n = Arc::new(AtomicUsize::new(0));
    let json_on_varying = url(serve(move |path, s| {
        let i = n.fetch_add(1, Ordering::SeqCst);
        if path == "/health" {
            reply(
                s,
                "200 OK",
                "Content-Type: application/json\r\n",
                &format!("{{\"uptime\":{i}}}"),
            );
        } else {
            reply(
                s,
                "200 OK",
                "",
                &format!("<!doctype html><html><body>shell {i}</body></html>"),
            );
        }
    }));
    assert_eq!(
        check(&json_on_varying).message,
        format!("Health endpoint at {json_on_varying}/health returned 200")
    );
}

#[test]
fn a_configured_path_that_is_missing_warns() {
    let base = site(&[("/", "200 OK", "text/html", "home")]);
    let r = with_path(&base, DefaultOn::Enabled, "/healthz");
    assert_eq!(
        (verdict(&r), suggestions(&r)),
        (
            (
                false,
                false,
                Severity::Warn,
                format!("Site reachable, but no health endpoint at {base}/healthz").as_str()
            ),
            vec![
                "Check that the health path is correct in preflight.yml",
                "Or remove the healthEndpoint block to rely on root URL reachability"
            ]
        )
    );
}

#[test]
fn a_path_without_enabled_is_tried_first_and_falls_back() {
    let base = site(&[
        ("/", "200 OK", "text/plain", "ok"),
        ("/internal/up", "200 OK", "text/plain", "ok"),
        ("/status", "200 OK", "text/plain", "ok"),
    ]);
    assert_eq!(
        with_path(&base, DefaultOn::Unset, "/internal/up").message,
        format!("Health endpoint at {base}/internal/up returned 200")
    );
    assert_eq!(
        with_path(&base, DefaultOn::Unset, "/missing").message,
        format!("Health endpoint at {base}/status returned 200")
    );
}

#[test]
fn a_configured_path_answering_204_or_asking_for_credentials_exists() {
    for (status, message) in [
        ("204 No Content", "returned 204"),
        (
            "401 Unauthorized",
            "exists but requires authentication (HTTP 401)",
        ),
        (
            "403 Forbidden",
            "exists but requires authentication (HTTP 403)",
        ),
    ] {
        let base = site(&[
            ("/", "200 OK", "text/plain", "home"),
            ("/healthz", status, "text/plain", ""),
        ]);
        let r = with_path(&base, DefaultOn::Enabled, "/healthz");
        assert_eq!(
            verdict(&r),
            (
                true,
                false,
                Severity::Info,
                format!("Health endpoint at {base}/healthz {message}").as_str()
            )
        );
    }
}

#[test]
fn a_path_without_its_leading_slash_is_joined_with_one() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let base = url(serve(move |path, s| {
        seen.lock().unwrap().push(path.to_string());
        match path {
            "/healthz" => reply(s, "200 OK", "", "ok"),
            _ => reply(s, "404 Not Found", "", ""),
        }
    }));
    let r = with_path(&base, DefaultOn::Enabled, " healthz ");
    assert_eq!(
        r.message,
        format!("Health endpoint at {base}/healthz returned 200")
    );
    assert!(asked.lock().unwrap().contains(&"/healthz".to_string()));
}

#[test]
fn production_answers_when_staging_is_down() {
    let production = site(&[("/health", "200 OK", "text/plain", "ok")]);
    let mut p = Project::new("unknown", &[]).production(&production);
    p.config.urls.staging = dead_site().into();
    assert_eq!(
        p.run(health_endpoint::run).message,
        format!("Health endpoint at {production}/health returned 200")
    );
}

#[test]
fn every_host_down_names_the_configured_url() {
    let staging = dead_site();
    let mut p = Project::new("unknown", &[]).production(&dead_site());
    p.config.urls.staging = format!("{staging}/").into();
    let r = p.run(health_endpoint::run);
    assert_eq!(
        (verdict(&r), suggestions(&r)),
        (
            (
                false,
                true,
                Severity::Warn,
                format!("Site unreachable: {staging}").as_str()
            ),
            vec!["Ensure your site is accessible"]
        )
    );
    let r = Project::new("unknown", &[]).run(health_endpoint::run);
    assert_eq!(
        (r.skipped, r.message.as_str()),
        (true, "No URLs configured to check")
    );
}

#[test]
fn a_host_that_refuses_the_scan_is_inconclusive() {
    for (status, reason) in [
        ("403 Forbidden", "prod: blocked (HTTP 403)"),
        ("503 Service Unavailable", "prod: server error (HTTP 503)"),
    ] {
        let base = url(serve(move |_, s| {
            reply(s, status, "Content-Type: text/html\r\n", "<html></html>")
        }));
        let r = check(&base);
        assert_eq!(
            verdict(&r),
            (
                false,
                true,
                Severity::Warn,
                format!("Could not verify the site is up: {reason}").as_str()
            )
        );
    }
}
