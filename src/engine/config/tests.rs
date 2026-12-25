use super::*;
use std::fs;

const NEWER: &str =
    ". Check the spelling; if this file was written by a newer Launchkit, upgrade the CLI";

fn project(body: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("launchkit.yml"), body).unwrap();
    dir
}

fn load_body(body: &str) -> Result<PreflightConfig, LoadError> {
    load(project(body).path())
}

fn error(body: &str) -> String {
    load_body(body).unwrap_err().to_string()
}

#[test]
fn points_at_a_bracket_left_open() {
    assert_eq!(
        error("ignore: [dist/**, build/**\nstack: node\n"),
        "failed to parse launchkit.yml: line 2 column 6: illegal placement of ':' indicator (the [ at line 1 column 9 is still open here; is a ] or a comma missing?)"
    );
}

#[test]
fn points_at_a_bracket_left_open_before_a_comment() {
    assert_eq!(
        error("ignore: [  # build output\n  dist/**\nstack: node\n"),
        "failed to parse launchkit.yml: line 3 column 6: illegal placement of ':' indicator (the [ at line 1 column 9 is still open here; is a ] or a comma missing?)"
    );
}

#[test]
fn says_a_quoted_value_is_never_closed() {
    assert_eq!(
        error("projectName: \"shop\nstack: nextjs\n"),
        "failed to parse launchkit.yml: line 1 column 14: this quoted value is never closed; add the closing quote, and indent any line it continues onto"
    );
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
            r#"line 3: unknown key "healthEndpont" under checks (did you mean "healthEndpoint"?)"#,
        ),
        (
            "projectName: demo\nchecks:\n  secrets:\n    enabled: true\n  sentry:\n    enabled: true\n",
            r#"line 5: unknown key "sentry" under checks (sentry is a service; declare it under services:)"#,
        ),
        (
            "projectName: demo\nprojctName: x\n",
            r#"line 2: unknown top-level key "projctName" (did you mean "projectName"?)"#,
        ),
        (
            "checks:\n  healthEndpoint:\n    enabeld: true\n",
            r#"line 3: unknown key "enabeld" under checks.healthEndpoint (did you mean "enabled"?)"#,
        ),
        (
            "services:\n  stripe:\n    declard: true\n",
            r#"line 3: unknown key "declard" under services.stripe (did you mean "declared"?)"#,
        ),
        (
            "checks:\n  sentry:\n    enabled: true\n",
            r#"line 2: unknown key "sentry" under checks (sentry is a service; declare it under services:)"#,
        ),
    ];
    for (body, want) in cases {
        assert_eq!(
            error(body),
            format!("failed to parse launchkit.yml: {want}{NEWER}"),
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
        ("services:\n  sentyr:\n    declared: true\n", Some(r#"invalid launchkit.yml: unknown service ID "sentyr" under services: (did you mean "sentry"?); run 'launchkit checks' to list service IDs, or upgrade if this config came from a newer Launchkit"#)),
        ("services:\n  newthing:\n    declared: false\n", None),
        ("ignore: [security_headerz]\n", None),
        ("ignore: ['web/[x']\n", Some(r#"invalid launchkit.yml: invalid glob "web/[x" in ignore"#)),
        ("ignore: [seoMeta]\n", Some(r#"invalid launchkit.yml: unknown check ID "seoMeta" in ignore: renamed to "seo_meta" in v0.22.0; run 'launchkit ignore seo_meta' to update the ignore list"#)),
        ("ignore: [indexnow]\n", None),
        ("ignore: ['web/**/*.js']\n", None),
        ("checks:\n  emailAuth:\n    enabled: true\n", None),
        ("checks:\n  emailAuth:\n    enabled: true\n    domain: -mail.example.com\n", Some("invalid launchkit.yml: invalid emailAuth.domain")),
        ("checks:\n  emailAuth:\n    enabled: true\n    domain: https://example.com\n", Some("invalid launchkit.yml: emailAuth.domain must name the email sending domain, e.g. mail.example.com")),
        ("checks:\n  emailAuth:\n    enabled: true\n    domain: MAIL.example.com.\n", None),
        ("checks:\n  envParity:\n    envFile: config/.env\n", None),
        ("checks:\n  envParity:\n    envFile: ../.env\n", Some(r#"invalid launchkit.yml: checks.envParity.envFile must be a path inside the project, without a leading / or any .. (got "../.env")"#)),
        ("checks:\n  envParity:\n    exampleFile: a/../../x\n", Some(r#"invalid launchkit.yml: checks.envParity.exampleFile must be a path inside the project, without a leading / or any .. (got "a/../../x")"#)),
        ("checks:\n  envParity:\n    envFile: /etc/passwd\n", Some(r#"invalid launchkit.yml: checks.envParity.envFile must be a path inside the project, without a leading / or any .. (got "/etc/passwd")"#)),
        ("checks:\n  seoMeta:\n    mainLayout: ../other/layout.html\n", Some(r#"invalid launchkit.yml: checks.seoMeta.mainLayout must be a path inside the project, without a leading / or any .. (got "../other/layout.html")"#)),
        ("checks:\n  seoMeta:\n    mainLayout: /tmp/layout.html\n", Some(r#"invalid launchkit.yml: checks.seoMeta.mainLayout must be a path inside the project, without a leading / or any .. (got "/tmp/layout.html")"#)),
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
fn validates_globs_with_windows_separators() {
    let cases = [
        (
            "ignore: ['web/*\\']\n",
            r#"invalid launchkit.yml: invalid glob "web/*\\" in ignore"#,
        ),
        (
            "checks:\n  secrets:\n    allowlist:\n      - path: 'web/*\\'\n        fingerprint: x\n",
            r#"invalid launchkit.yml: invalid secrets allowlist path "web/*\\""#,
        ),
    ];
    for (body, want) in cases {
        let got = load_body(body).err().map(|e| e.to_string());
        assert_eq!(got.as_deref(), (!cfg!(windows)).then_some(want), "{body}");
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
        [r#"service ID "groq" is now "grok"; rename it under services: in launchkit.yml."#]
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
            r#"skipping undeclared service IDs this version does not know: "newthing" (a newer Launchkit may support them)."#
        ]
    );
    assert!(cfg.services.is_empty());
    assert_eq!(
        error("services:\n  sentyr:\n    declared: true\n"),
        r#"invalid launchkit.yml: unknown service ID "sentyr" under services: (did you mean "sentry"?); run 'launchkit checks' to list service IDs, or upgrade if this config came from a newer Launchkit"#
    );
}

#[test]
fn loads_the_fuzz_seed_configs() {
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
    let path = dir.path().join("launchkit.yml");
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
        target.path().join("launchkit.yml"),
        dir.path().join("launchkit.yml"),
    )
    .unwrap();
    assert_eq!(
        load(dir.path()).unwrap_err().to_string(),
        "launchkit.yml is a symlink, which Launchkit does not follow; replace it with a real file (copy the target into the project root)"
    );
}

#[test]
fn quotes_undeclared_service_ids_in_notes() {
    let cfg = load_body("services:\n  \"\\e]0;x\\abogus\":\n    declared: false\n").unwrap();
    assert_eq!(
        cfg.notes,
        [
            r#"skipping undeclared service IDs this version does not know: "\x1b]0;x\abogus" (a newer Launchkit may support them)."#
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

fn base_case(name: &str) -> String {
    let suite: serde_json::Value =
        serde_json::from_str(&fs::read_to_string("tests/parity/config/base.json").unwrap())
            .unwrap();
    suite[name]["yaml"].as_str().unwrap().to_string()
}

fn s(text: &str) -> GoString {
    text.into()
}

#[test]
fn decodes_valid_full() {
    let body = base_case("valid_full");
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
    let body = base_case("defaults_applied");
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
fn quotes_binary_keys() {
    assert_eq!(
        error("!!binary YQr/: 1\n"),
        format!(
            "failed to parse launchkit.yml: line 1: unknown top-level key \"a\\n\\xff\"{NEWER}"
        )
    );
}

/// vendor/saphyr-parser/PATCHES.md: upstream rejects this ("invalid
/// indentation", saphyr issue #55).
#[test]
fn reads_a_closing_bracket_at_the_key_column() {
    let cfg = load_body("ignore: [\n  \"dist/**\",\n  \"build/**\",\n]\n").unwrap();
    assert_eq!(cfg.ignore, ["dist/**", "build/**"]);
}

#[test]
fn reads_bool_tags_and_merge_tags_as_yaml_v3_does() {
    let checks = |yaml: &str| load_body(yaml).unwrap().checks;
    let on = checks("checks: {envParity: {enabled: !!bool true}}\n");
    assert!(matches!(on.env_parity, OptIn::Enabled(_)));
    let off = checks("checks: {envParity: {enabled: !!bool \"false\"}}\n");
    assert!(matches!(off.env_parity, OptIn::Disabled(_)));
    let named = checks("checks: {envParity: {!!merge enabled: true}}\n");
    assert!(matches!(named.env_parity, OptIn::Enabled(_)));
    assert_eq!(
        error("checks: {envParity: {enabled: !!str true}}\n"),
        "failed to parse launchkit.yml: line 1: checks.envParity.enabled must be true or false without quotes, got \"true\""
    );
}

#[test]
fn keeps_binary_bytes() {
    let cfg = load_body("projectName: !!binary /w==\nignore: [!!binary wIA=]\n").unwrap();
    assert_eq!(cfg.project_name, GoString::from(vec![0xff]));
    assert_eq!(cfg.ignore, [GoString::from(vec![0xc0, 0x80])]);
    assert_eq!(
        cfg.notes,
        [
            r#"ignore entry "\xc0\x80" is not a check or service ID, so it only skips a file named "\xc0\x80" at the project root in source scans; use "\xc0\x80/**" to skip a directory"#
        ]
    );
}

#[test]
fn reports_an_alias_type_error_once() {
    assert_eq!(
        error("projectName: &a !!map xyz\nservices: {s0: *a, s1: *a}\n"),
        "failed to parse launchkit.yml: line 1: services.s0 must be a mapping, got a single value"
    );
}

#[test]
fn reports_an_unknown_alias_key_once() {
    assert_eq!(
        error("projectName: &k zz\nservices:\n  s1: {*k : true}\n  s2: {*k : true}\n"),
        format!(
            "failed to parse launchkit.yml: line 1: unknown key \"zz\" under services.s1{NEWER}"
        )
    );
    assert_eq!(
        error("projectName: &k \"a\\nb\"\nservices:\n  s1: {*k : true}\n  s2: {*k : true}\n"),
        format!(
            "failed to parse launchkit.yml: line 1: unknown key \"a\\nb\" under services.s1{NEWER}"
        )
    );
}

#[test]
fn reports_an_alias_once_as_an_unknown_key_and_once_as_a_wrong_type() {
    assert_eq!(
        error("projectName: &k zz\nservices:\n  s1: {*k : true}\n  s2: *k\n"),
        format!("failed to parse launchkit.yml: line 1: unknown key \"zz\" under services.s1; line 1: services.s2 must be a mapping, got a single value{NEWER}")
    );
    assert_eq!(
        error("projectName: &k zz\nservices:\n  s1: *k\n  s2: {*k : true}\n"),
        format!("failed to parse launchkit.yml: line 1: services.s1 must be a mapping, got a single value; line 1: unknown key \"zz\" under services.s2{NEWER}")
    );
}

#[test]
fn keeps_each_set_entry_once() {
    let cfg = load_body(concat!(
        "ignore: [&x foo/**, *x, foo/**, bar/**]\n",
        "checks:\n  secrets:\n    allowlist:\n",
        "    - &e {path: a/**, reason: r}\n",
        "    - *e\n",
        "    - {path: a/**, reason: r}\n",
        "    - {<<: *e, reason: s}\n",
        "    - {<<: *e, fingerprint: f}\n",
    ))
    .unwrap();
    assert_eq!(cfg.ignore, [s("foo/**"), s("bar/**")]);
    let entry = |fingerprint: &str, reason: &str| SecretAllowlistEntry {
        path: s("a/**"),
        fingerprint: s(fingerprint),
        reason: s(reason),
    };
    assert_eq!(
        cfg.checks.secrets.block().unwrap().allowlist,
        [entry("", "r"), entry("", "s"), entry("f", "r")]
    );
}

mod limits;
mod parity;

#[cfg(windows)]
#[test]
fn windows_paths_that_leave_the_project_are_refused() {
    for path in [
        r"..\..\secret",
        r"C:\x",
        r"C:x",
        r"\x",
        r"\\host\share\x",
        "NUL",
        "conf/COM1.txt",
    ] {
        for key in [
            "envParity:\n    envFile",
            "envParity:\n    exampleFile",
            "seoMeta:\n    mainLayout",
        ] {
            let body = format!("checks:\n  {key}: '{path}'\n");
            let error = format!("{:?}", load_body(&body).unwrap_err());
            assert!(
                error.contains("must be a path inside the project"),
                "{body}{error}"
            );
        }
    }
    load_body("checks:\n  envParity:\n    envFile: 'config\\.env'\n").unwrap();
}
