use super::{
    fetch_on_site, fetch_page, is_auth_redirect, is_challenge_page, looks_like_html, page_digest,
    prefetch_homepages, resolve_on_site, same_site, scan_client, CatchAll, ProbeCache,
    CATCH_ALL_PROBE_PATHS,
};
use crate::engine::config::UrlConfig;
use crate::engine::http::tests::{reply, serve};
use crate::engine::http::{Client, MAX_RESPONSE_BODY};
use std::io::Write;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ureq::http::HeaderMap;

fn client(addr: SocketAddr) -> Client {
    Client::new(Duration::from_secs(2), &[addr.to_string()])
}

#[test]
fn fetches_a_page_and_how_the_request_went() {
    let addr = serve(|_, s| {
        reply(
            s,
            "200 OK",
            "Content-Type: text/html\r\n",
            "<title>Hi</title>",
        )
    });
    let page = fetch_page(&client(addr), &format!("http://{addr}"));
    assert_eq!(&*page.html, b"<title>Hi</title>");
    assert_eq!(page.fetch.status, 200);
    assert_eq!(page.fetch.url, format!("http://{addr}/"));
    assert_eq!(page.fetch.headers["content-type"], "text/html");
}

#[test]
fn an_error_status_keeps_the_status_and_no_page() {
    let addr = serve(|_, s| reply(s, "404 Not Found", "", "missing"));
    let page = fetch_page(&client(addr), &format!("http://{addr}/"));
    assert_eq!((page.html.len(), page.fetch.status), (0, 404));
}

#[test]
fn a_host_that_never_answers_is_attempted_with_status_zero() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let page = fetch_page(&client(closed), &format!("http://{closed}"));
    assert_eq!(page.fetch.status, 0);
    assert!(page.fetch.attempted());
    assert_eq!(page.fetch.url, format!("http://{closed}/"));
}

#[test]
fn a_first_failure_is_retried_once() {
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = seen.clone();
    let addr = serve(move |_, s| {
        if counter.fetch_add(1, Ordering::SeqCst) >= 1 {
            reply(s, "200 OK", "", "awake");
        }
    });
    let page = fetch_page(&client(addr), &format!("http://{addr}"));
    assert_eq!(&*page.html, b"awake");
    assert_eq!(seen.load(Ordering::SeqCst), 2);
}

#[test]
fn a_bot_challenge_reads_as_blocked() {
    let addr = serve(|path, s| match path {
        "/header/" => reply(s, "200 OK", "cf-mitigated: challenge\r\n", "<html></html>"),
        _ => reply(
            s,
            "200 OK",
            "",
            "<html><title>Just a moment...</title></html>",
        ),
    });
    for path in ["/header", "/title"] {
        let page = fetch_page(&client(addr), &format!("http://{addr}{path}"));
        assert_eq!((page.html.len(), page.fetch.status), (0, 403), "{path}");
    }
}

#[test]
fn an_endless_body_is_cut_at_the_response_cap() {
    let addr = serve(|_, s| {
        let _ = write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
        let chunk = vec![b'a'; 1 << 16];
        while s.write_all(&chunk).is_ok() {}
    });
    let page = fetch_page(&client(addr), &format!("http://{addr}"));
    assert_eq!(page.html.len() as u64, MAX_RESPONSE_BODY);
    assert_eq!(page.fetch.status, 200);
}

#[test]
fn a_local_url_without_a_protocol_falls_back_to_http() {
    let addr = serve(|_, s| reply(s, "200 OK", "", "plain"));
    let page = fetch_page(&client(addr), &addr.to_string());
    assert_eq!(&*page.html, b"plain");
    assert_eq!(page.fetch.url, format!("http://{addr}/"));
}

#[test]
fn prefetch_trusts_only_the_configured_local_targets() {
    let staging = serve(|_, s| reply(s, "200 OK", "", "staging"));
    let production = serve(|_, s| reply(s, "200 OK", "", "production"));
    let urls = UrlConfig {
        staging: format!("http://{staging}").into(),
        production: format!("http://localhost:{}", production.port()).into(),
    };
    let pages = prefetch_homepages(&urls, &scan_client(&urls));
    assert_eq!(&*pages.staging.html, b"staging");
    assert_eq!(&*pages.production.html, b"production");
    assert_eq!(&**pages.html(), b"staging");

    let urls = UrlConfig {
        staging: "".into(),
        production: "http://10.0.0.1".into(),
    };
    let pages = prefetch_homepages(&urls, &scan_client(&urls));
    assert!(!pages.staging.fetch.attempted());
    assert_eq!(pages.production.fetch.status, 0);
    assert_eq!(pages.production.fetch.url, "http://10.0.0.1/");
}

#[test]
fn a_catch_all_that_varies_per_request_is_unstable() {
    let n = Arc::new(AtomicUsize::new(0));
    let addr = serve(move |_, s| {
        let body = format!(
            "<!doctype html><html><body><div id=root></div><p>request {}</p></body></html>",
            n.fetch_add(1, Ordering::SeqCst)
        );
        reply(s, "200 OK", "", &body);
    });
    let shell = ProbeCache::default().catch_all(&client(addr), &format!("http://{addr}/"));
    assert!(shell.answers && shell.unstable && shell.html, "{shell:?}");
}

#[test]
fn a_stable_catch_all_echoing_the_path_has_one_digest() {
    let addr = serve(|path, s| {
        let body = format!("<!doctype html><link rel=canonical href=\"{path}\"><p>Not here</p>");
        reply(s, "200 OK", "", &body);
    });
    let shell = ProbeCache::default().catch_all(&client(addr), &format!("http://{addr}"));
    assert!(shell.answers && !shell.unstable, "{shell:?}");
    let other = page_digest(
        b"<!doctype html><link rel=canonical href=\"/privacy\"><p>Not here</p>",
        "/privacy",
    );
    assert!(shell.serves(&other));
    assert!(!shell.serves(&page_digest(b"<h1>Privacy policy</h1>", "/privacy")));
}

#[test]
fn a_host_that_answers_404_has_no_catch_all() {
    let addr = serve(|_, s| reply(s, "404 Not Found", "", "nope"));
    let shell = ProbeCache::default().catch_all(&client(addr), &format!("http://{addr}"));
    assert_eq!(shell, CatchAll::default());
}

#[test]
fn the_catch_all_probe_is_shared_per_scan() {
    let probes = Arc::new(AtomicUsize::new(0));
    let counter = probes.clone();
    let addr = serve(move |path, s| {
        if CATCH_ALL_PROBE_PATHS.contains(&path) {
            counter.fetch_add(1, Ordering::SeqCst);
        }
        reply(s, "404 Not Found", "", "");
    });
    let cache = ProbeCache::default();
    let client = client(addr);
    for _ in 0..3 {
        cache.catch_all(&client, &format!("http://{addr}"));
    }
    assert_eq!(probes.load(Ordering::SeqCst), 2);
}

#[test]
fn a_catch_all_probe_cut_short_by_the_deadline_is_asked_again() {
    let addr = serve(|_, s| reply(s, "200 OK", "Content-Type: text/plain\r\n", "shell"));
    let base = format!("http://{addr}");
    let cache = ProbeCache::default();
    for left in [0, 5] {
        let late = client(addr).with_deadline(Instant::now() + Duration::from_millis(left));
        assert!(!cache.catch_all(&late, &base).answers, "{left} ms left");
    }
    assert!(cache.catch_all(&client(addr), &base).answers);
}

#[test]
fn serves_file_ignores_an_unstable_html_shell() {
    let digest = [7u8; 32];
    let html_shell = CatchAll {
        answers: true,
        digest: [1; 32],
        unstable: true,
        html: true,
    };
    assert!(html_shell.serves(&digest));
    assert!(!html_shell.serves_file(&digest));
    assert!(CatchAll {
        html: false,
        ..html_shell.clone()
    }
    .serves_file(&digest));
    assert!(CatchAll {
        digest,
        unstable: false,
        ..html_shell
    }
    .serves_file(&digest));
}

#[test]
fn follows_a_same_site_redirect_to_the_final_page() {
    let addr = serve(|path, s| match path {
        "/privacy" => reply(
            s,
            "301 Moved Permanently",
            "Location: /privacy-policy\r\n",
            "",
        ),
        _ => reply(s, "200 OK", "", "policy"),
    });
    let answer = fetch_on_site(&client(addr), &format!("http://{addr}/privacy"));
    assert!(answer.ok());
    assert_eq!(
        (
            answer.status,
            answer.redirected,
            answer.body.as_slice(),
            answer.url
        ),
        (
            200,
            true,
            &b"policy"[..],
            format!("http://{addr}/privacy-policy")
        )
    );
}

#[test]
fn an_off_site_redirect_is_not_followed() {
    let addr = serve(|_, s| {
        reply(
            s,
            "302 Found",
            "Location: https://elsewhere.example/\r\n",
            "",
        )
    });
    let answer = fetch_on_site(&client(addr), &format!("http://{addr}/terms"));
    assert_eq!(
        (answer.status, answer.off_site, answer.ok()),
        (302, true, false)
    );
}

#[test]
fn a_redirect_to_a_login_page_is_an_auth_wall() {
    let addr = serve(|_, s| {
        reply(
            s,
            "302 Found",
            "Location: /users/sign_in?next=/terms\r\n",
            "",
        )
    });
    let answer = fetch_on_site(&client(addr), &format!("http://{addr}/terms"));
    assert_eq!(
        (answer.status, answer.auth_wall, answer.ok()),
        (302, true, false)
    );
}

#[test]
fn stops_after_four_same_site_hops() {
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = seen.clone();
    let addr = serve(move |path, s| {
        counter.fetch_add(1, Ordering::SeqCst);
        reply(s, "302 Found", &format!("Location: {path}x\r\n"), "");
    });
    let answer = fetch_on_site(&client(addr), &format!("http://{addr}/a"));
    assert_eq!(
        (answer.status, answer.url),
        (302, format!("http://{addr}/axxxx"))
    );
    assert_eq!(seen.load(Ordering::SeqCst), 5);
}

#[test]
fn an_unreachable_host_is_a_failed_answer() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let answer = fetch_on_site(&client(closed), &format!("http://{closed}/x"));
    assert!(answer.failed && !answer.ok());
    assert_eq!(answer.url, format!("http://{closed}/x"));
}

#[test]
fn redirect_targets_on_and_off_the_site() {
    for (from, location, want) in [
        ("http://example.com/a", "/b", Some("http://example.com/b")),
        (
            "http://example.com/a",
            "https://www.example.com/a",
            Some("https://www.example.com/a"),
        ),
        (
            "https://www.example.com/a/",
            "../b",
            Some("https://www.example.com/b"),
        ),
        ("http://example.com/", "https://example.org/", None),
        ("http://example.com/", "https://user@example.com/", None),
        ("http://example.com/", "ftp://example.com/", None),
        ("http://example.com/", "  ", None),
        ("http://a.vercel.app/", "https://b.vercel.app/", None),
        (
            "http://127.0.0.1:3000/",
            "/next",
            Some("http://127.0.0.1:3000/next"),
        ),
    ] {
        assert_eq!(
            resolve_on_site(from, location).as_deref(),
            want,
            "{from} -> {location}"
        );
    }
}

#[test]
fn same_site_hosts() {
    for (a, b, want) in [
        ("example.com", "www.example.com", true),
        ("Example.COM.", "example.com", true),
        ("shop.example.co.uk", "example.co.uk", true),
        ("example.com", "example.org", false),
        ("a.vercel.app", "b.vercel.app", false),
        ("a.github.io", "a.github.io", true),
        ("localhost", "localhost", true),
        ("app.localhost", "api.localhost", false),
        ("127.0.0.1", "localhost", false),
        ("", "", false),
        ("a..example.com", "example.com", false),
    ] {
        assert_eq!(same_site(a, b), want, "{a} vs {b}");
    }
}

#[test]
fn login_redirects() {
    for (location, want) in [
        ("/login", true),
        ("https://example.com/users/sign_in?next=/", true),
        ("/auth/callback", true),
        ("/account/settings", true),
        ("/session/new", true),
        ("/privacy-policy", false),
        ("", false),
        ("https://example.com/?redirect=login", false),
    ] {
        assert_eq!(is_auth_redirect(location), want, "{location}");
    }
}

#[test]
fn digests_ignore_per_request_tokens_and_the_path() {
    let a = page_digest(
        br#"<meta name="csrf-token" content="aaa"><script nonce="111"></script><input type=hidden value=1><p>/x not found</p>"#,
        "/x",
    );
    let b = page_digest(
        br#"<meta name="csrf-token" content="bbb"><script nonce="222"></script><input type=hidden value=2><p>/y not found</p>"#,
        "/y",
    );
    assert_eq!(a, b);
    assert_ne!(a, page_digest(b"<p>/x not found</p><p>more</p>", "/x"));
}

#[test]
fn html_by_content_type_or_first_bytes() {
    for (content_type, body, want) in [
        ("TEXT/HTML; charset=utf-8", &b"User-agent: *"[..], true),
        (
            "",
            b"\xef\xbb\xbf  <!-- build 4 -->\n<!DOCTYPE html><html>",
            true,
        ),
        ("", b"<HEAD>", true),
        ("text/plain", b"User-agent: *\nDisallow:", false),
        ("", b"<?xml version=\"1.0\"?><urlset>", false),
    ] {
        assert_eq!(
            looks_like_html(content_type, body),
            want,
            "{content_type:?}"
        );
    }
}

#[test]
fn challenge_pages() {
    let mut cf = HeaderMap::new();
    cf.insert("cf-mitigated", " Challenge ".parse().unwrap());
    assert!(is_challenge_page(&cf, b"<html>"));
    let none = HeaderMap::new();
    assert!(is_challenge_page(
        &none,
        b"<script src=/sucuri_cloudproxy_js></script>"
    ));
    assert!(is_challenge_page(
        &none,
        b"<iframe src=/_Incapsula_Resource?x=1>"
    ));
    assert!(!is_challenge_page(
        &none,
        format!("{}_Incapsula_Resource", "a".repeat(4096)).as_bytes()
    ));
    assert!(!is_challenge_page(
        &none,
        b"<title>Shop</title><script src=/sucuri.js></script>"
    ));
}
