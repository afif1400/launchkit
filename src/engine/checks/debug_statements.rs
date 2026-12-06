//! debug_statements.go: the patterns, file filters, walk, dev-guard scanner
//! and code-example detection.

use super::{CheckResult, Context, FileCoverage, Severity};
use crate::engine::text::{
    contains, go_lower, go_re, mask_code_strings, trim_left_blank, trim_space, CommentRes,
};
use crate::engine::walk::{self, looks_bundled, read_source_file, Policy};
use crate::engine::GoString;
use crate::engine::{fsutil, glob};
use regex::bytes::Regex;
use std::fs;
use std::path::Path;

pub const MAX_DEBUG_FILE_BYTES: u64 = 500 * 1024;

pub struct Pattern {
    re: Regex,
    exclude: Option<Regex>,
    pub description: &'static str,
    extensions: &'static [&'static str],
}

const JS: &[&str] = &[
    ".js",
    ".jsx",
    ".ts",
    ".tsx",
    ".mjs",
    ".cjs",
    ".vue",
    ".svelte",
    ".html",
    ".htm",
    ".twig",
    ".blade.php",
    ".erb",
    ".ejs",
    ".hbs",
    ".njk",
    ".astro",
];
const RUBY: &[&str] = &[".rb", ".erb", ".rake"];
const PHP: &[&str] = &[
    ".php",
    ".blade.php",
    ".module",
    ".inc",
    ".theme",
    ".install",
    ".profile",
];
const PY: &[&str] = &[".py"];
const GO: &[&str] = &[".go"];
const RUST: &[&str] = &[".rs"];
const JVM: &[&str] = &[".java", ".kt"];
const ELIXIR: &[&str] = &[".ex", ".exs"];
const TWIG: &[&str] = &[".twig"];

const DEBUGGER_STATEMENT: &str = r"(?:^|[;{}])\s*debugger\s*(?:;|\}|$|\s+(?:if|unless)\b)";

fn patterns() -> Vec<Pattern> {
    let p = |re: &str, description, extensions| Pattern {
        re: go_re(re),
        exclude: None,
        description,
        extensions,
    };
    let mut print_r = p(r"\bprint_r\s*\(", "print_r()", PHP);
    print_r.exclude = Some(go_re(r"(?i)\bprint_r\s*\([^;]*,\s*true\s*\)"));
    vec![
        p(
            r"\bconsole\.(log|debug|info|trace|dir|table)\s*\(",
            "console.log",
            JS,
        ),
        p(DEBUGGER_STATEMENT, "debugger", JS),
        p(r"\bbinding\.pry\b", "binding.pry", RUBY),
        p(r"\bbyebug\b", "byebug", RUBY),
        p(r"\bbinding\.irb\b", "binding.irb", RUBY),
        p(DEBUGGER_STATEMENT, "debugger", RUBY),
        p(
            r"(?:^|[^\w.@$:])pp[ \t]+[^\s=.,|&?:)\]}+\-*/%<>]",
            "pp (pretty print)",
            RUBY,
        ),
        p(r"(?:^|[^\w:>.$])dd\s*\(", "dd()", PHP),
        p(r"(?:^|[^\w:>.$])dump\s*\(", "dump()", PHP),
        p(r"\bvar_dump\s*\(", "var_dump()", PHP),
        print_r,
        p(r"(?:^|[^\w:>.$])d(?:pm|sm|vm|pr)\s*\(", "dpm()", PHP),
        p(r"(?:^|[^\w:>.$])k(?:int|sm)\s*\(", "kint()", PHP),
        p(r"\bray\s*\(", "ray() - Spatie Ray debugger", PHP),
        p(r"\bbreakpoint\s*\(\s*\)", "breakpoint()", PY),
        p(r"\bpdb\.set_trace\s*\(", "pdb.set_trace()", PY),
        p(r"\bipdb\.set_trace\s*\(", "ipdb.set_trace()", PY),
        p(r"\bimport\s+pdb\b", "import pdb", PY),
        p(r"\bimport\s+ipdb\b", "import ipdb", PY),
        p(
            r#"\bfmt\.Print(ln|f)?\s*\([^)]*"DEBUG"#,
            "fmt.Print with DEBUG",
            GO,
        ),
        p(r"\bspew\.Dump\s*\(", "spew.Dump()", GO),
        p(r"\bdbg!\s*\(", "dbg!()", RUST),
        p(r"\btodo!\s*\(", "todo!()", RUST),
        p(r"\bunimplemented!\s*\(", "unimplemented!()", RUST),
        p(
            r"\bSystem\.out\.print(ln)?\s*\(",
            "System.out.println()",
            JVM,
        ),
        p(r"\bIO\.inspect\b", "IO.inspect()", ELIXIR),
        p(r"(?:^|[^\w.!])dbg\s*\(|\|>\s*dbg\b", "dbg()", ELIXIR),
        p(r"\bIEx\.pry\b", "IEx.pry", ELIXIR),
        p(r"\{\{\s*(?:dump|kint)\s*\(", "{{ dump() }}", TWIG),
        p(r"\{%\s*dump\s*", "{% dump %}", TWIG),
    ]
}

const SKIP_INFIXES: &[&str] = &[
    ".min.js",
    ".bundle.js",
    ".config.js",
    ".config.ts",
    ".test.",
    ".spec.",
    ".stories.",
    "_test.go",
    "_test.rb",
    "_spec.rb",
    "_test.py",
    "_test.exs",
];
const SKIP_PREFIXES: &[&str] = &[
    "webpack.config",
    "vite.config",
    "gulpfile",
    "gruntfile",
    "jest.config",
    "vitest.config",
    "tailwind.config",
    "postcss.config",
    "eslint",
    "eslintrc",
    "prettier",
    "prettierrc",
    "test_",
    "conftest.py",
    "alpine",
    "jquery",
    "lodash",
    "underscore",
    "react.",
    "react-dom",
    "vue.",
    "angular",
    "ember",
    "backbone",
    "moment",
    "axios",
    "d3.",
    "chart.",
    "three.",
    "gsap",
    "anime.",
    "htmx",
    "hyperscript",
    "turbo",
    "stimulus",
];

/// debugSkipFile, on a lowercased file name.
pub fn skip_file_name(name: &[u8]) -> bool {
    if SKIP_INFIXES.iter().any(|s| contains(name, s.as_bytes())) {
        return true;
    }
    let start = name.iter().position(|&b| b != b'.').unwrap_or(name.len());
    let name = &name[start..];
    SKIP_PREFIXES.iter().any(|p| {
        let p = p.as_bytes();
        if !name.starts_with(p) {
            return false;
        }
        let rest = &name[p.len()..];
        p.ends_with(b".") || p.ends_with(b"_") || rest.is_empty() || b".-_".contains(&rest[0])
    })
}

/// debugFileExt: ".blade.php", or the lowercased filepath.Ext.
pub fn file_ext(name: &[u8]) -> Vec<u8> {
    if name.ends_with(b".blade.php") {
        return b".blade.php".to_vec();
    }
    match name.iter().rposition(|&b| b == b'.') {
        Some(i) => go_lower(&name[i..]),
        None => Vec::new(),
    }
}

fn is_ext(ext: &[u8], set: &[&str]) -> bool {
    set.iter().any(|s| s.as_bytes() == ext)
}
const HASH_COMMENT_EXTS: &[&str] = &[".rb", ".rake", ".py", ".ex", ".exs"];
const HEREDOC_EXTS: &[&str] = &[
    ".rb",
    ".rake",
    ".erb",
    ".php",
    ".blade.php",
    ".module",
    ".inc",
    ".theme",
    ".install",
    ".profile",
];
const BUNDLE_EXTS: &[&str] = &[".js", ".mjs", ".cjs"];

fn hash_comment_start(masked: &[u8]) -> Option<usize> {
    (0..masked.len())
        .find(|&i| masked[i] == b'#' && (i == 0 || masked[i - 1] == b' ' || masked[i - 1] == b'\t'))
}

/// Every compiled regex the check uses, built once.
pub struct Res {
    patterns: Vec<Pattern>,
    comments: CommentRes,
    inline_code_span: Regex,
    guard_keyword: Regex,
    python_colon: Regex,
    cfg_attr: Regex,
    trailing_guard: Regex,
    twig_tag: Regex,
    erb_tag: Regex,
    erb_do: Regex,
    mustache_tag: Regex,
    svelte_tag: Regex,
    blade_tag: Regex,
    env_comparison: Regex,
    env_call: Regex,
    rails_env: Regex,
    hugo_server: Regex,
    dev_ident: Regex,
    prod_ident: Regex,
    disjunction: Regex,
    dev_env_values: Regex,
    heredoc_start: Regex,
    html_code_open: Regex,
    html_code_close: Regex,
}

impl Res {
    pub fn new() -> Self {
        Res {
            patterns: patterns(),
            comments: CommentRes::new(),
            inline_code_span: go_re(r"(?i)<(code|pre)\b[^>]*>.*?</(?:code|pre)>"),
            guard_keyword: go_re(r"^(else\s*if|elseif|elif|elsif|if|unless|else)\b"),
            python_colon: go_re(r"^(.*?[^\s:]):(?:\s|$)"),
            cfg_attr: go_re(r"^#\[cfg\("),
            trailing_guard: go_re(r"\s(if|unless)\s+(.+)$"),
            twig_tag: go_re(r"^\{%-?\s*(if|elseif|elif|else|endif|unless|endunless)\b(.*?)-?%\}"),
            erb_tag: go_re(r"^<%[-=]?\s*(if|unless|elsif|else|end)\b([^{}%]*?)-?%>"),
            erb_do: go_re(r"^<%[-=]?[^{}%]*\bdo\b\s*(?:\|[^|%]*\|)?\s*-?%>"),
            mustache_tag: go_re(
                r"^\{\{[-~]?\s*(#if|#unless|/if|/unless|if|else\s+if|else|end|range|with|define|block)\b(.*?)[-~]?\}\}",
            ),
            svelte_tag: go_re(r"^\{(#if|:else\s+if|:else|/if)\b(.*?)\}"),
            blade_tag: go_re(
                r"^@(if|elseif|unless|env|production|else|endif|endunless|endenv|endproduction)\b",
            ),
            env_comparison: go_re(
                r#"(?i)(===?|!==?|<>|\beq\b|\bne\b)\s*(?:['"]|:)(development|dev|local|debug|testing|test|production|prod|staging|live)\b"#,
            ),
            env_call: go_re(
                r#"(?i)\b(?:environment|env)\s*\(\s*\[?\s*['"](development|dev|local|testing|test|production|prod|staging|live)\b"#,
            ),
            rails_env: go_re(r"(?i)\brails\.env\.(development|local|test|production|staging)\?"),
            hugo_server: go_re(r"(?:\.Site|\bhugo)\.IsServer\b"),
            dev_ident: go_re(
                r"(?i)\b(?:is_?dev(?:elopment)?(?:_?mode)?|is_?debug(?:_?mode)?|is_?local|in_?development|dev_?mode|debug_?mode|dev|debug|__dev__|\w+_debug|debug_\w+)\b",
            ),
            prod_ident: go_re(
                r"(?i)\b(?:is_?prod(?:uction)?|in_?production|prod|production|__prod__)\b",
            ),
            disjunction: go_re(r"(?i)\|\||\bor\b"),
            dev_env_values: go_re(r"(?i)^(?:development|dev|local|debug|testing|test)$"),
            heredoc_start: go_re(r#"<<[<~-]?['"]?([A-Z_][A-Z0-9_]*)"#),
            html_code_open: go_re(r"<(?:pre|code|PRE|CODE)(?:\s[^>]*)?>"),
            html_code_close: go_re(r"</(?:pre|code|PRE|CODE)>"),
        }
    }
}

/// DebugStatementsCheck.Run.
pub fn run(ctx: &Context) -> CheckResult {
    let Scan {
        findings,
        count,
        coverage,
    } = scan(&Res::new(), ctx.root, &ctx.config.ignore, SHOWN);
    let mut result = CheckResult {
        id: "debug_statements",
        title: "Debug statements",
        passed: true,
        skipped: false,
        inconclusive: false,
        severity: Severity::Info,
        message: "No debug statements found".into(),
        file_coverage: None,
        suggestions: Vec::new(),
    };
    if count > 0 {
        result.passed = false;
        result.severity = Severity::Warn;
        result.message = format!("Found {count} debug statement(s)");
        result.suggestions = findings;
        if count > SHOWN {
            result
                .suggestions
                .push(format!("... and {} more", count - SHOWN).into());
        }
    }
    let partial = coverage.oversized + coverage.unreadable;
    if partial + coverage.bundled > 0 {
        if result.passed {
            result.passed = false;
            result.inconclusive = true;
            result.severity = Severity::Warn;
            result.message = "Debug scan incomplete".into();
        }
        if partial > 0 {
            result.message += &format!(
                ". Partial coverage: {} file(s) over {} KiB, {} unreadable path(s)",
                coverage.oversized,
                coverage.size_limit / 1024,
                coverage.unreadable
            );
        }
    }
    result.message += &format!(". Scanned {} source file(s)", coverage.scanned);
    if coverage.bundled > 0 {
        result.message += &format!(", excluded {} suspected bundle(s)", coverage.bundled);
    }
    result.file_coverage = Some(coverage);
    result
}

/// The findings the report names; the rest are only counted.
const SHOWN: usize = 5;

/// Go keeps every finding's text; this keeps the first `keep` and counts
/// all, so a repository full of debug statements stays small in memory.
#[derive(Default)]
pub struct Scan {
    pub findings: Vec<GoString>,
    pub count: usize,
    pub coverage: FileCoverage,
}

/// scanForDebugStatementsCtx, without the cancellation context.
pub fn scan(res: &Res, root: &Path, ignore: &[GoString], keep: usize) -> Scan {
    let ignore: Vec<Vec<u8>> = ignore
        .iter()
        .map(|g| fsutil::to_slash(g.to_vec()))
        .collect();
    let mut w = Walker {
        res,
        policy: Policy {
            root,
            tracked: walk::load_tracked(root),
        },
        ignore: &ignore,
        keep,
        scan: Scan {
            coverage: FileCoverage {
                size_limit: MAX_DEBUG_FILE_BYTES as usize,
                ..Default::default()
            },
            ..Default::default()
        },
    };
    match fs::symlink_metadata(root) {
        Err(_) => w.unreadable(root, "unreadable path"),
        Ok(m) if m.is_dir() => w.dir(root),
        Ok(m) => w.file(
            root,
            root.file_name().map_or(&b""[..], |n| n.as_encoded_bytes()),
            m.file_type().is_file(),
        ),
    }
    w.scan
}

struct Walker<'a> {
    res: &'a Res,
    policy: Policy<'a>,
    ignore: &'a [Vec<u8>],
    keep: usize,
    scan: Scan,
}

impl Walker<'_> {
    fn unreadable(&mut self, path: &Path, reason: &str) {
        self.scan.coverage.unreadable += 1;
        let rel = self.policy.rel(path);
        self.scan.coverage.example(&rel, reason);
    }

    /// filepath.WalkDir's visit of one directory: entries in byte order of
    /// their names; a directory that cannot be listed is counted and skipped.
    fn dir(&mut self, path: &Path) {
        if path != self.policy.root && self.policy.skip_dir(path) {
            return;
        }
        let entries: Result<Vec<_>, _> = match fs::read_dir(path) {
            Ok(rd) => rd.collect(),
            Err(e) => Err(e),
        };
        let mut entries = match entries {
            Ok(e) => e,
            Err(_) => return self.unreadable(path, "unreadable path"),
        };
        entries.sort_by(|a, b| {
            a.file_name()
                .as_encoded_bytes()
                .cmp(b.file_name().as_encoded_bytes())
        });
        for e in entries {
            let child = e.path();
            let ft = e.file_type();
            match ft {
                Ok(ft) if ft.is_dir() => self.dir(&child),
                Ok(ft) => self.file(&child, e.file_name().as_encoded_bytes(), ft.is_file()),
                Err(_) => self.file(&child, e.file_name().as_encoded_bytes(), false),
            }
        }
    }

    fn file(&mut self, path: &Path, name: &[u8], regular: bool) {
        // Symlinks, devices and pipes are never read.
        if !regular {
            return;
        }
        let ext = file_ext(name);
        let patterns: Vec<&Pattern> = self
            .res
            .patterns
            .iter()
            .filter(|p| p.extensions.iter().any(|e| e.as_bytes() == ext))
            .collect();
        if patterns.is_empty() || skip_file_name(&go_lower(name)) || self.policy.skip_file(path) {
            return;
        }
        let rel = self.policy.rel(path);
        if self.ignore.iter().any(|g| glob::matches(g, &rel)) {
            return;
        }
        let cov = &mut self.scan.coverage;
        let size = match fs::symlink_metadata(path) {
            Ok(m) => m.len(),
            Err(_) => {
                cov.unreadable += 1;
                return cov.example(&rel, "unreadable metadata");
            }
        };
        if size > MAX_DEBUG_FILE_BYTES {
            cov.oversized += 1;
            return cov.example(&rel, "over file size limit");
        }
        let content = match read_source_file(path) {
            Ok(c) => c,
            Err(_) => {
                cov.unreadable += 1;
                return cov.example(&rel, "read failed");
            }
        };
        if is_ext(&ext, BUNDLE_EXTS) && looks_bundled(&content) {
            cov.bundled += 1;
            return cov.example(&rel, "suspected bundle (long source line)");
        }
        cov.scanned += 1;
        for (line, description) in findings_in_file(self.res, &ext, &content, &patterns) {
            self.scan.count += 1;
            if self.scan.findings.len() < self.keep {
                let place = format!(":{line} - {description}");
                self.scan
                    .findings
                    .push([&rel, place.as_bytes()].concat().into());
            }
        }
    }
}

/// debugFindingsInFile: the line number and description of each finding.
pub fn findings_in_file(
    res: &Res,
    ext: &[u8],
    content: &[u8],
    patterns: &[&Pattern],
) -> Vec<(usize, &'static str)> {
    let mut findings = Vec::new();
    let blanked = res.comments.blank_block_comments(content);
    let lines: Vec<&[u8]> = blanked.split(|&b| b == b'\n').collect();
    let mut guard = Guard::default();
    let mut replayed = 0;
    let hash_comments = is_ext(ext, HASH_COMMENT_EXTS);
    let heredocs = is_ext(ext, HEREDOC_EXTS);

    for (line_num, &raw) in lines.iter().enumerate() {
        let t = trim_space(raw);
        if t.is_empty()
            || [&b"//"[..], b"#", b"*", b"/*", b"{#", b"<!--"]
                .iter()
                .any(|p| t.starts_with(p))
        {
            continue;
        }
        let stripped = res.comments.strip_code_comments(raw);
        let mut line = res
            .inline_code_span
            .replace_all(&stripped, &b""[..])
            .into_owned();
        let mut code = mask_code_strings(&line);
        if hash_comments {
            if let Some(i) = hash_comment_start(&code) {
                line.truncate(i);
                code.truncate(i);
            }
        }
        for p in patterns {
            let match_line =
                if p.description.starts_with("fmt.Print") && contains(&code, b"fmt.Print") {
                    &line
                } else {
                    &code
                };
            let Some(m) = p.re.find(match_line) else {
                continue;
            };
            if p.exclude.as_ref().is_some_and(|ex| ex.is_match(&line)) {
                continue;
            }
            while replayed < line_num {
                guard.line(res, lines[replayed], None);
                replayed += 1;
            }
            if guard.statement(res, lines[line_num], m.start())
                || in_code_example(res, &lines, line_num, heredocs)
            {
                continue;
            }
            findings.push((line_num + 1, p.description));
        }
    }
    findings
}

#[derive(Debug)]
struct Frame {
    kind: String,
    dev: bool,
}

/// A change `line` made while the guard keeps an undo log.
#[derive(Debug)]
enum Undo {
    Push,
    Remove(usize, Frame),
    SetDev(usize, bool),
    PopIndent((usize, bool)),
}

/// devGuardScanner. Go clones it for each statement; here a statement's
/// line runs on the guard itself with an undo log, so a file deep in
/// frames does not copy them per statement. `dev_frames` and `dev_indents`
/// count the dev entries, for the same reason.
#[derive(Default, Debug)]
pub struct Guard {
    frames: Vec<Frame>,
    indents: Vec<(usize, bool)>,
    pending: bool,
    sticky: bool,
    dev_frames: usize,
    dev_indents: usize,
    undo: Option<Vec<Undo>>,
}

fn is_ident_byte(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphanumeric()
}

fn is_word_start(code: &[u8], j: usize) -> bool {
    if !code[j].is_ascii_lowercase() {
        return false;
    }
    j == 0
        || (!is_ident_byte(code[j - 1])
            && code[j - 1] != b'.'
            && code[j - 1] != b'$'
            && code[j - 1] != b'@')
}

fn matching_paren(code: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (i, &c) in code.iter().enumerate().skip(open) {
        match c {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Go's s[lo:hi], including its panic when lo > hi (runOneCheck turns that
/// panic into the check's result).
fn go_slice(s: &[u8], lo: usize, hi: usize) -> &[u8] {
    if lo > hi {
        panic!("runtime error: slice bounds out of range [{lo}:{hi}]");
    }
    &s[lo..hi]
}

impl Guard {
    fn log(&mut self, u: Undo) {
        if let Some(log) = &mut self.undo {
            log.push(u);
        }
    }

    fn push(&mut self, kind: String, dev: bool) {
        self.dev_frames += usize::from(dev);
        self.frames.push(Frame { kind, dev });
        self.log(Undo::Push);
    }

    fn pop(&mut self, matches: impl Fn(&str) -> bool) {
        if let Some(i) = self.frames.iter().rposition(|f| matches(&f.kind)) {
            let f = self.frames.remove(i);
            self.dev_frames -= usize::from(f.dev);
            self.log(Undo::Remove(i, f));
        }
    }

    /// Sets the dev flag of the innermost frame of `family`.
    fn set_innermost(&mut self, family: &str, dev: bool) {
        let prefix = format!("{family}:");
        if let Some(i) = self
            .frames
            .iter()
            .rposition(|f| f.kind.starts_with(&prefix))
        {
            let old = std::mem::replace(&mut self.frames[i].dev, dev);
            self.dev_frames = self.dev_frames + usize::from(dev) - usize::from(old);
            self.log(Undo::SetDev(i, old));
        }
    }

    /// Whether the statement at `position` of `raw_line` is guarded, leaving
    /// the guard as it was.
    pub fn statement(&mut self, res: &Res, raw_line: &[u8], position: usize) -> bool {
        let (pending, sticky) = (self.pending, self.sticky);
        self.undo = Some(Vec::new());
        let guarded = self.line(res, raw_line, Some(position));
        for u in self.undo.take().unwrap().into_iter().rev() {
            match u {
                Undo::Push => {
                    let f = self.frames.pop().unwrap();
                    self.dev_frames -= usize::from(f.dev);
                }
                Undo::Remove(i, f) => {
                    self.dev_frames += usize::from(f.dev);
                    self.frames.insert(i, f);
                }
                Undo::SetDev(i, old) => {
                    let dev = std::mem::replace(&mut self.frames[i].dev, old);
                    self.dev_frames = self.dev_frames + usize::from(old) - usize::from(dev);
                }
                Undo::PopIndent(f) => {
                    self.dev_indents += usize::from(f.1);
                    self.indents.push(f);
                }
            }
        }
        (self.pending, self.sticky) = (pending, sticky);
        guarded
    }

    /// devGuardScanner.line. With a position it is the statement's own line
    /// and reports whether the statement there is guarded.
    pub fn line(&mut self, res: &Res, raw_line: &[u8], position: Option<usize>) -> bool {
        let raw = res.comments.strip_code_comments(raw_line);
        let code = mask_code_strings(&raw);
        let target = position.is_some();
        if trim_space(&code).is_empty() && !target {
            return false;
        }
        let indent = code.len() - trim_left_blank(&code).len();
        while self.indents.last().is_some_and(|f| f.0 >= indent) {
            let f = self.indents.pop().unwrap();
            self.dev_indents -= usize::from(f.1);
            self.log(Undo::PopIndent(f));
        }
        let limit = position.map_or(code.len(), |p| p.min(code.len()));

        let (mut cond_found, mut cond_dev, mut cond_at_start) = (false, false, false);
        let (mut brace_cond, mut inline, mut set_pending) = (false, false, false);
        let mut cond_end: Option<usize> = None;
        let mut j = 0;
        while j < limit {
            let c = code[j];
            if c == b'{' || c == b'<' || c == b'@' {
                let n = self.template_tag(res, &raw, &code, j, limit);
                if n > 0 {
                    j += n;
                    continue;
                }
            }
            if c == b'#' && res.cfg_attr.is_match(&code[j..]) {
                let open = j + "#[cfg".len();
                let end = matching_paren(&code, open).unwrap_or(code.len() - 1);
                if dev_polarity(res, go_slice(&raw, open + 1, end)) > 0 {
                    (self.pending, self.sticky, set_pending) = (true, true, true);
                }
                j = end + 1;
                continue;
            }
            if is_word_start(&code, j) {
                if let Some(m) = res.guard_keyword.captures(&code[j..]) {
                    let kw = m.get(1).unwrap().as_bytes();
                    if kw == b"else" {
                        (brace_cond, inline, self.pending) = (false, false, false);
                        j += kw.len();
                        continue;
                    }
                    let (cond, end) = guard_condition(res, &raw, &code, j + kw.len());
                    let mut p = dev_polarity(res, cond);
                    if kw == b"unless" {
                        p = -p;
                    }
                    (cond_found, cond_dev, brace_cond, inline, cond_end) =
                        (true, p > 0, true, true, Some(end));
                    cond_at_start = j == indent;
                    j = end.max(j + kw.len());
                    continue;
                }
            }
            match c {
                b'{' => {
                    let mut dev = false;
                    if brace_cond {
                        (dev, brace_cond) = (cond_dev, false);
                    } else if self.pending {
                        (dev, self.pending, self.sticky) = (true, false, false);
                    }
                    self.push("{".into(), dev);
                    inline = false;
                }
                b'}' => {
                    self.pop(|k| k == "{");
                    inline = false;
                }
                b';' => (brace_cond, inline, self.pending) = (false, false, false),
                _ => {}
            }
            j += 1;
        }

        if target {
            return self.pending
                || (inline && cond_dev)
                || guarded_operand(res, &raw, &code, limit)
                || trailing_guard(res, &raw, &code, limit)
                || self.dev_frames > 0
                || self.dev_indents > 0;
        }
        if let Some(end) = cond_end {
            if brace_cond && cond_dev && end <= code.len() && trim_space(&code[end..]).is_empty() {
                (self.pending, self.sticky, set_pending) = (true, false, true);
            }
        }
        if !set_pending && !self.sticky {
            self.pending = false;
        }
        if cond_found && cond_at_start && !code.contains(&b'{') {
            self.dev_indents += usize::from(cond_dev);
            self.indents.push((indent, cond_dev));
        }
        false
    }

    /// templateTag: consume a template control tag at code[j..], returning
    /// its length, or 0.
    fn template_tag(
        &mut self,
        res: &Res,
        raw: &[u8],
        code: &[u8],
        j: usize,
        limit: usize,
    ) -> usize {
        let s = &code[j..limit];
        let sub = |re: &Regex| {
            re.captures(s).map(|m| {
                let kw: &[u8] = m.get(1).map_or(b"", |g| &s[g.start()..g.end()]);
                let cond = m
                    .get(2)
                    .map_or(Vec::new(), |g| raw[j + g.start()..j + g.end()].to_vec());
                (m.get(0).unwrap().end(), kw, cond)
            })
        };
        let (family, (mut n, kw, mut cond)) = if let Some(r) = sub(&res.twig_tag) {
            ("twig", r)
        } else if let Some(r) = sub(&res.erb_tag) {
            ("erb", r)
        } else if let Some(r) = sub(&res.erb_do) {
            ("erb", (r.0, &b"do"[..], r.2))
        } else if let Some(r) = sub(&res.mustache_tag) {
            ("mustache", r)
        } else if let Some(r) = sub(&res.svelte_tag) {
            ("svelte", r)
        } else if let Some(r) = (j == 0 || !is_ident_byte(code[j - 1]))
            .then(|| sub(&res.blade_tag))
            .flatten()
        {
            ("blade", r)
        } else {
            return 0;
        };
        if family == "blade" && [&b"if"[..], b"elseif", b"unless", b"env"].contains(&kw) {
            let mut open = j + n;
            while open < code.len() && code[open] == b' ' {
                open += 1;
            }
            if open < limit && code[open] == b'(' {
                if let Some(end) = matching_paren(code, open).filter(|&e| e < limit) {
                    cond = raw[open + 1..end].to_vec();
                    n = end + 1 - j;
                }
            }
        }

        let closing = kw.starts_with(b"/");
        let start = kw
            .iter()
            .position(|b| !b"#/:".contains(b))
            .unwrap_or(kw.len());
        let kw = String::from_utf8_lossy(&kw[start..])
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let kind = |k: &str| format!("{family}:{k}");
        if closing {
            let k = kind(&kw);
            self.pop(|f| f == k);
        } else if kw == "if" || kw == "env" {
            if kw == "env" {
                cond = [&b"environment("[..], &cond, b")"].concat();
            }
            let dev = dev_polarity(res, &cond) > 0;
            self.push(kind(&kw), dev);
        } else if kw == "unless" {
            let dev = dev_polarity(res, &cond) < 0;
            self.push(kind("unless"), dev);
        } else if ["production", "do", "range", "with", "define", "block"].contains(&kw.as_str()) {
            self.push(kind(&kw), false);
        } else if ["elseif", "elif", "elsif", "else if"].contains(&kw.as_str()) {
            let dev = dev_polarity(res, &cond) > 0;
            self.set_innermost(family, dev);
        } else if kw == "else" {
            self.set_innermost(family, false);
        } else if kw == "end" {
            let prefix = format!("{family}:");
            self.pop(|f| f.starts_with(&prefix));
        } else if let Some(rest) = kw.strip_prefix("end") {
            let k = kind(rest);
            self.pop(|f| f == k);
        }
        n
    }
}

/// guardCondition: the condition after a keyword ending at k, and its end.
fn guard_condition<'a>(res: &Res, raw: &'a [u8], code: &[u8], mut k: usize) -> (&'a [u8], usize) {
    while k < code.len() && (code[k] == b' ' || code[k] == b'\t') {
        k += 1;
    }
    if k < code.len() && code[k] == b'(' {
        return match matching_paren(code, k) {
            Some(end) => (&raw[k + 1..end], end + 1),
            None => (&raw[k..], code.len()),
        };
    }
    let end = code[k..]
        .iter()
        .position(|&b| b == b'{' || b == b';')
        .map_or(code.len(), |i| k + i);
    if let Some(m) = res.python_colon.captures(&code[k..end]) {
        return (
            &raw[k..k + m.get(1).unwrap().end()],
            k + m.get(0).unwrap().end(),
        );
    }
    (&raw[k..end], end)
}

/// guardedOperand: code before limit ends in a dev `cond &&`, `cond and`
/// or `cond ?`.
fn guarded_operand(res: &Res, raw: &[u8], code: &[u8], limit: usize) -> bool {
    let mut head = &code[..limit];
    while let Some((&b, rest)) = head.split_last() {
        if b != b' ' && b != b'\t' {
            break;
        }
        head = rest;
    }
    let op = if head.ends_with(b"&&") {
        head.len() - 2
    } else if head.ends_with(b"?") && !head.ends_with(b"??") {
        head.len() - 1
    } else if head.ends_with(b" and") {
        head.len() - 4
    } else {
        return false;
    };
    dev_polarity(res, &raw[operand_start(code, op)..op]) > 0
}

fn operand_start(code: &[u8], end: usize) -> usize {
    let mut depth = 0;
    for i in (0..end).rev() {
        match code[i] {
            b')' | b']' => depth += 1,
            b'(' | b'[' => {
                if depth == 0 {
                    return i + 1;
                }
                depth -= 1;
            }
            b';' | b'{' | b'}' | b',' | b'?' if depth == 0 => return i + 1,
            b':' if depth == 0 && i + 1 < code.len() && code[i + 1] == b' ' => return i + 1,
            b'|' if depth == 0 && i > 0 && code[i - 1] == b'|' => return i + 1,
            b'=' => {
                let prev = if i > 0 { code[i - 1] } else { 0 };
                let next = code.get(i + 1).copied().unwrap_or(0);
                if depth == 0 && next != b'=' && !b"=!<>".contains(&prev) {
                    return i + 1;
                }
            }
            _ => {}
        }
    }
    0
}

/// trailingGuard: a Ruby-style `stmt if cond` after the statement.
fn trailing_guard(res: &Res, raw: &[u8], code: &[u8], position: usize) -> bool {
    if position >= code.len() {
        return false;
    }
    let rest = &code[position..];
    let Some(m) = res.trailing_guard.captures(rest) else {
        return false;
    };
    let m0 = m.get(0).unwrap();
    if rest[..m0.start()].iter().any(|b| b";{".contains(b)) {
        return false;
    }
    let g = m.get(2).unwrap();
    let mut p = dev_polarity(res, &raw[position + g.start()..position + g.end()]);
    if m.get(1).unwrap().as_bytes() == b"unless" {
        p = -p;
    }
    p > 0
}

/// devPolarity: 1 development, -1 production, 0 neither or mixed.
pub fn dev_polarity(res: &Res, cond: &[u8]) -> i32 {
    let masked = mask_code_strings(cond);
    let mut bounds: Vec<(usize, usize)> = res
        .disjunction
        .find_iter(&masked)
        .map(|m| (m.start(), m.end()))
        .collect();
    bounds.push((cond.len(), cond.len()));
    let (mut result, mut prev) = (0, 0);
    for (k, (s, e)) in bounds.into_iter().enumerate() {
        let p = conjunct_polarity(res, &cond[prev..s]);
        prev = e;
        if k == 0 {
            result = p;
        } else if p != result {
            return 0;
        }
    }
    result
}

fn conjunct_polarity(res: &Res, cond: &[u8]) -> i32 {
    let mut work = cond.to_vec();
    let (mut dev, mut prod) = (false, false);
    let value = |m: &[Option<(usize, usize)>], group: usize| {
        let (s, e) = m[group].unwrap();
        if res.dev_env_values.is_match(&cond[s..e]) {
            1
        } else {
            -1
        }
    };
    let mut scan = |re: &Regex, polarity: &dyn Fn(&[GroupRange]) -> i32, negatable: bool| {
        let all: Vec<Vec<GroupRange>> = re
            .captures_iter(&work)
            .map(|c| c.iter().map(|g| g.map(|g| (g.start(), g.end()))).collect())
            .collect();
        for m in all {
            let (s, e) = m[0].unwrap();
            let mut p = polarity(&m);
            if negatable && negated_at(cond, s) {
                p = -p;
            }
            dev |= p > 0;
            prod |= p < 0;
            work[s..e].fill(b' ');
        }
    };
    scan(
        &res.env_comparison,
        &|m| {
            let mut p = value(m, 2);
            let (s, e) = m[1].unwrap();
            let op = go_lower(&cond[s..e]);
            if op[0] == b'!' || op == b"<>" || op == b"ne" {
                p = -p;
            }
            p
        },
        false,
    );
    scan(&res.env_call, &|m| value(m, 1), true);
    scan(&res.rails_env, &|m| value(m, 1), true);
    scan(&res.hugo_server, &|_| 1, true);
    scan(&res.dev_ident, &|_| 1, true);
    scan(&res.prod_ident, &|_| -1, true);
    if dev {
        1
    } else if prod {
        -1
    } else {
        0
    }
}

/// negatedAt: is the term starting at i negated (`!x`, `not x`)?
fn negated_at(s: &[u8], mut i: usize) -> bool {
    loop {
        if i > 0 && s[i - 1] == b'.' {
            i -= 1;
        } else if i > 1 && (&s[i - 2..i] == b"->" || &s[i - 2..i] == b"::") {
            i -= 2;
        } else {
            break;
        }
        if i > 1 && &s[i - 2..i] == b"()" {
            i -= 2;
        }
        while i > 0 && (is_ident_byte(s[i - 1]) || s[i - 1] == b'$') {
            i -= 1;
        }
    }
    while i > 0 && (s[i - 1] == b' ' || s[i - 1] == b'\t' || s[i - 1] == b'(') {
        i -= 1;
    }
    let mut bangs = 0;
    while i > 0 && s[i - 1] == b'!' {
        bangs += 1;
        i -= 1;
    }
    if bangs > 0 {
        return bangs % 2 == 1 && (i == 0 || !is_ident_byte(s[i - 1]));
    }
    let mut w = i;
    while w > 0 && is_ident_byte(s[w - 1]) {
        w -= 1;
    }
    s[w..i].eq_ignore_ascii_case(b"not")
}

/// isInCodeExample: inside a heredoc, Markdown fence or HTML <pre>/<code>
/// opened within the last 30 lines, or labelled as an example.
fn in_code_example(res: &Res, lines: &[&[u8]], line_num: usize, heredocs: bool) -> bool {
    let start = line_num.saturating_sub(30);
    let mut marker: Option<Vec<u8>> = None;
    let (mut in_md, mut in_html) = (false, false);
    for &line in &lines[start..=line_num] {
        if heredocs {
            match &marker {
                None => {
                    if let Some(m) = res.heredoc_start.captures(line) {
                        marker = Some(m[1].to_vec());
                    }
                }
                Some(mk) => {
                    if closes_heredoc(trim_space(line), mk) {
                        marker = None;
                    }
                }
            }
        }
        if trim_space(line).starts_with(b"```") {
            in_md = !in_md;
        }
        if res.html_code_open.is_match(line) {
            in_html = true;
        }
        if res.html_code_close.is_match(line) {
            in_html = false;
        }
    }
    if marker.is_some() || in_md || in_html {
        return true;
    }
    let lower = lines[line_num].to_ascii_lowercase();
    [
        "// example",
        "# example",
        "/* example",
        "<!-- example",
        "{# example",
    ]
    .iter()
    .any(|m| contains(&lower, m.as_bytes()))
}

type GroupRange = Option<(usize, usize)>;

fn closes_heredoc(trimmed: &[u8], marker: &[u8]) -> bool {
    trimmed.starts_with(marker) && trimmed.get(marker.len()).is_none_or(|&b| !is_ident_byte(b))
}
