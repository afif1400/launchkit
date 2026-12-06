use super::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

const CASES: &str = "tests/parity/config";

/// One deliberate difference from Go in tests/parity/known_differences.json.
/// Each case it covers holds Rust's exact output in its suite's
/// `<suite>.rust.json`; `tests` names the tests that pin it on inputs too
/// big for the corpus.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KnownDifference {
    id: String,
    reason: String,
    changes_exit: bool,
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

/// A case as capture_config.py stores it: one kind of input, and Go's
/// output.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    yaml: Option<String>,
    yaml_base64: Option<String>,
    symlink_to: Option<String>,
    file: Option<String>,
    recipe: Option<Value>,
    go: Expected,
}

/// Every case by name, with the suite file that holds it.
fn cases() -> BTreeMap<String, (String, Case)> {
    let mut all = BTreeMap::new();
    for path in suite_files("") {
        let suite = path.file_stem().unwrap().to_str().unwrap().to_string();
        let cases: BTreeMap<String, Case> =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        for (name, case) in cases {
            assert!(
                all.insert(name.clone(), (suite.clone(), case)).is_none(),
                "{name} is in two suites"
            );
        }
    }
    all
}

/// The suite files whose names end in `<suffix>.json`, `.rust` or none.
fn suite_files(suffix: &str) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = fs::read_dir(CASES)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_str().unwrap();
            name.ends_with(".json") && name.ends_with(".rust.json") == (suffix == ".rust")
        })
        .collect();
    paths.sort();
    paths
}

fn rust_expectations() -> HashMap<String, Expected> {
    let mut all = HashMap::new();
    for path in suite_files(".rust") {
        let expected: BTreeMap<String, Expected> =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        all.extend(expected);
    }
    all
}

/// The difference each listed case belongs to, by case name. Fails on a
/// missing field, a repeated id or case, an unknown case, or a test this
/// test binary does not have.
fn known_differences(cases: &BTreeMap<String, (String, Case)>) -> HashMap<String, (String, bool)> {
    let entries: Vec<KnownDifference> =
        serde_json::from_str(&fs::read_to_string("tests/parity/known_differences.json").unwrap())
            .unwrap();
    let tests = test_names();
    let mut ids = HashSet::new();
    let mut listed = HashMap::new();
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
                cases.contains_key(&case),
                "{}: no case named {case}",
                entry.id
            );
            let at = (entry.id.clone(), entry.changes_exit);
            assert!(
                listed.insert(case.clone(), at).is_none(),
                "{case} is listed twice"
            );
        }
    }
    listed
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

fn rust_output(name: &str, case: &Case) -> Expected {
    ["ci", "local"]
        .into_iter()
        .map(|mode| {
            let (exit, stderr) = run_case(name, case, mode == "ci");
            (mode.to_string(), Output::new(exit, stderr))
        })
        .collect()
}

#[test]
fn matches_the_go_engine_on_parity_cases() {
    let cases = cases();
    let source = fs::read_to_string("tests/parity/GOLDEN_SOURCE").unwrap();
    let recorded = source
        .lines()
        .find_map(|line| line.strip_prefix("cases "))
        .unwrap();
    assert_eq!(cases.len().to_string(), recorded, "case count");
    let known = known_differences(&cases);
    let mut expectations = rust_expectations();
    let mut failures = Vec::new();
    for (name, (_, case)) in &cases {
        if cfg!(not(unix)) && case.symlink_to.is_some() {
            continue;
        }
        let golden = &case.go;
        let rust = rust_output(name, case);
        let expected = expectations.remove(name);
        let Some((id, changes_exit)) = known.get(name) else {
            if expected.is_some() {
                failures.push(format!(
                    "{name}: a Rust expectation but no known difference lists it"
                ));
            }
            if rust != *golden {
                failures.push(format!("{name}\n  go:   {golden:?}\n  rust: {rust:?}"));
            }
            continue;
        };
        let Some(expected) = expected else {
            failures.push(format!(
                "{name}: {id} lists it but it has no Rust expectation"
            ));
            continue;
        };
        if rust != expected {
            failures.push(format!(
                "{name} ({id})\n  want: {expected:?}\n  rust: {rust:?}"
            ));
        }
        if expected == *golden {
            failures.push(format!("{name}: matches Go now; drop it from {id}"));
        }
        let exit_changes = expected
            .iter()
            .any(|(mode, out)| out.exit != golden[mode].exit);
        if exit_changes != *changes_exit {
            failures.push(format!("{name}: {id} says changes_exit is {changes_exit}"));
        }
    }
    failures.extend(
        expectations
            .keys()
            .map(|name| format!("{name}: a Rust expectation for no case")),
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "rewrites <suite>.rust.json; run with BLESS_KNOWN_DIFFERENCES=1 and --ignored --exact"]
fn bless_known_differences() {
    if std::env::var("BLESS_KNOWN_DIFFERENCES").as_deref() != Ok("1") {
        return;
    }
    let cases = cases();
    let known = known_differences(&cases);
    let mut suites: BTreeMap<&str, BTreeMap<&str, Expected>> = BTreeMap::new();
    for (name, (suite, case)) in &cases {
        if known.contains_key(name) {
            let out = rust_output(name, case);
            suites.entry(suite).or_default().insert(name, out);
        }
    }
    for path in suite_files(".rust") {
        fs::remove_file(path).unwrap();
    }
    for (suite, expected) in suites {
        let text = serde_json::to_string_pretty(&expected).unwrap() + "\n";
        fs::write(Path::new(CASES).join(format!("{suite}.rust.json")), text).unwrap();
    }
}

/// The exit code and stderr for one parity case, with the case built as
/// capture_config.py builds it for the Go engine.
fn run_case(name: &str, case: &Case, ci: bool) -> (i64, String) {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join(name);
    build(&project, case);
    let (code, stderr) = match load_for_scan(&project, ci) {
        Ok(cfg) => (0, render_notes(&cfg.notes)),
        Err(exit) => (i64::from(exit.code), exit.stderr),
    };
    let at = format!("{CASES}/{name}");
    let file = project.join("preflight.yml").display().to_string();
    let stderr = stderr
        .replace(&file, &format!("{at}/preflight.yml"))
        .replace(&project.display().to_string(), &at);
    (code, stderr)
}

fn build(project: &Path, case: &Case) {
    fs::create_dir(project).unwrap();
    let file = project.join("preflight.yml");
    if let Some(recipe) = &case.recipe {
        let mut yaml = String::new();
        expand(recipe, 0, &mut yaml);
        fs::write(file, yaml).unwrap();
    } else if let Some(bytes) = &case.yaml_base64 {
        fs::write(file, crate::engine::yaml::decode_base64(bytes).unwrap()).unwrap();
    } else if let Some(target) = &case.symlink_to {
        fs::write(project.join(target), case.yaml.as_deref().unwrap()).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, file).unwrap();
    } else if let Some(yaml) = &case.yaml {
        fs::write(file, yaml).unwrap();
    } else {
        match case.file.as_deref() {
            Some("directory") => fs::create_dir(file).unwrap(),
            Some("missing") => {}
            other => panic!("{}: no input ({other:?})", project.display()),
        }
    }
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
