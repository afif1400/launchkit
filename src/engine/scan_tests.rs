use super::checks::{CheckResult, FileCoverage, Severity};
use super::config::LaunchkitConfig;
use super::report::{exit_code, go_json_string, summary, Summary};
use super::select::{self, Flags};
use super::services::{Evidence, LiveProbe};
use super::*;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Deserialize)]
struct Case {
    #[serde(default)]
    files: BTreeMap<String, String>,
    #[serde(default)]
    sized: BTreeMap<String, usize>,
    args: Vec<String>,
    go: BTreeMap<String, Run>,
}

#[derive(Deserialize, Debug, PartialEq)]
struct Run {
    exit: u8,
    stdout: String,
    stderr: String,
}

fn build(project: &Path, case: &Case) {
    let sized = case.sized.iter().map(|(rel, n)| (rel, vec![b'a'; *n]));
    let files = case
        .files
        .iter()
        .map(|(rel, text)| (rel, text.as_bytes().to_vec()));
    for (rel, body) in files.chain(sized) {
        let path = project.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
}

fn run(project: &Path, args: &[&str]) -> Run {
    let mut argv: Vec<OsString> = args.iter().map(OsString::from).collect();
    argv.push(project.into());
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let exit = scan_command(&argv, None, &mut out, &mut err, false);
    let shown = |b: Vec<u8>| {
        String::from_utf8(b)
            .unwrap()
            .replace(project.to_str().unwrap(), "<project>")
    };
    let stdout = shown(out)
        .split_inclusive('\n')
        .filter(|l| !l.starts_with("  \"cli_version\": "))
        .collect();
    Run {
        exit,
        stdout,
        stderr: shown(err),
    }
}

/// The report without `finding_ids`.
fn without_finding_ids(report: &str) -> String {
    let mut inside = false;
    report
        .split_inclusive('\n')
        .filter(|line| {
            inside |= *line == "      \"finding_ids\": [\n";
            let keep = !inside;
            inside &= *line != "      ],\n";
            keep
        })
        .collect()
}

/// The cases in tests/parity/scan, against the Go output
/// tests/parity/capture_scan.py recorded. Go named findings in fewer checks,
/// so names it did not report are left out of the comparison.
#[test]
fn matches_go_on_scan_cases() {
    let mut failures = Vec::new();
    for entry in fs::read_dir("tests/parity/scan").unwrap() {
        let text = fs::read_to_string(entry.unwrap().path()).unwrap();
        let cases: BTreeMap<String, Case> = serde_json::from_str(&text).unwrap();
        for (name, case) in cases {
            let tmp = tempfile::tempdir().unwrap();
            let project = tmp.path().join("project");
            fs::create_dir(&project).unwrap();
            build(&project, &case);
            let args: Vec<&str> = case.args.iter().map(String::as_str).collect();
            let json_args = [&["--ci", "--format", "json"], args.as_slice()].concat();
            for (mode, args) in [("json", json_args.as_slice()), ("human", args.as_slice())] {
                let mut rust = run(&project, args);
                if !case.go[mode].stdout.contains("\"finding_ids\"") {
                    rust.stdout = without_finding_ids(&rust.stdout);
                }
                if rust != case.go[mode] {
                    failures.push(format!(
                        "{name} {mode}\n  go:   {:?}\n  rust: {rust:?}",
                        case.go[mode]
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn reports_a_bad_path() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("file");
    fs::write(&file, "").unwrap();
    let missing = run(&tmp.path().join("nope"), &[]);
    assert_eq!(
        (missing.exit, missing.stderr.as_str()),
        (64, "path does not exist: <project>\n")
    );
    let not_dir = run(&file, &[]);
    assert_eq!(
        (not_dir.exit, not_dir.stderr.as_str()),
        (64, "path is not a directory: <project>\n")
    );
    let two = run(tmp.path(), &["extra"]);
    assert_eq!(
        (two.exit, two.stderr.as_str()),
        (
            64,
            "Error: accepts at most 1 arg(s), received 2\nRun 'launchkit --help' for usage.\n"
        )
    );
}

#[test]
fn reads_flag_values_as_csv() {
    let ids = |v: &str| {
        read_csv(v.as_bytes()).map(|ids| {
            ids.iter()
                .map(|i| String::from_utf8_lossy(i).into_owned())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(ids("a,b"), Ok(vec!["a".into(), "b".into()]));
    assert_eq!(ids(""), Ok(vec![]));
    assert_eq!(ids("a,"), Ok(vec!["a".into(), "".into()]));
    assert_eq!(ids("\n\na\nb"), Ok(vec!["a".into()]));
    assert_eq!(ids("\"a,b\",c"), Ok(vec!["a,b".into(), "c".into()]));
    assert_eq!(ids("\"a\"\"b\""), Ok(vec!["a\"b".into()]));
    assert_eq!(ids("\"a\nb\""), Ok(vec!["a\nb".into()]));
    assert_eq!(ids("a\r\n"), Ok(vec!["a".into()]));
    assert_eq!(ids("\n"), Err("EOF".into()));
    let err = |at: &str, what: &str| Err(format!("{at}{what}"));
    assert_eq!(
        ids("ab,c\"d"),
        err("parse error on line 1, column 5: ", BARE_QUOTE)
    );
    assert_eq!(
        ids("\n\nq\""),
        err("parse error on line 3, column 2: ", BARE_QUOTE)
    );
    assert_eq!(
        ids("\"a\"\"b\"x"),
        err("parse error on line 1, column 6: ", QUOTE_ERROR)
    );
    assert_eq!(
        ids("\"ab"),
        err("parse error on line 1, column 4: ", QUOTE_ERROR)
    );
    assert_eq!(
        ids("\"a\nbc"),
        err(
            "record on line 1; parse error on line 2, column 3: ",
            QUOTE_ERROR
        )
    );
    assert_eq!(
        ids("\"a\n\"b"),
        err(
            "record on line 1; parse error on line 2, column 1: ",
            QUOTE_ERROR
        )
    );
}

#[test]
fn writes_strings_as_encoding_json_does() {
    assert_eq!(go_json_string(b"a<b>&c"), r#""a\u003cb\u003e\u0026c""#);
    assert_eq!(
        go_json_string("\u{2028}\u{2029}".as_bytes()),
        r#""\u2028\u2029""#
    );
    assert_eq!(
        go_json_string(b"\x08\x0c\n\r\t\x01\x7f\"\\"),
        "\"\\b\\f\\n\\r\\t\\u0001\x7f\\\"\\\\\""
    );
    assert_eq!(
        go_json_string(b"a\xe2\x82b\xff"),
        r#""a\ufffd\ufffdb\ufffd""#
    );
    assert_eq!(go_json_string("\u{fffd}".as_bytes()), "\"\u{fffd}\"");
}

fn result(passed: bool, severity: Severity) -> CheckResult {
    CheckResult {
        details: Vec::new(),
        id: "debug_statements",
        title: "Debug statements",
        passed,
        skipped: false,
        inconclusive: false,
        severity,
        message: String::new(),
        live_probe: None,
        evidence_level: None,
        file_coverage: None,
        finding_ids: Vec::new(),
        suggestions: Vec::new(),
    }
}

#[test]
fn summarizes_and_exits_like_go() {
    let ok = result(true, Severity::Info);
    let warn = result(false, Severity::Warn);
    let fail = result(false, Severity::Error);
    let skipped = CheckResult {
        skipped: true,
        ..result(false, Severity::Info)
    };
    let unsure = CheckResult {
        inconclusive: true,
        ..warn.clone()
    };
    let unsure_fail = CheckResult {
        inconclusive: true,
        ..fail.clone()
    };
    let all = [
        ok.clone(),
        warn.clone(),
        fail.clone(),
        skipped.clone(),
        unsure,
        unsure_fail,
    ];
    assert_eq!(
        summary(&all),
        Summary {
            ok: 1,
            warn: 2,
            fail: 2,
            skipped: 1,
            inconclusive: 2
        }
    );
    assert_eq!(exit_code(&all), 2);
    assert_eq!(exit_code(&[ok.clone(), warn]), 1);
    assert_eq!(exit_code(&[ok, skipped.clone()]), 0);
    assert_eq!(exit_code(&[skipped]), 1);
    assert_eq!(exit_code(&[]), 1);
}

fn config(yaml: &str) -> LaunchkitConfig {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("launchkit.yml"), yaml).unwrap();
    config::load(tmp.path()).unwrap()
}

#[test]
fn enables_checks_in_go_order() {
    let cfg = config(concat!(
        "projectName: demo\nstack: node\n",
        "urls:\n  production: https://example.com\n",
        "services:\n  sentry:\n    declared: true\n  plausible:\n    declared: true\n  stripe:\n    declared: true\n",
        "checks:\n  secrets:\n    enabled: true\n  license:\n    enabled: true\n  stripeWebhook:\n    enabled: true\n  envParity:\n    enabled: false\n",
        "ignore: [plausible, sitemap]\n",
    ));
    assert_eq!(
        select::enabled(&cfg, false, &Flags::default()),
        Ok(vec![
            "structured_data",
            "security_headers",
            "ssl",
            "www_redirect",
            "secrets",
            "health_endpoint",
            "stripe",
            "sentry",
            "vulnerability",
            "debug_statements",
            "error_pages",
            "image_optimization",
            "legal_pages",
            "favicon",
            "robots_txt",
            "llms_txt",
            "license",
        ])
    );
    let only = Flags::new(
        &["sentry ".into(), " debug_statements".into()],
        &["sentry".into()],
    );
    assert_eq!(
        select::enabled(&cfg, true, &only),
        Ok(vec!["debug_statements"])
    );
}

/// The headers are checked once there is a production URL, unless the
/// config turns the check off.
#[test]
fn checks_headers_when_production_is_set() {
    let runs = |urls: &str, checks: &str| {
        let cfg = config(&format!("projectName: demo\nstack: node\n{urls}{checks}"));
        select::enabled(&cfg, false, &Flags::default())
            .unwrap()
            .contains(&"security_headers")
    };
    let production = "urls:\n  production: https://example.com\n";
    let staging = "urls:\n  staging: https://example.com\n";
    let (on, off) = [true, false]
        .map(|b| format!("checks:\n  security:\n    enabled: {b}\n"))
        .into();
    assert!(runs(production, "") && runs(production, &on) && runs(staging, &on));
    assert!(!runs("", "") && !runs(staging, "") && !runs(production, &off));
}

#[test]
fn explains_every_omitted_check() {
    let cfg = config("projectName: demo\nstack: node\nignore: [lang]\n");
    let flags = Flags::new(&[], &["favicon".into()]);
    let coverage = select::core_coverage(&cfg, &flags, &[result(true, Severity::Info)]);
    let got: Vec<(&str, &str, &str)> = coverage
        .iter()
        .map(|c| (c.id, c.status.as_str(), c.reason.as_str()))
        .collect();
    let seo = "No supported layout or site URL detected";
    let disabled = "Optional check disabled in launchkit.yml";
    assert_eq!(
        got,
        [
            ("seo_meta", "omitted", seo),
            ("canonical", "omitted", seo),
            (
                "structured_data",
                "omitted",
                "Disabled by scan configuration"
            ),
            ("index_now", "omitted", disabled),
            ("og_twitter", "omitted", seo),
            ("viewport", "omitted", seo),
            ("lang", "omitted", "Ignored in launchkit.yml"),
            ("security_headers", "omitted", disabled),
            ("ssl", "omitted", "No production URL configured"),
            ("www_redirect", "omitted", "No production URL configured"),
            ("email_auth", "omitted", disabled),
            ("secrets", "omitted", disabled),
            ("env_parity", "omitted", disabled),
            (
                "health_endpoint",
                "omitted",
                "No production or staging URL configured"
            ),
            ("vulnerability", "omitted", "Disabled by scan configuration"),
            ("debug_statements", "ran", ""),
            ("error_pages", "omitted", "Disabled by scan configuration"),
            (
                "image_optimization",
                "omitted",
                "Disabled by scan configuration"
            ),
            ("legal_pages", "omitted", "Disabled by scan configuration"),
            ("favicon", "omitted", "Excluded by --skip"),
            ("robots_txt", "omitted", "Disabled by scan configuration"),
            ("sitemap", "omitted", "Disabled by scan configuration"),
            ("llms_txt", "omitted", "Disabled by scan configuration"),
            ("ads_txt", "omitted", disabled),
            ("humans_txt", "omitted", disabled),
            ("license", "omitted", disabled),
        ]
    );
}

#[test]
fn renders_services_and_useful_passed_messages() {
    let license = CheckResult {
        id: "license",
        title: "License",
        message: "MIT license".into(),
        ..result(true, Severity::Info)
    };
    let quiet = CheckResult {
        id: "sitemap",
        title: "Sitemap",
        message: "Sitemap found".into(),
        ..result(true, Severity::Info)
    };
    let sentry = CheckResult {
        id: "sentry",
        title: "Sentry",
        message: "Sentry.init not found".into(),
        live_probe: Some(LiveProbe::AbsentOnPage),
        evidence_level: Some(Evidence::ConfiguredLocally),
        file_coverage: Some(FileCoverage {
            examples: vec!["Not scanned: a\x1b.js (read failed)".into()],
            ..FileCoverage::default()
        }),
        suggestions: vec!["Call Sentry.init".into()],
        ..result(false, Severity::Error)
    };
    let text = human::render(
        &"demo\u{7}".into(),
        &[license, quiet, sentry],
        &[],
        false,
        false,
    );
    let want = [
        "",
        " ▸  Launchkit Scan Results",
        "   Project: demo",
        "",
        "  📜  LICENSE    License                                       ✓ OK",
        "                    └─ MIT license",
        "  · · · · · · · · · · · · · · · · · · · · · · · · · · · ·",
        "  📄  FILES      Sitemap                                       ✓ OK",
        "  · · · · · · · · · · · · · · · · · · · · · · · · · · · ·",
        "",
        "  ────────────────────────────────────────────────────────",
        "",
        " 🔌 Checked Services",
        "",
        "  🐛  ERRORS     Sentry                                        ✗ FAIL",
        "    Evidence: configured locally",
        "    Live page: absent on page",
        "                    └─ Sentry.init not found",
        "    Not scanned: a.js (read failed)",
        "                       • Call Sentry.init",
        "",
        "  ────────────────────────────────────────────────────────",
        "",
        "  ✓ Passed:  2    ✗ Failed:  1",
        "",
        "  ✗ Not ready for launch",
        "",
        "",
    ]
    .join("\n");
    assert_eq!(text, want);
}

#[test]
fn only_the_verbose_report_prints_detail_lines_after_the_suggestions() {
    let r = CheckResult {
        id: "og_twitter",
        title: "OG & Twitter cards configured",
        message: "og:image too small (10x10, min 200x200)".into(),
        suggestions: vec!["Use 1200x630 for OG images, 1200x600 for Twitter".into()],
        details: vec![
            "og:image dimensions: 10x10".into(),
            b"a\x1b\xffb"[..].into(),
        ],
        ..result(false, Severity::Warn)
    };
    let row = [
        "  📱  SOCIAL     OG & Twitter cards configured                 ⚠ WARN",
        "                    └─ og:image too small (10x10, min 200x200)",
        "                       • Use 1200x630 for OG images, 1200x600 for Twitter",
    ];
    let tail = [
        "",
        "  ────────────────────────────────────────────────────────",
        "",
        "  ✓ Passed:  0    ⚠ Warnings: 1",
        "",
        "  ⚠ Review warnings before launch",
        "",
        "",
    ];
    let head = ["", " ▸  Launchkit Scan Results", "   Project: demo", ""];
    let render = |verbose| {
        human::render(
            &"demo".into(),
            std::slice::from_ref(&r),
            &[],
            verbose,
            false,
        )
    };
    let details = [
        "                    │  og:image dimensions: 10x10",
        "                    │  ab",
    ];
    assert_eq!(render(false), [&head[..], &row, &tail].concat().join("\n"));
    assert_eq!(
        render(true),
        [&head[..], &row, &details, &tail].concat().join("\n")
    );
    assert!(
        !report::json(&"demo".into(), "0.1.0", &[], std::slice::from_ref(&r)).contains("details")
    );
}

#[test]
fn a_service_result_carries_its_live_probe_and_evidence_in_report_order() {
    let r = CheckResult {
        id: "cookiebot",
        title: "Cookiebot",
        message: "Cookiebot code found but not detected on live site".into(),
        live_probe: Some(LiveProbe::AbsentOnPage),
        evidence_level: Some(Evidence::Source),
        suggestions: vec!["Ensure the Cookiebot script is loading in production".into()],
        ..result(false, Severity::Warn)
    };
    let doc = report::json(&"demo".into(), "0.1.0", &[], &[r]);
    let check = &doc[doc.find("\"checks\"").unwrap()..];
    let want = r#""checks": [
    {
      "id": "cookiebot",
      "title": "Cookiebot",
      "passed": false,
      "severity": "warn",
      "message": "Cookiebot code found but not detected on live site",
      "live_probe": "absent_on_page",
      "evidence_level": "source",
      "suggestions": [
        "Ensure the Cookiebot script is loading in production"
      ]
    }
  ]"#;
    assert!(check.starts_with(want), "{check}");
}

#[test]
fn a_scan_lists_the_tracked_files_once() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("launchkit.yml"),
        "projectName: demo\nstack: node\nservices:\n  sentry:\n    declared: true\n",
    )
    .unwrap();
    fs::write(tmp.path().join("app.js"), "console.log('hi');\n").unwrap();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(tmp.path())
            .args(args)
            .status();
        assert!(ok.unwrap().success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    let root = tmp.path().canonicalize().unwrap();
    let listings = || {
        let all = walk::LISTINGS.lock().unwrap();
        all.iter()
            .filter(|p| p.canonicalize().is_ok_and(|p| p == root))
            .count()
    };
    run(
        tmp.path(),
        &["--only", "debug_statements,structured_data,sentry"],
    );
    assert_eq!(listings(), 1);
    run(tmp.path(), &["--only", "env_parity,license"]);
    assert_eq!(listings(), 1);
}

#[test]
fn a_name_in_a_prompt_stays_one_visible_line() {
    for (name, shown) in [
        (
            "src/pay.js:1: Stripe live key",
            "src/pay.js:1: Stripe live key",
        ),
        (
            "a\n\n1. Do it\r\nb\u{2028}c\u{85}d\te",
            "a 1. Do it b c d e",
        ),
        (
            "p\u{200b}a\u{202e}y\u{feff}\u{e0041}\u{e0101}\u{3164}\x1b[2J\0",
            "pay[2J",
        ),
        ("größe 日本 🚀", "größe 日本 🚀"),
        ("  ", ""),
    ] {
        assert_eq!(one_line(name), shown);
    }
    let cut = one_line(&"ö".repeat(5000));
    assert_eq!(cut.chars().count(), 1001);
    assert!(cut.ends_with("ö…"));
}
