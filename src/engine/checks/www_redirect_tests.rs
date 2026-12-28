use super::error_pages_tests::{suggestions, url};
use super::www_redirect::{final_answer, judge, platform_host, Answer, Failure, Landed};
use super::{CheckResult, Severity};
use crate::engine::http::tests::{reply, serve};
use crate::engine::http::{Client, Error};
use std::collections::HashMap;
use std::io::Read;
use std::net::{SocketAddr, TcpListener};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

fn verdict(r: &CheckResult) -> (bool, bool, bool, Severity, &str) {
    (
        r.passed,
        r.skipped,
        r.inconclusive,
        r.severity,
        r.message.as_str(),
    )
}

fn landed(url: &str, status: u16) -> Answer {
    Ok(Landed {
        url: url.into(),
        status,
    })
}

/// Runs the check with `answers` standing in for the network, and returns
/// the result and the URLs asked, sorted.
fn run(production: &str, answers: &[(&str, Answer)]) -> (CheckResult, Vec<String>) {
    let answers: HashMap<&str, Answer> = answers.iter().cloned().collect();
    let asked = Mutex::new(Vec::new());
    let r = judge(production, |u| {
        asked.lock().unwrap().push(u.to_string());
        answers
            .get(u)
            .cloned()
            .unwrap_or_else(|| panic!("asked {u}"))
    });
    let mut asked = asked.into_inner().unwrap();
    asked.sort();
    (r, asked)
}

#[test]
fn names_with_no_www_counterpart_are_skipped_without_a_request() {
    for (production, message) in [
        ("", "No production URL configured"),
        ("http://localhost:3000", "Skipped for local URL"),
        ("https://myapp.test", "Skipped for local URL"),
        (
            "https://app.preflight.sh",
            "Skipped for subdomain app.preflight.sh",
        ),
        ("https://10.0.0.1", "Skipped for IP address 10.0.0.1"),
        ("https://[fd00::1]:8443", "Skipped for IP address fd00::1"),
        (
            "http://[::ffff:192.168.1.1]",
            "Skipped for IP address ::ffff:192.168.1.1",
        ),
        ("https://203.0.113.9", "Skipped for IP address 203.0.113.9"),
        (
            "https://myapp.vercel.app",
            "Skipped for platform subdomain myapp.vercel.app",
        ),
        (
            "https://myapp.netlify.app",
            "Skipped for platform subdomain myapp.netlify.app",
        ),
        (
            "https://user.github.io",
            "Skipped for platform subdomain user.github.io",
        ),
        (
            "https://myapp.pages.dev",
            "Skipped for platform subdomain myapp.pages.dev",
        ),
    ] {
        let (r, asked) = run(production, &[]);
        assert_eq!(
            (verdict(&r), asked.len()),
            ((false, true, false, Severity::Info, message), 0)
        );
    }
    let (r, _) = run("https://exa mple.com", &[]);
    assert_eq!(
        verdict(&r),
        (
            false,
            false,
            false,
            Severity::Warn,
            "Invalid production URL"
        )
    );
}

#[test]
fn a_name_that_answers_an_error_on_its_own_host_is_a_warning() {
    let (r, _) = run(
        "https://example.com",
        &[
            (
                "https://www.example.com",
                landed("https://www.example.com/", 404),
            ),
            ("https://example.com", landed("https://example.com/", 200)),
        ],
    );
    assert_eq!(
        verdict(&r),
        (
            false,
            false,
            false,
            Severity::Warn,
            "www.example.com resolves but answers HTTP 404 instead of serving or redirecting"
        )
    );
    assert_eq!(
        suggestions(&r),
        ["Configure the web server or CDN to redirect this name to your canonical URL"]
    );
}

#[test]
fn a_blocked_name_is_inconclusive() {
    let (r, _) = run(
        "https://example.com",
        &[
            (
                "https://www.example.com",
                landed("https://www.example.com/", 403),
            ),
            ("https://example.com", landed("https://example.com/", 200)),
        ],
    );
    assert_eq!(
        verdict(&r),
        (
            false,
            false,
            true,
            Severity::Warn,
            "Could not verify the www redirect: www.example.com blocked (HTTP 403)"
        )
    );
}

#[test]
fn a_redirect_passes_whatever_the_page_it_lands_on_answers() {
    let (r, _) = run(
        "https://www.example.com",
        &[
            (
                "https://www.example.com",
                landed("https://example.com/", 403),
            ),
            ("https://example.com", landed("https://example.com/", 403)),
        ],
    );
    assert_eq!(
        verdict(&r),
        (
            true,
            false,
            false,
            Severity::Info,
            "Both redirect to non-www (example.com)"
        )
    );
    let (r, _) = run(
        "https://example.com",
        &[
            (
                "https://www.example.com",
                landed("https://www.example.com/", 200),
            ),
            (
                "https://example.com",
                landed("https://www.example.com/", 200),
            ),
        ],
    );
    assert_eq!(r.message, "Both redirect to www (www.example.com)");
}

#[test]
fn both_names_serving_on_their_own_hosts_pass() {
    let (r, _) = run(
        "https://example.com",
        &[
            (
                "https://www.example.com",
                landed("https://www.example.com/", 200),
            ),
            ("https://example.com", landed("https://example.com/", 301)),
        ],
    );
    assert_eq!(
        verdict(&r),
        (
            true,
            false,
            false,
            Severity::Info,
            "Both www and non-www resolve correctly"
        )
    );
}

#[test]
fn the_port_is_kept() {
    let (r, asked) = run(
        "https://example.com:8443",
        &[
            (
                "https://www.example.com:8443",
                landed("https://example.com:8443/", 200),
            ),
            (
                "https://example.com:8443",
                landed("https://example.com:8443/", 200),
            ),
        ],
    );
    assert!(r.passed, "{}", r.message);
    assert_eq!(
        asked,
        ["https://example.com:8443", "https://www.example.com:8443"]
    );
    let (_, asked) = run(
        "http://Example.com",
        &[
            ("http://www.Example.com", landed("http://Example.com/", 200)),
            ("http://Example.com", landed("http://Example.com/", 200)),
        ],
    );
    assert_eq!(asked, ["http://Example.com", "http://www.Example.com"]);
}

#[test]
fn names_landing_on_different_domains_are_a_warning() {
    let (r, _) = run(
        "https://example.com",
        &[
            ("https://www.example.com", landed("https://other.net/", 200)),
            ("https://example.com", landed("https://example.com/", 200)),
        ],
    );
    assert_eq!(
        verdict(&r),
        (
            false,
            false,
            false,
            Severity::Warn,
            "www and non-www resolve to different domains"
        )
    );
    assert_eq!(
        suggestions(&r),
        [
            "Configure redirects so both point to your canonical URL",
            "www → other.net, non-www → example.com"
        ]
    );
}

#[test]
fn a_name_with_no_answer_says_what_went_wrong() {
    let ok = landed("https://example.com/", 200);
    let (r, _) = run(
        "https://example.com",
        &[
            ("https://www.example.com", Err(Failure::Unresolved)),
            ("https://example.com", ok.clone()),
        ],
    );
    assert_eq!(
        (verdict(&r), suggestions(&r)),
        (
            (
                false,
                false,
                false,
                Severity::Warn,
                "www.example.com does not resolve"
            ),
            vec![
                "Add a CNAME or A record for www subdomain",
                "Or redirect www to non-www in your DNS/CDN"
            ]
        )
    );
    let (r, _) = run(
        "https://www.example.com",
        &[
            ("https://www.example.com", ok.clone()),
            ("https://example.com", Err(Failure::Certificate)),
        ],
    );
    assert_eq!(
        (verdict(&r), suggestions(&r)),
        (
            (
                false,
                false,
                false,
                Severity::Warn,
                "example.com (non-www) has a TLS certificate error"
            ),
            vec![
                "Add an A record for the apex domain",
                "Or redirect non-www to www in your DNS/CDN"
            ]
        )
    );
    let (r, _) = run(
        "https://example.com",
        &[
            ("https://www.example.com", Err(Failure::Timeout)),
            ("https://example.com", Err(Failure::Unreachable)),
        ],
    );
    assert_eq!(
        (verdict(&r), suggestions(&r)),
        (
            (
                false,
                false,
                false,
                Severity::Warn,
                "Neither www nor non-www is reachable (www timed out, non-www is unreachable)"
            ),
            vec![
                "Check your DNS configuration",
                "Ensure both www and non-www have DNS records"
            ]
        )
    );
}

#[test]
fn request_errors_are_told_apart() {
    for (error, want) in [
        (Error::Unresolved("lookup x".into()), Failure::Unresolved),
        (
            Error::Certificate("io: invalid peer certificate: UnknownIssuer".into()),
            Failure::Certificate,
        ),
        (Error::Timeout("timeout: global".into()), Failure::Timeout),
        (
            Error::Request("connection refused".into()),
            Failure::Unreachable,
        ),
        (
            Error::PrivateAddress("10.0.0.1".parse().unwrap()),
            Failure::Unreachable,
        ),
    ] {
        assert_eq!(Failure::of(&error), want);
    }
}

/// Refuses HEAD with a 405. GET is redirected from / to /home, answered
/// at /home, and dropped unanswered at /drop.
fn head_refusing_site() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && s.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head);
            match head.split(' ').take(2).collect::<Vec<_>>()[..] {
                ["HEAD", _] => reply(&mut s, "405 Method Not Allowed", "", ""),
                ["GET", "/"] => reply(&mut s, "302 Found", "Location: /home\r\n", ""),
                ["GET", "/home"] => reply(&mut s, "200 OK", "", "home"),
                _ => {}
            }
        }
    });
    addr
}

#[test]
fn head_is_asked_again_with_get_when_it_gets_an_error() {
    let addr = head_refusing_site();
    let client = Client::new(Duration::from_secs(2), &[addr.to_string()]);
    assert_eq!(
        final_answer(&client, &url(addr)),
        landed(&format!("{}/home", url(addr)), 200)
    );
    let drop = format!("{}/drop", url(addr));
    assert_eq!(final_answer(&client, &drop), landed(&drop, 405));
    let redirect = url(serve(|path, s| match path {
        "/" => reply(s, "301 Moved Permanently", "Location: /en/\r\n", ""),
        _ => reply(s, "200 OK", "", "home"),
    }));
    let client = Client::new(Duration::from_secs(2), &[redirect[7..].to_string()]);
    assert_eq!(
        final_answer(&client, &redirect),
        landed(&format!("{redirect}/en/"), 200)
    );
    let closed = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    // Windows retries a refused connection for about two seconds.
    let client = Client::new(Duration::from_secs(10), &[closed.to_string()]);
    assert_eq!(
        final_answer(&client, &url(closed)),
        Err(Failure::Unreachable)
    );
    assert_eq!(
        final_answer(&Client::new(Duration::from_secs(2), &[]), &url(addr)),
        Err(Failure::Unreachable)
    );
}

#[test]
fn platform_hosts() {
    for host in [
        "myapp.vercel.app",
        "myapp.netlify.app",
        "myapp.pages.dev",
        "user.github.io",
        "myapp.fly.dev",
        "myapp.herokuapp.com",
        "myapp.web.app",
        "MyApp.Vercel.App.",
    ] {
        assert!(platform_host(host), "{host}");
    }
    for host in [
        "example.com",
        "www.example.com",
        "example.co.uk",
        "app.example.dev",
        "localhost",
        "example.invalid",
        "vercel.app",
    ] {
        assert!(!platform_host(host), "{host}");
    }
}
