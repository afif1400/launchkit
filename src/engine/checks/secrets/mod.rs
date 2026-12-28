mod shapes;

use shapes::{find_secrets, Rules};

use super::{CheckResult, Context, FileCoverage, Severity};
use crate::engine::git::{self, Status};
use crate::engine::text::{contains, go_lower};
use crate::engine::walk::{read_source_file, TOOLCHAIN_DIRS};
use crate::engine::{cancel, fsutil, glob, go_trim_space, GoString};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path};

const ID: &str = "secrets";
const TITLE: &str = "Secrets scan";
const MAX_FILE_SIZE: u64 = 2 << 20;
const SHOWN: usize = 5;

const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "vendor",
    "dist",
    "build",
    ".next",
    "coverage",
    "tmp",
];

const EXTENSIONS: &str = "\
    .js .mjs .cjs .ts .mts .cts .tsx .jsx .vue .svelte .astro \
    .rb .py .php .go .java .kt .kts .scala .groovy .gradle .cs .rs .swift .dart .ex .exs .lua .pl \
    .module .inc .theme .install .profile .engine \
    .html .htm .erb .twig .liquid .njk .hbs \
    .yml .yaml .json .toml .xml .properties .tf .tfvars .tfstate .hcl .pem .key .p8 .env .conf .cfg .ini .txt .npmrc .pypirc .netrc .sql \
    .sh .bash .zsh .ps1";

fn one_of(name: &[u8], set: &[&str]) -> bool {
    set.iter().any(|s| s.as_bytes() == name)
}

fn ext(name: &[u8]) -> &[u8] {
    name.iter()
        .rposition(|&b| b == b'.')
        .map_or(&b""[..], |i| &name[i..])
}

fn in_scope(name: &[u8]) -> bool {
    let e = ext(name);
    e.is_empty()
        || EXTENSIONS.split(' ').any(|x| x.as_bytes() == e)
        || name.starts_with(b".env")
        || name.starts_with(b"Dockerfile.")
}

fn oversized_needs_scan(name: &[u8]) -> bool {
    let lower = go_lower(name);
    let data = [
        ".json", ".jsonl", ".ndjson", ".geojson", ".sql", ".csv", ".tsv", ".txt", ".log", ".xml",
        ".map", ".lock",
    ];
    !one_of(ext(&lower), &data)
        && ![".min.", ".bundle.", ".chunk.", "-bundle."]
            .iter()
            .any(|g| contains(&lower, g.as_bytes()))
}

fn is_example_file(name: &[u8]) -> bool {
    let lower = go_lower(name);
    lower
        .split(|&b| b == b'.')
        .skip(1)
        .any(|p| one_of(p, &["example", "sample", "template", "dist"]))
}

fn name_skipped(name: &[u8]) -> bool {
    one_of(name, SKIP_DIRS) || one_of(name, TOOLCHAIN_DIRS)
}

fn under_name_skipped_dir(rel: &[u8]) -> bool {
    let mut d = parent(rel);
    while !d.is_empty() {
        let (up, name) = (parent(d), last(d));
        if name_skipped(name)
            || (name == b"worktrees" && (up == b".claude" || up.ends_with(b"/.claude")))
        {
            return true;
        }
        d = up;
    }
    false
}

fn parent(p: &[u8]) -> &[u8] {
    p.iter()
        .rposition(|&b| b == b'/')
        .map_or(&b""[..], |i| &p[..i])
}

fn last(p: &[u8]) -> &[u8] {
    p.iter()
        .rposition(|&b| b == b'/')
        .map_or(p, |i| &p[i + 1..])
}

// ponytail: names, globs, directory rules, anchored paths and negation only, not git's full .gitignore grammar.
#[derive(Debug, PartialEq)]
pub struct IgnoreRule {
    pattern: Vec<u8>,
    negate: bool,
    dir_only: bool,
    anchored: bool,
}

pub fn load_root_gitignore(root: &Path) -> Vec<IgnoreRule> {
    let Ok(data) = read_source_file(&root.join(".gitignore")) else {
        return Vec::new();
    };
    let data = data.strip_prefix("\u{FEFF}".as_bytes()).unwrap_or(&data);
    let mut rules = Vec::new();
    for line in data.split(|&b| b == b'\n') {
        let mut line = go_trim_space(line);
        if line.is_empty() || line.starts_with(b"#") {
            continue;
        }
        let negate = line.starts_with(b"!");
        if negate {
            line = &line[1..];
        }
        let dir_only = line.ends_with(b"/");
        if dir_only {
            line = &line[..line.len() - 1];
        }
        let anchored = line.contains(&b'/');
        let line = line.strip_prefix(b"/").unwrap_or(line);
        if line.is_empty() || !glob::valid(line) {
            continue;
        }
        rules.push(IgnoreRule {
            pattern: line.to_vec(),
            negate,
            dir_only,
            anchored,
        });
    }
    rules
}

/// The root's .gitignore, when git itself can't say what it ignores.
pub fn ignore_rules(root: &Path, git: &Status) -> Vec<IgnoreRule> {
    match git {
        Status::Inside { .. } => Vec::new(),
        _ => load_root_gitignore(root),
    }
}

pub fn gitignored(rules: &[IgnoreRule], rel: &[u8], is_dir: bool) -> bool {
    let mut ignored = false;
    for r in rules {
        if r.dir_only && !is_dir {
            continue;
        }
        let name = if r.anchored { rel } else { last(rel) };
        if glob::matches(&r.pattern, name) {
            ignored = !r.negate;
        }
    }
    ignored
}

/// Whether the scan stays out of the directory `rel`, whose name is the last
/// part of `path`.
pub fn dir_skipped(git: &Status, rules: &[IgnoreRule], path: &[u8], rel: &[u8]) -> bool {
    let name = last(path);
    if name == b".git" {
        return true;
    }
    let agent_worktrees = name == b"worktrees" && last(parent(path)) == b".claude";
    match git {
        Status::Inside { .. } if git.tracks_under(rel) => false,
        Status::Inside { .. } => git.ignores_dir(rel) || name_skipped(name) || agent_worktrees,
        _ => name_skipped(name) || agent_worktrees || gitignored(rules, rel, true),
    }
}

/// How git sees a file, or None when it cannot be committed and is not read.
pub fn file_state(git: &Status, rules: &[IgnoreRule], rel: &[u8]) -> Option<State> {
    match git {
        Status::Inside { .. } if git.is_tracked(rel) => Some(State::Tracked),
        Status::Inside { .. } => {
            let skipped = git.ignores_file(rel) || under_name_skipped_dir(rel);
            (!skipped).then_some(State::Committable)
        }
        _ => {
            let skipped = gitignored(rules, rel, false) || rel.ends_with(b".local");
            (!skipped).then_some(State::Unknown)
        }
    }
}

pub fn run(ctx: &Context) -> CheckResult {
    check(ctx, &git::status(ctx.root))
}

pub fn check(ctx: &Context, git: &Status) -> CheckResult {
    let ignore_rules = ignore_rules(ctx.root, git);
    let allowlist = match ctx.config.checks.secrets.block() {
        Some(c) => &c.allowlist[..],
        None => &[],
    };
    let allowlist: Vec<(Vec<u8>, &[u8])> = allowlist
        .iter()
        .filter(|e| !e.path.is_empty())
        .map(|e| (fsutil::to_slash(e.path.to_vec()), &e.fingerprint[..]))
        .collect();
    let mut w = Walk {
        root_path: clean(ctx.root),
        git,
        ignore_rules: &ignore_rules,
        allowlist: &allowlist,
        rules: Rules::new(),
        coverage: FileCoverage {
            size_limit: MAX_FILE_SIZE as usize,
            ..Default::default()
        },
        skipped_source: Vec::new(),
        found: Found::default(),
    };
    match fs::symlink_metadata(ctx.root) {
        Err(_) => w.unreadable(b".", "unreadable path"),
        Ok(m) if m.is_dir() => w.dir(ctx.root, b"."),
        Ok(_) => {}
    }
    result(w, git)
}

#[derive(Default)]
struct Found {
    total: usize,
    browser: usize,
    example: usize,
    shown: Vec<Vec<u8>>,
    ids: BTreeSet<Vec<u8>>,
}

struct Walk<'a> {
    root_path: Vec<u8>,
    git: &'a Status,
    ignore_rules: &'a [IgnoreRule],
    allowlist: &'a [(Vec<u8>, &'a [u8])],
    rules: Rules,
    coverage: FileCoverage,
    skipped_source: Vec<Vec<u8>>,
    found: Found,
}

fn clean(root: &Path) -> Vec<u8> {
    let (mut lead, mut parts): (Vec<u8>, Vec<&[u8]>) = (Vec::new(), Vec::new());
    for c in root.components() {
        match c {
            Component::Prefix(p) => {
                lead.extend(fsutil::to_slash(p.as_os_str().as_encoded_bytes().to_vec()))
            }
            Component::RootDir => lead.push(b'/'),
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(&p) if p != b".." => {
                    parts.pop();
                }
                _ if lead.ends_with(b"/") => {}
                _ => parts.push(b".."),
            },
            Component::Normal(n) => parts.push(n.as_encoded_bytes()),
        }
    }
    let joined = parts.join(&b'/');
    match (lead.is_empty(), joined.is_empty()) {
        (true, true) => b".".to_vec(),
        _ => [lead, joined].concat(),
    }
}

impl Walk<'_> {
    fn path(&self, rel: &[u8]) -> Vec<u8> {
        match (&self.root_path[..], rel) {
            (_, b".") => self.root_path.clone(),
            (b".", _) => rel.to_vec(),
            (root, _) if root.ends_with(b"/") => [root, rel].concat(),
            (root, _) => [root, b"/", rel].concat(),
        }
    }

    fn unreadable(&mut self, rel: &[u8], reason: &str) {
        self.coverage.unreadable += 1;
        self.coverage.example(rel, reason);
    }

    fn dir_skipped(&self, rel: &[u8]) -> bool {
        dir_skipped(self.git, self.ignore_rules, &self.path(rel), rel)
    }

    fn dir(&mut self, full: &Path, rel: &[u8]) {
        let skipped = self.dir_skipped(rel);
        if rel != b"." && skipped {
            return;
        }
        let entries: Result<Vec<_>, _> = fs::read_dir(full).and_then(|rd| rd.collect());
        let Ok(mut entries) = entries else {
            if !skipped {
                self.unreadable(rel, "unreadable path");
            }
            return;
        };
        entries.sort_by(|a, b| {
            a.file_name()
                .as_encoded_bytes()
                .cmp(b.file_name().as_encoded_bytes())
        });
        for e in entries {
            if cancel::requested() {
                return;
            }
            let name = e.file_name();
            let name = name.as_encoded_bytes();
            let child_rel = match rel {
                b"." => name.to_vec(),
                _ => [rel, b"/", name].concat(),
            };
            let child_rel = fsutil::to_slash(child_rel);
            match e.file_type() {
                Ok(t) if t.is_dir() => self.dir(&e.path(), &child_rel),
                Ok(t) if t.is_file() => self.file(&e, name, &child_rel),
                Ok(_) => {}
                Err(_) => self.unreadable(&child_rel, "unreadable path"),
            }
        }
    }

    fn file(&mut self, e: &fs::DirEntry, name: &[u8], rel: &[u8]) {
        let lockfile = ext(name) == b".lock";
        if !in_scope(name) && !lockfile {
            return;
        }
        let Some(state) = file_state(self.git, self.ignore_rules, rel) else {
            return;
        };
        if lockfile {
            self.coverage.excluded_lockfiles += 1;
            return self
                .coverage
                .example(rel, ".lock files are outside the secret scan");
        }
        let size = match e.metadata() {
            Ok(m) => m.len(),
            Err(_) => return self.unreadable(rel, "unreadable path"),
        };
        if size > MAX_FILE_SIZE {
            self.coverage.oversized += 1;
            self.coverage.example(rel, "over file size limit");
            if state == State::Tracked && oversized_needs_scan(name) {
                self.skipped_source.push(rel.to_vec());
            }
            return;
        }
        if cancel::requested() {
            return;
        }
        let content = match fsutil::read_file(&e.path(), MAX_FILE_SIZE) {
            Ok(c) => c,
            Err(_) => return self.unreadable(rel, "incomplete read"),
        };
        self.coverage.scanned += 1;
        let hits = find_secrets(&self.rules, &content, name, &[b"/", rel].concat());
        let example = is_example_file(name);
        let mut names: HashMap<String, HashSet<String>> = HashMap::new();
        for hit in hits {
            if allowlisted(self.allowlist, rel, &hit.fingerprint) {
                continue;
            }
            let found = &mut self.found;
            found.total += 1;
            if hit.browser {
                found.browser += 1;
            } else if example {
                found.example += 1;
            }
            // Two passwords for one database share a name, so they are counted.
            let keys = names.entry(hit.name.clone()).or_default();
            if keys.insert(hit.fingerprint) {
                let id = match keys.len() {
                    1 => format!(": {}", hit.name),
                    n => format!(": {} #{n}", hit.name),
                };
                found.ids.insert([rel, id.as_bytes()].concat());
            }
            if found.shown.len() < SHOWN {
                let place = format!(":{} ({}){}", hit.line, hit.label, state.tag());
                found.shown.push([rel, place.as_bytes()].concat());
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Tracked,
    Committable,
    Unknown,
}

impl State {
    fn tag(self) -> &'static str {
        match self {
            State::Tracked => " [tracked by git]",
            State::Committable => " [not gitignored]",
            State::Unknown => "",
        }
    }
}

/// `entries` holds each allowlist path in slash form with its fingerprint;
/// the cheap fingerprint test runs before the glob.
fn allowlisted(entries: &[(Vec<u8>, &[u8])], rel: &[u8], fingerprint: &str) -> bool {
    entries.iter().any(|(path, want)| {
        (want.is_empty() || *want == fingerprint.as_bytes()) && glob::matches(path, rel)
    })
}

fn result(w: Walk, git: &Status) -> CheckResult {
    let Walk {
        coverage,
        skipped_source,
        found,
        ..
    } = w;
    let mut summary = format!("Scanned {} files", coverage.scanned);
    if !skipped_source.is_empty() {
        let names: Vec<String> = skipped_source
            .iter()
            .take(3)
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect();
        summary += &format!(
            ", {} tracked file(s) over {}MB not scanned ({})",
            skipped_source.len(),
            MAX_FILE_SIZE >> 20,
            names.join(", ")
        );
    }
    if coverage.oversized > skipped_source.len() {
        summary += &format!(
            ", {} other file(s) over 2 MiB excluded",
            coverage.oversized - skipped_source.len()
        );
    }
    if coverage.excluded_lockfiles > 0 {
        summary += &format!(", {} .lock file(s) excluded", coverage.excluded_lockfiles);
    }
    if coverage.unreadable > 0 {
        summary += &format!(", {} files could not be read", coverage.unreadable);
    }
    if let Status::Failed(why) = git {
        summary += &format!(", {why} so committed files could not be told from ignored ones");
    }
    let incomplete =
        coverage.unreadable > 0 || !skipped_source.is_empty() || matches!(git, Status::Failed(_));
    let mut r = CheckResult {
        details: Vec::new(),
        id: ID,
        title: TITLE,
        passed: false,
        skipped: false,
        inconclusive: incomplete,
        severity: Severity::Error,
        message: String::new(),
        live_probe: None,
        evidence_level: None,
        file_coverage: Some(coverage),
        finding_ids: Vec::new(),
        suggestions: Vec::new(),
    };
    if found.total == 0 {
        if incomplete {
            r.severity = Severity::Warn;
            r.message = format!("Secret scan incomplete: {summary}");
        } else {
            r.passed = true;
            r.severity = Severity::Info;
            let clean = match git {
                Status::Inside { .. } => "No secrets detected in committable files",
                _ => "No secrets detected",
            };
            r.message = format!("{clean}. {summary}");
        }
        return r;
    }
    let mut shown = found.shown;
    if found.total > SHOWN {
        if let Some(last) = shown.last_mut() {
            last.extend_from_slice(format!(" (and {} more)", found.total - SHOWN).as_bytes());
        }
    }
    let mut message = format!("Potential secrets found in {} place(s)", found.total);
    let mut advice = vec![
        "Remove secrets from source code",
        "Use environment variables instead",
        "Add sensitive files to .gitignore",
        "Consider using git-crypt or similar for encrypted secrets",
    ];
    if found.browser == found.total {
        r.severity = Severity::Warn;
        message = format!(
            "Browser-side Google API key(s) in {} place(s), check they are restricted by HTTP referrer",
            found.total
        );
    } else if found.browser + found.example == found.total {
        r.severity = Severity::Warn;
        message = format!(
            "Key-shaped values in example files in {} place(s), check they are placeholders and not real keys",
            found.total
        );
        advice = vec![
            "Replace real values in example files with obvious placeholders (your_key_here)",
            "If a real key was committed, rotate it",
        ];
    }
    r.message = format!("{message} ({summary})");
    r.finding_ids = found.ids.into_iter().map(GoString::from).collect();
    r.suggestions = shown.into_iter().map(GoString::from).collect();
    r.suggestions.extend(advice.into_iter().map(GoString::from));
    r
}
