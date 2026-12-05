use super::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

const CASES: &str = "tests/parity/config";

/// One deliberate difference from Go in tests/parity/known_differences.json.
/// Each case it covers holds Rust's exact output in `rust.json` beside
/// Go's `golden.json`; `tests` names the tests that pin it on inputs too
/// big for the corpus.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KnownDifference {
    id: String,
    reason: String,
    cases: Vec<String>,
    tests: Vec<String>,
}

const DIGEST_ABOVE: usize = 16 << 10;

#[derive(Deserialize, Serialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
struct Output {
    exit: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stderr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stderr_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stderr_sha256: Option<String>,
}

impl Output {
    fn new(exit: i64, stderr: String) -> Self {
        if stderr.len() <= DIGEST_ABOVE {
            return Output {
                exit,
                stderr: Some(stderr),
                stderr_bytes: None,
                stderr_sha256: None,
            };
        }
        Output {
            exit,
            stderr: None,
            stderr_bytes: Some(stderr.len()),
            stderr_sha256: Some(format!("{:x}", Sha256::digest(&stderr))),
        }
    }
}

type Expected = BTreeMap<String, Output>;

/// The case each listed difference covers, by case name. Fails on a
/// missing field, a repeated id or case, a case with no directory, or a
/// test this test binary does not have.
fn known_differences(dirs: &[PathBuf]) -> HashMap<String, String> {
    let entries: Vec<KnownDifference> =
        serde_json::from_str(&fs::read_to_string("tests/parity/known_differences.json").unwrap())
            .unwrap();
    let tests = test_names();
    let mut ids = HashSet::new();
    let mut cases = HashMap::new();
    for entry in entries {
        assert!(ids.insert(entry.id.clone()), "{} is listed twice", entry.id);
        assert!(!entry.reason.is_empty(), "{} has no reason", entry.id);
        assert!(
            !entry.cases.is_empty() || !entry.tests.is_empty(),
            "{} covers no case and no test",
            entry.id
        );
        for test in &entry.tests {
            assert!(tests.contains(test), "{}: no test named {test}", entry.id);
        }
        for case in entry.cases {
            assert!(
                dirs.iter().any(|dir| dir.ends_with(&case)),
                "{}: no case named {case}",
                entry.id
            );
            let id = entry.id.clone();
            assert!(
                cases.insert(case.clone(), id).is_none(),
                "{case} is listed twice"
            );
        }
    }
    cases
}

fn test_names() -> HashSet<String> {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--list", "--format", "terse"])
        .output()
        .unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_suffix(": test"))
        .map(|path| path.rsplit("::").next().unwrap().to_string())
        .collect()
}

fn case_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(CASES)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    dirs
}

fn rust_output(dir: &Path) -> Expected {
    ["ci", "local"]
        .into_iter()
        .map(|mode| {
            let (exit, stderr) = run_case(dir, mode == "ci");
            (mode.to_string(), Output::new(exit, stderr))
        })
        .collect()
}

#[test]
fn matches_the_go_engine_on_parity_cases() {
    let dirs = case_dirs();
    let source = fs::read_to_string("tests/parity/GOLDEN_SOURCE").unwrap();
    let recorded = source
        .lines()
        .find_map(|line| line.strip_prefix("cases "))
        .unwrap();
    assert_eq!(dirs.len().to_string(), recorded, "case count");
    let known = known_differences(&dirs);
    let mut failures = Vec::new();
    for dir in dirs {
        let name = dir.file_name().unwrap().to_str().unwrap();
        let golden: Expected =
            serde_json::from_str(&fs::read_to_string(dir.join("golden.json")).unwrap()).unwrap();
        let rust = rust_output(&dir);
        let expected_path = dir.join("rust.json");
        let Some(id) = known.get(name) else {
            if expected_path.exists() {
                failures.push(format!(
                    "{name}: rust.json but no known difference lists it"
                ));
            }
            if rust != golden {
                failures.push(format!("{name}\n  go:   {golden:?}\n  rust: {rust:?}"));
            }
            continue;
        };
        let Ok(text) = fs::read_to_string(&expected_path) else {
            failures.push(format!("{name}: {id} lists it but it has no rust.json"));
            continue;
        };
        let expected: Expected = serde_json::from_str(&text).unwrap();
        if rust != expected {
            failures.push(format!(
                "{name} ({id})\n  want: {expected:?}\n  rust: {rust:?}"
            ));
        }
        if expected == golden {
            failures.push(format!("{name}: matches Go now; drop it from {id}"));
        }
        if expected
            .iter()
            .any(|(mode, out)| out.exit != golden[mode].exit)
        {
            failures.push(format!("{name}: {id} changes the exit code"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "rewrites rust.json; run with BLESS_KNOWN_DIFFERENCES=1 and --ignored --exact"]
fn bless_known_differences() {
    if std::env::var("BLESS_KNOWN_DIFFERENCES").as_deref() != Ok("1") {
        return;
    }
    let dirs = case_dirs();
    for name in known_differences(&dirs).keys() {
        let dir = Path::new(CASES).join(name);
        let text = serde_json::to_string_pretty(&rust_output(&dir)).unwrap() + "\n";
        fs::write(dir.join("rust.json"), text).unwrap();
    }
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
    let recipe = dir.join("recipe.json");
    let recipe = match fs::read_to_string(&recipe) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("{}: {e}", recipe.display()),
    };
    let built = recipe.map(|recipe| {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join(dir.file_name().unwrap());
        fs::create_dir(&project).unwrap();
        let mut yaml = String::new();
        expand(&serde_json::from_str(&recipe).unwrap(), 0, &mut yaml);
        fs::write(project.join("preflight.yml"), yaml).unwrap();
        (tmp, project)
    });
    let project = built.as_ref().map_or(dir, |(_, p)| p.as_path());
    let (code, stderr) = match load_for_scan(project, ci) {
        Ok(cfg) => (0, render_notes(&cfg.notes)),
        Err(exit) => (i64::from(exit.code), exit.stderr),
    };
    let case = format!("{CASES}/{}", dir.file_name().unwrap().to_string_lossy());
    let file = project.join("preflight.yml").display().to_string();
    let stderr = stderr
        .replace(&file, &format!("{case}/preflight.yml"))
        .replace(&project.display().to_string(), &case);
    (code, stderr)
}

fn number(value: &Value) -> u32 {
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or_else(|| panic!("recipe number {value} is not an integer from 0 to 2^32 - 1"))
}

fn expand(parts: &Value, index: u32, out: &mut String) {
    for part in parts.as_array().unwrap() {
        match part {
            Value::String(text) => out.push_str(text),
            Value::Object(o) => match o.get("repeat") {
                Some(n) => (0..number(n)).for_each(|i| expand(&o["of"], i, out)),
                None => {
                    let at = index.checked_add(number(&o["index"]));
                    out.push_str(&at.expect("recipe index sum passes 2^32 - 1").to_string());
                }
            },
            other => panic!("not a recipe part: {other}"),
        }
    }
}

#[test]
fn expands_recipes_within_their_number_domain() {
    let mut out = String::new();
    let recipe = serde_json::json!(["a", {"repeat": 3, "of": ["k", {"index": 1}, ","]}]);
    expand(&recipe, 0, &mut out);
    assert_eq!(out, "ak1,k2,k3,");
    for bad in [
        serde_json::json!([{"repeat": -1, "of": []}]),
        serde_json::json!([{"repeat": 1.5, "of": []}]),
        serde_json::json!([{"repeat": 2, "of": [{"index": 4_294_967_295_u64}]}]),
        serde_json::from_str(r#"[{"index": -0}]"#).unwrap(),
        serde_json::from_str(r#"[{"repeat": -0, "of": []}]"#).unwrap(),
        serde_json::from_str(r#"[{"repeat": 1, "of": "ab"}]"#).unwrap(),
        serde_json::from_str(r#""ab""#).unwrap(),
    ] {
        let expanded = std::panic::catch_unwind(|| expand(&bad, 0, &mut String::new()));
        assert!(expanded.is_err(), "{bad} expanded");
    }
}
