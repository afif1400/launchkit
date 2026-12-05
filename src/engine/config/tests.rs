use super::*;
use std::fs;

const NEWER: &str =
    ". Check the spelling; if this file was written by a newer Preflight, upgrade the CLI";

fn project(body: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("preflight.yml"), body).unwrap();
    dir
}

fn load_body(body: &str) -> Result<PreflightConfig, LoadError> {
    load(project(body).path())
}

fn error(body: &str) -> String {
    load_body(body).unwrap_err().to_string()
}

#[test]
fn applies_defaults() {
    let cfg =
        load_body("projectName: demo\nchecks:\n  healthEndpoint:\n    enabled: true\n").unwrap();
    assert_eq!(cfg.stack, "unknown");
    assert_eq!(
        cfg.checks.health_endpoint,
        DefaultOn::Enabled(HealthEndpointConfig {
            path: "/health".into()
        })
    );
}

#[test]
fn rejects_unknown_keys_in_config_terms() {
    let cases = [
        (
            "projectName: demo\nchecks:\n  healthEndpont:\n    enabled: true\n",
            r#"unknown key "healthEndpont" under checks: at line 3"#,
        ),
        (
            "projectName: demo\nchecks:\n  secrets:\n    enabled: true\n  sentry:\n    enabled: true\n",
            r#"unknown key "sentry" under checks: at line 5 (sentry is a service; declare it under services:)"#,
        ),
        (
            "projectName: demo\nprojctName: x\n",
            r#"unknown top-level key "projctName" at line 2"#,
        ),
        (
            "checks:\n  healthEndpoint:\n    enabeld: true\n",
            r#"unknown key "enabeld" under checks.healthEndpoint: at line 3"#,
        ),
        (
            "services:\n  stripe:\n    declard: true\n",
            r#"unknown key "declard" under services.stripe: at line 3"#,
        ),
        (
            "checks:\n  sentry:\n    enabled: true\n",
            r#"unknown key "sentry" under checks: at line 2 (sentry is a service; declare it under services:)"#,
        ),
    ];
    for (body, want) in cases {
        assert_eq!(
            error(body),
            format!("failed to parse preflight.yml: {want}{NEWER}"),
            "{body}"
        );
    }
}

#[test]
fn loads_an_empty_file() {
    let cfg = load_body("").unwrap();
    assert_eq!(cfg.stack, "unknown");
    assert_eq!(cfg.checks, ChecksConfig::default());
}

#[test]
fn normalizes_schemeless_urls() {
    let cfg =
        load_body("projectName: p\nurls:\n  staging: localhost:3000\n  production: example.com\n")
            .unwrap();
    assert_eq!(
        cfg.urls,
        UrlConfig {
            staging: "http://localhost:3000".into(),
            production: "https://example.com".into(),
        }
    );
}

#[test]
fn validates_values() {
    let cases = [
        ("services:\n  sentyr:\n    declared: true\n", Some(r#"invalid preflight.yml: unknown service ID "sentyr" under services: (did you mean "sentry"?); run 'preflight checks' to list service IDs, or upgrade if this config came from a newer Preflight"#)),
        ("services:\n  newthing:\n    declared: false\n", None),
        ("ignore: [security_headerz]\n", None),
        ("ignore: ['web/[x']\n", Some(r#"invalid preflight.yml: invalid glob "web/[x" in ignore"#)),
        ("ignore: [seoMeta]\n", Some(r#"invalid preflight.yml: unknown check ID "seoMeta" in ignore: renamed to "seo_meta" in v0.22.0; run 'preflight ignore seo_meta' to update the ignore list"#)),
        ("ignore: [indexnow]\n", None),
        ("ignore: ['web/**/*.js']\n", None),
        ("checks:\n  emailAuth:\n    enabled: true\n", None),
        ("checks:\n  emailAuth:\n    enabled: true\n    domain: -mail.example.com\n", Some("invalid preflight.yml: invalid emailAuth.domain")),
        ("checks:\n  emailAuth:\n    enabled: true\n    domain: https://example.com\n", Some("invalid preflight.yml: emailAuth.domain must name the email sending domain, e.g. mail.example.com")),
        ("checks:\n  emailAuth:\n    enabled: true\n    domain: MAIL.example.com.\n", None),
        ("checks:\n  envParity:\n    envFile: config/.env\n", None),
        ("checks:\n  envParity:\n    envFile: ../.env\n", Some(r#"invalid preflight.yml: checks.envParity.envFile must be a path inside the project, without a leading / or any .. (got "../.env")"#)),
        ("checks:\n  envParity:\n    exampleFile: a/../../x\n", Some(r#"invalid preflight.yml: checks.envParity.exampleFile must be a path inside the project, without a leading / or any .. (got "a/../../x")"#)),
        ("checks:\n  envParity:\n    envFile: /etc/passwd\n", Some(r#"invalid preflight.yml: checks.envParity.envFile must be a path inside the project, without a leading / or any .. (got "/etc/passwd")"#)),
        ("checks:\n  seoMeta:\n    mainLayout: ../other/layout.html\n", Some(r#"invalid preflight.yml: checks.seoMeta.mainLayout must be a path inside the project, without a leading / or any .. (got "../other/layout.html")"#)),
        ("checks:\n  seoMeta:\n    mainLayout: /tmp/layout.html\n", Some(r#"invalid preflight.yml: checks.seoMeta.mainLayout must be a path inside the project, without a leading / or any .. (got "/tmp/layout.html")"#)),
        ("checks:\n  seoMeta:\n    mainLayout: app/layout.tsx\n", None),
    ];
    for (body, want) in cases {
        let got = load_body(body);
        assert_eq!(
            got.as_ref().err().map(ToString::to_string).as_deref(),
            want,
            "{body}"
        );
        if let Ok(OptIn::Enabled(c)) = got.map(|cfg| cfg.checks.email_auth) {
            assert!(
                c.domain.is_empty() || c.domain == "mail.example.com",
                "{body}"
            );
        }
    }
}

#[test]
fn reads_groq_as_grok() {
    let cfg = load_body("services:\n  groq:\n    declared: true\n").unwrap();
    assert_eq!(
        cfg.services,
        BTreeMap::from([("grok".to_string(), ServiceConfig { declared: true })])
    );
    assert_eq!(
        cfg.notes,
        [r#"service ID "groq" is now "grok"; rename it under services: in preflight.yml."#]
    );

    let cfg = load_body("services:\n  groq:\n    declared: false\n  grok:\n    declared: true\n")
        .unwrap();
    assert_eq!(
        cfg.services,
        BTreeMap::from([("grok".to_string(), ServiceConfig { declared: true })])
    );
}

#[test]
fn warns_on_bare_ignore_entries() {
    let cfg = load_body("ignore: [vendor, security_headerz]\n").unwrap();
    assert_eq!(
        cfg.notes,
        [
            r#"ignore entry "vendor" is not a check or service ID, so it only skips a file named "vendor" at the project root in source scans; use "vendor/**" to skip a directory"#,
            r#"ignore entry "security_headerz" is not a check or service ID, so it only skips a file named "security_headerz" at the project root in source scans; did you mean "security_headers"?"#,
        ]
    );
    assert_eq!(cfg.ignore, ["vendor", "security_headerz"]);
}

#[test]
fn notes_undeclared_unknown_services_and_rejects_declared_ones() {
    let cfg = load_body("services:\n  newthing:\n    declared: false\n").unwrap();
    assert_eq!(
        cfg.notes,
        [
            r#"skipping undeclared service IDs this version does not know: "newthing" (a newer Preflight may support them)."#
        ]
    );
    assert!(cfg.services.is_empty());
    assert_eq!(
        error("services:\n  sentyr:\n    declared: true\n"),
        r#"invalid preflight.yml: unknown service ID "sentyr" under services: (did you mean "sentry"?); run 'preflight checks' to list service IDs, or upgrade if this config came from a newer Preflight"#
    );
}

#[test]
fn handles_the_fuzz_seeds() {
    assert_eq!(
        load_body("projectName: demo\n").unwrap().project_name,
        "demo"
    );
    assert_eq!(
        load_body("ignore: [seoMeta]\n"),
        Err(LoadError::Renamed(vec![RenamedId {
            old: "seoMeta".into(),
            current: "seo_meta",
            place: "ignore",
        }]))
    );
    let cfg = load_body("checks:\n  secrets:\n    allowlist: [{path: '**'}]\n").unwrap();
    assert_eq!(
        cfg.checks.secrets,
        OptIn::Enabled(SecretsConfig {
            allowlist: vec![SecretAllowlistEntry {
                path: "**".into(),
                ..Default::default()
            }]
        })
    );
}

#[cfg(unix)]
#[test]
fn refuses_a_fifo_config() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preflight.yml");
    let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    assert_eq!(
        load(dir.path()).unwrap_err(),
        LoadError::Failed(format!(
            "failed to read config: {}: not a regular file",
            path.display()
        ))
    );
}

#[cfg(unix)]
#[test]
fn says_so_when_the_config_is_a_symlink() {
    let target = project("projectName: x\n");
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(
        target.path().join("preflight.yml"),
        dir.path().join("preflight.yml"),
    )
    .unwrap();
    assert_eq!(
        load(dir.path()).unwrap_err().to_string(),
        "preflight.yml is a symlink, which Preflight does not follow; replace it with a real file (copy the target into the project root)"
    );
}

#[test]
fn quotes_undeclared_service_ids_in_notes() {
    let cfg = load_body("services:\n  \"\\e]0;x\\abogus\":\n    declared: false\n").unwrap();
    assert_eq!(
        cfg.notes,
        [
            r#"skipping undeclared service IDs this version does not know: "\x1b]0;x\abogus" (a newer Preflight may support them)."#
        ]
    );
}

#[test]
fn settles_opt_in_blocks_from_the_enabled_key() {
    let cfg = load_body(
        "checks:\n  security:\n    enabled: true\n  license:\n    enabled: false\n  secrets:\n    allowlist: [{path: 'a/**'}]\n  emailAuth: {}\n  adsTxt: ~\n",
    )
    .unwrap();
    assert_eq!(cfg.checks.security, OptIn::Enabled(SecurityConfig));
    assert_eq!(cfg.checks.license, OptIn::Disabled(LicenseConfig));
    assert!(matches!(cfg.checks.secrets, OptIn::Enabled(_)));
    assert_eq!(
        cfg.checks.email_auth,
        OptIn::Enabled(EmailAuthConfig::default())
    );
    assert_eq!(cfg.checks.ads_txt, OptIn::Absent);
    assert_eq!(cfg.checks.humans_txt, OptIn::Absent);
}

#[test]
fn keeps_the_default_for_default_on_blocks_without_an_enabled_key() {
    let cfg = load_body(
        "checks:\n  healthEndpoint:\n    path: /up\n  seoMeta:\n    mainLayout: app/layout.tsx\n",
    )
    .unwrap();
    assert!(!cfg.checks.health_endpoint.runs(false));
    assert!(cfg.checks.health_endpoint.runs(true));
    assert!(cfg.checks.seo_meta.runs(false));

    let cfg = load_body("checks:\n  healthEndpoint:\n    enabled: false\n    path: /up\n").unwrap();
    assert!(!cfg.checks.health_endpoint.runs(true));
    assert!(cfg.notes.is_empty());

    let cfg =
        load_body("checks:\n  healthEndpoint:\n    enabled: false\n    path: /health\n").unwrap();
    assert!(cfg.checks.health_endpoint.runs(true));
    assert_eq!(cfg.notes, [LEGACY_HEALTH_NOTE]);
}

#[test]
fn merges_keys_like_yaml_v3() {
    let cfg = load_body(
        "services:\n  stripe: &a {declared: true}\n  sentry: &b {declared: false}\n  slack:\n    <<: [*b, *a]\n  resend:\n    declared: true\n    <<: *b\nchecks:\n  security: &off {enabled: false}\n  license:\n    <<: *off\n",
    )
    .unwrap();
    let declared: Vec<(&str, bool)> = cfg
        .services
        .iter()
        .map(|(id, svc)| (id.as_str(), svc.declared))
        .collect();
    assert_eq!(
        declared,
        [
            ("resend", true),
            ("sentry", false),
            ("slack", false),
            ("stripe", true)
        ]
    );
    assert_eq!(cfg.checks.security, OptIn::Disabled(SecurityConfig));
    assert_eq!(cfg.checks.license, OptIn::Enabled(LicenseConfig));
}

/// Seeded token soup through the loader: no input may panic or
/// overflow. Release builds run 200,000 inputs.
#[test]
fn loader_never_panics_on_token_soup() {
    const TOKENS: &[&str] = &[
        "projectName",
        "ignore",
        "checks",
        "services",
        "emailAuth",
        "enabled",
        "declared",
        "a",
        "b:c",
        "http://x",
        "é",
        "İ",
        ":",
        ": ",
        " ",
        "  ",
        "\t",
        "\n",
        "\r\n",
        "\r",
        "\u{85}",
        "\u{2028}",
        "\u{feff}",
        "- ",
        "-",
        "[",
        "]",
        "{",
        "}",
        ",",
        "?",
        "? ",
        "!",
        "!a",
        "!!str",
        "!!binary ",
        "!<x>",
        "&a ",
        "*a",
        "<<: ",
        "'",
        "\"",
        "\\",
        "\\/",
        "\\x4",
        "\\u12",
        "#",
        " # c",
        "|",
        "|-",
        ">+2",
        "---",
        "...",
        "%YAML 1.2",
        "%TAG ! !x",
        "~",
        "0x1f",
        "1e3",
        "2001-01-01",
        "\u{0}",
        "\u{7}",
        "\u{1b}",
    ];
    const SEEDS: &[&str] = &[
        "ignore: [!a, b]",
        "ignore: [!a,b]",
        "x: [!,b]",
        "x: {!a,b: 1}",
        "projectName: \"\\",
        "projectName: \"\\/\"",
        "ignore: [!a[b]",
        "services: {a?b: {declared: false}}",
    ];
    let count = if cfg!(debug_assertions) {
        5_000
    } else {
        200_000
    };
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut inputs: Vec<Vec<u8>> = SEEDS
        .iter()
        .flat_map(|seed| (0..=seed.len()).map(|n| seed.as_bytes()[..n].to_vec()))
        .collect();
    while inputs.len() < count {
        let mut input = Vec::new();
        if next() % 4 == 0 {
            input.extend_from_slice(SEEDS[next() as usize % SEEDS.len()].as_bytes());
        }
        for _ in 0..next() % 24 {
            input.extend_from_slice(TOKENS[next() as usize % TOKENS.len()].as_bytes());
        }
        if next() % 16 == 0 {
            input.push(next() as u8);
        }
        inputs.push(input);
    }
    let panics: Vec<String> = inputs
        .iter()
        .filter(|input| std::panic::catch_unwind(|| load_bytes(input)).is_err())
        .map(|input| String::from_utf8_lossy(input).into_owned())
        .collect();
    assert!(
        panics.is_empty(),
        "{} inputs panicked: {panics:?}",
        panics.len()
    );
}

#[test]
fn matches_the_go_engine_on_parity_cases() {
    let cases = Path::new("tests/parity/config");
    let mut dirs: Vec<PathBuf> = fs::read_dir(cases)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    let source = fs::read_to_string("tests/parity/GOLDEN_SOURCE").unwrap();
    let recorded = source
        .lines()
        .find_map(|line| line.strip_prefix("cases "))
        .unwrap();
    assert_eq!(dirs.len().to_string(), recorded, "case count");
    let mut failures = Vec::new();
    for dir in dirs {
        let golden: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join("golden.json")).unwrap()).unwrap();
        for (mode, ci) in [("ci", true), ("local", false)] {
            let (code, stderr) = run_case(&dir, ci);
            let want = &golden[mode];
            if want["exit"] != code || want["stderr"] != stderr.as_str() {
                failures.push(format!(
                    "{} ({mode})\n  go:   {} {:?}\n  rust: {code} {stderr:?}",
                    dir.display(),
                    want["exit"],
                    want["stderr"].as_str().unwrap_or_default()
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The exit code and stderr for one parity case, built as
/// capture_config.py builds it for the Go engine.
fn run_case(dir: &Path, ci: bool) -> (i64, String) {
    let symlink = dir.join("preflight.yml");
    if dir.ends_with("symlinked_file") && !cfg!(windows) {
        assert!(
            fs::symlink_metadata(&symlink).is_ok_and(|m| m.is_symlink()),
            "{} lost its symlink; restore it with git checkout",
            symlink.display()
        );
    }
    let oversized = dir.ends_with("oversized").then(|| {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("oversized");
        fs::create_dir(&project).unwrap();
        fs::write(
            project.join("preflight.yml"),
            vec![b'#'; MAX_CONFIG_BYTES as usize + 1],
        )
        .unwrap();
        (tmp, project)
    });
    let project = oversized.as_ref().map_or(dir, |(_, p)| p.as_path());
    let (code, stderr) = match load_for_scan(project, ci) {
        Ok(cfg) => (0, render_notes(&cfg.notes)),
        Err(exit) => (i64::from(exit.code), exit.stderr),
    };
    let stderr = stderr.replace(&project.display().to_string(), &dir.display().to_string());
    let stderr = if cfg!(windows) {
        stderr.replace('\\', "/")
    } else {
        stderr
    };
    (code, stderr)
}
