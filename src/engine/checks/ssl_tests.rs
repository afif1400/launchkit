use super::error_pages_tests::suggestions;
use super::ssl::{expires_in, expiry_result, judge, Validity};
use super::{CheckResult, Severity};
use crate::engine::http::Url;

const HOUR: i128 = 3_600_000_000_000;
const DAY: i128 = 24 * HOUR;
const NOW: i128 = 1_900_000_000 * 1_000_000_000;

fn verdict(r: &CheckResult) -> (bool, bool, Severity, &str) {
    (r.passed, r.skipped, r.severity, r.message.as_str())
}

/// A certificate that has `lifetime` and `remaining` left at NOW.
fn window(lifetime: i128, remaining: i128) -> Validity {
    Validity {
        not_before: NOW + remaining - lifetime,
        not_after: NOW + remaining,
    }
}

fn no_network(_: &Url) -> CheckResult {
    panic!("graded without a handshake to make")
}

#[test]
fn expiry_is_graded_by_the_time_left() {
    for (remaining, want) in [
        (
            3 * DAY,
            (
                false,
                false,
                Severity::Error,
                "SSL certificate expires in 3 days",
            ),
        ),
        (
            20 * DAY,
            (
                false,
                false,
                Severity::Warn,
                "SSL certificate expires in 20 days",
            ),
        ),
        (
            60 * DAY,
            (true, false, Severity::Info, "Valid, expires in 60 days"),
        ),
    ] {
        let r = expiry_result(window(300 * DAY + remaining, remaining), NOW);
        assert_eq!(verdict(&r), want);
    }
    let r = expiry_result(window(300 * DAY, 3 * DAY), NOW);
    assert_eq!(
        suggestions(&r),
        [
            "Renew your SSL certificate soon",
            "Consider enabling auto-renewal"
        ]
    );
    let r = expiry_result(window(300 * DAY, 20 * DAY), NOW);
    assert_eq!(suggestions(&r), ["Plan to renew your SSL certificate"]);
}

#[test]
fn expiry_windows_scale_with_a_short_lifetime() {
    for (lifetime, remaining, want) in [
        (160 * HOUR, 159 * HOUR, Severity::Info),
        (160 * HOUR, 60 * HOUR, Severity::Info),
        (160 * HOUR, 40 * HOUR, Severity::Warn),
        (160 * HOUR, 10 * HOUR, Severity::Error),
        (45 * DAY, 29 * DAY, Severity::Info),
        (45 * DAY, 10 * DAY, Severity::Warn),
        (45 * DAY, 3 * DAY, Severity::Error),
        (90 * DAY, 29 * DAY, Severity::Warn),
        (365 * DAY, 20 * DAY, Severity::Warn),
        (365 * DAY, 5 * DAY, Severity::Error),
    ] {
        let r = expiry_result(window(lifetime, remaining), NOW);
        assert_eq!(r.severity, want, "{lifetime} {remaining}: {}", r.message);
    }
}

#[test]
fn time_left_reads_in_hours_under_two_days() {
    assert_eq!(expires_in(10 * HOUR), "10 hours");
    assert_eq!(expires_in(47 * HOUR + 59 * 60 * 1_000_000_000), "47 hours");
    assert_eq!(expires_in(20 * DAY), "20 days");
    assert_eq!(expires_in(20 * DAY + 12 * HOUR), "21 days");
    assert_eq!(expires_in(20 * DAY + 11 * HOUR), "20 days");
}

#[test]
fn a_local_url_is_skipped() {
    for url in [
        "http://localhost:3000",
        "http://myapp.test",
        "http://127.0.0.1:8080",
        "localhost:3000",
        "https://myapp.ddev.site",
    ] {
        let r = judge(url, |_| panic!("asked the network"), no_network);
        assert_eq!(
            verdict(&r),
            (false, true, Severity::Info, "Skipped for local URL"),
            "{url}"
        );
    }
    let r = judge("", |_| None, no_network);
    assert_eq!(
        verdict(&r),
        (false, true, Severity::Info, "No production URL configured")
    );
}

#[test]
fn a_url_without_a_scheme_says_so() {
    let r = judge("example.com", |_| None, no_network);
    assert_eq!(
        verdict(&r),
        (
            false,
            false,
            Severity::Warn,
            "Production URL has no scheme: example.com"
        )
    );
    assert_eq!(
        suggestions(&r),
        ["Write the production URL in launchkit.yml with its scheme, e.g. https://example.com"]
    );
    let r = judge("//example.com", |_| None, no_network);
    assert_eq!(
        suggestions(&r),
        ["Write the production URL in launchkit.yml with its scheme, e.g. https://example.com"]
    );
    let r = judge("example.com:443", |_| None, no_network);
    assert_eq!(r.message, "Production URL has no scheme: example.com:443");
    let r = judge("10.0.0.1:443", |_| None, no_network);
    assert_eq!(
        verdict(&r),
        (false, false, Severity::Warn, "Invalid production URL")
    );
}

#[test]
fn plain_http_that_does_not_reach_https_is_an_error() {
    let r = judge("http://example.com", |_| None, no_network);
    assert_eq!(
        verdict(&r),
        (
            false,
            false,
            Severity::Error,
            "Production URL does not use HTTPS"
        )
    );
    assert_eq!(
        suggestions(&r),
        [
            "Use HTTPS for your production site",
            "Get a free SSL certificate from Let's Encrypt"
        ]
    );
}

#[test]
fn plain_http_that_redirects_to_https_grades_the_landing_host() {
    let upgrade = |_: &Url| Url::parse("https://www.example.com/");
    let good = |u: &Url| {
        assert_eq!(u.host, "www.example.com");
        expiry_result(window(300 * DAY, 60 * DAY), NOW)
    };
    let r = judge("http://example.com", upgrade, good);
    assert_eq!(
        verdict(&r),
        (
            false,
            false,
            Severity::Warn,
            "Production URL is written with http:// but redirects to HTTPS (valid, expires in 60 days)"
        )
    );
    assert_eq!(
        suggestions(&r),
        ["Write the production URL in launchkit.yml with https://"]
    );

    let bad = |_: &Url| expiry_result(window(300 * DAY, 3 * DAY), NOW);
    let r = judge("http://example.com", upgrade, bad);
    assert_eq!(
        verdict(&r),
        (
            false,
            false,
            Severity::Error,
            "SSL certificate expires in 3 days (production URL is written with http:// and redirects to HTTPS)"
        )
    );
    assert_eq!(
        suggestions(&r),
        [
            "Renew your SSL certificate soon",
            "Consider enabling auto-renewal",
            "Write the production URL in launchkit.yml with https://"
        ]
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod live {
    use super::*;
    use crate::engine::checks::ssl::{grade_addrs, validity};
    use crate::engine::http::tests::{new_ca, serve_without_chain};
    use crate::engine::http::TIMEOUT;
    use rustls::RootCertStore;
    use std::net::{SocketAddr, TcpListener};
    use std::sync::Arc;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    const NOT_BEFORE: i64 = 1_893_456_000; // 2030-01-01
    const NOT_AFTER: i64 = 1_901_232_000; // 2030-04-01

    struct Host {
        addr: SocketAddr,
        roots: Arc<RootCertStore>,
        der: Vec<u8>,
    }

    /// A TLS host whose certificate for `names`, valid through the first
    /// quarter of 2030, is signed by a CA in `roots`, or by one that is
    /// not when `trusted` is false.
    fn host(names: &[&str], trusted: bool) -> Host {
        let (ca, issuer) = new_ca("Test CA", None);
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params =
            rcgen::CertificateParams::new(names.iter().map(|n| n.to_string()).collect::<Vec<_>>())
                .unwrap();
        params.not_before = rcgen::date_time_ymd(2030, 1, 1);
        params.not_after = rcgen::date_time_ymd(2030, 4, 1);
        let cert = params.signed_by(&key, &issuer).unwrap();
        let mut roots = RootCertStore::empty();
        if trusted {
            roots.add(ca.der().clone()).unwrap();
        }
        Host {
            addr: serve_without_chain(&cert, &key),
            roots: Arc::new(roots),
            der: cert.der().to_vec(),
        }
    }

    fn at(unix: i64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(unix as u64)
    }

    fn grade(host: &Host, name: &str, unix: i64) -> CheckResult {
        let deadline = Instant::now() + TIMEOUT;
        grade_addrs(&[host.addr], name, &host.roots, at(unix), deadline)
    }

    #[test]
    fn validity_is_read_from_the_certificate() {
        let h = host(&["127.0.0.1"], true);
        assert_eq!(
            validity(&h.der),
            Some(Validity {
                not_before: i128::from(NOT_BEFORE) * 1_000_000_000,
                not_after: i128::from(NOT_AFTER) * 1_000_000_000,
            })
        );
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::new()).unwrap();
        params.not_after = rcgen::date_time_ymd(2051, 6, 1);
        let late = params.self_signed(&key).unwrap();
        assert_eq!(
            validity(late.der()).map(|v| v.not_after),
            Some(2_569_190_400 * 1_000_000_000)
        );
        assert_eq!(validity(&h.der[..h.der.len() / 2]), None);
        assert_eq!(validity(b""), None);
    }

    #[test]
    fn a_trusted_certificate_is_graded_by_its_expiry() {
        let h = host(&["127.0.0.1"], true);
        let r = grade(&h, "127.0.0.1", NOT_AFTER - 12 * 86_400);
        assert_eq!(
            verdict(&r),
            (
                false,
                false,
                Severity::Warn,
                "SSL certificate expires in 12 days"
            )
        );
        let r = grade(&h, "127.0.0.1", NOT_BEFORE + 86_400);
        assert_eq!(
            verdict(&r),
            (true, false, Severity::Info, "Valid, expires in 89 days")
        );
    }

    #[test]
    fn a_rejected_certificate_names_what_is_wrong_with_it() {
        let named = host(&["127.0.0.1"], true);
        let r = grade(&named, "127.0.0.1", NOT_AFTER + 5 * 86_400 + 3_600);
        assert_eq!(
            (verdict(&r), suggestions(&r)),
            (
                (
                    false,
                    false,
                    Severity::Error,
                    "SSL certificate expired 5 days ago"
                ),
                vec!["Renew your SSL certificate immediately"]
            )
        );
        let r = grade(&named, "127.0.0.1", NOT_BEFORE - 86_400);
        assert_eq!(
            (verdict(&r), suggestions(&r)),
            (
                (
                    false,
                    false,
                    Severity::Error,
                    "SSL certificate is not valid yet"
                ),
                vec!["Check the clock on the host that issued the certificate"]
            )
        );

        let other_name = host(&["example.com"], true);
        let r = grade(&other_name, "localhost", NOT_BEFORE + 86_400);
        assert_eq!(
            (verdict(&r), suggestions(&r)),
            (
                (
                    false,
                    false,
                    Severity::Error,
                    "Certificate hostname mismatch"
                ),
                vec!["Issue a certificate that covers localhost"]
            )
        );

        let unknown_ca = host(&["127.0.0.1"], false);
        let r = grade(&unknown_ca, "127.0.0.1", NOT_BEFORE + 86_400);
        assert_eq!(
            (verdict(&r), suggestions(&r)),
            (
                (
                    false,
                    false,
                    Severity::Error,
                    "Certificate is not trusted (self-signed or unknown issuer)"
                ),
                vec!["Use a certificate from a trusted CA such as Let's Encrypt"]
            )
        );
    }

    #[test]
    fn a_host_that_refuses_the_connection_is_a_warning() {
        let closed = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let h = host(&["127.0.0.1"], true);
        let r = grade_addrs(
            &[closed],
            "127.0.0.1",
            &h.roots,
            at(NOT_BEFORE),
            Instant::now() + TIMEOUT,
        );
        assert_eq!((r.passed, r.severity), (false, Severity::Warn));
        assert!(
            r.message.starts_with("Could not connect: "),
            "{}",
            r.message
        );
    }

    #[test]
    fn a_later_address_that_verifies_wins() {
        let closed = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let h = host(&["127.0.0.1"], true);
        let r = grade_addrs(
            &[closed, h.addr],
            "127.0.0.1",
            &h.roots,
            at(NOT_AFTER - 40 * 86_400),
            Instant::now() + TIMEOUT,
        );
        assert_eq!(
            verdict(&r),
            (true, false, Severity::Info, "Valid, expires in 40 days")
        );
    }

    #[test]
    fn a_peer_that_stalls_mid_handshake_is_abandoned_at_the_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            // A 16 KiB handshake record that arrives a byte at a time.
            let mut chunk: &[u8] = b"\x16\x03\x03\x40\x00";
            for _ in 0..200 {
                if std::io::Write::write_all(&mut s, chunk).is_err() {
                    return;
                }
                chunk = b"\0";
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let h = host(&["127.0.0.1"], true);
        let start = Instant::now();
        let r = grade_addrs(
            &[addr],
            "127.0.0.1",
            &h.roots,
            at(NOT_BEFORE),
            start + Duration::from_millis(300),
        );
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
        assert_eq!(
            verdict(&r),
            (
                false,
                false,
                Severity::Warn,
                &*format!("Could not connect: tls handshake with {addr}: i/o timeout")
            )
        );
    }

    #[test]
    fn a_production_host_on_a_private_address_is_never_dialed() {
        for url in [
            "https://10.255.255.1",
            "https://[fd00::1]:8443",
            "https://169.254.169.254",
        ] {
            let r = super::super::ssl::run(&crate::engine::checks::Context {
                root: std::path::Path::new("."),
                config: &crate::engine::config::LaunchkitConfig {
                    urls: crate::engine::config::UrlConfig {
                        production: url.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                tracked: Default::default(),
            });
            assert_eq!(
                verdict(&r),
                (
                    false,
                    false,
                    Severity::Warn,
                    "Refused to connect: production URL resolved to a private/loopback address"
                ),
                "{url}"
            );
        }
    }
}
