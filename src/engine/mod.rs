mod cancel;
pub mod catalog;
pub mod catalog_services;
pub mod checks;
mod checks_cmd;
mod completion;
pub mod config;
mod dns;
mod fingerprint;
pub mod fsutil;
mod git;
mod glob;
#[allow(dead_code, reason = "no check calls it yet")]
pub mod html;
#[allow(dead_code, reason = "no check calls it yet")]
pub mod http;
mod human;
mod ignore;
pub mod init;
mod isprint;
mod layouts;
#[allow(dead_code, reason = "no check uses the site probes yet")]
pub mod page;
pub mod report;
#[cfg(test)]
mod scan_tests;
pub mod select;
pub mod services;
#[cfg(test)]
mod services_tests;
mod text;
mod walk;
pub mod yaml;

pub use fingerprint::fingerprint;
pub use ignore::write_file;

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;

/// A Go `string`: bytes that are usually UTF-8. A `!!binary` value in the
/// config can decode to any bytes, and Go keeps them as they are. Clones
/// share the bytes, so every use of an alias holds one copy.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GoString(Arc<[u8]>);

impl GoString {
    pub fn as_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.0).ok()
    }
}

impl std::ops::Deref for GoString {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl AsRef<[u8]> for GoString {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl From<&[u8]> for GoString {
    fn from(s: &[u8]) -> Self {
        GoString(s.into())
    }
}

impl From<Vec<u8>> for GoString {
    fn from(s: Vec<u8>) -> Self {
        GoString(s.into())
    }
}

impl From<&str> for GoString {
    fn from(s: &str) -> Self {
        s.as_bytes().into()
    }
}

impl From<String> for GoString {
    fn from(s: String) -> Self {
        s.into_bytes().into()
    }
}

impl PartialEq<&str> for GoString {
    fn eq(&self, other: &&str) -> bool {
        *self.0 == *other.as_bytes()
    }
}

impl std::fmt::Debug for GoString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&go_quote(self))
    }
}

pub const MAX_LIST_TEXT: usize = 1 << 20;

// PORT: Go writes every message, so an 8 MiB file can ask for hundreds of
// megabytes of errors or notes.
#[derive(Default)]
pub struct TextCap {
    bytes: usize,
    pub left_out: u64,
}

impl TextCap {
    pub fn is_full(&self) -> bool {
        self.bytes >= MAX_LIST_TEXT
    }

    pub fn keep(&mut self, build: impl FnOnce() -> String) -> Option<String> {
        if self.is_full() {
            self.left_out += 1;
            return None;
        }
        let msg = build();
        self.bytes += msg.len();
        Some(msg)
    }
}

/// Go's `strconv.Quote`, which the engine's messages use for `%q`. A byte
/// that is not part of valid UTF-8 prints as `\xNN`.
pub fn go_quote(s: impl AsRef<[u8]>) -> String {
    let mut out = String::with_capacity(s.as_ref().len() + 2);
    out.push('"');
    for chunk in s.as_ref().utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                _ if isprint::is_print(c) => out.push(c),
                '\x07' => out.push_str("\\a"),
                '\x08' => out.push_str("\\b"),
                '\x0c' => out.push_str("\\f"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\x0b' => out.push_str("\\v"),
                _ if c < ' ' || c == '\x7f' => out.push_str(&format!("\\x{:02x}", c as u32)),
                _ if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
                _ => out.push_str(&format!("\\U{:08x}", c as u32)),
            }
        }
        for b in chunk.invalid() {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    out.push('"');
    out
}

/// Go's `strings.ToLower`, which maps each character on its own: `İ` is
/// `i`, where Rust's `to_lowercase` gives `i` and a combining dot. Each
/// byte that is not valid UTF-8 becomes U+FFFD, as Go's `strings.Map` does.
// PORT: Rust's case tables are a newer Unicode than Go's 15.0.0, so a
// character with a case added since then lowers here and not in Go.
pub fn go_to_lower(s: impl AsRef<[u8]>) -> String {
    let mut out = String::with_capacity(s.as_ref().len());
    for chunk in s.as_ref().utf8_chunks() {
        out.extend(chunk.valid().chars().map(|c| match c {
            '\u{130}' => 'i',
            _ => c.to_lowercase().next().unwrap_or(c),
        }));
        out.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    out
}

/// Go's `strings.TrimSpace`. Bytes that are not valid UTF-8 are not space.
pub fn go_trim_space(s: &[u8]) -> &[u8] {
    let mut start = 0;
    for chunk in s.utf8_chunks() {
        let valid = chunk.valid();
        let kept = valid.trim_start();
        start += valid.len() - kept.len();
        if !kept.is_empty() || !chunk.invalid().is_empty() {
            break;
        }
    }
    let s = &s[start..];
    let end = match s.utf8_chunks().last() {
        Some(chunk) if chunk.invalid().is_empty() => {
            s.len() - (chunk.valid().len() - chunk.valid().trim_end().len())
        }
        _ => s.len(),
    };
    &s[..end]
}

/// The text of `s` without its invalid UTF-8 bytes.
pub fn valid_text(s: &[u8]) -> String {
    s.utf8_chunks().map(|chunk| chunk.valid()).collect()
}

/// Go's `output.Sanitize`: drops terminal control characters, newlines
/// included, keeping tabs.
pub fn sanitize(s: &str) -> String {
    s.chars().filter(|&c| !is_terminal_control(c)).collect()
}

/// Go's `output.SanitizeLines`: `sanitize` that keeps newlines.
pub fn sanitize_lines(s: &str) -> String {
    s.chars()
        .filter(|&c| c == '\n' || !is_terminal_control(c))
        .collect()
}

/// `s` as data in a prompt: on one line, without the characters nobody sees,
/// and cut when it is very long. A name or a path in a project may hold all
/// three, to pose as instructions.
pub fn one_line(s: &str) -> String {
    const LONGEST: usize = 1000;
    static HIDDEN: OnceLock<regex::Regex> = OnceLock::new();
    let hidden = HIDDEN.get_or_init(|| {
        regex::Regex::new(r"[\p{C}\p{Default_Ignorable_Code_Point}&&\S]").expect("pattern compiles")
    });
    let seen = hidden.replace_all(s, "");
    let line = seen.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

fn is_terminal_control(c: char) -> bool {
    c != '\t' && (c < ' ' || ('\x7f'..='\u{9f}').contains(&c))
}

const EXIT_USAGE: u8 = config::EXIT_USAGE;
const EXIT_CANCELED: u8 = 130;

/// How a command failed: a usage error gets the `--help` hint, any other
/// failure prints its message alone. Both exit 64.
#[derive(Debug, PartialEq)]
pub enum CommandError {
    Usage(String),
    Failed(String),
}

/// `launchkit <command>`: `checks`, `completion`, `ignore`, `unignore`,
/// `init` and the `__complete` callback.
pub fn engine_command(args: &[OsString], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let rest = args.get(1..).unwrap_or_default();
    let result = match args.first().and_then(|a| a.to_str()) {
        Some("checks") => checks_command(rest, stdout),
        Some("completion") => completion::run(rest, stdout),
        Some("__complete") => completion::complete(rest, true, stdout),
        Some("__completeNoDesc") => completion::complete(rest, false, stdout),
        Some("ignore") => ignore::ignore_command(rest, stdout),
        Some("unignore") => ignore::unignore_command(rest, stdout),
        Some("init") => init::init_command(rest, &mut std::io::stdin().lock(), stdout, stderr),
        Some(name) => Err(CommandError::Usage(format!(
            "unknown command {} for \"launchkit\"",
            go_quote(name)
        ))),
        None => Err(CommandError::Usage("missing command".into())),
    };
    match result {
        Ok(code) => code,
        Err(CommandError::Usage(message)) => {
            let _ = write!(
                stderr,
                "Error: {}\nRun 'launchkit --help' for usage.\n",
                sanitize_lines(&message)
            );
            EXIT_USAGE
        }
        Err(CommandError::Failed(message)) => {
            let _ = writeln!(stderr, "{}", sanitize_lines(&message));
            EXIT_USAGE
        }
    }
}

fn checks_command(args: &[OsString], out: &mut dyn Write) -> Result<u8, CommandError> {
    let parsed = parse_args(args, &[])?;
    if parsed.help {
        return write_out(out, checks_cmd::HELP);
    }
    parsed.no_args("launchkit checks")?;
    checks_cmd::print(out).map_err(|e| CommandError::Failed(format!("Error: {e}")))?;
    Ok(0)
}

fn write_out(out: &mut dyn Write, text: &str) -> Result<u8, CommandError> {
    out.write_all(text.as_bytes())
        .map_err(|e| CommandError::Failed(format!("Error: {e}")))?;
    Ok(0)
}

/// A command line after its bool flags are read.
#[derive(Debug, Default)]
pub struct Parsed {
    pub positional: Vec<OsString>,
    pub help: bool,
    flags: Vec<(&'static str, bool)>,
}

impl Parsed {
    pub fn flag(&self, name: &str) -> bool {
        self.flags
            .iter()
            .rev()
            .find(|(n, _)| *n == name)
            .is_some_and(|(_, v)| *v)
    }

    /// A command that takes no arguments names the first one it was given.
    pub fn no_args(&self, command: &str) -> Result<(), CommandError> {
        match self.positional.first() {
            None => Ok(()),
            Some(arg) => Err(CommandError::Usage(format!(
                "unknown command {} for {}",
                go_quote(arg.as_encoded_bytes()),
                go_quote(command)
            ))),
        }
    }

    pub fn arg_count(&self, min: usize, max: usize) -> Result<(), CommandError> {
        let n = self.positional.len();
        if (min..=max).contains(&n) {
            return Ok(());
        }
        Err(CommandError::Usage(if min == max {
            format!("accepts {min} arg(s), received {n}")
        } else {
            format!("accepts between {min} and {max} arg(s), received {n}")
        }))
    }
}

/// A command line whose flags are all bools: `--name`,
/// `--name=value`, and `-h` for `--help`.
pub fn parse_args(args: &[OsString], bools: &[&'static str]) -> Result<Parsed, CommandError> {
    let mut out = Parsed::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let bytes = arg.as_encoded_bytes();
        if bytes == b"--" {
            out.positional.extend(rest.by_ref().cloned());
            break;
        }
        if !bytes.starts_with(b"-") || bytes == b"-" {
            out.positional.push(arg.clone());
            continue;
        }
        let usage = CommandError::Usage;
        let Some(long) = bytes.strip_prefix(b"--") else {
            let mut shorthands = &bytes[1..];
            while let Some(&c) = shorthands.first() {
                if c != b'h' {
                    let r = if c < 0x80 { c } else { 0xc0 | (c >> 6) };
                    return Err(usage(format!(
                        "unknown shorthand flag: {} in -{}",
                        go_quote_rune(char::from(r)),
                        String::from_utf8_lossy(shorthands)
                    )));
                }
                if shorthands.len() > 2 && shorthands[1] == b'=' {
                    out.help = parse_bool("-h, --help", Some(&shorthands[2..])).map_err(usage)?;
                    break;
                }
                out.help = true;
                shorthands = &shorthands[1..];
            }
            continue;
        };
        if long.is_empty() || long[0] == b'-' || long[0] == b'=' {
            return Err(usage(format!(
                "bad flag syntax: {}",
                String::from_utf8_lossy(bytes)
            )));
        }
        let (name, inline) = match long.iter().position(|&b| b == b'=') {
            Some(i) => (&long[..i], Some(&long[i + 1..])),
            None => (long, None),
        };
        let name = String::from_utf8_lossy(name);
        if name == "help" {
            out.help = parse_bool("-h, --help", inline).map_err(usage)?;
        } else if let Some(&flag) = bools.iter().find(|&&f| f == name) {
            let value = parse_bool(&format!("--{flag}"), inline).map_err(usage)?;
            out.flags.push((flag, value));
        } else {
            return Err(usage(format!("unknown flag: --{name}")));
        }
    }
    Ok(out)
}

/// The first argument that is not a flag or what looks like a flag's
/// value names a command's subcommand.
fn subcommand(args: &[OsString]) -> Option<&str> {
    let mut rest = args.iter().map(|a| a.as_encoded_bytes());
    while let Some(arg) = rest.next() {
        // The subcommand's flags, help included, are not defined yet, so
        // every flag without `=` is taken to have a value.
        let value_follows =
            (arg.starts_with(b"--") && !arg.contains(&b'=')) || (arg.len() == 2 && arg[0] == b'-');
        if arg == b"--" {
            return None;
        }
        if value_follows {
            if rest.len() <= 1 {
                return None;
            }
            rest.next();
        } else if !arg.is_empty() && !arg.starts_with(b"-") {
            return std::str::from_utf8(arg).ok();
        }
    }
    None
}

fn without_first(args: &[OsString], name: &str) -> Vec<OsString> {
    let mut out = args.to_vec();
    if let Some(i) = out.iter().position(|a| a == name) {
        out.remove(i);
    }
    out
}

/// A check the scan runs: a core check, or a declared service's.
enum Job {
    Core(&'static checks::Check),
    Service(&'static services::ServiceEntry),
}

/// How many core checks run at once, so one that waits on an audit tool
/// does not hold up the rest. More workers, or service checks alongside
/// them, raise the scan's peak memory.
const SCAN_WORKERS: usize = 2;

/// Each job's result, in list order: the core checks on SCAN_WORKERS
/// threads, then the service checks, which share one search, in turn. No
/// job starts once the scan is cancelled.
fn run_jobs(
    list: &[Job],
    ctx: &checks::Context,
    service_scan: &services::ServiceScan,
) -> Vec<checks::CheckResult> {
    let slots: Vec<OnceLock<checks::CheckResult>> = list.iter().map(|_| OnceLock::new()).collect();
    let next = AtomicUsize::new(0);
    thread::scope(|s| {
        for _ in 0..SCAN_WORKERS {
            s.spawn(|| {
                while !cancel::requested() {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = list.get(i) else { break };
                    if let Job::Core(c) = job {
                        let _ = slots[i].set(checks::run_one(c, ctx));
                    }
                }
            });
        }
    });
    for (job, slot) in list.iter().zip(&slots) {
        if cancel::requested() {
            break;
        }
        if let Job::Service(e) = job {
            let _ = slot.set(checks::guarded(e.id, e.title, || service_scan.run(e)));
        }
    }
    slots.into_iter().filter_map(OnceLock::into_inner).collect()
}

/// What `launchkit __scan` was asked to do: Go's `scan` flags.
struct ScanArgs {
    path: Option<OsString>,
    ci: bool,
    format: GoString,
    verbose: bool,
    help: bool,
    only: Vec<GoString>,
    skip: Vec<GoString>,
}

/// `launchkit __scan`: Go's `scan` command for the checks ported to Rust.
///
/// `detected` is a config to use in place of the project's launchkit.yml.
pub fn scan_command(
    args: &[OsString],
    detected: Option<&[u8]>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    color: bool,
) -> u8 {
    match scan(args, detected, stdout, stderr, color) {
        Ok(code) => code,
        Err(message) => {
            let _ = writeln!(stderr, "{}", sanitize_lines(&message));
            EXIT_USAGE
        }
    }
}

/// Keeps everything this program does from now on off the network. Call it
/// before anything else: finding out what an app uses can go online too.
pub fn go_offline() {
    http::OFFLINE.store(true, Ordering::Relaxed);
}

/// A JSON scan of the current directory's files with `config`. After
/// `go_offline` it asks no site and no name server, and it never runs the
/// dependency audit.
pub fn local_scan(config: &[u8], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let args = [
        "--ci",
        "--format",
        "json",
        "--skip",
        "vulnerability,email_auth",
    ]
    .map(OsString::from);
    scan_command(&args, Some(config), stdout, stderr, false)
}

fn scan(
    args: &[OsString],
    detected: Option<&[u8]>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    color: bool,
) -> Result<u8, String> {
    let args = parse_scan_args(args)
        .map_err(|e| format!("Error: {e}\nRun 'launchkit --help' for usage."))?;
    if args.help {
        let _ = stdout.write_all(SCAN_HELP.as_bytes());
        return Ok(0);
    }
    let json = match args.format.as_str() {
        Some("json") => true,
        Some("human") => false,
        _ => {
            return Err(format!(
                "invalid --format {} (want human or json)",
                go_quote(&args.format)
            ))
        }
    };
    let root = match &args.path {
        None => std::env::current_dir()
            .map_err(|e| format!("Error: failed to get current directory: {e}"))?,
        Some(path) => {
            let shown = valid_text(path.as_encoded_bytes());
            match std::fs::metadata(path) {
                Err(_) => return Err(format!("path does not exist: {shown}")),
                Ok(m) if !m.is_dir() => return Err(format!("path is not a directory: {shown}")),
                Ok(_) => PathBuf::from(path),
            }
        }
    };

    let flags = select::Flags::new(&args.only, &args.skip);
    let flag_renamed = [
        catalog::find_renamed("--only", flags.only().iter().filter_map(|id| id.as_str())),
        catalog::find_renamed("--skip", flags.skip().iter().filter_map(|id| id.as_str())),
    ]
    .concat();
    cancel::watch();
    let mut cfg = match config::load_for_scan(&root, detected, args.ci, &flag_renamed) {
        Ok(cfg) => cfg,
        Err(exit) => {
            let _ = stderr.write_all(exit.stderr.as_bytes());
            return Ok(exit.code);
        }
    };
    if !flag_renamed.is_empty() {
        return Err(format!(
            "Error: {}",
            catalog::renamed_ids_message(&flag_renamed)
        ));
    }
    let _ = stderr.write_all(config::render_notes(&cfg.notes).as_bytes());
    if http::OFFLINE.load(Ordering::Relaxed) {
        cfg.urls = Default::default();
    }

    let seo_default = !cfg.urls.production.is_empty()
        || !cfg.urls.staging.is_empty()
        || layouts::find_main_layout(&root, &cfg.stack).is_some();
    let enabled = select::enabled(&cfg, seo_default, &flags)?;
    let mut list = Vec::new();
    for id in enabled {
        match (checks::ported(id), services::entry(id)) {
            (Some(check), _) => list.push(Job::Core(check)),
            (None, Some(entry)) => list.push(Job::Service(entry)),
            (None, None) => {
                return Err(format!(
                "Error: check {id} is not ported to Rust yet; pass --only with ported checks ({})",
                checks::ported_ids().join(", ")
            ))
            }
        }
    }
    let ctx = checks::Context {
        root: &root,
        config: &cfg,
        tracked: walk::Tracked::default(),
    };
    let urls = &cfg.urls;
    let any_url = !urls.production.is_empty() || !urls.staging.is_empty();
    let homepages = (any_url && list.iter().any(|j| matches!(j, Job::Service(_))))
        .then(|| page::prefetch_homepages(urls, &page::scan_client(urls)));
    let service_scan = services::ServiceScan::new(
        &root,
        &cfg,
        &ctx.tracked,
        homepages.as_ref(),
        catalog_services::SERVICES,
    );
    let results = run_jobs(&list, &ctx, &service_scan);
    if cancel::requested() {
        let _ = writeln!(stderr, "\nScan cancelled.");
        return Ok(EXIT_CANCELED);
    }

    let coverage = select::core_coverage(&cfg, &flags, &results);
    let text = if json {
        report::json(
            &cfg.project_name,
            env!("CARGO_PKG_VERSION"),
            &coverage,
            &results,
        )
    } else {
        human::render(&cfg.project_name, &results, &coverage, args.verbose, color)
    };
    if let Err(e) = stdout
        .write_all(text.as_bytes())
        .and_then(|_| stdout.flush())
    {
        let _ = writeln!(stderr, "write scan report: {e}");
        return Ok(report::EXIT_FAIL);
    }
    Ok(report::exit_code(&results))
}

/// Text of `launchkit scan --help`.
const SCAN_HELP: &str = "Run all enabled checks against your project and report results.
If path is provided, scans that directory. Otherwise scans current directory.
Exits 0 on success, 1 for warnings only (or when no check verified
anything), 2 when checks find errors,
64 when launchkit could not run (bad path, unreadable config, unknown
check ID, or a bad flag), and 130 when the scan is cancelled (Ctrl-C).

Usage:
  launchkit scan [path] [flags]

Flags:
      --ci              Run in CI mode (no interactivity)
      --format string   Output format: human or json (default \"human\")
  -h, --help            help for scan
      --only strings    Run only these check/service IDs (comma-separated; see 'launchkit checks')
      --skip strings    Skip these check/service IDs for this run (comma-separated)
  -v, --verbose         Show detailed information about each check
";

/// pflag's parsing of the `scan` flags, which cobra checks for `--help`
/// before it counts the arguments.
fn parse_scan_args(args: &[OsString]) -> Result<ScanArgs, String> {
    let mut out = ScanArgs {
        path: None,
        ci: false,
        format: "human".into(),
        verbose: false,
        help: false,
        only: Vec::new(),
        skip: Vec::new(),
    };
    let mut positional = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let bytes = arg.as_encoded_bytes();
        if bytes == b"--" {
            positional.extend(rest.by_ref().cloned());
            break;
        }
        if !bytes.starts_with(b"-") || bytes == b"-" {
            positional.push(arg.clone());
            continue;
        }
        let Some(long) = bytes.strip_prefix(b"--") else {
            let mut shorthands = &bytes[1..];
            if shorthands.starts_with(b"test.") {
                continue;
            }
            while let Some(&c) = shorthands.first() {
                let flag = match c {
                    b'v' => &mut out.verbose,
                    b'h' => &mut out.help,
                    _ => {
                        // pflag quotes rune(string(c)[0]): a byte over 0x7f
                        // becomes the lead byte of its two-byte encoding.
                        let r = if c < 0x80 { c } else { 0xc0 | (c >> 6) };
                        return Err(format!(
                            "unknown shorthand flag: {} in -{}",
                            go_quote_rune(char::from(r)),
                            String::from_utf8_lossy(shorthands)
                        ));
                    }
                };
                let name = if c == b'v' {
                    "-v, --verbose"
                } else {
                    "-h, --help"
                };
                if shorthands.len() > 2 && shorthands[1] == b'=' {
                    *flag = parse_bool(name, Some(&shorthands[2..]))?;
                    break;
                }
                *flag = true;
                shorthands = &shorthands[1..];
            }
            continue;
        };
        if long.is_empty() || long[0] == b'-' || long[0] == b'=' {
            return Err(format!(
                "bad flag syntax: {}",
                String::from_utf8_lossy(bytes)
            ));
        }
        let (name, inline) = match long.iter().position(|&b| b == b'=') {
            Some(i) => (&long[..i], Some(&long[i + 1..])),
            None => (long, None),
        };
        let name = String::from_utf8_lossy(name).into_owned();
        let mut value = || -> Result<GoString, String> {
            match inline {
                Some(v) => Ok(v.into()),
                None => rest
                    .next()
                    .map(|v| v.as_encoded_bytes().into())
                    .ok_or_else(|| format!("flag needs an argument: --{name}")),
            }
        };
        match name.as_str() {
            "ci" => out.ci = parse_bool("--ci", inline)?,
            "verbose" => out.verbose = parse_bool("-v, --verbose", inline)?,
            "help" => out.help = parse_bool("-h, --help", inline)?,
            "format" => out.format = value()?,
            "only" | "skip" => {
                let raw = value()?;
                let ids = read_csv(&raw).map_err(|e| {
                    format!(
                        "invalid argument {} for \"--{name}\" flag: {e}",
                        go_quote(&raw)
                    )
                })?;
                if name == "only" {
                    out.only.extend(ids)
                } else {
                    out.skip.extend(ids)
                }
            }
            _ => return Err(format!("unknown flag: --{name}")),
        }
    }
    if out.help {
        return Ok(out);
    }
    if positional.len() > 1 {
        return Err(format!(
            "accepts at most 1 arg(s), received {}",
            positional.len()
        ));
    }
    out.path = positional.pop();
    Ok(out)
}

/// strconv.QuoteRune.
fn go_quote_rune(c: char) -> String {
    match c {
        '\'' => r"'\''".into(),
        '"' => "'\"'".into(),
        _ => {
            let q = go_quote(c.to_string().as_bytes());
            format!("'{}'", &q[1..q.len() - 1])
        }
    }
}

/// strconv.ParseBool, for a bool flag's optional `=value`.
fn parse_bool(name: &str, value: Option<&[u8]>) -> Result<bool, String> {
    match value {
        None => Ok(true),
        Some(b"1" | b"t" | b"T" | b"TRUE" | b"true" | b"True") => Ok(true),
        Some(b"0" | b"f" | b"F" | b"FALSE" | b"false" | b"False") => Ok(false),
        Some(v) => Err(format!(
            "invalid argument {} for \"{name}\" flag: strconv.ParseBool: parsing {}: invalid syntax",
            go_quote(v),
            go_quote(v)
        )),
    }
}

const BARE_QUOTE: &str = "bare \" in non-quoted-field";
const QUOTE_ERROR: &str = "extraneous or missing \" in quoted-field";

/// pflag's `readAsCSV`: the first record of `value` read by Go's
/// `encoding/csv`, so `"a,b"` quoting works and a bare quote is an error.
fn read_csv(value: &[u8]) -> Result<Vec<GoString>, String> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    let normalized = value
        .split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let lines: Vec<&[u8]> = normalized.collect();
    // csv skips empty lines before the first record, and finds no record
    // in a value that is only line breaks.
    let start = lines.iter().position(|l| !l.is_empty()).ok_or("EOF")?;
    let mut line_no = start;
    let mut line = lines[line_no];
    // A column is a 1-based byte offset into the whole line.
    let error = |line_no: usize, column: usize, what: &str| {
        let at = format!(
            "parse error on line {}, column {column}: {what}",
            line_no + 1
        );
        if line_no == start {
            at
        } else {
            format!("record on line {}; {at}", start + 1)
        }
    };
    let mut fields = Vec::new();
    loop {
        let offset = lines[line_no].len() - line.len();
        if line.first() != Some(&b'"') {
            let end = line.iter().position(|&b| b == b',').unwrap_or(line.len());
            if let Some(quote) = line[..end].iter().position(|&b| b == b'"') {
                return Err(error(line_no, offset + quote + 1, BARE_QUOTE));
            }
            fields.push(GoString::from(&line[..end]));
            if end == line.len() {
                return Ok(fields);
            }
            line = &line[end + 1..];
            continue;
        }
        line = &line[1..];
        let mut field = Vec::new();
        loop {
            match line.iter().position(|&b| b == b'"') {
                Some(i) => {
                    field.extend_from_slice(&line[..i]);
                    line = &line[i + 1..];
                    match line.first() {
                        Some(b'"') => {
                            field.push(b'"');
                            line = &line[1..];
                        }
                        Some(b',') => {
                            line = &line[1..];
                            break;
                        }
                        None => {
                            fields.push(field.into());
                            return Ok(fields);
                        }
                        Some(_) => {
                            let column = lines[line_no].len() - line.len();
                            return Err(error(line_no, column, QUOTE_ERROR));
                        }
                    }
                }
                None if line_no + 1 < lines.len() => {
                    field.extend_from_slice(line);
                    field.push(b'\n');
                    line_no += 1;
                    line = lines[line_no];
                }
                None => return Err(error(line_no, lines[line_no].len() + 1, QUOTE_ERROR)),
            }
        }
        fields.push(field.into());
    }
}
