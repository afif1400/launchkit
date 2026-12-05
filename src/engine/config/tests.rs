use super::*;
use crate::engine::yaml::MAX_DUPLICATE_KEY_ERRORS;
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
    }
}

#[test]
fn normalizes_the_email_domain() {
    let cases = [
        ("", ""),
        ("domain: MAIL.example.com.", "mail.example.com"),
        ("domain: \"  Mail.Example.COM \"", "mail.example.com"),
        ("domain: \"\\u0130x.com\"", "ix.com"),
    ];
    for (domain, want) in cases {
        let body = format!("checks:\n  emailAuth:\n    enabled: true\n    {domain}\n");
        let cfg = load_body(&body).unwrap();
        assert_eq!(
            cfg.checks.email_auth,
            OptIn::Enabled(EmailAuthConfig {
                domain: want.into()
            }),
            "{body}"
        );
    }
}

#[test]
fn reads_groq_as_grok() {
    let cfg = load_body("services:\n  groq:\n    declared: true\n").unwrap();
    assert_eq!(
        cfg.services,
        BTreeMap::from([("grok".into(), ServiceConfig { declared: true })])
    );
    assert_eq!(
        cfg.notes,
        [r#"service ID "groq" is now "grok"; rename it under services: in preflight.yml."#]
    );

    let cfg = load_body("services:\n  groq:\n    declared: false\n  grok:\n    declared: true\n")
        .unwrap();
    assert_eq!(
        cfg.services,
        BTreeMap::from([("grok".into(), ServiceConfig { declared: true })])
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
        .map(|(id, svc)| (id.as_str().unwrap(), svc.declared))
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

fn s(text: &str) -> GoString {
    text.into()
}

/// Go's NormalizeMailDomain lowers the fixture's mail domain.
#[test]
fn decodes_valid_full() {
    let body = fs::read_to_string("tests/parity/config/valid_full/preflight.yml").unwrap();
    assert_eq!(
        load_body(&body).unwrap(),
        PreflightConfig {
            project_name: s("shop"),
            stack: s("next"),
            urls: UrlConfig {
                staging: s("https://staging.example.com"),
                production: s("https://example.com"),
            },
            services: BTreeMap::from([
                (s("sentry"), ServiceConfig { declared: false }),
                (s("stripe"), ServiceConfig { declared: true }),
            ]),
            checks: ChecksConfig {
                env_parity: OptIn::Enabled(EnvParityConfig {
                    env_file: s(".env.local"),
                    example_file: s(".env.example"),
                }),
                health_endpoint: DefaultOn::Enabled(HealthEndpointConfig {
                    path: s("/api/health")
                }),
                stripe_webhook: OptIn::Enabled(StripeWebhookConfig {
                    url: s("https://example.com/api/stripe")
                }),
                seo_meta: DefaultOn::Enabled(SeoMetaConfig {
                    main_layout: s("app/layout.tsx")
                }),
                security: OptIn::Enabled(SecurityConfig),
                secrets: OptIn::Enabled(SecretsConfig {
                    allowlist: vec![SecretAllowlistEntry {
                        path: s("test/fixtures/**"),
                        fingerprint: s("abc123"),
                        reason: s("fake keys"),
                    }]
                }),
                ads_txt: OptIn::Absent,
                license: OptIn::Disabled(LicenseConfig),
                index_now: OptIn::Enabled(IndexNowConfig {
                    key: s("0123456789abcdef")
                }),
                email_auth: OptIn::Enabled(EmailAuthConfig {
                    domain: s("mail.example.com")
                }),
                humans_txt: OptIn::Absent,
            },
            ignore: vec![s("ssl"), s("legacy/**")],
            notes: vec![],
        }
    );
}

/// Go's applyDefaults: stack "unknown", http for localhost URLs, default paths.
#[test]
fn decodes_defaults_applied() {
    let body = fs::read_to_string("tests/parity/config/defaults_applied/preflight.yml").unwrap();
    assert_eq!(
        load_body(&body).unwrap(),
        PreflightConfig {
            project_name: s("demo"),
            stack: s("unknown"),
            urls: UrlConfig {
                staging: s("http://localhost:3000"),
                production: s("https://example.com"),
            },
            checks: ChecksConfig {
                env_parity: OptIn::Enabled(EnvParityConfig {
                    env_file: s(".env"),
                    example_file: s(".env.example"),
                }),
                health_endpoint: DefaultOn::Enabled(HealthEndpointConfig { path: s("/health") }),
                ..ChecksConfig::default()
            },
            ..PreflightConfig::default()
        }
    );
}

/// tests/parity/config/adv_optin_merge_enabled with the anchor moved under
/// checks so it loads: Go's markExplicitEnabled looks for `enabled` in the
/// block's own node, so a block whose `enabled: false` comes from a `<<`
/// merge still asks to run.
#[test]
fn decodes_adv_optin_merge_enabled() {
    let cfg = load_body(
        "checks:\n  adsTxt: &a {enabled: false}\n  security:\n    <<: *a\n  license: {}\n",
    )
    .unwrap();
    assert_eq!(
        cfg.checks,
        ChecksConfig {
            ads_txt: OptIn::Disabled(AdsTxtConfig),
            security: OptIn::Enabled(SecurityConfig),
            license: OptIn::Enabled(LicenseConfig),
            ..ChecksConfig::default()
        }
    );
}

/// tests/parity/config/adv_seo_enabled_via_merge with the anchor moved
/// under checks: a merged `enabled: false` is not explicit to Go, so seoMeta
/// keeps its default.
#[test]
fn decodes_adv_seo_enabled_via_merge() {
    let cfg = load_body(
        "checks:\n  adsTxt: &a {enabled: false}\n  seoMeta:\n    <<: *a\n    mainLayout: app/x.tsx\n",
    )
    .unwrap();
    assert_eq!(
        cfg.checks,
        ChecksConfig {
            ads_txt: OptIn::Disabled(AdsTxtConfig),
            seo_meta: DefaultOn::Unset(SeoMetaConfig {
                main_layout: s("app/x.tsx")
            }),
            ..ChecksConfig::default()
        }
    );
}

/// tests/parity/config/merge_keys without the envParity block Go rejects.
#[test]
fn decodes_merge_keys() {
    let cfg = load_body(
        "services:\n  stripe: &on\n    declared: true\n  sentry:\n    <<: *on\nchecks:\n  secrets: &s\n    allowlist:\n      - path: 'a/**'\n",
    )
    .unwrap();
    assert_eq!(
        cfg,
        PreflightConfig {
            stack: s("unknown"),
            services: BTreeMap::from([
                (s("sentry"), ServiceConfig { declared: true }),
                (s("stripe"), ServiceConfig { declared: true }),
            ]),
            checks: ChecksConfig {
                secrets: OptIn::Enabled(SecretsConfig {
                    allowlist: vec![SecretAllowlistEntry {
                        path: s("a/**"),
                        ..Default::default()
                    }]
                }),
                ..ChecksConfig::default()
            },
            ..PreflightConfig::default()
        }
    );
}

/// Go's markExplicitEnabled: no `enabled` key runs opt-in blocks and leaves
/// default-on ones Unset.
#[test]
fn settles_every_block_state() {
    let cfg = load_body(
        "checks:\n  security: {}\n  license: {enabled: true}\n  adsTxt: {enabled: false}\n  healthEndpoint: {path: /up}\n  seoMeta: {enabled: true}\n",
    )
    .unwrap();
    assert_eq!(
        cfg.checks,
        ChecksConfig {
            security: OptIn::Enabled(SecurityConfig),
            license: OptIn::Enabled(LicenseConfig),
            ads_txt: OptIn::Disabled(AdsTxtConfig),
            health_endpoint: DefaultOn::Unset(HealthEndpointConfig { path: s("/up") }),
            seo_meta: DefaultOn::Enabled(SeoMetaConfig::default()),
            ..ChecksConfig::default()
        }
    );
    let cfg = load_body("checks:\n  healthEndpoint: {enabled: false, path: /up}\n").unwrap();
    assert_eq!(
        cfg.checks,
        ChecksConfig {
            health_endpoint: DefaultOn::Disabled(HealthEndpointConfig { path: s("/up") }),
            ..ChecksConfig::default()
        }
    );
}

#[test]
fn keeps_binary_bytes() {
    let cfg = load_body("projectName: !!binary /w==\nignore: [!!binary wIA=]\n").unwrap();
    assert_eq!(cfg.project_name, GoString(vec![0xff]));
    assert_eq!(cfg.ignore, [GoString(vec![0xc0, 0x80])]);
    assert_eq!(
        cfg.notes,
        [
            r#"ignore entry "\xc0\x80" is not a check or service ID, so it only skips a file named "\xc0\x80" at the project root in source scans; use "\xc0\x80/**" to skip a directory"#
        ]
    );
}

/// A `<<` chain as long as 8 MiB allows, padded with plain entries so the
/// aliasing limit lets it run, decodes on a 1 MiB stack, the main thread's
/// size on Windows. Go overflows its 1 GB stack on this file; at 300,000
/// links it gives the same error.
#[test]
fn decodes_the_longest_merge_chain_on_a_small_stack() {
    const LINKS: usize = 420_000;
    let mut yaml = String::from("x:\n- &b {}\n");
    for i in 1..LINKS {
        yaml.push_str(if i % 2 == 1 {
            "- &a {<<: *b}\n"
        } else {
            "- &b {<<: *a}\n"
        });
    }
    yaml.push_str("services:\n");
    for i in 0..100_000 {
        yaml.push_str(&format!("  s{i}: {{}}\n"));
    }
    yaml.push_str("  z: *a\n");
    assert!(yaml.len() <= MAX_CONFIG_BYTES as usize, "{}", yaml.len());
    let got = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || load_bytes(yaml.as_bytes()).map_err(|e| e.to_string()))
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(
        got.unwrap_err(),
        format!("failed to parse preflight.yml: unknown top-level key \"x\" at line 1{NEWER}")
    );
}

#[test]
fn caps_duplicate_key_errors() {
    let got = load_bytes("a: b\n".repeat(4000).as_bytes())
        .unwrap_err()
        .to_string();
    let mut want = Vec::new();
    'pairs: for first in 1..=4000 {
        for later in first + 1..=4000 {
            if want.len() == MAX_DUPLICATE_KEY_ERRORS {
                break 'pairs;
            }
            want.push(format!(
                "line {later}: mapping key \"a\" already defined at line {first}"
            ));
        }
    }
    assert_eq!(
        got,
        format!("failed to parse preflight.yml: {}", want.join("; "))
    );
}

/// Each line Go would write, kept while the total stays under the cap
/// (the line that crosses it is kept too).
fn capped_unknown_keys(lines: impl Iterator<Item = String>) -> String {
    let mut bytes = 0;
    let kept: Vec<String> = lines
        .take_while(|line| {
            let keep = bytes < MAX_UNKNOWN_KEY_BYTES;
            bytes += line.len();
            keep
        })
        .collect();
    format!("failed to parse preflight.yml: {}{NEWER}", kept.join("; "))
}

/// Appends `line(0)`, `line(1)`, ... and then `tail`, up to the 8 MiB cap;
/// returns the line count.
fn fill_to_cap(yaml: &mut String, tail: &str, line: impl Fn(usize) -> String) -> usize {
    let mut i = 0;
    loop {
        let next = line(i);
        if yaml.len() + next.len() + tail.len() > MAX_CONFIG_BYTES as usize {
            yaml.push_str(tail);
            return i;
        }
        yaml.push_str(&next);
        i += 1;
    }
}

fn load_within_5_seconds(yaml: &str) -> String {
    let start = std::time::Instant::now();
    let got = load_bytes(yaml.as_bytes()).unwrap_err().to_string();
    if !cfg!(debug_assertions) {
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(5), "took {took:?}");
    }
    got
}

/// Go looks up each unknown key's path with a walk of the whole tree, so
/// 8 MiB of them runs for minutes there.
#[test]
fn loads_8_mib_of_unknown_keys_quickly() {
    let mut top = String::new();
    let n = fill_to_cap(&mut top, "", |i| format!("k{i}: 1\n"));
    assert_eq!(
        load_within_5_seconds(&top),
        capped_unknown_keys(
            (0..n).map(|i| format!("unknown top-level key \"k{i}\" at line {}", i + 1))
        )
    );

    let mut checks = String::from("checks:\n");
    let n = fill_to_cap(&mut checks, "", |i| format!("  k{i}: 1\n"));
    assert_eq!(
        load_within_5_seconds(&checks),
        capped_unknown_keys(
            (0..n).map(|i| format!("unknown key \"k{i}\" under checks: at line {}", i + 2))
        )
    );
}

/// An alias to a mapping 9,000 levels deep repeats its 18 KB path for every
/// unknown key in it, gigabytes of error text in Go; the cap keeps about
/// 1 MiB. The `ignore` list before it keeps the aliasing limit quiet.
#[test]
fn caps_unknown_key_errors_under_a_deep_alias() {
    const DEPTH: usize = 9000;
    const KEYS: usize = 20_000;
    let mut yaml = format!("x: {}&m {{", "{a: ".repeat(DEPTH));
    for i in 0..KEYS {
        yaml.push_str(&format!("k{i}: 1, "));
    }
    yaml.push_str(&format!("}}{}\nignore: [", "}".repeat(DEPTH)));
    fill_to_cap(&mut yaml, "a]\nchecks: *m\n", |_| "a, ".into());
    let path = vec!["a"; DEPTH].join(".");
    let lines = (0..KEYS).map(|i| format!("unknown key \"k{i}\" under x.{path}: at line 1"));
    assert_eq!(
        load_within_5_seconds(&yaml),
        capped_unknown_keys(
            std::iter::once("unknown top-level key \"x\" at line 1".into()).chain(lines)
        )
    );
}

#[test]
#[ignore]
fn load_config_dir_from_env() {
    let dir = std::env::var_os("PREFLIGHT_CONFIG_DIR").expect("set PREFLIGHT_CONFIG_DIR");
    let stderr = match load_for_scan(Path::new(&dir), true) {
        Ok(cfg) => render_notes(&cfg.notes),
        Err(exit) => exit.stderr,
    };
    eprint!("{stderr}");
}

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
        .filter(
            |input| match std::panic::catch_unwind(|| load_bytes(input)) {
                Ok(Ok(_)) => false,
                Ok(Err(e)) => e.to_string().contains("internal error"),
                Err(_) => true,
            },
        )
        .map(|input| String::from_utf8_lossy(input).into_owned())
        .collect();
    assert!(
        panics.is_empty(),
        "{} inputs panicked or hit an internal error: {panics:?}",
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
    let known: serde_json::Value =
        serde_json::from_str(&fs::read_to_string("tests/parity/known_differences.json").unwrap())
            .unwrap();
    let differs: Vec<&str> = known
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["case"].as_str())
        .collect();
    let mut failures = Vec::new();
    for dir in dirs {
        let golden: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join("golden.json")).unwrap()).unwrap();
        let known_difference = differs.iter().any(|case| dir.ends_with(case));
        for (mode, ci) in [("ci", true), ("local", false)] {
            let (code, stderr) = run_case(&dir, ci);
            let want = &golden[mode];
            let stderr_matches = want["stderr"] == stderr.as_str();
            if want["exit"] != code || stderr_matches == known_difference {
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
