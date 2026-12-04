use clap::Parser;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    error::Error,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Parser)]
#[command(
    name = "launchkit review",
    about = "Scan a project and save a local release report"
)]
struct Review {
    #[arg(default_value = ".")]
    project: PathBuf,
    /// Directory for private local run history
    #[arg(long)]
    history_dir: Option<PathBuf>,
    /// Earlier scan.json from this project to compare against
    #[arg(long)]
    baseline: Option<PathBuf>,
    /// Fail CI on new or worsened checks and lost coverage
    #[arg(long, requires = "baseline")]
    gate_changes: bool,
    #[arg(long)]
    only: Option<String>,
    #[arg(long)]
    skip: Option<String>,
}

#[derive(Deserialize)]
struct Scan {
    schema_version: u32,
    project: String,
    checks: Vec<Check>,
    #[serde(default)]
    core_coverage: Vec<CoreCoverage>,
}
#[derive(Deserialize)]
struct CoreCoverage {
    id: String,
    status: String,
    #[serde(default)]
    reason: String,
}
#[derive(Default, Deserialize)]
struct FileCoverage {
    #[serde(default)]
    examples: Vec<String>,
}

#[derive(Deserialize)]
struct Check {
    #[serde(default)]
    file_coverage: FileCoverage,
    id: String,
    title: String,
    passed: bool,
    severity: String,
    #[serde(default)]
    skipped: bool,
    #[serde(default)]
    inconclusive: bool,
    #[serde(default)]
    message: String,
    #[serde(default)]
    suggestions: Vec<String>,
    #[serde(default)]
    finding_ids: BTreeSet<String>,
    #[serde(default)]
    evidence_level: Option<String>,
    #[serde(default)]
    live_probe: Option<String>,
}
impl Check {
    fn added_findings<'a>(&'a self, old: &'a Check) -> impl Iterator<Item = &'a String> {
        // A legacy warning carries no identities. Keep the check-level gate for it.
        let comparable = old.passed || old.inconclusive || !old.finding_ids.is_empty();
        self.finding_ids
            .difference(&old.finding_ids)
            .filter(move |_| comparable)
    }
    fn status(&self) -> &'static str {
        if self.skipped {
            "Skipped"
        } else if self.inconclusive {
            "Unverified"
        } else if self.passed {
            "Passed"
        } else if self.severity == "error" {
            "Failed"
        } else {
            "Warning"
        }
    }
}
fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn decode(bytes: &[u8]) -> Result<Scan> {
    let scan: Scan = serde_json::from_slice(bytes)?;
    if scan.schema_version != 2 {
        return Err("Expected Preflight report schema 2".into());
    }
    Ok(scan)
}
fn regression_code(scan: &Scan, baseline: &Scan, scan_code: i32) -> i32 {
    let mut previous: BTreeMap<_, _> = baseline.checks.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut code = 0;
    for check in &scan.checks {
        let old = previous.remove(check.id.as_str());
        let level = |c: &Check| -> i32 {
            if c.skipped || c.passed {
                0
            } else if c.severity == "error" {
                2
            } else {
                1
            }
        };
        if level(check) > old.map(level).unwrap_or(0)
            || old.is_some_and(|c| check.added_findings(c).next().is_some())
        {
            code = code.max(level(check));
        }
        if old.is_some_and(|c| !c.skipped && !c.inconclusive)
            && (check.skipped || check.inconclusive)
        {
            code = code.max(1);
        }
    }
    if previous.values().any(|c| !c.skipped)
        || scan.checks.iter().all(|c| c.skipped || c.inconclusive)
    {
        code = code.max(1);
    }
    if baseline.checks.is_empty() {
        return scan_code.max(code);
    }
    code
}
fn render(scan: &Scan, baseline: Option<&Scan>, code: i32) -> String {
    let mut previous: BTreeMap<_, _> = baseline
        .into_iter()
        .flat_map(|s| &s.checks)
        .map(|c| (c.id.as_str(), c))
        .collect();
    let mut body = String::new();
    for status in ["Failed", "Warning", "Unverified", "Skipped", "Passed"] {
        let rows: Vec<_> = scan
            .checks
            .iter()
            .filter(|c| c.status() == status)
            .collect();
        if rows.is_empty() {
            continue;
        }
        body.push_str(&format!(
            "<section><h2>{status} <small>{}</small></h2>",
            rows.len()
        ));
        for c in rows {
            let old = previous.remove(c.id.as_str());
            let change = match old {
                Some(old) if old.status() != status => format!(" · previously {}", old.status()),
                None if baseline.is_some() => " · newly checked".into(),
                _ => String::new(),
            };
            let items = c
                .suggestions
                .iter()
                .chain(&c.file_coverage.examples)
                .map(|s| format!("<li>{}</li>", escape(s)))
                .collect::<String>();
            let additions = old
                .into_iter()
                .flat_map(|prior| c.added_findings(prior))
                .map(|id| format!("<li>New finding: <code>{}</code></li>", escape(id)))
                .collect::<String>();
            let evidence = match c.evidence_level.as_deref() {
                Some("documented") => "<p>Evidence: key name documented</p>".to_owned(),
                Some("configured_locally") => "<p>Evidence: value set locally</p>".to_owned(),
                Some("source") => "<p>Evidence: found in project files</p>".into(),
                Some("live") if c.live_probe.as_deref() == Some("key_not_served") => {
                    "<p>Evidence: live response</p>".into()
                }
                Some("live") => "<p>Evidence: observed on the live site</p>".into(),
                Some(other) => format!("<p>Evidence: {}</p>", escape(other)),
                None => String::new(),
            };
            let probe = match c.live_probe.as_deref() {
                Some("unavailable") => "<p>Live page unavailable for inspection.</p>",
                Some("no_url") => "<p>No site URL configured.</p>",
                Some("no_key") => {
                    "<p>Live probe skipped because no IndexNow key was configured.</p>"
                }
                Some("key_not_served") => "<p>The live site did not serve the expected key.</p>",
                Some("endpoint_reachable") => "<p>The webhook endpoint responded.</p>",
                Some("endpoint_missing") => "<p>The webhook endpoint returned HTTP 404.</p>",
                Some("absent_on_page") => "<p>Integration absent from the inspected page.</p>",
                _ => "",
            };
            body.push_str(&format!("<details><summary>{} <small>{}</small></summary><code>{}</code><p>{}</p>{evidence}{probe}<ul>{additions}{items}</ul></details>",escape(&c.title),change,escape(&c.id),escape(&c.message)));
        }
        body.push_str("</section>");
    }
    if !previous.is_empty() {
        body.push_str("<section><h2>Outside this scan</h2>");
        for id in previous.keys() {
            body.push_str(&format!("<p>{}</p>", escape(id)))
        }
        body.push_str("</section>");
    }
    if !scan.core_coverage.is_empty() {
        let completed = scan
            .core_coverage
            .iter()
            .filter(|entry| entry.status == "ran")
            .count();
        body.push_str(&format!("<section><h2>Core check coverage</h2><details><summary>{completed} of {} core checks produced a verdict</summary><ul>", scan.core_coverage.len()));
        for entry in &scan.core_coverage {
            let reason = if entry.reason.is_empty() {
                String::new()
            } else {
                format!(" · {}", escape(&entry.reason))
            };
            body.push_str(&format!(
                "<li><code>{}</code> {}{reason}</li>",
                escape(&entry.id),
                escape(&entry.status)
            ));
        }
        body.push_str("</ul></details></section>");
    }
    let verdict = match code {
        0 => "Selected checks passed",
        1 => "Review required",
        _ => "Launch blockers found",
    };
    format!(
        include_str!("report.html"),
        project = escape(&scan.project),
        verdict = verdict,
        body = body
    )
}
fn engine() -> Result<Command> {
    let path =
        env::current_exe()?.with_file_name(format!("launchkit-engine{}", env::consts::EXE_SUFFIX));
    if !path.is_file() {
        return Err(
            "Scanner engine missing. Run make build and keep both executables together.".into(),
        );
    }
    Ok(Command::new(path))
}
fn review(args: Review) -> Result<i32> {
    let baseline = args
        .baseline
        .as_ref()
        .map(fs::read)
        .transpose()?
        .as_deref()
        .map(decode)
        .transpose()?;
    let project = args.project.canonicalize()?;
    let mut cmd = engine()?;
    cmd.current_dir(&project)
        .args(["scan", "--ci", "--format", "json"])
        .stderr(Stdio::inherit());
    if let Some(ids) = args.only {
        cmd.args(["--only", &ids]);
    }
    if let Some(ids) = args.skip {
        cmd.args(["--skip", &ids]);
    }
    let out = cmd.output()?;
    let code = out.status.code().unwrap_or(130);
    if !matches!(code, 0..=2) {
        return Ok(code);
    }
    let scan = decode(&out.stdout)?;
    if baseline.as_ref().is_some_and(|b| b.project != scan.project) {
        return Err("Baseline project name differs from current scan".into());
    }
    let history = match args.history_dir {
        Some(dir) => dir,
        None => default_history(&project)?,
    };
    fs::create_dir_all(&history)?;
    let tmp = tempfile::Builder::new()
        .prefix(".pending-")
        .tempdir_in(&history)?;
    fs::write(tmp.path().join("scan.json"), &out.stdout)?;
    fs::write(
        tmp.path().join("report.html"),
        render(&scan, baseline.as_ref(), code),
    )?;
    let key = tmp.path().file_name().unwrap().to_string_lossy();
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis();
    let run = history.join(format!(
        "run-{timestamp}-{}",
        key.trim_start_matches(".pending-")
    ));
    fs::rename(tmp.path(), &run)?;
    println!("{}", run.join("report.html").display());
    Ok(match baseline.as_ref() {
        Some(old) if args.gate_changes => regression_code(&scan, old, code),
        _ => code,
    })
}
fn default_history(project: &Path) -> Result<PathBuf> {
    let root = dirs::data_local_dir()
        .ok_or("Missing user data directory. Specify a history directory.")?;
    let hash = Sha256::digest(project.canonicalize()?.as_os_str().as_encoded_bytes());
    Ok(root.join("launchkit").join(format!("{hash:x}")))
}

fn install_skill() -> Result<()> {
    let directory = Path::new(".agents/skills/launch-review");
    fs::create_dir_all(directory)?;
    let path = directory.join("SKILL.md");
    let content = include_bytes!("../skills/launch-review/SKILL.md");
    if fs::read(&path).is_ok_and(|v| v == content) {
        println!("{}", path.display());
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(content)?;
    file.persist_noclobber(&path)?;
    println!("{}", path.display());
    Ok(())
}
fn local_history(dir: &Path) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(it) => it,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            println!("No local runs.");
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    let mut reports = Vec::new();
    for entry in entries {
        let entry = entry?;
        let file = entry.path().join("report.html");
        if entry.file_name().to_string_lossy().starts_with("run-") && file.is_file() {
            reports.push(file)
        }
    }
    reports.sort();
    if reports.is_empty() {
        println!("No local runs.")
    }
    for path in reports.iter().rev() {
        println!("{}", path.display())
    }
    Ok(())
}
fn run() -> Result<i32> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.first().and_then(|v| v.to_str()) {
        None | Some("--help" | "-h" | "help") if args.len() <= 1 => {
            println!("Launchkit · launch readiness\n\n  init              Configure checks\n  skill             Install the project agent skill\n  checks            List checks and integrations\n  scan              Run checks in the terminal or CI\n  review [project]   Save a local HTML and JSON report (see review --help)\n  runs [directory]   List local reports, newest first\n  ignore / unignore  Manage check selection\n  auth / history     Access the optional Preflight service\n  completion         Generate engine CLI completions");
            Ok(0)
        }
        Some("skill") if args.len() == 1 => {
            install_skill()?;
            Ok(0)
        }
        Some("--version" | "-V") => {
            println!("launchkit {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        Some("review") => review(Review::parse_from(&args)),
        Some("runs") if args.len() <= 2 => {
            let directory = match args.get(1) {
                Some(dir) => PathBuf::from(dir),
                None => default_history(Path::new("."))?,
            };
            local_history(&directory)?;
            Ok(0)
        }
        _ => Ok(engine()?.args(args).status()?.code().unwrap_or(130)),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(c) => ExitCode::from(c as u8),
        Err(e) => {
            eprintln!("launchkit: {e}");
            ExitCode::from(64)
        }
    }
}
