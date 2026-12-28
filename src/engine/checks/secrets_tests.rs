//! Every secret-shaped value is assembled at run time from parts, so this
//! file holds no literal key.

use super::secrets::{gitignored, load_root_gitignore, run};
use super::{CheckResult, Context, Severity};
use crate::engine::config::{LaunchkitConfig, OptIn, SecretAllowlistEntry, SecretsConfig};
use crate::engine::git;
use crate::engine::walk::Tracked;
use crate::engine::GoString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const BODY24: &str = "a1B2c3D4e5F6g7H8i9J0k1L2";
const BODY32: &str = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6";
const BODY48: &str = "a1B2c3D4e5F6g7H8i9J0k1L2Z9y8X7w6V5u4T3s2R1q0P9o8";
const HEX32: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
const HEX64: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f01a2b3c4d5e6f708192a3b4c5d6e7f809";
const UPPER: &str = "Q7W2E9R4T1Y8U3I6";
const KEY_BODY: &str = "MIIEpAIBAAKCAQEAx3k9Q2b7Zr1Lw8YpV0nTq5HcJmU4aFgDsE6iKoP2lB9yWvXt";
const MIXED12: &str = concat!("h7Gk2", "pQ9zL4x");

fn cat(parts: &[&str]) -> String {
    parts.concat()
}

fn pat_a() -> String {
    cat(&["ghp_", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8"])
}

fn pat_b() -> String {
    cat(&["ghp_", "Z9y8X7w6V5u4T3s2R1q0P9o8N7m6L5k4J3i2"])
}

fn stripe_live() -> String {
    cat(&["sk_", "live_", BODY24])
}

fn stripe_test() -> String {
    cat(&["sk_", "test_", BODY24])
}

fn begin(kind: &str) -> String {
    cat(&["-----", "BEGIN ", kind, "PRIVATE KEY-----"])
}

fn end(kind: &str) -> String {
    cat(&["-----", "END ", kind, "PRIVATE KEY-----"])
}

fn temp_dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "launchkit-secrets-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn config(allowlist: &[(&str, &str)]) -> LaunchkitConfig {
    let mut cfg = LaunchkitConfig::default();
    cfg.checks.secrets = OptIn::Enabled(SecretsConfig {
        allowlist: allowlist
            .iter()
            .map(|&(path, fingerprint)| SecretAllowlistEntry {
                path: path.into(),
                fingerprint: fingerprint.into(),
                reason: Default::default(),
            })
            .collect(),
    });
    cfg
}

fn scan_with(root: &Path, allowlist: &[(&str, &str)]) -> CheckResult {
    run(&Context {
        root,
        config: &config(allowlist),
        tracked: Tracked::default(),
    })
}

fn scan(root: &Path) -> CheckResult {
    scan_with(root, &[])
}

fn one_file(name: &str, body: &str) -> CheckResult {
    let root = temp_dir();
    write(&root, name, body);
    scan(&root)
}

fn suggestions(r: &CheckResult) -> Vec<String> {
    r.suggestions
        .iter()
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

fn places(r: &CheckResult) -> Vec<String> {
    suggestions(r)
        .into_iter()
        .filter(|s| s.contains(':'))
        .collect()
}

const ADVICE: [&str; 4] = [
    "Remove secrets from source code",
    "Use environment variables instead",
    "Add sensitive files to .gitignore",
    "Consider using git-crypt or similar for encrypted secrets",
];

fn sha256(s: &str) -> String {
    use sha2::{Digest, Sha256};
    let sum = Sha256::digest(s.as_bytes());
    let hex: String = sum.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

fn dev_null() -> &'static str {
    if cfg!(windows) {
        "NUL"
    } else {
        "/dev/null"
    }
}

fn git_in(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", dev_null())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_repo(root: &Path) {
    git_in(root, &["init", "-q"]);
}

fn commit(root: &Path, paths: &[&str]) {
    git_in(root, &[&["add", "--"], paths].concat());
    git_in(root, &["commit", "-qm", "x"]);
}

#[test]
fn a_path_only_allowlist_entry_suppresses() {
    let root = temp_dir();
    write(
        &root,
        "web/js/golden-hour.js",
        &format!("const KEY = \"{}\";\n", pat_a()),
    );
    let r = scan_with(&root, &[("web/js/golden-hour.js", "")]);
    assert!(r.passed);
    assert_eq!(r.message, "No secrets detected. Scanned 1 files");
}

#[test]
fn a_fingerprint_for_another_secret_still_alerts() {
    let root = temp_dir();
    write(
        &root,
        "web/js/golden-hour.js",
        &format!("const KEY = \"{}\";\n", pat_a()),
    );
    let r = scan_with(&root, &[("web/js/golden-hour.js", &sha256(&pat_b()))]);
    assert!(!r.passed);
    assert_eq!(
        places(&r),
        ["web/js/golden-hour.js:1 (GitHub personal access token)"]
    );
}

#[test]
fn allowlist_globs_match_across_directories() {
    let root = temp_dir();
    write(
        &root,
        "web/tools/a/one.php",
        &format!("<?php $k = '{}';\n", pat_a()),
    );
    write(
        &root,
        "web/tools/b/deep/two.php",
        &format!("<?php $k = '{}';\n", pat_b()),
    );
    let r = scan_with(&root, &[("web/tools/**/*.php", "")]);
    assert!(r.passed, "{r:?}");
    assert_eq!(r.message, "No secrets detected. Scanned 2 files");
}

#[test]
fn an_allowlisted_fingerprint_leaves_other_secrets_in_the_file() {
    let root = temp_dir();
    write(
        &root,
        "web/js/mixed.js",
        &format!("line A: {}\nline B: {}\n", pat_a(), pat_b()),
    );
    let r = scan_with(&root, &[("web/js/mixed.js", &sha256(&pat_a()))]);
    assert_eq!(
        places(&r),
        ["web/js/mixed.js:2 (GitHub personal access token)"]
    );
}

#[test]
fn a_secret_with_no_allowlist_alerts() {
    let r = one_file("app.js", &format!("const K = \"{}\";\n", pat_a()));
    assert_eq!(
        (r.passed, r.severity, r.message.as_str()),
        (
            false,
            Severity::Error,
            "Potential secrets found in 1 place(s) (Scanned 1 files)"
        )
    );
    let mut want = vec!["app.js:1 (GitHub personal access token)".to_string()];
    want.extend(ADVICE.iter().map(|s| s.to_string()));
    assert_eq!(suggestions(&r), want);
}

#[test]
fn env_files_per_environment_are_scanned() {
    for name in [
        ".env.production",
        ".env.staging",
        ".env.development",
        ".env.prod",
    ] {
        let r = one_file(name, &format!("GITHUB_TOKEN={}\n", pat_a()));
        assert_eq!(
            places(&r),
            [format!("{name}:1 (GitHub personal access token)")]
        );
    }
}

#[test]
fn the_env_local_family_is_skipped_outside_git() {
    for name in [".env.local", ".env.production.local"] {
        let r = one_file(name, &format!("GITHUB_TOKEN={}\n", pat_a()));
        assert!(r.passed, "{name}: {r:?}");
        assert_eq!(r.message, "No secrets detected. Scanned 0 files");
    }
}

#[cfg(unix)]
#[test]
fn symlinks_are_not_followed() {
    let root = temp_dir();
    let outside = temp_dir();
    write(
        &outside,
        "real-secrets.env",
        &format!("GITHUB_TOKEN={}\n", pat_a()),
    );
    std::os::unix::fs::symlink(outside.join("real-secrets.env"), root.join("leak.env")).unwrap();
    let r = scan(&root);
    assert!(r.passed, "{r:?}");
    assert_eq!(r.message, "No secrets detected. Scanned 0 files");
}

#[test]
fn a_tracked_file_alerts_even_when_gitignore_lists_it() {
    let root = temp_dir();
    init_repo(&root);
    write(
        &root,
        ".env.development",
        &format!("STRIPE={}\n", stripe_test()),
    );
    commit(&root, &[".env.development"]);
    write(&root, ".gitignore", ".env.development\n");
    commit(&root, &[".gitignore"]);
    let r = scan(&root);
    assert_eq!(
        places(&r),
        [".env.development:1 (Stripe test key) [tracked by git]"]
    );
}

#[test]
fn an_ignored_untracked_file_is_skipped() {
    let root = temp_dir();
    init_repo(&root);
    write(&root, ".gitignore", ".env.development\n");
    commit(&root, &[".gitignore"]);
    write(
        &root,
        ".env.development",
        &format!("STRIPE={}\n", stripe_test()),
    );
    let r = scan(&root);
    assert!(r.passed, "{r:?}");
    assert_eq!(
        r.message,
        "No secrets detected in committable files. Scanned 0 files"
    );
}

#[test]
fn an_untracked_file_git_would_add_alerts() {
    let root = temp_dir();
    init_repo(&root);
    write(
        &root,
        ".env.development",
        &format!("STRIPE={}\n", stripe_test()),
    );
    let r = scan(&root);
    assert_eq!(
        places(&r),
        [".env.development:1 (Stripe test key) [not gitignored]"]
    );
}

#[test]
fn a_tracked_env_local_alerts_in_a_repository() {
    let root = temp_dir();
    init_repo(&root);
    write(&root, ".env.local", &format!("STRIPE={}\n", stripe_test()));
    commit(&root, &[".env.local"]);
    assert_eq!(
        places(&scan(&root)),
        [".env.local:1 (Stripe test key) [tracked by git]"]
    );
}

#[test]
fn an_allowlisted_secret_does_not_hide_another_on_its_line() {
    let root = temp_dir();
    write(
        &root,
        "config.js",
        &format!("const A = \"{}\"; const B = \"{}\";\n", pat_a(), pat_b()),
    );
    let r = scan_with(&root, &[("config.js", &sha256(&pat_a()))]);
    assert_eq!(places(&r), ["config.js:1 (GitHub personal access token)"]);
}

#[test]
fn key_blocks_in_example_files() {
    let rsa = |body: &str| format!("{}{body}{}", begin("RSA "), end("RSA "));
    let cases: Vec<(&str, &str, String, bool)> = vec![
        (
            "escaped newline placeholder",
            ".env.example",
            format!(
                "GITHUB_PRIVATE_KEY=\"{}\"\n",
                rsa("\\nYour private key here...\\n")
            ),
            false,
        ),
        (
            "multiline placeholder",
            ".env.example",
            format!(
                "GITHUB_PRIVATE_KEY=\"{}\"\n",
                rsa("\nYour private key here\n")
            ),
            false,
        ),
        (
            "header only",
            ".env.sample",
            format!("KEY=\"{}\"\n", begin("")),
            false,
        ),
        (
            "repeated filler",
            ".env.example",
            format!("KEY=\"{}\n{}\n{}\"\n", begin(""), "x".repeat(64), end("")),
            false,
        ),
        (
            "template file",
            "config.template.yml",
            format!(
                "key: |\n  {}\n  <paste your key>\n  {}\n",
                begin("OPENSSH "),
                end("OPENSSH ")
            ),
            false,
        ),
        (
            "real key escaped",
            ".env.example",
            format!(
                "GITHUB_PRIVATE_KEY=\"{}\"\n",
                rsa(&format!("\\n{KEY_BODY}\\n"))
            ),
            true,
        ),
        (
            "real key multiline",
            ".env.example",
            format!(
                "GITHUB_PRIVATE_KEY=\"{}\"\n",
                rsa(&format!("\n{KEY_BODY}\n{KEY_BODY}\n"))
            ),
            true,
        ),
        (
            "placeholder outside an example file",
            ".env",
            format!("KEY=\"{}\"\n", rsa("\nYour private key here\n")),
            false,
        ),
        (
            "header literal in source",
            "src/pem.js",
            format!("const body = k.replace(\"{}\", \"\")\n", begin("")),
            false,
        ),
        (
            "real key in a value outside an example file",
            ".env",
            format!("KEY=\"{}\"\n", rsa(&format!("\n{KEY_BODY}\n"))),
            true,
        ),
        (
            "real key in a source string",
            "src/key.js",
            format!("const k = \"{}\\n{KEY_BODY}\\n{}\"\n", begin(""), end("")),
            true,
        ),
        (
            "key file layout",
            "deploy.pem",
            format!("{}\nprivate key data\n{}\n", begin(""), end("")),
            true,
        ),
    ];
    for (name, file, body, found) in cases {
        let r = one_file(file, &body);
        let want = match found {
            true => vec![format!("{file}:1 (Private key)")],
            false => vec![],
        };
        assert_eq!(places(&r), want, "{name}");
    }
}

#[test]
fn an_example_file_finding_alone_is_a_warning() {
    let body = format!("KEY=\"{}\n{KEY_BODY}\n{}\"\n", begin("RSA "), end("RSA "));
    let r = one_file(".env.example", &body);
    assert_eq!(
        (r.severity, r.message.as_str()),
        (
            Severity::Warn,
            "Key-shaped values in example files in 1 place(s), check they are placeholders and not real keys (Scanned 1 files)"
        )
    );
    assert_eq!(
        suggestions(&r),
        [
            ".env.example:1 (Private key)",
            "Replace real values in example files with obvious placeholders (your_key_here)",
            "If a real key was committed, rotate it"
        ]
    );
}

#[test]
fn config_and_template_files_are_scanned_and_docs_are_not() {
    let root = temp_dir();
    let key = cat(&["sk_", "live_", BODY32]);
    let files = [
        "next.config.mjs",
        "wrangler.toml",
        "main.tf",
        "src/App.vue",
        "src/Pay.svelte",
        "index.html",
        "app.properties",
        "server.cjs",
        "control.js",
    ];
    for n in files {
        write(&root, n, &format!("const k = \"{key}\"\n"));
    }
    write(&root, "README.md", &format!("Set STRIPE_KEY={key}\n"));
    let r = run(&Context {
        root: &root,
        config: &LaunchkitConfig::default(),
        tracked: Tracked::default(),
    });
    assert_eq!(
        r.message,
        "Potential secrets found in 9 place(s) (Scanned 9 files)"
    );
    assert_eq!(
        places(&r),
        [
            "app.properties:1 (Stripe live key)",
            "control.js:1 (Stripe live key)",
            "index.html:1 (Stripe live key)",
            "main.tf:1 (Stripe live key)",
            "next.config.mjs:1 (Stripe live key) (and 4 more)",
        ]
    );
}

#[test]
fn a_browser_google_key_is_a_warning() {
    let key = cat(&["AIza", &"Sy0_aB1-cD2".repeat(3), "xy"]);
    let root = temp_dir();
    write(
        &root,
        "web/js/golden-hour.js",
        &format!("fetch(`https://maps.googleapis.com/maps/api/timezone/json?key={key}`)\n"),
    );
    let r = scan(&root);
    assert_eq!(
        (r.passed, r.severity, r.message.as_str()),
        (
            false,
            Severity::Warn,
            "Browser-side Google API key(s) in 1 place(s), check they are restricted by HTTP referrer (Scanned 1 files)"
        )
    );
    assert_eq!(places(&r), ["web/js/golden-hour.js:1 (Google API key)"]);

    write(
        &root,
        "server/ai.go",
        &format!("package server\nconst geminiKey = \"{key}\"\n"),
    );
    let r = scan(&root);
    assert_eq!(
        (r.severity, r.message.as_str()),
        (
            Severity::Error,
            "Potential secrets found in 2 place(s) (Scanned 2 files)"
        )
    );
}

#[test]
fn a_browser_key_counts_by_its_place_in_the_project() {
    let key = cat(&["AIza", &"Sy0_aB1-cD2".repeat(3), "xy"]);
    let line = format!("const k = \"{key}\"\n");
    let root = temp_dir();
    write(&root, "public/k.js", &line);
    assert_eq!(scan(&root).severity, Severity::Warn);

    let root = temp_dir().join("static").join("app");
    write(&root, "src/k.js", &line);
    assert_eq!(scan(&root).severity, Severity::Error);
}

fn big(root: &Path, name: &str, len: u64) {
    write(root, name, &format!("TOKEN={}\n", pat_a()));
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open(root.join(name))
        .unwrap();
    f.set_len(len).unwrap();
}

#[test]
fn oversized_files() {
    let root = temp_dir();
    big(&root, "dump.js", 3 << 20);
    big(&root, "huge.js", 40 << 20);
    let r = scan(&root);
    assert_eq!(
        (r.passed, r.inconclusive, r.message.as_str()),
        (
            true,
            false,
            "No secrets detected. Scanned 0 files, 2 other file(s) over 2 MiB excluded"
        )
    );
    let cov = r.file_coverage.unwrap();
    assert_eq!((cov.oversized, cov.examples.len()), (2, 2));
    assert_eq!(
        &cov.examples[0][..],
        b"Not scanned: dump.js (over file size limit)"
    );

    let root = temp_dir();
    init_repo(&root);
    big(&root, "fixtures.json", 3 << 20);
    big(&root, "app.min.js", 3 << 20);
    commit(&root, &["fixtures.json", "app.min.js"]);
    let r = scan(&root);
    assert_eq!(
        (r.passed, r.inconclusive, r.message.as_str()),
        (
            true,
            false,
            "No secrets detected in committable files. Scanned 0 files, 2 other file(s) over 2 MiB excluded"
        )
    );

    let root = temp_dir();
    init_repo(&root);
    big(&root, "settings.py", 3 << 20);
    commit(&root, &["settings.py"]);
    let r = scan(&root);
    assert_eq!(
        (r.passed, r.inconclusive, r.severity, r.message.as_str()),
        (
            false,
            true,
            Severity::Warn,
            "Secret scan incomplete: Scanned 0 files, 1 tracked file(s) over 2MB not scanned (settings.py)"
        )
    );

    let r = one_file(
        "large.js",
        &format!("{}\nTOKEN={}", " ".repeat(3 << 19), pat_a()),
    );
    assert_eq!((r.passed, r.severity), (false, Severity::Error));
    assert_eq!(places(&r), ["large.js:2 (GitHub personal access token)"]);
}

#[test]
fn a_file_of_exactly_the_cap_is_scanned() {
    let cap = 2 << 20;
    let token = format!("TOKEN={}", pat_a());
    for tail in [token.clone(), format!("{token}\n")] {
        let mut body = "a\n".repeat((cap - tail.len()) / 2);
        body += &" ".repeat(cap - tail.len() - body.len());
        body += &tail;
        assert_eq!(body.len(), cap);
        let r = one_file("big.js", &body);
        assert_eq!(
            (r.passed, r.inconclusive, r.severity),
            (false, false, Severity::Error)
        );
        assert_eq!(
            places(&r),
            [format!(
                "big.js:{} (GitHub personal access token)",
                (cap - tail.len()) / 2 + 1
            )]
        );
    }
}

fn jwt(payload: &str) -> String {
    let enc = |s: &str| {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for chunk in s.as_bytes().chunks(3) {
            let n = chunk.iter().fold(0u32, |n, &b| n << 8 | b as u32) << (8 * (3 - chunk.len()));
            for i in 0..=chunk.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        out
    };
    [
        enc(r#"{"alg":"HS256","typ":"JWT"}"#),
        enc(payload),
        BODY48.into(),
    ]
    .join(".")
}

#[test]
fn supabase_service_role_keys() {
    let service = jwt(
        r#"{"iss":"supabase","ref":"abcdefghijklmnopqrst","role":"service_role","iat":1700000000,"exp":2000000000}"#,
    );
    let r = one_file("src/admin.ts", &format!("const key = '{service}'\n"));
    assert_eq!((r.passed, r.severity), (false, Severity::Error));
    assert_eq!(places(&r), ["src/admin.ts:1 (Supabase service-role key)"]);

    let not_secrets = [
        (
            "anon key",
            jwt(
                r#"{"iss":"supabase","ref":"abcdefghijklmnopqrst","role":"anon","iat":1700000000,"exp":2000000000}"#,
            ),
        ),
        (
            "local demo key",
            jwt(r#"{"iss":"supabase-demo","role":"service_role","exp":1983812996}"#),
        ),
        (
            "some other JWT",
            jwt(r#"{"sub":"1234567890","name":"Example User","iat":1700000000}"#),
        ),
        (
            "payload not JSON",
            ["eyJhbGciOiJIUzI1NiJ9", "eyJub3QganNvbiBhdCBhbGw", BODY48].join("."),
        ),
        (
            "role in a sentence",
            jwt(r#"{"note":"ask an admin for the service_role key"}"#),
        ),
        ("role not a string", jwt(r#"{"role":["service_role"]}"#)),
        ("null payload", jwt("null")),
    ];
    for (name, token) in not_secrets {
        let r = one_file("src/client.ts", &format!("const key = '{token}'\n"));
        assert!(r.passed, "{name}: {r:?}");
    }

    let still_secrets = [
        ("field names fold case", jwt(r#"{"ROLE":"service_role"}"#)),
        (
            "the last duplicate wins",
            jwt(r#"{"role":"anon","Role":"service_role"}"#),
        ),
        (
            "an unpaired surrogate elsewhere",
            jwt(r#"{"role":"service_role","\ud800":"x","iss":"\udc00"}"#),
        ),
        (
            "a null role keeps the earlier one",
            jwt(r#"{"role":"service_role","role":null}"#),
        ),
    ];
    for (name, token) in still_secrets {
        let r = one_file("src/admin.ts", &format!("const key = '{token}'\n"));
        assert_eq!(
            places(&r),
            ["src/admin.ts:1 (Supabase service-role key)"],
            "{name}"
        );
    }
}

#[test]
fn lookalikes_are_not_reported() {
    let cases: Vec<(&str, &str, String)> = vec![
        (
            "env var name starting GOOGLE_",
            "src/config.js",
            "const bucket = process.env.GOOGLE_CLOUD_STORAGE_BUCKET_NAME;\n".into(),
        ),
        (
            "longer GOOGLE_ name",
            "src/config.js",
            "const k = process.env.GOOGLE_APPLICATION_CREDENTIALS_JSON_BASE64;\n".into(),
        ),
        (
            "GOOG run without digits",
            "src/a.js",
            "const GOOGLEANALYTICSMEASUREMENTID = 1;\n".into(),
        ),
        (
            "AWS docs example key",
            ".env",
            format!("AWS_ACCESS_KEY_ID={}\n", cat(&["AKIA", "IOSFODNN7EXAMPLE"])),
        ),
        (
            "x filler token",
            ".env",
            format!("GITHUB_TOKEN=ghp_{}\n", "x".repeat(36)),
        ),
        (
            "x filler stripe key in an example file",
            ".env.example",
            format!("STRIPE_SECRET_KEY=sk_test_{}\n", "x".repeat(24)),
        ),
        (
            "zero filler",
            "config.yml",
            format!("token: ghp_{}\n", "0".repeat(36)),
        ),
        (
            "placeholder words",
            ".env.example",
            format!(
                "STRIPE_SECRET_KEY={}\n",
                cat(&["sk_", "live_", "YourStripeSecretKeyGoesHere1"])
            ),
        ),
        (
            "two character body",
            "config.yml",
            format!("key: {}\n", cat(&["sk_", "live_", &"ab".repeat(14)])),
        ),
        (
            "cache key with an md5",
            "src/cache.js",
            format!("const id = 'cache-key-{HEX32}'\n"),
        ),
        (
            "mailgun shape inside a longer hash",
            "src/a.js",
            format!("const id = 'key-{HEX64}'\n"),
        ),
        (
            "identifier ending re_",
            "src/store.js",
            format!("const v = store_{BODY32};\n"),
        ),
        (
            "identifier ending sk-",
            "src/task.js",
            format!("const id = 'task-{BODY48}'\n"),
        ),
        (
            "identifier ending npm_",
            "src/a.js",
            format!("const v = 'pnpm_{BODY24}Z9y8X7w6V5u4'\n"),
        ),
        (
            "AKIA inside a longer run",
            "src/a.js",
            format!("const v = 'ZZAKIA{UPPER}'\n"),
        ),
        (
            "AKIA followed by more",
            "src/a.js",
            format!("const v = 'AKIA{UPPER}Q7W2'\n"),
        ),
        (
            "ASIA inside a word",
            "src/a.js",
            format!("const v = 'FANTASIA{UPPER}'\n"),
        ),
        (
            "AIza inside a base64 run",
            "package-lock.json",
            format!("{{\"integrity\": \"sha512-Qm9/AIza{BODY24}Z9y8X7w6V5u+x/3w==\"}}\n"),
        ),
        (
            "discord shape inside a longer token",
            "src/a.js",
            format!("const jwt = 'eyJhbGciOiJIUzI1NiJ9.M{BODY24}.a1B2c3.{BODY24}Z9y'\n"),
        ),
        (
            "shopify shape with a prefix",
            "src/a.js",
            format!("const v = 'myshpat_{HEX32}'\n"),
        ),
        (
            "restricted test key shape with a prefix",
            "src/a.js",
            format!("const v = 'mark_test_{BODY24}'\n"),
        ),
        (
            "service account shape with a prefix",
            "src/a.js",
            format!("const v = 'task-svcacct-{BODY48}'\n"),
        ),
        (
            "slack app shape with a prefix",
            "src/a.js",
            format!("const v = 'boxapp-1-A0B1C2D3-1234-{BODY32}'\n"),
        ),
        (
            "digitalocean shape too short",
            "src/a.js",
            format!("const v = 'dop_v1_{HEX32}'\n"),
        ),
        (
            "PEM header literal",
            "src/pem.js",
            format!("k.replace(\"{}\", \"\")\n", begin("")),
        ),
    ];
    for (name, file, body) in cases {
        let r = one_file(file, &body);
        assert_eq!(
            (r.passed, r.message.as_str()),
            (true, "No secrets detected. Scanned 1 files"),
            "{name}"
        );
    }
}

#[test]
fn real_shapes_are_reported() {
    let cases: Vec<(&str, String, &str)> = vec![
        (
            "stripe live",
            format!("k = \"{}\"", stripe_live()),
            "Stripe live key",
        ),
        (
            "stripe restricted test",
            format!("k = \"{}\"", cat(&["rk_", "test_", BODY24])),
            "Stripe restricted test key",
        ),
        (
            "aws access key",
            format!("AWS_ACCESS_KEY_ID={}", cat(&["AKIA", UPPER])),
            "AWS Access Key ID",
        ),
        (
            "aws temporary key",
            format!("AWS_ACCESS_KEY_ID={}", cat(&["ASIA", UPPER])),
            "AWS temporary Access Key ID",
        ),
        (
            "gcs hmac id",
            format!("HMAC_ID={}", cat(&["GOOG", "1E", UPPER, UPPER])),
            "Google Cloud HMAC access ID",
        ),
        (
            "google api key",
            format!("key: {}", cat(&["AIza", BODY24, "Z9y8X7w6V5u"])),
            "Google API key",
        ),
        (
            "mailgun",
            format!("MAILGUN_KEY={}", cat(&["key-", HEX32])),
            "Mailgun API key",
        ),
        (
            "resend, one run",
            format!("RESEND={}", cat(&["re_", BODY32])),
            "Resend API key",
        ),
        (
            "resend, two runs",
            format!("RESEND={}", cat(&["re_", "a1B2c3D4_", BODY24])),
            "Resend API key",
        ),
        (
            "discord",
            format!("DISCORD={}", cat(&["M", BODY24, ".a1B2c3.", BODY24, "Z9y"])),
            "Discord bot token",
        ),
        (
            "openai service account",
            format!("OPENAI={}", cat(&["sk-", "svcacct-", BODY48])),
            "OpenAI service account key",
        ),
        (
            "shopify",
            format!("SHOPIFY={}", cat(&["shpat_", HEX32])),
            "Shopify access token",
        ),
        (
            "slack app",
            format!("SLACK={}", cat(&["xapp-", "1-A0B1C2D3-1234-", BODY32])),
            "Slack app-level token",
        ),
        (
            "digitalocean",
            format!("DO={}", cat(&["dop_", "v1_", HEX64])),
            "DigitalOcean access token",
        ),
    ];
    for (name, body, label) in cases {
        let r = one_file("config.yml", &format!("{body}\n"));
        assert_eq!(
            (r.passed, r.severity, places(&r)),
            (
                false,
                Severity::Error,
                vec![format!("config.yml:1 ({label})")]
            ),
            "{name}"
        );
    }
    let two = format!(
        "a={},{}\n",
        cat(&["ghp_", BODY24, "m3N4o5P6q7R8"]),
        cat(&["ghp_", BODY24, "Z9y8X7w6V5u4"])
    );
    let r = one_file("config.yml", &two);
    assert_eq!(
        r.message,
        "Potential secrets found in 2 place(s) (Scanned 1 files)"
    );
}

#[test]
fn credentials_in_urls() {
    let pw = MIXED12;
    const SEP: &str = "://";
    let cases: Vec<(&str, String, bool)> = vec![
        (
            "database url",
            format!("DATABASE_URL=postgres{SEP}app:{BODY24}@db.prod.acme.io:5432/app"),
            true,
        ),
        (
            "mongodb srv",
            format!("MONGO=mongodb+srv{SEP}svc:{pw}@cluster0.ab1cd.mongodb.net/app"),
            true,
        ),
        (
            "basic auth in a registry url",
            format!("\"url\": \"https{SEP}deploy:{pw}@git.acme.io/repo.git\""),
            true,
        ),
        (
            "placeholder password",
            cat(&[
                "DATABASE_URL=postgres",
                SEP,
                "app:password@db.prod.acme.io/app",
            ]),
            false,
        ),
        (
            "your password here",
            cat(&[
                "DATABASE_URL=mysql",
                SEP,
                "user:your_password_here@db.prod.acme.io/app",
            ]),
            false,
        ),
        (
            "shell interpolation",
            cat(&[
                "DATABASE_URL=postgres",
                SEP,
                "app:${DB_PASSWORD}@db.prod.acme.io/app",
            ]),
            false,
        ),
        (
            "ruby interpolation",
            cat(&[
                "url = \"postgres",
                SEP,
                "app:#{password}@db.prod.acme.io/app\"",
            ]),
            false,
        ),
        (
            "format verb",
            cat(&[
                "dsn := fmt.Sprintf(\"postgres",
                SEP,
                "app:%s@db.prod.acme.io/app\", pw)",
            ]),
            false,
        ),
        (
            "angle bracket template",
            cat(&["postgres", SEP, "<user>:<password>@db.prod.acme.io/app"]),
            false,
        ),
        (
            "compose service host",
            format!("DATABASE_URL=postgres{SEP}app:{pw}@db:5432/app"),
            false,
        ),
        (
            "localhost",
            format!("REDIS_URL=redis{SEP}default:{pw}@localhost:6379"),
            false,
        ),
        (
            "loopback",
            format!("DATABASE_URL=mysql{SEP}root:{pw}@127.0.0.1/app"),
            false,
        ),
        (
            "private address",
            format!("connect ECONNREFUSED postgres{SEP}app:{pw}@10.0.0.12:5432/db"),
            false,
        ),
        (
            "private address, 172 range",
            format!("DATABASE_URL=postgres{SEP}app:{pw}@172.20.0.5/db"),
            false,
        ),
        (
            "public address",
            format!("DATABASE_URL=postgres{SEP}app:{pw}@172.32.0.5/db"),
            true,
        ),
        (
            "leet placeholder",
            cat(&["\"https", SEP, "jon:s3cr3t@github.com/acme/app.git\""]),
            false,
        ),
        (
            "leet password word",
            cat(&[
                "DATABASE_URL=postgres",
                SEP,
                "app:P4ssw0rd!@db.prod.acme.io/app",
            ]),
            false,
        ),
        (
            "documentation host",
            format!("https{SEP}deploy:{pw}@git.example.com/repo.git"),
            false,
        ),
        (
            "password same as user",
            cat(&[
                "DATABASE_URL=postgres",
                SEP,
                "postgres:postgres@db.prod.acme.io/app",
            ]),
            false,
        ),
        (
            "no password",
            "https://deploy@git.acme.io/repo.git".into(),
            false,
        ),
        (
            "port, not a password",
            "proxy = http://proxy.acme.io:8080/path?x=a@b.co".into(),
            false,
        ),
        (
            "email after a url",
            "see https://acme.io/docs: mail ops@acme.io".into(),
            false,
        ),
    ];
    for (name, line, found) in cases {
        let r = one_file("settings.conf", &format!("{line}\n"));
        let want: Vec<String> = if found {
            vec!["settings.conf:1 (Credentials in a URL)".into()]
        } else {
            vec![]
        };
        assert_eq!(places(&r), want, "{name}");
    }
}

fn names(body: &str) -> Vec<String> {
    let r = one_file("settings.conf", body);
    let name = |id: &GoString| id.as_str().unwrap().to_string();
    r.finding_ids.iter().map(name).collect()
}

#[test]
fn a_url_is_named_without_its_password() {
    let url = |user: &str, password: &str, site: &str| {
        cat(&["postgres://", user, ":", password, "@", site, "?a=b\n"])
    };
    let known = names(&url("admin", "Hq7mZt2w", "db.acme.io:5432/app"));
    let hash = sha256("postgres://admin@db.acme.io:5432/app");
    let name = format!("settings.conf: Credentials in a URL {}", &hash[..19]);
    assert_eq!(known, [name.as_str()]);
    // Also a password that should have been escaped.
    for password in [
        "Vx4kPd9r",
        "Hq7m:Zt2w",
        "Hq7mZt2w@Kp4.vR",
        "Hq7mZt@Xw2.vR:c@Kp4",
    ] {
        assert_eq!(names(&url("admin", password, "db.acme.io:5432/app")), known);
    }
    assert_ne!(
        names(&url("owner", "Hq7mZt2w", "db.acme.io:5432/app")),
        known
    );
    assert_ne!(
        names(&url("admin", "Hq7mZt2w", "db.acme.io:5432/bills")),
        known
    );
    let one = url("admin", "Hq7mZt2w", "db.acme.io:5432/app");
    let two = url("admin", "Vx4kPd9r", "db.acme.io:5432/app");
    assert_eq!(names(&cat(&[&one, &one])), known);
    assert_eq!(names(&cat(&[&one, &two])), [name.clone(), name + " #2"]);
}

#[test]
fn a_key_is_named_by_itself_and_not_the_code_around_it() {
    let aws = |quote: &str, space: &str, key: &str| {
        let end = "x7Kq2mVb9TzRw4Lp8Nc3Yd6Hs";
        cat(&[
            "AWS_SECRET_KEY",
            space,
            "=",
            space,
            quote,
            key,
            end,
            quote,
            "\n",
        ])
    };
    let known = names(&aws("'", "", "Fj5Gt1Wq8Zr3Xn6"));
    assert_eq!(known.len(), 1);
    assert_eq!(names(&aws("\"", " ", "Fj5Gt1Wq8Zr3Xn6")), known);
    assert_ne!(names(&aws("'", "", "Pj5Gt1Wq8Zr3Xn6")), known);

    let block = |indent: &str, seed: &str| {
        let lines = [sha256(seed), sha256(&cat(&[seed, "2"]))].map(|h| h[7..].to_string());
        let body = lines.map(|l| cat(&[indent, &l, "\n"])).concat();
        cat(&[&begin("RSA "), "\n", &body, indent, &end("RSA "), "\n"])
    };
    let known = names(&block("", "a"));
    assert_eq!(known.len(), 1);
    assert_eq!(names(&block("  ", "a")), known);
    assert_ne!(names(&block("", "b")), known);
    let both = names(&cat(&[&block("", "a"), &block("", "b")]));
    assert_eq!(both.len(), 2);
    assert!(both.contains(&known[0]));
}

#[test]
fn drupal_and_infra_files_are_scanned() {
    for name in [
        "web/modules/custom/pay/pay.module",
        "includes/keys.inc",
        "pay.theme",
        "pay.install",
        "terraform.tfstate",
        "seed.sql",
        "Dockerfile.prod",
        "Dockerfile",
    ] {
        let r = one_file(name, &format!("KEY {}\n", stripe_live()));
        assert_eq!(places(&r), [format!("{name}:1 (Stripe live key)")]);
    }
}

#[test]
fn tracked_files_under_skipped_directories_are_scanned() {
    let line = format!("KEY=\"{}\"\n", stripe_live());
    for dir in [
        "build",
        "vendor",
        "tmp",
        "deps",
        "target",
        "dist",
        "coverage",
        "node_modules/pkg",
        "deploy/vendor",
    ] {
        let root = temp_dir();
        init_repo(&root);
        let rel = format!("{dir}/release.sh");
        write(&root, &rel, &line);
        commit(&root, &[&rel]);
        let r = scan(&root);
        assert_eq!(
            (r.severity, places(&r)),
            (
                Severity::Error,
                vec![format!("{rel}:1 (Stripe live key) [tracked by git]")]
            )
        );
    }

    let root = temp_dir();
    init_repo(&root);
    write(&root, "src/app.js", "export {}\n");
    write(&root, "build/tracked.sh", "echo ok\n");
    commit(&root, &["src/app.js", "build/tracked.sh"]);
    write(&root, "build/bundle.js", &line);
    write(&root, "node_modules/pkg/index.js", &line);
    write(&root, "vendor/lib/a.php", &line);
    let r = scan(&root);
    assert_eq!(
        (r.passed, r.message.as_str()),
        (
            true,
            "No secrets detected in committable files. Scanned 2 files"
        )
    );

    let root = temp_dir();
    init_repo(&root);
    write(&root, ".gitignore", "secrets/\n");
    commit(&root, &[".gitignore"]);
    write(&root, "secrets/prod.env", &line);
    let st = git::status(&root);
    assert!(st.ignores_dir(b"secrets"));
    assert!(!st.ignores_file(b"secrets/prod.env"));
    assert!(st.is_tracked(b".gitignore"));
    assert!(scan(&root).passed);
}

#[test]
fn without_git_the_root_gitignore_decides() {
    let line = format!("STRIPE_SECRET_KEY={}\n", stripe_live());
    let root = temp_dir();
    write(
        &root,
        ".gitignore",
        "# local settings\n.env\n/config/local/\n*.secret.yml\n",
    );
    write(&root, ".env", &line);
    write(&root, "config/local/keys.yml", &line);
    write(&root, "deploy/prod.secret.yml", &line);
    let r = scan(&root);
    assert_eq!(
        (r.passed, r.inconclusive, r.message.as_str()),
        (true, false, "No secrets detected. Scanned 0 files")
    );

    let root = temp_dir();
    write(&root, ".gitignore", "node_modules/\n");
    write(&root, ".env", &line);
    let r = scan(&root);
    assert_eq!(
        (r.severity, places(&r)),
        (
            Severity::Error,
            vec![".env:1 (Stripe live key)".to_string()]
        )
    );

    let root = temp_dir();
    write(&root, ".gitignore", ".env*\n!.env.production\n");
    write(&root, ".env.production", &line);
    assert_eq!(
        places(&scan(&root)),
        [".env.production:1 (Stripe live key)"]
    );
}

fn without_git_on_path() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let empty = temp_dir();
    std::env::vars_os()
        .filter(|(k, _)| !k.eq_ignore_ascii_case("PATH"))
        .chain([("PATH".into(), empty.into_os_string())])
        .collect()
}

fn scan_with_status(root: &Path, st: &git::Status) -> CheckResult {
    super::secrets::check(
        &Context {
            root,
            config: &config(&[]),
            tracked: Tracked::default(),
        },
        st,
    )
}

#[test]
fn a_missing_git_makes_the_scan_inconclusive() {
    let line = format!("STRIPE_SECRET_KEY={}\n", stripe_live());

    let root = temp_dir();
    init_repo(&root);
    write(&root, ".gitignore", ".env\n");
    write(&root, ".env", &line);
    write(&root, "src/app.js", "export {}\n");
    let st = git::status_in(&root, without_git_on_path);
    let r = scan_with_status(&root, &st);
    assert_eq!(
        (r.passed, r.inconclusive, r.severity, r.message.as_str()),
        (
            false,
            true,
            Severity::Warn,
            "Secret scan incomplete: Scanned 1 files, git is not installed so committed files could not be told from ignored ones"
        )
    );

    let root = temp_dir();
    init_repo(&root);
    write(
        &root,
        "src/app.js",
        &format!("const k = \"{}\"\n", stripe_live()),
    );
    let st = git::status_in(&root, without_git_on_path);
    let r = scan_with_status(&root, &st);
    assert_eq!(
        (r.passed, r.inconclusive, r.severity),
        (false, true, Severity::Error)
    );
    assert_eq!(places(&r), ["src/app.js:1 (Stripe live key)"]);

    let root = temp_dir();
    write(&root, "src/app.js", "export {}\n");
    let st = git::status_in(&root, without_git_on_path);
    let r = scan_with_status(&root, &st);
    assert_eq!(
        (r.passed, r.inconclusive, r.message.as_str()),
        (true, false, "No secrets detected. Scanned 1 files")
    );
}

#[test]
fn a_broken_repository_makes_the_scan_inconclusive() {
    let root = temp_dir();
    std::fs::create_dir(root.join(".git")).unwrap();
    write(&root, "src/app.js", "export {}\n");
    let r = scan(&root);
    assert_eq!(
        (r.passed, r.inconclusive, r.message.as_str()),
        (
            false,
            true,
            "Secret scan incomplete: Scanned 1 files, git could not read this repository so committed files could not be told from ignored ones"
        )
    );
}

#[cfg(unix)]
#[test]
fn an_unreadable_ignored_directory_is_not_a_gap() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let root = temp_dir();
    init_repo(&root);
    write(&root, ".gitignore", "data/\n");
    write(&root, "src/app.js", "export {}\n");
    commit(&root, &[".gitignore", "src/app.js"]);
    let locked = root.join("data");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let r = scan(&root);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        (r.passed, r.inconclusive, r.message.as_str()),
        (
            true,
            false,
            "No secrets detected in committable files. Scanned 1 files"
        )
    );
}

#[cfg(unix)]
#[test]
fn unreadable_files_and_directories_are_gaps() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let root = temp_dir();
    write(&root, "src/app.js", "export {}\n");
    write(&root, "src/locked.js", "export {}\n");
    write(&root, "data/a.yml", "a: 1\n");
    let mode = |p: &str, m| {
        std::fs::set_permissions(root.join(p), std::fs::Permissions::from_mode(m)).unwrap()
    };
    mode("src/locked.js", 0o000);
    mode("data", 0o000);
    let r = scan(&root);
    mode("data", 0o755);
    assert_eq!(
        (r.passed, r.inconclusive, r.message.as_str()),
        (
            false,
            true,
            "Secret scan incomplete: Scanned 1 files, 2 files could not be read"
        )
    );
    let examples: Vec<_> = r
        .file_coverage
        .unwrap()
        .examples
        .iter()
        .map(|e| String::from_utf8_lossy(e).into_owned())
        .collect();
    assert_eq!(
        examples,
        [
            "Not scanned: data (unreadable path)",
            "Not scanned: src/locked.js (incomplete read)"
        ]
    );
}

#[test]
fn lockfiles_are_counted_not_read() {
    let root = temp_dir();
    write(&root, "Cargo.lock", &format!("k = \"{}\"\n", stripe_live()));
    write(&root, "yarn.lock", "x\n");
    let r = scan(&root);
    assert_eq!(
        r.message,
        "No secrets detected. Scanned 0 files, 2 .lock file(s) excluded"
    );
    let cov = r.file_coverage.unwrap();
    assert_eq!(cov.excluded_lockfiles, 2);
    assert_eq!(
        &cov.examples[0][..],
        b"Not scanned: Cargo.lock (.lock files are outside the secret scan)"
    );
}

#[test]
fn root_gitignore_rules() {
    let root = temp_dir();
    write(
        &root,
        ".gitignore",
        "\u{FEFF}# comment\n.env\n*.log\nbuild/\n/config/local.yml\ndocs/**/draft.txt\n!keep.log\n",
    );
    let rules = load_root_gitignore(&root);
    for (rel, dir, ignored) in [
        (".env", false, true),
        ("apps/web/.env", false, true),
        (".env.production", false, false),
        ("debug.log", false, true),
        ("logs/keep.log", false, false),
        ("build", true, true),
        ("build", false, false),
        ("config/local.yml", false, true),
        ("apps/config/local.yml", false, false),
        ("docs/a/b/draft.txt", false, true),
        ("src/app.js", false, false),
    ] {
        assert_eq!(
            gitignored(&rules, rel.as_bytes(), dir),
            ignored,
            "{rel} dir={dir}"
        );
    }
}

#[test]
fn crlf_lines_and_more_than_five_findings() {
    let root = temp_dir();
    let body: String = (0..7)
        .map(|i| {
            format!(
                "K{i}={}{i:02}\r\n",
                cat(&["ghp_", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7"])
            )
        })
        .collect();
    write(&root, "a.env", &body);
    let r = scan(&root);
    assert_eq!(
        r.message,
        "Potential secrets found in 7 place(s) (Scanned 1 files)"
    );
    assert_eq!(
        places(&r),
        [
            "a.env:1 (GitHub personal access token)",
            "a.env:2 (GitHub personal access token)",
            "a.env:3 (GitHub personal access token)",
            "a.env:4 (GitHub personal access token)",
            "a.env:5 (GitHub personal access token) (and 2 more)",
        ]
    );
}

#[test]
fn many_keys_on_one_line_scan_in_linear_time() {
    const DIGITS: &[u8] = b"BCDFGHJKLMNPQRSTVWZbcdfghjklmnpqrstvwz23456789";
    let key = |mut n: usize| {
        let mut tail = String::new();
        for _ in 0..4 {
            tail.push(DIGITS[n % DIGITS.len()] as char);
            n /= DIGITS.len();
        }
        cat(&["AIza", "Sy9_bC8-dF7gH6jK5mN4pQ3rS2tVwXz", &tail])
    };
    let keys: Vec<String> = (0..45_000).map(|n| format!("\"{}\"", key(n))).collect();
    let root = temp_dir();
    write(&root, "app.js", &format!("const k=[{}];\n", keys.join(",")));
    let start = std::time::Instant::now();
    let r = scan(&root);
    let elapsed = start.elapsed();
    assert_eq!(
        r.message,
        "Potential secrets found in 45000 place(s) (Scanned 1 files)"
    );
    assert!(elapsed < std::time::Duration::from_secs(5), "{elapsed:?}");
}

#[test]
fn many_urls_on_one_line_scan_in_linear_time() {
    let url = |n: usize| cat(&["redis://u:", &format!("q{n:06}Z"), "@db.acme.io,"]);
    let root = temp_dir();
    write(&root, "a.env", &(0..60_000).map(url).collect::<String>());
    let start = std::time::Instant::now();
    let r = scan(&root);
    let elapsed = start.elapsed();
    // A few look like placeholders.
    assert!(r.finding_ids.len() > 59_000, "{}", r.message);
    assert!(elapsed < std::time::Duration::from_secs(5), "{elapsed:?}");
}

#[test]
fn many_rejected_key_headers_scan_in_linear_time() {
    let pair = format!("x{}\n{}\n", begin(""), cat(&["ya29", ".a"]));
    let body = pair.repeat((2 << 20) / pair.len());
    let root = temp_dir();
    for n in 0..1 {
        write(&root, &format!("k{n}.js"), &body);
    }
    let start = std::time::Instant::now();
    let r = scan(&root);
    let elapsed = start.elapsed();
    assert_eq!(
        r.message,
        "Potential secrets found in 58254 place(s) (Scanned 1 files)"
    );
    assert!(elapsed < std::time::Duration::from_secs(5), "{elapsed:?}");
}
