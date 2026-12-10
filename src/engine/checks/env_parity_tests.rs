//! The Go tests of the env_parity check, case for case: env_parity_test.go
//! and env_parity_parse_test.go, then the recorded improvements.

use super::env_parity::{parse_env, run, ScanError};
use super::{CheckResult, Context};
use crate::engine::config::{EnvParityConfig, OptIn, PreflightConfig};
use crate::engine::fsutil::{open_regular_file_in, ReadError};
use crate::engine::walk::Tracked;
use crate::engine::GoString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const MAX: usize = 2 << 20;

fn temp_dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "launchkit-env-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_fixture(root: &Path, rel: &str, body: impl AsRef<[u8]>) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn check(root: &Path, env: &str, example: &str) -> CheckResult {
    check_bytes(root, env.as_bytes(), example.as_bytes())
}

fn check_bytes(root: &Path, env: &[u8], example: &[u8]) -> CheckResult {
    let mut config = PreflightConfig::default();
    config.checks.env_parity = OptIn::Enabled(EnvParityConfig {
        env_file: GoString::from(env),
        example_file: GoString::from(example),
    });
    run(&Context {
        root,
        config: &config,
        tracked: Tracked::default(),
    })
}

fn default_check(root: &Path) -> CheckResult {
    check(root, ".env", ".env.example")
}

fn strings(list: &[GoString]) -> Vec<String> {
    list.iter()
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

#[test]
fn export_prefix() {
    let root = temp_dir();
    write_fixture(&root, ".env", "export API_KEY=1\nexport DB_URL=2\n");
    write_fixture(&root, ".env.example", "API_KEY=\nDB_URL=\n");
    let res = default_check(&root);
    assert!(res.passed, "msg={:?}", res.message);
}

#[test]
fn message_is_stable() {
    let root = temp_dir();
    write_fixture(&root, ".env", "ZED=1\nALPHA=1\nMIKE=1\nBRAVO=1\n");
    write_fixture(&root, ".env.example", "\n");
    for _ in 0..10 {
        let res = default_check(&root);
        assert_eq!(
            res.message,
            "Missing in .env.example: ALPHA, BRAVO, MIKE, ZED"
        );
        assert_eq!(
            strings(&res.finding_ids),
            [
                "undocumented:ALPHA",
                "undocumented:BRAVO",
                "undocumented:MIKE",
                "undocumented:ZED"
            ]
        );
        assert_eq!(
            strings(&res.suggestions),
            ["Add ALPHA, BRAVO, MIKE, ZED to .env.example"]
        );
    }
}

#[test]
fn ignores_bom() {
    let root = temp_dir();
    write_fixture(&root, ".env", "\u{FEFF}APP_KEY=1\r\nDB_URL=2\r\n");
    write_fixture(&root, ".env.example", "APP_KEY=\nDB_URL=\n");
    let res = default_check(&root);
    assert!(res.passed, "msg={:?}", res.message);
}

#[test]
fn multiline_values_are_not_keys() {
    let root = temp_dir();
    let lines = [
        r#"APP_KEY=base64:abc="#,
        concat!(r#"JWT_PRIVATE_KEY="-----BEGIN PRIVATE"#, " KEY-----"),
        r#"MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7"#,
        r#"FAKElastlineOFtheKEYmaterial0123456789=="#,
        concat!("-----END PRIVATE", r#" KEY-----""#),
        r#"SINGLE='line one"#,
        r#"OTHER_LOOKING=value"#,
        r#"line three'"#,
        r#"ESCAPED="a \" still open"#,
        r#"NOT_A_KEY=1""#,
        r#"AFTER=1"#,
        r#"some prose = not a variable"#,
        r#"1BAD=1"#,
    ];
    write_fixture(&root, ".env", lines.join("\n") + "\n");
    write_fixture(&root, ".env.example", "APP_KEY=\n");
    let res = default_check(&root);
    assert_eq!(
        res.message,
        "Missing in .env.example: AFTER, ESCAPED, JWT_PRIVATE_KEY, SINGLE"
    );
    for s in strings(&res.suggestions).iter().chain([&res.message]) {
        assert!(
            !s.contains("FAKElastline") && !s.contains("MIIEv"),
            "key material in output: {s:?}"
        );
    }
}

#[test]
fn commented_example_keys_are_documented() {
    let root = temp_dir();
    write_fixture(
        &root,
        ".env.example",
        "APP_KEY=\n# Optional, set to enable error tracking: see docs\n# SENTRY_DSN=\n#MAIL_HOST=smtp.example.com\n",
    );
    write_fixture(&root, ".env", "APP_KEY=1\nSENTRY_DSN=https://x\n");
    let res = default_check(&root);
    assert!(res.passed, "msg={:?}", res.message);

    write_fixture(&root, ".env", "# APP_KEY=1\n");
    let res = default_check(&root);
    assert!(!res.passed);
    assert_eq!(res.message, "Missing in .env: APP_KEY");
    assert_eq!(strings(&res.finding_ids), ["missing_value:APP_KEY"]);
    assert_eq!(strings(&res.suggestions), ["Add APP_KEY to .env"]);
}

#[test]
fn files_stay_inside_the_project() {
    let base = temp_dir();
    let root = base.join("project");
    write_fixture(&root, ".env.example", "APP_KEY=\n");
    write_fixture(&root, ".env", "APP_KEY=1\n");
    write_fixture(
        &base,
        "outside-secret.cfg",
        concat!("SECRET_KEY", "=hunter2\n"),
    );
    write_fixture(&base, "elsewhere/.env", "OTHER_PROJECT_TOKEN=1\n");
    let outside = base.join("outside-secret.cfg");
    let mut cases = vec![
        (
            "../outside-secret.cfg".to_string(),
            ".env.example".to_string(),
            "../outside-secret.cfg: path is outside the project",
        ),
        (
            ".env".into(),
            "../outside-secret.cfg".into(),
            "../outside-secret.cfg: path is outside the project",
        ),
        (
            outside.to_string_lossy().into_owned(),
            ".env.example".into(),
            "",
        ),
    ];
    if cfg!(unix) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("elsewhere"), root.join("apps")).unwrap();
        cases.push((
            "apps/.env".into(),
            ".env.example".into(),
            "apps/.env: path escapes from parent",
        ));
    }
    for (env, example, want) in cases {
        let res = check(&root, &env, &example);
        assert!(!res.passed && res.inconclusive, "{env}: {res:?}");
        assert!(
            !res.message.contains("SECRET_KEY") && !res.message.contains("OTHER_PROJECT_TOKEN"),
            "a name from outside the project reached Message: {:?}",
            res.message
        );
        if !want.is_empty() {
            assert_eq!(
                res.message,
                format!("Environment comparison incomplete: {want}")
            );
        }
    }

    write_fixture(&root, "config/.env", "APP_KEY=1\n");
    let res = check(&root, "config/.env", ".env.example");
    assert!(res.passed, "subdirectory env file: {res:?}");
    let mut data = String::new();
    open_regular_file_in(&root, b"config/.env")
        .unwrap()
        .read_to_string(&mut data)
        .unwrap();
    assert_eq!(data, "APP_KEY=1\n");
    assert!(open_regular_file_in(&root, b"../outside-secret.cfg").is_err());
    assert!(matches!(
        open_regular_file_in(&root, b"missing.env"),
        Err(ReadError::NotFound)
    ));
}

#[test]
fn skips_and_counts() {
    let root = temp_dir();
    let res = default_check(&root);
    assert!(res.skipped);
    assert_eq!(res.message, "No .env.example found (skipped)");
    write_fixture(&root, ".env.example", "A=\nB=\n# C=\n");
    let res = default_check(&root);
    assert!(res.skipped);
    assert_eq!(res.message, ".env.example documents 2 required variables");
}

#[test]
fn reads_split_like_bufio_scanner() {
    let long = format!("K={}\n", "v".repeat(MAX));
    assert_eq!(parse_env(long.as_bytes()), Err(ScanError::TooLong));
    let under = "K=v\n".repeat(MAX / 4) + "L=1\n";
    assert_eq!(parse_env(under.as_bytes()), Err(ScanError::OverLimit));
    let last = format!("K={}", "v".repeat(MAX - 3));
    let keys = parse_env(last.as_bytes()).unwrap();
    assert_eq!(keys.set.into_iter().collect::<Vec<_>>(), ["K"]);
}

#[test]
fn read_limit_counts_every_byte() {
    let mut crlf = "K=v\r\n".repeat(MAX / 5 + 1).into_bytes();
    crlf.truncate(MAX + 1);
    assert_eq!(parse_env(&crlf), Err(ScanError::OverLimit));
    let mut exact = "K=v\n".repeat(MAX / 4 - 1) + "L=";
    exact.push_str(&"v".repeat(MAX - exact.len()));
    let keys = parse_env(exact.as_bytes()).unwrap();
    assert_eq!(keys.set.into_iter().collect::<Vec<_>>(), ["K", "L"]);
}

#[test]
fn config_path_bytes_show_as_replacement_characters() {
    let root = temp_dir();
    write_fixture(&root, ".env", "A=1\n");
    let res = check_bytes(&root, b".env", b".env\xff");
    assert_eq!(res.message, "No .env\u{FFFD} found (skipped)");
}

#[test]
fn many_dot_parts_resolve_in_linear_time() {
    let root = temp_dir();
    write_fixture(&root, ".env", "A=1\n");
    write_fixture(&root, ".env.example", "A=\n");
    let env = "./".repeat(2 << 20) + ".env";
    let start = std::time::Instant::now();
    let res = check(&root, &env, ".env.example");
    assert!(res.passed, "{res:?}");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
}

#[cfg(unix)]
#[test]
fn unreadable_directory_on_the_path_is_inconclusive() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_dir();
    write_fixture(&root, "config/.env", "A=1\n");
    write_fixture(&root, ".env.example", "A=\n");
    let config = root.join("config");
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o111)).unwrap();
    let readable = std::fs::read_dir(&config).is_ok();
    let res = check(&root, "config/.env", ".env.example");
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o755)).unwrap();
    if readable {
        return;
    }
    assert!(res.inconclusive, "{res:?}");
    assert_eq!(
        res.message,
        "Environment comparison incomplete: config/.env: permission denied"
    );
}

#[cfg(unix)]
#[test]
fn unreadable_project_root_is_inconclusive() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_dir();
    write_fixture(&root, ".env", "A=1\n");
    write_fixture(&root, ".env.example", "A=\n");
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o111)).unwrap();
    let readable = std::fs::read_dir(&root).is_ok();
    let res = check(&root, ".env", ".env.example");
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    if readable {
        return;
    }
    assert!(res.inconclusive, "{res:?}");
    assert_eq!(
        res.message,
        format!(
            "Environment comparison incomplete: open {}: permission denied",
            root.display()
        )
    );
}

#[cfg(windows)]
#[test]
fn drive_and_device_parts_stay_inside_the_project() {
    let root = temp_dir();
    write_fixture(&root, ".env.example", "A=\n");
    for rel in [
        "config/C:x/.env",
        "config/C:/.env",
        "a:b",
        "config/NUL/.env",
        "config/com1",
    ] {
        let res = check(&root, rel, ".env.example");
        let want = format!("{rel}: path is outside the project");
        assert!(res.message.ends_with(&want), "{rel}: {res:?}");
    }
}
