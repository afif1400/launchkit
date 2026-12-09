use super::error_pages_tests::{suggestions, url, Project};
use super::security_headers::{self, csp_weakness, judge, valid_header};
use super::{CheckResult, Severity};
use crate::engine::http::tests::{reply, serve};
use crate::engine::page::{Page, PageFetch};
use ureq::http::{HeaderMap, HeaderName, HeaderValue};

const ALL: [(&str, &str); 4] = [
    ("Strict-Transport-Security", "max-age=31536000"),
    ("X-Content-Type-Options", "nosniff"),
    ("Referrer-Policy", "strict-origin-when-cross-origin"),
    ("Content-Security-Policy", "default-src 'self'"),
];

fn page(url: &str, status: u16, headers: &[(&str, &str)]) -> Page {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        map.append(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    Page {
        html: Default::default(),
        fetch: PageFetch {
            url: url.into(),
            status,
            headers: map,
        },
    }
}

fn without(name: &str) -> Vec<(&'static str, &'static str)> {
    ALL.into_iter().filter(|(n, _)| *n != name).collect()
}

fn prod(page: &Page) -> CheckResult {
    judge(Some(page), None)
}

fn verdict(r: &CheckResult) -> (bool, bool, Severity, &str) {
    (r.passed, r.inconclusive, r.severity, r.message.as_str())
}

#[test]
fn a_weak_policy_is_a_note_not_a_missing_header() {
    for (csp, passed, message) in [
        (
            "default-src 'self'; script-src 'self' 'unsafe-inline'",
            true,
            "prod: ✓ (weak Content-Security-Policy: script-src allows 'unsafe-inline')",
        ),
        (
            "script-src 'self' 'unsafe-eval'",
            true,
            "prod: ✓ (weak Content-Security-Policy: script-src allows 'unsafe-eval')",
        ),
        (
            "default-src * 'unsafe-inline'",
            true,
            "prod: ✓ (weak Content-Security-Policy: default-src allows *)",
        ),
        (
            "frame-ancestors 'none'",
            true,
            "prod: ✓ (weak Content-Security-Policy: no script-src or default-src)",
        ),
        ("default-src 'self'", true, "prod: ✓"),
        ("", false, "prod missing: Content-Security-Policy"),
    ] {
        let mut headers = without("Content-Security-Policy");
        if !csp.is_empty() {
            headers.push(("Content-Security-Policy", csp));
        }
        let r = prod(&page("https://prod/", 200, &headers));
        assert_eq!((r.passed, r.message.as_str()), (passed, message), "{csp}");
        let want: Vec<&str> = match (csp, passed) {
            ("default-src 'self'", _) => vec![],
            (_, true) => vec!["Tighten script-src: replace 'unsafe-inline' with nonces or hashes, drop 'unsafe-eval' and wildcard sources"],
            (_, false) => vec![
                "Add missing security headers to your server configuration",
                "Consider adding a Content-Security-Policy header",
            ],
        };
        assert_eq!(suggestions(&r), want, "{csp}");
    }
}

#[test]
fn a_host_that_never_showed_its_headers_is_not_missing_them() {
    for (status, reason) in [
        (0, "prod: unreachable"),
        (403, "prod: blocked (HTTP 403)"),
        (502, "prod: server error (HTTP 502)"),
    ] {
        let headers: &[(&str, &str)] = if status == 0 {
            &[]
        } else {
            &[("Server", "edge"), ("X-Content-Type-Options", "nosniff")]
        };
        let r = prod(&page("https://example.com/", status, headers));
        assert_eq!(
            (verdict(&r), suggestions(&r)),
            (
                (
                    false,
                    true,
                    Severity::Warn,
                    format!("Could not verify security headers: {reason}").as_str()
                ),
                vec!["Run the scan again once the site answers, or from a network the site does not block"]
            )
        );
    }
}

#[test]
fn a_404_homepage_is_measured() {
    let r = prod(&page("https://api.example.com/", 404, &ALL));
    assert_eq!(verdict(&r), (true, false, Severity::Info, "prod: ✓"));
    let r = prod(&page(
        "https://api.example.com/",
        404,
        &without("Referrer-Policy"),
    ));
    assert_eq!(
        (verdict(&r), suggestions(&r)),
        (
            (
                false,
                false,
                Severity::Warn,
                "prod missing: Referrer-Policy"
            ),
            vec![
                "Add missing security headers to your server configuration",
                "Referrer-Policy: strict-origin-when-cross-origin"
            ]
        )
    );
}

#[test]
fn hsts_is_required_only_over_https() {
    let headers = without("Strict-Transport-Security");
    let r = prod(&page("http://example.com/", 200, &headers));
    assert_eq!(r.message, "prod: ✓");
    let r = prod(&page("https://example.com/", 200, &headers));
    assert_eq!(
        (r.message.as_str(), suggestions(&r)),
        (
            "prod missing: Strict-Transport-Security",
            vec![
                "Add missing security headers to your server configuration",
                "HSTS: Strict-Transport-Security: max-age=31536000; includeSubDomains"
            ]
        )
    );
    let mut bad = headers.clone();
    bad.push(("Strict-Transport-Security", "max-age=0"));
    bad.push(("X-Content-Type-Options", "sniff"));
    let r = prod(&page("https://example.com/", 200, &bad[1..]));
    assert_eq!(
        r.message,
        "prod missing: Strict-Transport-Security (invalid or ineffective), X-Content-Type-Options (invalid or ineffective)"
    );
    assert_eq!(
        suggestions(&r),
        ["Add missing security headers to your server configuration"]
    );
}

#[test]
fn production_is_authoritative_once_it_answered() {
    let staging_bare = page("http://localhost:3000/", 200, &[("X-Powered-By", "dev")]);
    let r = judge(
        Some(&page("https://example.com/", 200, &ALL)),
        Some(&staging_bare),
    );
    assert_eq!(
        verdict(&r),
        (
            true,
            false,
            Severity::Info,
            "prod: ✓; staging missing: X-Content-Type-Options, Referrer-Policy, Content-Security-Policy (not a failure: production sends them)"
        )
    );

    let prod_no_csp = page(
        "https://example.com/",
        200,
        &without("Content-Security-Policy"),
    );
    let r = judge(Some(&prod_no_csp), Some(&staging_bare));
    assert_eq!(
        (verdict(&r), suggestions(&r)),
        (
            (
                false,
                false,
                Severity::Warn,
                "prod missing: Content-Security-Policy; staging missing: X-Content-Type-Options, Referrer-Policy, Content-Security-Policy"
            ),
            vec![
                "Add missing security headers to your server configuration",
                "Consider adding a Content-Security-Policy header",
                "X-Content-Type-Options: nosniff",
                "Referrer-Policy: strict-origin-when-cross-origin"
            ]
        )
    );

    let r = judge(None, Some(&staging_bare));
    assert_eq!((r.passed, r.inconclusive), (false, false), "{}", r.message);
}

#[test]
fn a_staging_host_that_is_down_does_not_fail_a_compliant_production() {
    let staging_down = page("http://localhost:3000/", 0, &[]);
    let r = judge(
        Some(&page("https://example.com/", 200, &ALL)),
        Some(&staging_down),
    );
    assert_eq!(
        verdict(&r),
        (true, false, Severity::Info, "prod: ✓; staging: unreachable")
    );
    let r = judge(
        Some(&page("https://example.com/", 0, &[])),
        Some(&staging_down),
    );
    assert_eq!(
        verdict(&r),
        (
            false,
            true,
            Severity::Warn,
            "Could not verify security headers: prod: unreachable; staging: unreachable"
        )
    );
}

#[test]
fn a_policy_in_a_meta_tag_counts() {
    let mut home = page(
        "https://example.com/",
        200,
        &without("Content-Security-Policy"),
    );
    home.html = "<html><head><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'self'\"></head></html>".into();
    assert_eq!(
        verdict(&prod(&home)),
        (true, false, Severity::Info, "prod: ✓")
    );
    home.html = "<html><head><meta http-equiv=\"Content-Security-Policy\" content=\"script-src *\"></head></html>".into();
    assert_eq!(
        prod(&home).message,
        "prod: ✓ (weak Content-Security-Policy: script-src allows *)"
    );
}

#[test]
fn a_strict_dynamic_policy_with_a_nonce_is_not_weak() {
    let strict = "script-src 'nonce-r4nd0m' 'strict-dynamic' https: 'unsafe-inline'; object-src 'none'; base-uri 'none'";
    assert_eq!(csp_weakness(strict), None);
    assert_eq!(
        csp_weakness("script-src 'strict-dynamic' https:").as_deref(),
        Some("script-src allows https:")
    );
    assert_eq!(
        csp_weakness("script-src 'nonce-x' 'strict-dynamic' 'unsafe-eval'").as_deref(),
        Some("script-src allows 'unsafe-eval'")
    );
    assert_eq!(
        csp_weakness("script-src; default-src 'self'").as_deref(),
        Some("no script-src or default-src")
    );
    assert_eq!(csp_weakness("DEFAULT-SRC 'self'; default-src *"), None);
}

#[test]
fn header_values() {
    for (name, value, valid) in [
        ("Strict-Transport-Security", "max-age=0", false),
        (
            "Strict-Transport-Security",
            "max-age=31536000; includeSubDomains",
            true,
        ),
        (
            "Strict-Transport-Security",
            "includeSubDomains; max-age=\"60\"",
            true,
        ),
        ("Strict-Transport-Security", "max-age = 60", false),
        ("Strict-Transport-Security", "max-age=x; max-age=60", false),
        ("X-Content-Type-Options", "invalid", false),
        ("X-Content-Type-Options", " NoSniff ", true),
        ("Referrer-Policy", "invalid", false),
        ("Referrer-Policy", "strict-origin-when-cross-origin", true),
        ("Referrer-Policy", "unsafe-url, no-referrer", true),
        (
            "Content-Security-Policy",
            "default-src * 'unsafe-inline' 'unsafe-eval'",
            false,
        ),
        ("Content-Security-Policy", "default-src 'self'", true),
        ("Content-Security-Policy", "style-src 'self'", false),
        (
            "Content-Security-Policy",
            "script-src 'nonce-a' 'unsafe-inline'",
            true,
        ),
    ] {
        assert_eq!(valid_header(name, value), valid, "{name}: {value}");
    }
}

#[test]
fn a_scan_reads_the_headers_off_the_homepage_request() {
    let addr = serve(|path, s| {
        let headers = "X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n";
        match path {
            "/" => reply(s, "200 OK", headers, "<html></html>"),
            _ => reply(s, "404 Not Found", "", ""),
        }
    });
    let r = Project::new("static", &[])
        .production(&url(addr))
        .run(security_headers::run);
    assert_eq!(
        verdict(&r),
        (
            false,
            false,
            Severity::Warn,
            "prod missing: Content-Security-Policy"
        )
    );
    let r = Project::new("static", &[]).run(security_headers::run);
    assert_eq!(
        (r.skipped, r.message.as_str()),
        (true, "No staging or production URL configured, skipping")
    );
}
