use super::email_auth::{
    judge, lookup_first, mail_domain_candidates, production_host, truncate, Found,
};
use super::{CheckResult, Severity};
use crate::engine::config::{EmailAuthConfig, OptIn, PreflightConfig};
use crate::engine::dns::Error;
use std::collections::HashMap;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

const NOTE: &str = " (domain from production URL; set checks.emailAuth.domain to choose it)";
const ADD_SPF: &str = "Add SPF record: v=spf1 include:... ~all";
const ONE_SPF: &str = "Publish exactly one SPF record, for example: v=spf1 include:... ~all";
const GOOD_SPF: &str = "v=spf1 include:_spf.example.net ~all";
const GOOD_DMARC: &str = "v=DMARC1; p=reject";

fn config(domain: &str, production: &str) -> PreflightConfig {
    let mut cfg = PreflightConfig::default();
    cfg.checks.email_auth = OptIn::Enabled(EmailAuthConfig {
        domain: domain.into(),
    });
    cfg.urls.production = production.into();
    cfg
}

/// Runs the check against a fixed table of TXT records, where a name
/// missing from the table does not exist, and returns the result with the
/// names asked, sorted.
fn run_with(cfg: &PreflightConfig, records: &[(&str, &[&[u8]])]) -> (CheckResult, Vec<String>) {
    let table: HashMap<&str, &[&[u8]]> = records.iter().copied().collect();
    let asked = Mutex::new(Vec::new());
    let result = judge(cfg, &|name: &str| {
        asked.lock().unwrap().push(name.to_string());
        match table.get(name) {
            Some(r) => Ok(r.iter().map(|r| r.to_vec()).collect()),
            None => Err(Error::NotFound),
        }
    });
    let mut asked = asked.into_inner().unwrap();
    asked.sort();
    (result, asked)
}

fn run_domain(records: &[(&str, &[&[u8]])]) -> CheckResult {
    run_with(&config("example.com", ""), records).0
}

fn result(passed: bool, severity: Severity, message: &str, suggestions: &[&str]) -> CheckResult {
    CheckResult {
        details: Vec::new(),
        id: "email_auth",
        title: "Email authentication (SPF/DMARC)",
        passed,
        skipped: false,
        inconclusive: false,
        severity,
        message: message.into(),
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: suggestions.iter().map(|s| (*s).into()).collect(),
    }
}

fn warning(message: &str, suggestions: &[&str]) -> CheckResult {
    result(false, Severity::Warn, message, suggestions)
}

fn pass(message: &str) -> CheckResult {
    result(true, Severity::Info, message, &[])
}

fn skip(message: &str) -> CheckResult {
    CheckResult {
        skipped: true,
        ..result(false, Severity::Info, message, &[])
    }
}

#[test]
fn mail_domain_candidates_try_the_host_then_its_organizational_domain() {
    for (host, want) in [
        // www is typically a CNAME with no TXT records of its own.
        ("www.kobo.com", &["www.kobo.com", "kobo.com"][..]),
        ("kobo.com", &["kobo.com"]),
        ("WWW.Kobo.com.", &["www.kobo.com", "kobo.com"]),
        (
            "blog.shop.example.co.uk",
            &["blog.shop.example.co.uk", "example.co.uk"],
        ),
        ("www.mail.test", &["www.mail.test", "mail.test"]),
        ("localhost", &["localhost"]),
        ("", &[""]),
    ] {
        assert_eq!(mail_domain_candidates(host), want, "{host}");
    }
}

#[test]
fn production_host_keeps_only_names_worth_looking_up() {
    for (raw, want) in [
        (" https://WWW.Example.com./shop ", "www.example.com"),
        ("https://www.example.com:8443", "www.example.com"),
        ("http://localhost:3000", ""),
        ("http://127.0.0.1:8080", ""),
        ("http://[::ffff:192.0.2.1]/", ""),
        ("", ""),
        ("https://exa mple.com", ""),
    ] {
        assert_eq!(production_host(raw.as_bytes()), want, "{raw:?}");
    }
}

fn domains() -> Vec<String> {
    vec!["www.example.com".into(), "example.com".into()]
}

#[test]
fn lookup_first_falls_back_to_the_organizational_domain() {
    let got = lookup_first(&domains(), |d| match d {
        "example.com" => Found::Valid("v=DMARC1; p=reject".into()),
        _ => Found::Absent,
    });
    assert_eq!(
        got,
        (
            Found::Valid("v=DMARC1; p=reject".into()),
            "example.com".into()
        )
    );
}

#[test]
fn lookup_first_prefers_the_most_specific_domain() {
    let got = lookup_first(&domains(), |_| Found::Valid("v=spf1 -all".into()));
    assert_eq!(
        got,
        (Found::Valid("v=spf1 -all".into()), "www.example.com".into())
    );
}

#[test]
fn lookup_first_never_hides_a_failure_behind_the_parent() {
    let got = lookup_first(&domains(), |d| match d {
        "www.example.com" => Found::Failed("server misbehaving".into()),
        _ => Found::Valid("v=spf1 -all".into()),
    });
    assert_eq!(
        got,
        (
            Found::Failed("server misbehaving".into()),
            "www.example.com".into()
        )
    );
}

#[test]
fn lookup_first_reports_absent_when_no_domain_has_a_record() {
    assert_eq!(
        lookup_first(&domains(), |_| Found::Absent),
        (Found::Absent, String::new())
    );
}

/// A config with no domain checks the production URL's domain and says
/// where the domain came from.
#[test]
fn without_a_domain_the_production_host_is_checked() {
    let cfg = config("", "https://www.example.com/shop");
    let (got, asked) = run_with(
        &cfg,
        &[
            ("example.com", &[GOOD_SPF.as_bytes()]),
            ("_dmarc.example.com", &[GOOD_DMARC.as_bytes()]),
        ],
    );
    assert_eq!(
        got,
        pass(&format!("SPF and DMARC configured for example.com{NOTE}"))
    );
    assert_eq!(
        asked,
        [
            "_dmarc.example.com",
            "_dmarc.www.example.com",
            "example.com",
            "www.example.com"
        ]
    );

    let (got, _) = run_with(&cfg, &[]);
    assert_eq!(
        got,
        warning(
            &format!("Missing: SPF, DMARC for example.com{NOTE}"),
            &[ADD_SPF, "Add DMARC record at _dmarc.example.com"]
        )
    );
}

#[test]
fn without_a_domain_or_a_production_url_nothing_is_looked_up() {
    for production in ["", "http://localhost:3000", "http://10.0.0.7"] {
        let (got, asked) = run_with(&config("", production), &[]);
        assert_eq!(
            got,
            skip("Skipped: set checks.emailAuth.domain to the email sending domain (there is no production URL to take it from)")
        );
        assert!(asked.is_empty(), "{asked:?}");
    }
}

#[test]
fn a_hosting_platform_subdomain_is_not_looked_up() {
    let (got, asked) = run_with(&config("", "https://myapp.vercel.app"), &[]);
    assert_eq!(
        got,
        skip("Skipped: myapp.vercel.app is a hosting platform subdomain; set checks.emailAuth.domain to the email sending domain")
    );
    assert!(asked.is_empty(), "{asked:?}");
}

#[test]
fn a_platform_suffix_itself_and_a_country_suffix_are_looked_up() {
    let (got, asked) = run_with(&config("", "https://vercel.app"), &[]);
    assert_eq!(
        got.message,
        format!("Missing: SPF, DMARC for vercel.app{NOTE}")
    );
    assert_eq!(asked, ["_dmarc.vercel.app", "vercel.app"]);
    let (got, _) = run_with(&config("", "https://shop.example.co.uk"), &[]);
    assert_eq!(
        got.message,
        format!("Missing: SPF, DMARC for example.co.uk{NOTE}")
    );
}

/// An explicit domain is used as written: SPF on the domain itself, with
/// no note about the production URL.
#[test]
fn an_explicit_domain_is_checked_as_written() {
    let (got, asked) = run_with(
        &config("mail.example.com", "https://other.example.org"),
        &[
            ("mail.example.com", &[b"v=spf1 -all"]),
            ("_dmarc.mail.example.com", &[b"v=DMARC1; p=none"]),
        ],
    );
    assert_eq!(got, pass("SPF and DMARC configured for mail.example.com"));
    assert_eq!(asked, ["_dmarc.mail.example.com", "mail.example.com"]);
}

#[test]
fn dmarc_on_the_organizational_domain_covers_an_explicit_subdomain() {
    let (got, asked) = run_with(
        &config("mail.example.com", ""),
        &[
            ("mail.example.com", &[b"v=spf1 -all"]),
            ("_dmarc.example.com", &[GOOD_DMARC.as_bytes()]),
        ],
    );
    assert_eq!(
        got,
        pass("SPF configured for mail.example.com, DMARC for example.com")
    );
    assert_eq!(
        asked,
        [
            "_dmarc.example.com",
            "_dmarc.mail.example.com",
            "mail.example.com"
        ]
    );
}

/// Asserts that `spf` and `dmarc` records for example.com read as an
/// invalid record with `problem` and the one suggestion `fix`.
fn assert_invalid(spf: &[&str], dmarc: &[&str], problem: &str, fix: &str) {
    let spf: Vec<&[u8]> = spf.iter().map(|r| r.as_bytes()).collect();
    let dmarc: Vec<&[u8]> = dmarc.iter().map(|r| r.as_bytes()).collect();
    let got = run_domain(&[("example.com", &spf), ("_dmarc.example.com", &dmarc)]);
    assert_eq!(got, warning(&format!("Invalid record: {problem}"), &[fix]));
}

/// A record that exists and is wrong is a finding, not a lookup error.
#[test]
fn malformed_records_are_findings() {
    let dmarc_fix = "Publish exactly one DMARC record at _dmarc.example.com with a p= policy of none, quarantine, or reject";
    let dmarc = &[GOOD_DMARC];
    assert_invalid(
        &["v=spf1 -all", "v=spf1 include:a.example ~all"],
        dmarc,
        "SPF for example.com: multiple SPF records (v=spf1 -all)",
        ONE_SPF,
    );
    assert_invalid(
        &["v=spf1 inlcude:_spf.example.net ~all"],
        dmarc,
        "SPF for example.com: unknown SPF mechanism inlcude (v=spf1 inlcude:_spf.example.net ~all)",
        ONE_SPF,
    );
    assert_invalid(
        &["v=spf1"],
        dmarc,
        "SPF for example.com: SPF record has no mechanisms (v=spf1)",
        ONE_SPF,
    );
    assert_invalid(
        &["v=spf1 +all"],
        dmarc,
        "SPF for example.com: SPF record ends in +all, which lets any server send as this domain (v=spf1 +all)",
        ONE_SPF,
    );
    assert_invalid(
        &["v=spf1 include: -all"],
        dmarc,
        "SPF for example.com: SPF mechanism include is missing its argument (v=spf1 include: -all)",
        ONE_SPF,
    );
    assert_invalid(
        &[GOOD_SPF],
        &["v=DMARC1; rua=mailto:d@example.com"],
        "DMARC for example.com: DMARC record has no valid p= policy (v=DMARC1; rua=mailto:d@example.com)",
        dmarc_fix,
    );
    assert_invalid(
        &[GOOD_SPF],
        &["v=DMARC1; p=none; p=reject"],
        "DMARC for example.com: invalid or duplicate DMARC tag p (v=DMARC1; p=none; p=reject)",
        dmarc_fix,
    );
    assert_invalid(
        &[GOOD_SPF],
        &["v=DMARC1; p=none", "v=DMARC1; p=reject"],
        "DMARC for example.com: multiple DMARC records (v=DMARC1; p=none)",
        dmarc_fix,
    );
}

#[test]
fn spf_modifiers_and_mechanisms_that_are_allowed() {
    let record = "v=spf1 a mx/24 a/24 ptr ip4:192.0.2.0/24 ip6:2001:db8::/32 exists:%{i}.x.test redirect=_spf.x.test ?all";
    let got = run_domain(&[
        (
            "example.com",
            &[record.as_bytes(), b"google-site-verification=x"],
        ),
        ("_dmarc.example.com", &[GOOD_DMARC.as_bytes()]),
    ]);
    assert_eq!(got, pass("SPF and DMARC configured for example.com"));
    for (bad, problem) in [
        ("v=spf1 =x -all", "invalid SPF modifier =x"),
        ("v=spf1 all:x", "invalid SPF all mechanism"),
        (
            "v=spf1 ALL",
            "SPF record ends in all, which lets any server send as this domain",
        ),
    ] {
        let got = run_domain(&[
            ("example.com", &[bad.as_bytes()]),
            ("_dmarc.example.com", &[GOOD_DMARC.as_bytes()]),
        ]);
        let record = bad.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(
            got.message,
            format!("Invalid record: SPF for example.com: {problem} ({record})")
        );
    }
}

/// Tag names and policy values are case-insensitive, and the version tag
/// may have spaces around the equals sign.
#[test]
fn dmarc_spelling_is_case_insensitive() {
    for record in [
        "v=DMARC1; p=Reject",
        "v = DMARC1; p=quarantine",
        "v=DMARC1; P=NONE",
        "v=dmarc1;p=reject",
    ] {
        let got = run_domain(&[
            ("example.com", &[b"v=spf1 -all"]),
            ("_dmarc.example.com", &[record.as_bytes()]),
        ]);
        assert_eq!(
            got,
            pass("SPF and DMARC configured for example.com"),
            "{record}"
        );
    }
}

/// One malformed record must not hide that the other one is missing.
#[test]
fn an_invalid_record_and_a_missing_one_are_both_named() {
    let got = run_domain(&[("example.com", &[b"v=spf1 +all"])]);
    assert_eq!(
        got,
        warning(
            "Invalid record: SPF for example.com: SPF record ends in +all, which lets any server send as this domain (v=spf1 +all); DMARC missing",
            &[ONE_SPF, "Add DMARC record at _dmarc.example.com"]
        )
    );
}

#[test]
fn a_missing_record_shows_the_one_that_exists() {
    let long = "v=spf1 include:_spf.example.net include:_spf.other.example.net -all";
    let got = run_domain(&[("example.com", &[long.as_bytes()])]);
    assert_eq!(
        got,
        warning(
            "Missing: DMARC for example.com",
            &[
                "SPF: v=spf1 include:_spf.example.net include:_spf.other.exampl...",
                "Add DMARC record at _dmarc.example.com"
            ]
        )
    );
    let got = run_domain(&[("_dmarc.example.com", &[GOOD_DMARC.as_bytes()])]);
    assert_eq!(
        got,
        warning(
            "Missing: SPF for example.com",
            &[ADD_SPF, "DMARC: v=DMARC1; p=reject"]
        )
    );
}

#[test]
fn a_failed_lookup_is_inconclusive() {
    let cfg = config("example.com", "");
    let got = judge(&cfg, &|name: &str| match name {
        "example.com" => Err(Error::Failed(
            "lookup example.com on 192.0.2.53:53: server misbehaving".into(),
        )),
        _ => Ok(vec![GOOD_DMARC.as_bytes().to_vec()]),
    });
    assert_eq!(
        got,
        CheckResult {
            inconclusive: true,
            ..warning(
                "DNS lookup error for example.com: SPF lookup failed: lookup example.com on 192.0.2.53:53: server misbehaving",
                &[
                    "Check your network connection and DNS resolver",
                    "Verify checks.emailAuth.domain is the email sending domain"
                ]
            )
        }
    );
}

#[test]
fn a_malformed_record_outranks_a_failed_lookup() {
    let cfg = config("example.com", "");
    let got = judge(&cfg, &|name: &str| match name {
        "example.com" => Ok(vec![b"v=spf1 +all".to_vec()]),
        _ => Err(Error::Failed("i/o timeout".into())),
    });
    assert_eq!(
        got,
        warning(
            "Invalid record: SPF for example.com: SPF record ends in +all, which lets any server send as this domain (v=spf1 +all)",
            &[ONE_SPF]
        )
    );
}

/// Known difference email-auth-lookups-run-together in
/// tests/parity/known_differences.json.
#[test]
fn spf_and_dmarc_lookups_wait_together() {
    let cfg = config("example.com", "");
    let start = Instant::now();
    let got = judge(&cfg, &|_: &str| {
        thread::sleep(Duration::from_secs(1));
        Err(Error::Failed("i/o timeout".into()))
    });
    let took = start.elapsed();
    assert_eq!(
        got.message,
        "DNS lookup error for example.com: SPF lookup failed: i/o timeout; DMARC lookup failed: i/o timeout"
    );
    assert!(took < Duration::from_millis(1900), "took {took:?}");
}

/// Known difference email-auth-record-text-is-whole-characters in
/// tests/parity/known_differences.json.
#[test]
fn record_text_is_cut_at_whole_characters_and_bad_bytes_read_as_one_mark() {
    assert_eq!(
        truncate(&format!("{}é tail", "a".repeat(56)), 60),
        format!("{}...", "a".repeat(56))
    );
    assert_eq!(truncate("short", 60), "short");
    let got = run_domain(&[
        ("example.com", &[b"v=spf1 \xe2\x82 -all"]),
        ("_dmarc.example.com", &[GOOD_DMARC.as_bytes()]),
    ]);
    assert_eq!(
        got.message,
        "Invalid record: SPF for example.com: unknown SPF mechanism \u{fffd} (v=spf1 \u{fffd} -all)"
    );
}

#[test]
fn records_from_dns_are_judged_as_text() {
    let got = run_domain(&[
        (
            "example.com",
            &[b"v=spf1 \xc4\xb0nclude:_spf.example.net -all"],
        ),
        ("_dmarc.example.com", &[b"v=DMARC1; p=quarant\xc4\xb0ne"]),
    ]);
    assert_eq!(got, pass("SPF and DMARC configured for example.com"));
}
