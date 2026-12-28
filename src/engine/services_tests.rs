//! The service check: step order, the live page, the shared source search,
//! its file coverage and the env-file messages.

use super::catalog_services::SERVICES;
use super::checks::CheckResult;
use super::checks::{FileCoverage, Severity};
use super::config::{LaunchkitConfig, ServiceConfig, UrlConfig};
use super::page::{Homepages, Page, PageFetch};
use super::services::{
    manifest_dependencies, EnvPrefix, Evidence, Live, LiveProbe, ServiceEntry, ServiceScan, Shape,
};
use super::walk::Tracked;
use super::GoString;
use std::path::Path;

fn write(root: &Path, rel: &str, body: impl AsRef<[u8]>) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn config(stack: &str, declared: &[&str]) -> LaunchkitConfig {
    LaunchkitConfig {
        stack: stack.into(),
        services: declared
            .iter()
            .map(|&id| (GoString::from(id), ServiceConfig { declared: true }))
            .collect(),
        ..Default::default()
    }
}

static ACME: &[ServiceEntry] = &[ServiceEntry {
    shape: Shape::Standard,
    id: "acme",
    title: "Acme",
    env: &[EnvPrefix {
        prefix: "ACME_",
        names: &[],
    }],
    live: Some(Live {
        patterns: &[r"acme\.js"],
        found: "live-found",
        missing: "live-missing",
        missing_suggestions: &["ship it"],
    }),
    code: &["acme-sdk"],
    deps: &[],
    signal_env: &[EnvPrefix {
        prefix: "ACMECO_",
        names: &[],
    }],
    code_found: "code-found",
    not_found: "not-found",
    not_found_suggestions: &["add it"],
}];

fn page(html: &str, status: u16) -> Page {
    Page {
        html: html.into(),
        fetch: PageFetch {
            url: "https://acme.test/".into(),
            status,
            headers: Default::default(),
        },
    }
}

fn production(html: &str) -> Homepages {
    Homepages {
        production: page(html, 200),
        ..Default::default()
    }
}

struct Svc<'a> {
    declared: bool,
    env: &'a str,
    code: &'a str,
    prod_url: &'a str,
    pages: Option<Homepages>,
}

const SVC: Svc = Svc {
    declared: true,
    env: "",
    code: "",
    prod_url: "",
    pages: None,
};

fn run_acme(o: Svc) -> CheckResult {
    let tmp = tempfile::tempdir().unwrap();
    if !o.env.is_empty() {
        write(tmp.path(), ".env", o.env);
    }
    if !o.code.is_empty() {
        write(tmp.path(), "index.html", o.code);
    }
    let mut cfg = config("static", if o.declared { &["acme"] } else { &[] });
    cfg.urls.production = o.prod_url.into();
    ServiceScan::new(
        tmp.path(),
        &cfg,
        &Tracked::default(),
        o.pages.as_ref(),
        ACME,
    )
    .run(&ACME[0])
}

fn summary(o: &CheckResult) -> (bool, &str, Option<Evidence>, Option<LiveProbe>) {
    (o.passed, o.message.as_str(), o.evidence_level, o.live_probe)
}

#[test]
fn steps_run_in_order() {
    let skip = run_acme(Svc {
        declared: false,
        ..SVC
    });
    assert_eq!(
        summary(&skip),
        (false, "Acme not declared, skipping", None, None)
    );
    assert!(skip.skipped);
    assert_eq!(skip.severity, Severity::Info);

    let env = run_acme(Svc {
        env: "ACME_KEY=x\n",
        code: "acme-sdk",
        ..SVC
    });
    let found_in_env = (
        true,
        "Acme key found in .env",
        Some(Evidence::ConfiguredLocally),
        None,
    );
    assert_eq!(summary(&env), found_in_env);

    let url = "https://acme.test";
    let live_beats_code = run_acme(Svc {
        code: "acme-sdk",
        prod_url: url,
        pages: Some(production(r#"<script src="/acme.js"></script>"#)),
        ..SVC
    });
    let live = (
        true,
        "live-found",
        Some(Evidence::Live),
        Some(LiveProbe::Observed),
    );
    assert_eq!(summary(&live_beats_code), live);

    let code_no_url = run_acme(Svc {
        code: "acme-sdk",
        ..SVC
    });
    let code = (
        true,
        "code-found",
        Some(Evidence::Source),
        Some(LiveProbe::NoUrl),
    );
    assert_eq!(summary(&code_no_url), code);

    let not_live = run_acme(Svc {
        code: "acme-sdk",
        prod_url: url,
        pages: Some(production("<html>nothing here</html>")),
        ..SVC
    });
    let missing = (
        false,
        "live-missing",
        Some(Evidence::Source),
        Some(LiveProbe::AbsentOnPage),
    );
    assert_eq!(summary(&not_live), missing);
    assert_eq!(not_live.suggestions, vec![GoString::from("ship it")]);
    assert_eq!(not_live.file_coverage, None);

    let nothing = run_acme(SVC);
    assert_eq!(
        summary(&nothing),
        (false, "not-found", None, Some(LiveProbe::NoUrl))
    );
    assert_eq!(nothing.severity, Severity::Warn);
    assert_eq!(nothing.suggestions, vec![GoString::from("add it")]);

    let live_alone = run_acme(Svc {
        prod_url: url,
        pages: Some(production("acme.js")),
        ..SVC
    });
    assert_eq!(summary(&live_alone), live);
}

#[test]
fn an_unreachable_site_is_not_evidence_the_service_is_missing() {
    let unreachable = run_acme(Svc {
        code: "acme-sdk",
        prod_url: "https://acme.test",
        pages: Some(Homepages {
            production: page("", 0),
            ..Default::default()
        }),
        ..SVC
    });
    let code = (
        true,
        "code-found",
        Some(Evidence::Source),
        Some(LiveProbe::Unavailable),
    );
    assert_eq!(summary(&unreachable), code);
}

#[test]
fn reads_the_live_page_only_when_one_arrived() {
    let shows = |prod: &str, staging: &str, pages: Option<Homepages>| {
        let mut cfg = config("static", &[]);
        cfg.urls = UrlConfig {
            production: prod.into(),
            staging: staging.into(),
        };
        let tmp = tempfile::tempdir().unwrap();
        ServiceScan::new(tmp.path(), &cfg, &Tracked::default(), pages.as_ref(), ACME)
            .live_page_shows(&[r"acme\.js"])
    };
    let url = "https://acme.test";
    assert_eq!(shows("", "", Some(production("acme.js"))), (false, false));
    assert_eq!(shows(url, "", None), (false, false));
    let dead = Homepages {
        production: page("acme.js", 0),
        ..Default::default()
    };
    assert_eq!(shows(url, "", Some(dead)), (false, false));
    let refused = Homepages {
        production: page("", 403),
        ..Default::default()
    };
    assert_eq!(shows(url, "", Some(refused)), (false, false));
    assert_eq!(
        shows(url, "", Some(production("<html>nothing</html>"))),
        (false, true)
    );
    let upper = production(r#"<script src="/ACME.JS"></script>"#);
    assert_eq!(shows(url, "", Some(upper)), (true, true));
    let commented = production("<!-- <script src=/acme.js></script> -->");
    assert_eq!(shows(url, "", Some(commented)), (false, true));
    let staging = Homepages {
        staging: page("acme.js", 200),
        ..Default::default()
    };
    assert_eq!(shows("", url, Some(staging)), (true, true));
}

#[test]
fn a_signal_env_name_passes_last_unless_the_page_was_read() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), ".env.example", "ACMECO_ID=\n");
    let mut cfg = config("static", &["acme"]);
    let tracked = Tracked::default();
    let scan = ServiceScan::new(tmp.path(), &cfg, &tracked, None, ACME);
    let documented =
        "Acme key documented in .env.example (no value set locally, so it is not verified)";
    let out = scan.run(&ACME[0]);
    let want = (
        true,
        documented,
        Some(Evidence::Documented),
        Some(LiveProbe::NoUrl),
    );
    assert_eq!(summary(&out), want);

    cfg.urls.production = "https://acme.test".into();
    let pages = production("<html></html>");
    let out =
        ServiceScan::new(tmp.path(), &cfg, &Tracked::default(), Some(&pages), ACME).run(&ACME[0]);
    assert_eq!(
        summary(&out),
        (false, "not-found", None, Some(LiveProbe::AbsentOnPage))
    );
}

#[test]
fn env_messages_name_the_file() {
    static KEYED: &[ServiceEntry] = &[ServiceEntry {
        shape: Shape::Standard,
        id: "acme",
        title: "Acme",
        env: &[EnvPrefix {
            prefix: "ACME_",
            names: &["ACMEKEY"],
        }],
        live: None,
        code: &[],
        deps: &[],
        signal_env: &[],
        code_found: "",
        not_found: "",
        not_found_suggestions: &[],
    }];
    let run = |files: &[(&str, &str)]| {
        let tmp = tempfile::tempdir().unwrap();
        for (name, body) in files {
            write(tmp.path(), name, body);
        }
        let cfg = config("static", &["acme"]);
        ServiceScan::new(tmp.path(), &cfg, &Tracked::default(), None, KEYED).run(&KEYED[0])
    };
    let documented =
        "Acme key documented in .env.example (no value set locally, so it is not verified)";
    let example = run(&[(".env.example", "ACMEKEY=\n")]);
    assert_eq!(
        summary(&example),
        (true, documented, Some(Evidence::Documented), None)
    );
    let set = run(&[
        (".env.example", "ACMEKEY=\n"),
        (".env", "ACMEKEY=live-value-123\n"),
    ]);
    let found = (
        true,
        "Acme key found in .env",
        Some(Evidence::ConfiguredLocally),
        None,
    );
    assert_eq!(summary(&set), found);

    let placeholder = run(&[(".env", "export NEXT_PUBLIC_ACME_KEY=\"your_key\" \n")]);
    assert_eq!(
        summary(&placeholder).1,
        "Acme key documented in .env (no value set locally, so it is not verified)"
    );
    let quoted_hash = run(&[(".env", "acme_key='a #b'\n")]);
    assert_eq!(summary(&quoted_hash).1, "Acme key found in .env");
    let trailing_comment = run(&[(".env.local", "ACME_KEY= # none yet\n")]);
    assert_eq!(summary(&trailing_comment).1, "Acme key found in .env.local");
    let commented = run(&[(".env", "# ACME_KEY=x\n"), ("env", "ACME_KEY=x\n")]);
    assert_eq!(summary(&commented).1, "");
    let sample_dir = run(&[
        (".env.test/x", "ACME_KEY=x\n"),
        (".env.Sample", "ACME_KEY=x\n"),
    ]);
    assert_eq!(sample_dir.evidence_level, Some(Evidence::Documented));
}

#[test]
fn strips_comments_without_treating_a_glob_as_one() {
    let res = crate::engine::text::CommentRes::new();
    let src = "app.use('/api/*', auth)\nconst client = new Resend(key)\nconst glob = 'src/**/*.ts' /* trailing note */\n/*\n new Mailgun()\n*/\n// new Postmark()\nok()\n";
    let got = String::from_utf8(res.strip_source_comments(src.as_bytes(), false)).unwrap();
    assert_eq!(
        got,
        "app.use('/api/*', auth)\nconst client = new Resend(key)\nconst glob = 'src/**/*.ts' \n\n\nok()\n"
    );
}

static SEARCHED: &[ServiceEntry] = &[
    searched(
        "fathom",
        &[r"usefathom\.com", r#"data-site=["'][A-Z]{6,12}["']"#],
        &[],
    ),
    searched("mailgun", &[r"\bnew Mailgun\b"], &["mailgun"]),
    searched("openai", &[r"\bnew OpenAI\b"], &[]),
    searched(
        "resend",
        &[r"\bnew Resend\b", r"from\s+[\x22']resend[\x22']"],
        &[],
    ),
];

const fn searched(
    id: &'static str,
    code: &'static [&'static str],
    deps: &'static [&'static str],
) -> ServiceEntry {
    ServiceEntry {
        shape: Shape::Standard,
        id,
        title: id,
        env: &[],
        live: None,
        code,
        deps,
        signal_env: &[],
        code_found: "code-found",
        not_found: "not-found",
        not_found_suggestions: &[],
    }
}

fn found_in(scan: &ServiceScan, id: &str) -> Option<(String, &'static str)> {
    let entry = SEARCHED.iter().find(|e| e.id == id).unwrap();
    scan.code_match(entry)
        .ok()
        .map(|m| (String::from_utf8(m.file).unwrap(), m.pattern))
}

#[test]
fn one_search_answers_every_declared_service() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "src/mail.js", "const resend = new Resend(key)\n");
    write(root, "src/ai.js", "const client = new OpenAI({ apiKey })\n");
    write(
        root,
        "index.html",
        "<script src=\"//cdn.usefathom.com/script.js\" data-site=\"ABCDEFGH\"></script>\n",
    );
    let cfg = config("", &["resend", "openai", "fathom", "mailgun"]);
    let tracked = Tracked::default();
    let scan = ServiceScan::new(root, &cfg, &tracked, None, SEARCHED);
    assert_eq!(
        found_in(&scan, "resend"),
        Some(("src/mail.js".into(), r"\bnew Resend\b"))
    );
    assert_eq!(
        found_in(&scan, "openai"),
        Some(("src/ai.js".into(), r"\bnew OpenAI\b"))
    );
    assert_eq!(
        found_in(&scan, "fathom"),
        Some(("index.html".into(), r"usefathom\.com"))
    );
    assert_eq!(found_in(&scan, "mailgun"), None);

    // The answers were computed once: a file added afterwards is not seen
    // by this scan, and is by the next.
    write(root, "src/late.js", "const mg = new Mailgun(formData)\n");
    assert_eq!(found_in(&scan, "mailgun"), None);
    let tracked = Tracked::default();
    let next = ServiceScan::new(root, &cfg, &tracked, None, SEARCHED);
    assert_eq!(
        found_in(&next, "mailgun"),
        Some(("src/late.js".into(), r"\bnew Mailgun\b"))
    );

    let undeclared = config("", &[]);
    let tracked = Tracked::default();
    let alone = ServiceScan::new(root, &undeclared, &tracked, None, SEARCHED);
    assert_eq!(
        found_in(&alone, "resend"),
        Some(("src/mail.js".into(), r"\bnew Resend\b"))
    );
}

#[test]
fn manifests_layouts_then_source() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"description":"no mailgun here","dependencies":{"mailgun.js":"^9"}}"#,
    );
    write(
        root,
        "dist/index.html",
        "<script>import x from 'resend'</script>",
    );
    write(root, "src/a.js", "const r = new Resend(k)\n");
    let cfg = config("static", &["resend", "mailgun"]);
    let tracked = Tracked::default();
    let scan = ServiceScan::new(root, &cfg, &tracked, None, SEARCHED);
    assert_eq!(
        found_in(&scan, "mailgun"),
        Some(("package.json".into(), "dependency manifest"))
    );
    let layout = Some(("dist/index.html".into(), r"from\s+[\x22']resend[\x22']"));
    assert_eq!(found_in(&scan, "resend"), layout);

    let other_stack = config("next", &["resend"]);
    let tracked = Tracked::default();
    let scan = ServiceScan::new(root, &other_stack, &tracked, None, SEARCHED);
    assert_eq!(
        found_in(&scan, "resend"),
        Some(("src/a.js".into(), r"\bnew Resend\b"))
    );
}

#[test]
fn skips_cms_core_and_output_but_not_plugins() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let hit = "const resend = new Resend(key)\n";
    for skipped in [
        "wp-admin/js/a.js",
        "wp-includes/js/a.js",
        "web/core/misc/a.js",
        "storage/framework/a.js",
        "node_modules/x/a.js",
        ".nuxt/a.js",
        ".output/a.js",
        "log/a.js",
    ] {
        write(root, skipped, hit);
    }
    let cfg = config("", &["resend"]);
    assert_eq!(
        found_in(
            &ServiceScan::new(root, &cfg, &Tracked::default(), None, SEARCHED),
            "resend"
        ),
        None
    );
    write(
        root,
        "wp-content/plugins/mailer/mailer.php",
        "<?php // x\n$r = new Resend($key);\n",
    );
    let plugin = Some((
        "wp-content/plugins/mailer/mailer.php".into(),
        r"\bnew Resend\b",
    ));
    assert_eq!(
        found_in(
            &ServiceScan::new(root, &cfg, &Tracked::default(), None, SEARCHED),
            "resend"
        ),
        plugin
    );
}

#[test]
fn a_route_glob_does_not_hide_the_sdk_call() {
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        "src/server.js",
        "app.use('/api/*', auth)\nconst resend = new Resend(key)\nexport const other = '*/'\n",
    );
    let cfg = config("node", &["resend"]);
    let tracked = Tracked::default();
    let scan = ServiceScan::new(tmp.path(), &cfg, &tracked, None, SEARCHED);
    assert_eq!(
        found_in(&scan, "resend"),
        Some(("src/server.js".into(), r"\bnew Resend\b"))
    );
}

#[test]
fn an_unusual_field_elsewhere_does_not_hide_dependencies() {
    let deps = r#""dependencies":{"@paypal/checkout-server-sdk":"^1"}"#;
    let deep = format!("{}{}", "[".repeat(300), "]".repeat(300));
    for other in ["1e400".to_string(), format!("\"\\u{}\"", "D800"), deep] {
        let pkg = format!(r#"{{"x":{other},{deps}}}"#);
        assert_eq!(
            String::from_utf8(manifest_dependencies("package.json", pkg.as_bytes())).unwrap(),
            "\"@paypal/checkout-server-sdk\": \"^1\"\n",
            "{other:.20}"
        );
    }
}

#[test]
fn reads_only_dependency_names_from_manifests() {
    let pkg =
        br#"{"name":"stripe-notes","description":"notes about sendgrid","keywords":["mailgun"],
        "scripts":{"deploy":"wrangler deploy"},
        "dependencies":{"@sendgrid/mail":"^8","z":1},"devDependencies":{"vitest":"^2"}}"#;
    let want = "\"@sendgrid/mail\": \"^8\"\n\"z\": \"\"\n\"vitest\": \"^2\"\nwrangler deploy\n";
    assert_eq!(
        String::from_utf8(manifest_dependencies("package.json", pkg)).unwrap(),
        want
    );
    assert_eq!(manifest_dependencies("package.json", b"{not json"), b"");
    let composer = br#"{"require":{"b/b":"1","a/a":"2"},"require-dev":[],"description":"x"}"#;
    assert_eq!(
        manifest_dependencies("composer.json", composer),
        b"\"a/a\": \"2\"\n\"b/b\": \"1\"\n"
    );
    let py = b"[project]\nname = \"stripe-notes\"\ndescription = \"notes about stripe\"\ndependencies = [\"stripe>=8\"]\n";
    assert_eq!(
        manifest_dependencies("pyproject.toml", py),
        b"[project]\n\n\ndependencies = [\"stripe>=8\"]\n"
    );
    let gem = b"# gem \"stripe\"\ngem \"rails\"\n";
    assert_eq!(manifest_dependencies("Gemfile", gem), b"\ngem \"rails\"\n");
}

#[test]
fn the_literal_prefilter_never_rules_out_a_match() {
    let tmp = tempfile::tempdir().unwrap();
    let cases = [
        (r"\bnew Resend\b", "x = NEW RESEND(", true),
        (r"\bnew Resend\b", "nothing here", false),
        (r"(?i)posthog\.init", "PostHog.Init()", true),
        (r#"from\s+["']resend["']"#, "import x from 'resend'", true),
        (
            r"cdn\.segment\.com|@segment/",
            "import '@segment/analytics-next'",
            true,
        ),
        (r"cdn\.segment\.com|@segment/", "import 'left-pad'", false),
        (r"(?m)^\s*(?:import|from)\s+redis\b", "import redis", true),
        (r"\b[A-Z]{2}[0-9]{4,}\b", "anything at all", true),
        (r"\bG-[A-Z0-9]{8,12}\b", "id = 'G-ABCDEFGH12'", true),
        (
            r"gemini-(?:\d|pro|flash)",
            "model = 'gemini-2.5-flash'",
            true,
        ),
        (r"gemini-(?:\d|pro|flash)", "zodiac: gemini", false),
        (r"rediss?://", "REDIS://", true),
        (r"rediss?://", "://", false),
        (r"ab+c{2,}", "xbc", true),
    ];
    for (pattern, text, may) in cases {
        let leaked: &'static str = Box::leak(pattern.to_string().into_boxed_str());
        let entries: &'static [ServiceEntry] = Box::leak(Box::new([searched(
            "p",
            Box::leak(Box::new([leaked])),
            &[],
        )]));
        write(tmp.path(), "a.js", text);
        let cfg = config("", &["p"]);
        let matched = crate::engine::text::go_re(pattern).is_match(text.as_bytes());
        let found = ServiceScan::new(tmp.path(), &cfg, &Tracked::default(), None, entries)
            .code_match(&entries[0])
            .is_ok();
        // A file the prefilter rules out is never matched; one it lets
        // through matches exactly when the pattern does.
        assert_eq!(found, may && matched, "{pattern} on {text:?}");
        assert!(
            !matched || may,
            "{pattern} matches {text:?} but the prefilter ruled it out"
        );
    }
}

#[test]
fn a_full_search_reports_its_file_coverage() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "src/comment.js",
        "// import \"@paypal/x\"\n/* PayPalButtons */\n",
    );
    let cfg = config("static", &["paypal"]);
    let out = ServiceScan::new(root, &cfg, &Tracked::default(), None, SERVICES).run(&SERVICES[0]);
    assert_eq!(
        summary(&out),
        (false, "PayPal is declared but SDK not found", None, None)
    );
    assert!(!out.inconclusive);
    let complete = FileCoverage {
        scanned: 1,
        size_limit: 2 << 20,
        ..Default::default()
    };
    assert_eq!(out.file_coverage, Some(complete));
}

#[cfg(unix)]
#[test]
fn an_incomplete_search_says_what_it_missed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "index.html", "<html></html>");
    write(root, "src/ok.js", "x\n");
    write(root, "src/big.js", vec![b'a'; 3_000_000]);
    std::os::unix::fs::symlink("ok.js", root.join("src/link.js")).unwrap();
    let fifo = std::ffi::CString::new(
        root.join("src/pipe.js")
            .into_os_string()
            .into_encoded_bytes(),
    )
    .unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0);
    // Root reads a mode-000 directory, so only other users see it fail.
    let unprivileged = unsafe { libc::geteuid() } != 0;
    use std::os::unix::fs::PermissionsExt;
    let locked = root.join("locked");
    if unprivileged {
        write(root, "locked/a.js", "hi\n");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    }

    let cfg = config("static", &["paypal"]);
    let out = ServiceScan::new(root, &cfg, &Tracked::default(), None, SERVICES).run(&SERVICES[0]);
    if unprivileged {
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let unreadable = 2 + usize::from(unprivileged);
    let msg = format!("PayPal is declared but SDK not found. Source search incomplete: 1 oversized, {unreadable} unreadable path(s); 2 source file(s) inspected");
    assert_eq!(summary(&out), (false, msg.as_str(), None, None));
    assert!(out.inconclusive);
    let examples = [
        "Not scanned: locked (unreadable path)",
        "Not scanned: src/big.js (over file size limit)",
        "Not scanned: src/link.js (read failed)",
        "Not scanned: src/pipe.js (read failed)",
    ];
    let coverage = FileCoverage {
        scanned: 2,
        oversized: 1,
        unreadable,
        size_limit: 2 << 20,
        examples: examples[usize::from(!unprivileged)..]
            .iter()
            .map(|&e| e.into())
            .collect(),
        ..Default::default()
    };
    assert_eq!(out.file_coverage, Some(coverage));
}

#[test]
fn paypal_passes_on_what_declares_it() {
    let run = |file: &str, body: &str| {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), file, body);
        let cfg = config("", &["paypal"]);
        let out = ServiceScan::new(tmp.path(), &cfg, &Tracked::default(), None, SERVICES)
            .run(&SERVICES[0]);
        (out.passed, out.message, out.evidence_level)
    };
    let documented =
        "PayPal key documented in .env.example (no value set locally, so it is not verified)";
    let env = run(".env.example", "PAYPAL_CLIENT_ID=\n");
    assert_eq!(env, (true, documented.into(), Some(Evidence::Documented)));
    let code = (
        true,
        "PayPal SDK initialization found".into(),
        Some(Evidence::Source),
    );
    let dep = run(
        "package.json",
        r#"{"name":"app","dependencies":{"@paypal/react-paypal-js":"^1.0.0"}}"#,
    );
    assert_eq!(dep, code);
    let tag = run(
        "index.html",
        r#"<script src="//www.paypal.com/sdk/js?client-id=x"></script>"#,
    );
    assert_eq!(tag, code);
    let prose = run(
        "package.json",
        r#"{"name":"paypal-notes","description":"paypal","dependencies":{}}"#,
    );
    assert_eq!(
        prose,
        (false, "PayPal is declared but SDK not found".into(), None)
    );
}

/// LAUNCHKIT_HOSTILE_TREE names a tree to search, built by hand and run
/// under a memory and wall-time guard.
#[test]
#[ignore = "needs a hostile tree in LAUNCHKIT_HOSTILE_TREE"]
fn a_hostile_tree_is_searched_within_five_seconds() {
    let root = std::env::var_os("LAUNCHKIT_HOSTILE_TREE").expect("LAUNCHKIT_HOSTILE_TREE");
    let cfg = config("static", &["paypal"]);
    let start = std::time::Instant::now();
    let out = ServiceScan::new(Path::new(&root), &cfg, &Tracked::default(), None, SERVICES)
        .run(&SERVICES[0]);
    let took = start.elapsed();
    let c = out.file_coverage.unwrap_or_default();
    eprintln!(
        "search took {took:?}: scanned {}, oversized {}, unreadable {}",
        c.scanned, c.oversized, c.unreadable
    );
    assert!(took < std::time::Duration::from_secs(5), "took {took:?}");
}

#[test]
fn a_digit_class_matches_ascii_digits_only() {
    use crate::engine::text::go_re;
    for pattern in [r"gemini-\d", r"gemini-[\d]"] {
        let re = go_re(pattern);
        assert!(re.is_match(b"gemini-1"), "{pattern}");
        assert!(!re.is_match("gemini-\u{661}".as_bytes()), "{pattern}");
    }
    assert!(go_re(r"gemini-[^\d]").is_match("gemini-\u{661}".as_bytes()));
}

fn service(id: &str) -> &'static ServiceEntry {
    super::services::entry(id).unwrap_or_else(|| panic!("no service {id}"))
}

/// Runs one declared service over `files`, with `pages` as the fetched
/// homepages of a production URL when given.
fn run_service(id: &str, files: &[(&str, &str)], pages: Option<Homepages>) -> CheckResult {
    let tmp = tempfile::tempdir().unwrap();
    for (rel, body) in files {
        write(tmp.path(), rel, body);
    }
    let mut cfg = config("static", &[id]);
    if pages.is_some() {
        cfg.urls.production = "https://acme.test".into();
    }
    ServiceScan::new(
        tmp.path(),
        &cfg,
        &Tracked::default(),
        pages.as_ref(),
        SERVICES,
    )
    .run(service(id))
}

fn verdict(r: &CheckResult) -> (bool, &str, Option<Evidence>, Option<LiveProbe>, Vec<String>) {
    let suggestions = r
        .suggestions
        .iter()
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    (
        r.passed,
        r.message.as_str(),
        r.evidence_level,
        r.live_probe,
        suggestions,
    )
}

#[test]
fn every_catalog_service_has_a_check_except_stripe_and_indexnow() {
    let catalog: Vec<&str> = super::catalog::SERVICES
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| !matches!(*id, "stripe" | "indexnow"))
        .collect();
    let checked: Vec<&str> = SERVICES.iter().map(|e| e.id).collect();
    assert_eq!(checked, catalog);
    assert_eq!(checked.len(), 71);
    for e in SERVICES {
        let live = e.live.iter().flat_map(|l| l.patterns.iter());
        let manifest = match &e.shape {
            Shape::Sentry { manifest, .. } => manifest.iter(),
            _ => [].iter(),
        };
        for p in e.code.iter().chain(live).chain(manifest) {
            super::text::go_re(p);
        }
        if matches!(e.shape, Shape::ConsentPlatform { .. }) {
            assert!(e.live.is_some(), "{} reads the live page", e.id);
        }
    }
}

/// One env name per service, as a project writes it.
const ENV_NAMES: &[(&str, &str)] = &[
    ("paypal", "PAYPAL_CLIENT_ID"),
    ("braintree", "BRAINTREE_MERCHANT_ID"),
    ("paddle", "PADDLE_API_KEY"),
    ("lemonsqueezy", "LEMON_SQUEEZY_API_KEY"),
    ("sentry", "SENTRY_DSN"),
    ("bugsnag", "BUGSNAG_API_KEY"),
    ("rollbar", "ROLLBAR_ACCESS_TOKEN"),
    ("honeybadger", "HONEYBADGER_API_KEY"),
    ("datadog", "DATADOG_API_KEY"),
    ("newrelic", "NEWRELIC_KEY"),
    ("logrocket", "LOGROCKET_APP_ID"),
    ("postmark", "POSTMARK_API_TOKEN"),
    ("sendgrid", "SENDGRID_API_KEY"),
    ("mailgun", "MAILGUN_DOMAIN"),
    ("aws_ses", "AWS_SES_REGION"),
    ("resend", "RESEND_API_KEY"),
    ("mailchimp", "MAILCHIMP_API_KEY"),
    ("convertkit", "KIT_API_KEY"),
    ("beehiiv", "BEEHIIV_API_KEY"),
    ("aweber", "AWEBER_CLIENT_ID"),
    ("activecampaign", "ACTIVECAMPAIGN_URL"),
    ("campaignmonitor", "CREATESEND_API_KEY"),
    ("drip", "DRIP_API_TOKEN"),
    ("klaviyo", "KLAVIYO_API_KEY"),
    ("buttondown", "BUTTONDOWN_API_KEY"),
    ("plausible", "PLAUSIBLE_DOMAIN"),
    ("fathom", "NEXT_PUBLIC_FATHOM_ID"),
    ("umami", "NEXT_PUBLIC_UMAMI_ID"),
    ("google_analytics", "GA_MEASUREMENT_ID"),
    ("fullres", "FULLRES_ID"),
    ("datafast", "DATAFAST_ID"),
    ("posthog", "NEXT_PUBLIC_POSTHOG_KEY"),
    ("mixpanel", "MIXPANEL_TOKEN"),
    ("amplitude", "AMPLITUDE_API_KEY"),
    ("segment", "SEGMENT_WRITE_KEY"),
    ("hotjar", "HOTJAR_ID"),
    ("auth0", "AUTH0_DOMAIN"),
    ("clerk", "CLERK_SECRET_KEY"),
    ("workos", "WORKOS_API_KEY"),
    ("firebase", "NEXT_PUBLIC_FIREBASE_API_KEY"),
    ("supabase", "NEXT_PUBLIC_SUPABASE_URL"),
    ("twilio", "TWILIO_ACCOUNT_SID"),
    ("slack", "SLACK_WEBHOOK_URL"),
    ("discord", "DISCORD_TOKEN"),
    ("intercom", "INTERCOM_APP_ID"),
    ("crisp", "CRISP_WEBSITE_ID"),
    ("redis", "REDISCLOUD_URL"),
    ("sidekiq", "SIDEKIQ_CONCURRENCY"),
    ("rabbitmq", "AMQP_URL"),
    ("elasticsearch", "ELASTICSEARCH_URL"),
    ("convex", "NEXT_PUBLIC_CONVEX_URL"),
    ("aws_s3", "AWS_BUCKET"),
    ("cloudinary", "CLOUDINARY_URL"),
    ("cloudflare", "CLOUDFLARE_API_TOKEN"),
    ("algolia", "ALGOLIA_APP_ID"),
    ("openai", "OPENAI_API_KEY"),
    ("anthropic", "ANTHROPIC_API_KEY"),
    ("google_ai", "GEMINI_API_KEY"),
    ("mistral", "MISTRAL_API_KEY"),
    ("cohere", "COHERE_API_KEY"),
    ("replicate", "REPLICATE_API_TOKEN"),
    ("huggingface", "HF_API_TOKEN"),
    ("grok", "GROK_API_KEY"),
    ("perplexity", "PERPLEXITY_API_KEY"),
    ("together_ai", "TOGETHER_API_KEY"),
    ("cookiebot", "COOKIEBOT_CBID"),
    ("onetrust", "ONETRUST_DOMAIN_SCRIPT"),
    ("termly", "TERMLY_ID"),
    ("iubenda", "IUBENDA_SITE_ID"),
];

#[test]
fn the_env_names_init_declares_a_service_from_pass_its_check() {
    for (id, name) in ENV_NAMES {
        let set = run_service(id, &[(".env", &format!("{name}=live-value-1\n"))], None);
        let want = format!("{} key found in .env", service(id).title);
        assert_eq!(
            (set.passed, set.message.as_str(), set.evidence_level),
            (true, want.as_str(), Some(Evidence::ConfiguredLocally)),
            "{id} {name}"
        );
        let documented = run_service(id, &[(".env.example", &format!("{name}=\n"))], None);
        assert_eq!(
            documented.evidence_level,
            Some(Evidence::Documented),
            "{id} {name}"
        );
    }
}

/// A dependency or a line of source per service: what gets it declared.
const SHOWN: &[(&str, &str, &str)] = &[
    (
        "paypal",
        "index.html",
        r#"<script src="//www.paypal.com/sdk/js?client-id=x"></script>"#,
    ),
    (
        "braintree",
        "package.json",
        r#"{"dependencies":{"braintree":"^3"}}"#,
    ),
    (
        "paddle",
        "index.html",
        r#"<script src="//cdn.paddle.com/paddle/v2/paddle.js"></script>"#,
    ),
    (
        "lemonsqueezy",
        "package.json",
        r#"{"dependencies":{"@lemonsqueezy/lemonsqueezy.js":"^1"}}"#,
    ),
    ("sentry", "src/app.js", "Sentry.init({ dsn: 'x' })"),
    ("bugsnag", "Gemfile", "gem \"bugsnag\"\n"),
    (
        "rollbar",
        "src/app.js",
        "Rollbar.init({ accessToken: 'x' })",
    ),
    ("honeybadger", "Gemfile", "gem \"honeybadger\"\n"),
    ("datadog", "src/app.js", "datadogRum.init({ site: 'x' })"),
    ("newrelic", "Gemfile", "gem \"newrelic_rpm\"\n"),
    ("logrocket", "src/app.js", "LogRocket.init('a/b')"),
    (
        "postmark",
        "composer.json",
        r#"{"require":{"wildbit/postmark-php":"^4"}}"#,
    ),
    (
        "sendgrid",
        "package.json",
        r#"{"dependencies":{"@sendgrid/mail":"^8"}}"#,
    ),
    (
        "mailgun",
        "composer.json",
        r#"{"require":{"mailgun/mailgun-php":"^4"}}"#,
    ),
    (
        "aws_ses",
        "composer.json",
        r#"{"require":{"putyourlightson/craft-amazon-ses":"^2"}}"#,
    ),
    ("resend", "src/mail.js", "await resend.emails.send({})"),
    (
        "mailchimp",
        "package.json",
        r#"{"dependencies":{"@mailchimp/mailchimp_marketing":"^3"}}"#,
    ),
    (
        "convertkit",
        "package.json",
        r#"{"dependencies":{"convertkit-react":"^1"}}"#,
    ),
    (
        "beehiiv",
        "package.json",
        r#"{"dependencies":{"@beehiiv/sdk":"^1"}}"#,
    ),
    (
        "aweber",
        "package.json",
        r#"{"dependencies":{"aweber-api":"^1"}}"#,
    ),
    (
        "activecampaign",
        "package.json",
        r#"{"dependencies":{"activecampaign":"^1"}}"#,
    ),
    ("campaignmonitor", "Gemfile", "gem \"createsend\"\n"),
    ("drip", "Gemfile", "gem \"getdrip\"\n"),
    (
        "klaviyo",
        "package.json",
        r#"{"dependencies":{"klaviyo-api":"^1"}}"#,
    ),
    (
        "buttondown",
        "package.json",
        r#"{"dependencies":{"buttondown":"^1"}}"#,
    ),
    (
        "plausible",
        "templates/_layout.twig",
        r#"<script data-domain="x" src="//plausible.io/js/script.js"></script>"#,
    ),
    (
        "fathom",
        "package.json",
        r#"{"dependencies":{"fathom-client":"^3"}}"#,
    ),
    (
        "umami",
        "package.json",
        r#"{"dependencies":{"@umami/node":"^1"}}"#,
    ),
    (
        "google_analytics",
        "index.html",
        "<script>gtag('config', 'G-ABCDEFGH12')</script>",
    ),
    ("fullres", "src/app.js", "window.fullres ||= { events: [] }"),
    (
        "datafast",
        "index.html",
        r#"<script src="//datafa.st/js/script.js"></script>"#,
    ),
    ("posthog", "src/app.js", "posthog.init('phc_x')"),
    (
        "mixpanel",
        "package.json",
        r#"{"dependencies":{"mixpanel-browser":"^2"}}"#,
    ),
    (
        "amplitude",
        "package.json",
        r#"{"dependencies":{"@amplitude/analytics-browser":"^2"}}"#,
    ),
    (
        "segment",
        "package.json",
        r#"{"dependencies":{"@segment/analytics-next":"^1"}}"#,
    ),
    (
        "hotjar",
        "index.html",
        r#"<script src="//static.hotjar.com/c/hotjar-1.js"></script>"#,
    ),
    (
        "auth0",
        "package.json",
        r#"{"dependencies":{"@auth0/nextjs-auth0":"^3"}}"#,
    ),
    (
        "clerk",
        "src/app.tsx",
        "import { ClerkProvider } from '@clerk/nextjs'",
    ),
    (
        "workos",
        "package.json",
        r#"{"dependencies":{"@workos-inc/node":"^7"}}"#,
    ),
    (
        "firebase",
        "src/fb.js",
        "const c = { authDomain: 'acme.firebaseapp.com' }",
    ),
    (
        "supabase",
        "package.json",
        r#"{"dependencies":{"@supabase/supabase-js":"^2"}}"#,
    ),
    (
        "twilio",
        "package.json",
        r#"{"dependencies":{"twilio":"^5"}}"#,
    ),
    (
        "slack",
        "package.json",
        r#"{"dependencies":{"@slack/web-api":"^7"}}"#,
    ),
    (
        "discord",
        "package.json",
        r#"{"dependencies":{"discord.js":"^14"}}"#,
    ),
    (
        "intercom",
        "index.html",
        r#"<script src="//widget.intercom.io/widget/abc"></script>"#,
    ),
    (
        "crisp",
        "index.html",
        r#"<script src="//client.crisp.chat/l.js"></script>"#,
    ),
    (
        "redis",
        "composer.json",
        r#"{"require":{"predis/predis":"^2"}}"#,
    ),
    ("sidekiq", "Gemfile", "gem \"sidekiq\"\n"),
    (
        "rabbitmq",
        "package.json",
        r#"{"dependencies":{"amqplib":"^0.10"}}"#,
    ),
    (
        "elasticsearch",
        "package.json",
        r#"{"dependencies":{"@elastic/elasticsearch":"^8"}}"#,
    ),
    (
        "convex",
        "package.json",
        r#"{"dependencies":{"convex":"^1"}}"#,
    ),
    (
        "aws_s3",
        "package.json",
        r#"{"dependencies":{"@aws-sdk/client-s3":"^3"}}"#,
    ),
    (
        "cloudinary",
        "index.html",
        r#"<img src="//res.cloudinary.com/acme/x.jpg">"#,
    ),
    (
        "cloudflare",
        "package.json",
        r#"{"dependencies":{"wrangler":"^3"}}"#,
    ),
    (
        "algolia",
        "package.json",
        r#"{"dependencies":{"algoliasearch":"^4"}}"#,
    ),
    ("openai", "app/ai.py", "from openai import OpenAI\n"),
    ("anthropic", "app/ai.py", "import anthropic\n"),
    (
        "google_ai",
        "package.json",
        r#"{"dependencies":{"@google/generative-ai":"^0.1"}}"#,
    ),
    (
        "mistral",
        "package.json",
        r#"{"dependencies":{"@mistralai/mistralai":"^1"}}"#,
    ),
    (
        "cohere",
        "package.json",
        r#"{"dependencies":{"cohere-ai":"^7"}}"#,
    ),
    (
        "replicate",
        "package.json",
        r#"{"dependencies":{"replicate":"^1"}}"#,
    ),
    (
        "huggingface",
        "package.json",
        r#"{"dependencies":{"@huggingface/inference":"^2"}}"#,
    ),
    (
        "grok",
        "package.json",
        r#"{"dependencies":{"@ai-sdk/xai":"^1"}}"#,
    ),
    (
        "perplexity",
        "package.json",
        r#"{"dependencies":{"perplexity":"^1"}}"#,
    ),
    (
        "together_ai",
        "package.json",
        r#"{"dependencies":{"together-ai":"^0.6"}}"#,
    ),
    ("cookieconsent", "src/consent.js", "CookieConsent.run({})"),
    (
        "cookiebot",
        "index.html",
        r#"<script src="//consent.cookiebot.com/uc.js"></script>"#,
    ),
    (
        "onetrust",
        "index.html",
        r#"<script src="//cdn.cookielaw.org/otSDKStub.js"></script>"#,
    ),
    (
        "termly",
        "index.html",
        r#"<script src="//app.termly.io/embed.min.js"></script>"#,
    ),
    (
        "cookieyes",
        "index.html",
        r#"<script src="//cdn-cookieyes.com/x/script.js"></script>"#,
    ),
    (
        "iubenda",
        "index.html",
        r#"<script src="//cdn.iubenda.com/cs/iubenda_cs.js"></script>"#,
    ),
];

#[test]
fn every_service_passes_on_its_dependency_or_source() {
    assert_eq!(SHOWN.len(), SERVICES.len());
    for (id, file, body) in SHOWN {
        let r = run_service(id, &[(file, body)], None);
        assert!(r.passed, "{id}: {}", r.message);
        assert_eq!(r.evidence_level, Some(Evidence::Source), "{id}");
        assert_eq!(r.message, service(id).code_found, "{id}");
        let empty = run_service(id, &[], None);
        assert_eq!(
            (empty.passed, empty.message.as_str()),
            (false, service(id).not_found),
            "{id}"
        );
    }
}

#[test]
fn a_transactional_email_key_named_in_a_deploy_file_passes() {
    let deploy = run_service(
        "mailgun",
        &[("fly.toml", "[env]\n  k = '$mailgun_secret'\n")],
        None,
    );
    assert_eq!(
        deploy.message,
        "Mailgun configured via env reference in fly.toml (secret resolved from the deploy environment)"
    );
    assert_eq!(deploy.evidence_level, Some(Evidence::Source));
    let config = run_service(
        "postmark",
        &[("config/mail/x.php", "env('POSTMARK_API_TOKEN')")],
        None,
    );
    assert_eq!(
        config.message,
        "Postmark configured via env reference in config/mail/x.php (secret resolved from the deploy environment)"
    );
    let big = "pad\n".repeat(128 * 1024 + 1) + "RESEND_API_KEY: x\n";
    for (file, body) in [
        ("config/vendor/x.yml", "AWS_SES_KEY: x"),
        ("config/node_modules/x.yml", "AWS_SES_KEY: x"),
        ("config/x.txt", "AWS_SES_KEY: x"),
        ("config/big.yml", big.as_str()),
    ] {
        let r = run_service("aws_ses", &[(file, body)], None);
        assert_eq!(
            verdict(&r),
            (
                false,
                "AWS SES is declared but configuration not found",
                None,
                None,
                vec![
                    "Configure AWS credentials for SES".into(),
                    "Initialize the SES client in your application".into()
                ]
            ),
            "{file}"
        );
    }
}

#[test]
fn a_consent_banner_is_judged_by_the_live_page_first() {
    let shown = r#"<script src="https://consent.cookiebot.com/uc.js"></script>"#;
    let observed = run_service("cookiebot", &[], Some(production(shown)));
    assert_eq!(
        verdict(&observed),
        (
            true,
            "Cookiebot script found on live site",
            Some(Evidence::Live),
            Some(LiveProbe::Observed),
            vec![]
        )
    );
    let bare = || Some(production("<html></html>"));
    let env = run_service("cookiebot", &[(".env", "COOKIEBOT_CBID=abc\n")], bare());
    assert_eq!(
        verdict(&env),
        (
            false,
            "Cookiebot key found in .env; script not detected on live site",
            Some(Evidence::ConfiguredLocally),
            Some(LiveProbe::AbsentOnPage),
            vec![
                "Verify COOKIEBOT_CBID is correct".into(),
                "Check that the script tag is in your page head".into()
            ]
        )
    );
    let code = run_service(
        "onetrust",
        &[("index.html", "<script src=\"//cdn.cookielaw.org/x.js\">")],
        bare(),
    );
    assert_eq!(
        verdict(&code),
        (
            false,
            "OneTrust code found but not detected on live site",
            Some(Evidence::Source),
            Some(LiveProbe::AbsentOnPage),
            vec!["Ensure the OneTrust script is loading in production".into()]
        )
    );
    let no_url = run_service(
        "onetrust",
        &[("index.html", "<script src=\"//cdn.cookielaw.org/x.js\">")],
        None,
    );
    assert_eq!(
        verdict(&no_url),
        (
            true,
            "OneTrust script found",
            Some(Evidence::Source),
            Some(LiveProbe::NoUrl),
            vec![]
        )
    );
    let nothing = run_service("termly", &[], None);
    assert_eq!(
        verdict(&nothing),
        (
            false,
            "Termly is declared but script not found",
            None,
            Some(LiveProbe::NoUrl),
            vec!["Add Termly consent banner script to your templates".into()]
        )
    );
}

#[test]
fn config_files_answer_redis_after_the_code_and_sidekiq_before_it() {
    let redis = run_service("redis", &[("config/cable.yml", "adapter: async\n")], None);
    assert_eq!(redis.message, "Redis configuration found");
    let redis_env = run_service("redis", &[(".env", "REDIS_HOST=cache\n")], None);
    assert_eq!(redis_env.message, "Redis key found in .env");
    let both = [
        ("config/sidekiq.yml", ":queues: [a]\n"),
        ("Gemfile", "gem \"sidekiq\"\n"),
    ];
    assert_eq!(
        run_service("sidekiq", &both, None).message,
        "Sidekiq configuration found"
    );
    assert_eq!(
        run_service("sidekiq", &both[1..], None).message,
        "Sidekiq found (running on its default configuration)"
    );
    assert_eq!(
        verdict(&run_service("sidekiq", &[], None)),
        (
            false,
            "Sidekiq is declared but not found in the Gemfile or the code",
            None,
            None,
            vec![
                "Add the sidekiq gem and a job class".into(),
                "Optionally create config/sidekiq.yml with queue configuration".into()
            ]
        )
    );
}

#[test]
fn sentry_reads_framework_config_manifests_then_source() {
    let found = "Sentry initialization found";
    for files in [
        &[("sentry.edge.config.js", "")][..],
        &[("apps/web/sentry.client.config.ts", "")],
        &[("go.mod", "require github.com/getsentry/sentry-go v0.27.0\n")],
        &[("requirements.txt", "sentry-sdk==2.0\n")],
        &[("src/a.ts", "class A {\n  #x = Sentry.init({})\n}\n")],
        &[("app.py", "import sentry_sdk\nsentry_sdk.init(dsn='x')\n")],
    ] {
        assert_eq!(
            run_service("sentry", files, None).message,
            found,
            "{files:?}"
        );
    }
    let missing = "Sentry is declared but initialization not found";
    for files in [
        &[("apps/web/nested/sentry.client.config.ts", "")][..],
        &[(
            "package.json",
            r#"{"description":"@sentry/nextjs","dependencies":{}}"#,
        )],
        &[("app.rb", "# Sentry.init do |c|\n")],
        &[("dist/index.html", "<script>Sentry.init({})</script>")],
    ] {
        assert_eq!(
            run_service("sentry", files, None).message,
            missing,
            "{files:?}"
        );
    }
    let env = run_service("sentry", &[(".env", "SENTRY_DSN=https://x\n")], None);
    assert_eq!(env.message, "Sentry key found in .env");
}

#[test]
fn a_source_only_search_counts_only_the_files_it_walked() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "dist/index.html", "<p>layout</p>");
    write(tmp.path(), "package.json", "{}");
    write(tmp.path(), "src/a.js", "export {}");
    let cfg = config("static", &["sentry", "paypal"]);
    let tracked = Tracked::default();
    let scan = ServiceScan::new(tmp.path(), &cfg, &tracked, None, SERVICES);
    let scanned = |id| scan.run(service(id)).file_coverage.map(|c| c.scanned);
    assert_eq!(scanned("sentry"), Some(1));
    assert_eq!(scanned("paypal"), Some(3));
}

#[test]
fn analytics_scripts_pass_on_code_then_env() {
    let env = run_service(
        "plausible",
        &[(".env", "PLAUSIBLE_DOMAIN=acme.com\n")],
        None,
    );
    assert_eq!(env.message, "Plausible Analytics key found in .env");
    let nothing = run_service("plausible", &[], None);
    assert_eq!(
        verdict(&nothing),
        (
            false,
            "Plausible is declared but script not found in templates",
            None,
            None,
            vec![
                "Add the Plausible script tag to your main layout".into(),
                r#"Example: <script defer data-domain="yourdomain.com" src="https://plausible.io/js/script.js"></script>"#.into()
            ]
        )
    );
}
