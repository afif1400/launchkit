//! `init`: detect the project's stack and services, ask about the rest,
//! and write launchkit.yml.

use super::checks_cmd::{service_name, SERVICE_INFO};
use super::config::{normalize_mail_domain, normalize_url};
use super::fsutil::{self, ReadError};
use super::{
    go_quote, go_to_lower, go_trim_space, http, ignore, parse_args, sanitize, CommandError,
};
use regex::bytes::{Regex, RegexSet};
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const HELP: &str = "Initialize launchkit by detecting your stack and services,
then generating a launchkit.yml configuration file.

Usage:
  launchkit init [flags]

Flags:
      --force   Overwrite an existing launchkit.yml
  -h, --help    help for init
      --yes     Accept every detected default without asking (for scripts and CI)
";

const MAX_MANIFEST_BYTES: u64 = 8 << 20;

const MONOREPO_ROOTS: &[&str] = &["apps", "packages", "services"];

const ENV_FILES: &[&str] = &[".env", ".env.example", ".env.local", ".env.development"];

/// Writes to the terminal. A closed stdout does not stop init, which
/// still writes the config.
macro_rules! say {
    ($out:expr, $($arg:tt)*) => {{
        let _ = write!($out, $($arg)*);
    }};
}

pub fn init_command(
    args: &[OsString],
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<u8, CommandError> {
    let parsed = parse_args(args, &["force", "yes"])?;
    if parsed.help {
        return super::write_out(out, HELP);
    }
    parsed.no_args("launchkit init")?;
    let root = std::env::current_dir().map_err(|e| {
        CommandError::Failed(format!(
            "Error: failed to get current directory: {}",
            fsutil::errno_text(&e)
        ))
    })?;
    Init {
        root,
        config: PathBuf::from("launchkit.yml"),
        home: home_dir(),
        force: parsed.flag("force"),
        yes: parsed.flag("yes"),
        ended: false,
        input,
        out,
        err,
    }
    .run()
}

fn home_dir() -> Option<PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name)
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

struct Init<'a> {
    root: PathBuf,
    /// Where launchkit.yml is written; errors name it by this path.
    config: PathBuf,
    /// Holds `.launchkit/init_done`, which shows the star message once.
    home: Option<PathBuf>,
    force: bool,
    /// Accept every default without reading input.
    yes: bool,
    /// A prompt found no more input. Without `--yes` nothing is written,
    /// since nobody gave the answers.
    ended: bool,
    input: &'a mut dyn BufRead,
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
}

/// The config `init --yes` would write for `root` and a line naming what it
/// was built from, or None when `root` does not look like an app.
pub fn detected_config(root: &Path, err: &mut dyn Write) -> Option<(String, String)> {
    let stack = detect_stack(root);
    if stack == "unknown" {
        return None;
    }
    let mut declared: BTreeSet<_> = detect_services(root, err).into_iter().collect();
    let mut found = vec![stack_name(stack).to_string()];
    let version = stack_version(root, stack);
    if !version.is_empty() {
        found[0] += &format!(" {version}");
    }
    found.extend(declared.iter().map(|id| service_name(id).to_string()));
    let answers = Answers {
        index_now_key: if declared.remove("indexnow") {
            detect_index_now_key(root)
        } else {
            String::new()
        },
        ..Answers::default()
    };
    let name = default_project_name(root);
    let text = config_text(root, &name, stack, "", "", &declared, &answers);
    Some((text, found.join(", ")))
}

/// The answers that shape `checks:`.
#[derive(Default)]
struct Answers {
    production_url: String,
    license: bool,
    ads: bool,
    email_auth: bool,
    mail_domain: String,
    humans_txt: bool,
    index_now_key: String,
}

impl Init<'_> {
    fn run(&mut self) -> Result<u8, CommandError> {
        say!(self.out, "🚀 Initializing Launchkit...\n\n");
        let root = self.root.clone();
        if fs::symlink_metadata(root.join("launchkit.yml")).is_ok() && !self.force {
            say!(
                self.out,
                "launchkit.yml already exists. Init would replace it, dropping your ignore list,\nsecrets allowlist and comments.\n"
            );
            if !self.yes_no("Overwrite launchkit.yml?", false) {
                say!(
                    self.out,
                    "Kept the existing launchkit.yml. Edit it directly, or use 'launchkit ignore'.\n"
                );
                return Ok(0);
            }
        }

        say!(self.out, "Detecting stack... ");
        let _ = self.out.flush();
        let stack = detect_stack(&root);
        let mut shown = stack_name(stack).to_string();
        let version = stack_version(&root, stack);
        if !version.is_empty() {
            shown = format!("{shown} {version}");
        }
        say!(self.out, "detected: {shown}\n");

        say!(self.out, "Detecting services...\n");
        let _ = self.out.flush();
        let detected = detect_services(&root, self.err);
        for id in &detected {
            say!(self.out, "  ✓ {} detected\n", service_name(id));
        }
        say!(self.out, "\n");

        let project_name = self.with_default("Project name", &default_project_name(&root));
        say!(self.out, "\n");
        let staging_url = url_text(&self.optional("Staging URL (optional)"));
        let production_url = url_text(&self.optional("Production URL (optional)"));

        say!(self.out, "\nConfirm detected services (y/n for each):\n");
        let mut confirmed = BTreeSet::new();
        for id in &detected {
            if self.yes_no(&format!("  Use {}?", service_name(id)), true) {
                confirmed.insert(*id);
            }
        }
        say!(
            self.out,
            "\nAny other services to check for?\n  1. Skip (use only detected services)\n  2. Go through full list (recommended for first setup)\n"
        );
        if self.with_default("  Choose", "1") == "2" {
            say!(self.out, "\n");
            for (id, name, ..) in SERVICE_INFO {
                if !confirmed.contains(id) && self.yes_no(&format!("  Use {name}?"), false) {
                    confirmed.insert(*id);
                }
            }
        }

        say!(self.out, "\n");
        let license = self.yes_no(
            "Does this project have a LICENSE file (e.g., MIT, Apache, GPL)?",
            false,
        );
        let ads = self.yes_no("Does this site serve ads or advertisements?", false);
        let mut email_auth = self.yes_no("Check email authentication (SPF/DMARC)?", false);
        let mut mail_domain = String::new();
        if email_auth {
            mail_domain = self.mail_domain();
            if mail_domain.is_empty() {
                email_auth = false;
                say!(
                    self.out,
                    "Email authentication disabled until emailAuth.domain is configured.\n"
                );
            }
        }
        let humans_txt = self.yes_no("Got a humans.txt crediting the team?", false);

        let mut index_now_key = String::new();
        let mut write_key_file = false;
        if confirmed.remove("indexnow") {
            (index_now_key, write_key_file) = self.choose_index_now_key();
        }

        let answers = Answers {
            production_url: production_url.clone(),
            license,
            ads,
            email_auth,
            mail_domain,
            humans_txt,
            index_now_key,
        };
        let text = config_text(
            &root,
            &project_name,
            stack,
            &staging_url,
            &production_url,
            &confirmed,
            &answers,
        );
        if self.ended && !self.yes {
            return Err(CommandError::Failed("Error: input ended before every question was answered, so nothing was written; run 'launchkit init' in a terminal, or pass --yes to accept the detected defaults".into()));
        }
        ignore::write_file(&self.config, text.as_bytes())
            .map_err(|e| CommandError::Failed(format!("Error: failed to write config: {e}")))?;
        say!(self.out, "\n✅ Created launchkit.yml\n");

        if write_key_file {
            self.create_key_file(stack, &answers.index_now_key);
        }
        if !self.offer_gitignore() {
            say!(
                self.out,
                "\nCommit launchkit.yml so CI and your team run the same checks.\nIf its staging URL is private, add it to .gitignore instead.\n"
            );
        }
        say!(
            self.out,
            "\nNext steps:\n  1. Review and customize launchkit.yml\n  2. Run 'launchkit review .' to check your project\n\n"
        );
        self.star_once();
        Ok(0)
    }

    /// One answer, trimmed. None when there is none to read: `--yes` was
    /// given, or input has ended. A last line without a newline is still
    /// an answer.
    fn answer(&mut self) -> Option<String> {
        if self.yes {
            say!(self.out, "\n");
            return None;
        }
        let _ = self.out.flush();
        let mut line = Vec::new();
        let read = self.input.read_until(b'\n', &mut line);
        let ended = !(read.is_ok() && line.ends_with(b"\n"));
        let line = String::from_utf8_lossy(go_trim_space(&line)).into_owned();
        if ended && line.is_empty() {
            self.ended = true;
            say!(self.out, "\n");
            return None;
        }
        Some(line)
    }

    fn with_default(&mut self, prompt: &str, default: &str) -> String {
        say!(self.out, "{prompt} [{}]: ", sanitize(default));
        match self.answer() {
            Some(a) if !a.is_empty() => a,
            _ => default.to_string(),
        }
    }

    /// The answer, and whether input can still be read.
    fn line(&mut self, prompt: &str) -> (String, bool) {
        say!(self.out, "{prompt}: ");
        match self.answer() {
            Some(a) => (a, true),
            None => (String::new(), false),
        }
    }

    fn optional(&mut self, prompt: &str) -> String {
        self.line(prompt).0
    }

    fn yes_no(&mut self, prompt: &str, default_yes: bool) -> bool {
        let choices = if default_yes { "Y/n" } else { "y/N" };
        say!(self.out, "{prompt} [{choices}]: ");
        match self.answer().map(go_to_lower) {
            Some(a) if !a.is_empty() => a == "y" || a == "yes",
            _ => default_yes,
        }
    }

    /// Asks for the email sending domain until the answer is a DNS name
    /// or empty.
    fn mail_domain(&mut self) -> String {
        loop {
            let (answer, more) = self.line("Email sending domain (e.g. mail.example.com)");
            if let Ok(domain) = normalize_mail_domain(answer.as_bytes()) {
                return String::from_utf8_lossy(&domain).into_owned();
            }
            say!(
                self.out,
                "  {} is not a domain name: enter just the domain, such as mail.example.com, or leave it empty to skip.\n",
                go_quote(&answer)
            );
            if !more {
                return String::new();
            }
        }
    }

    /// The project's IndexNow key, or one the user pastes or has
    /// generated, and whether a generated key still needs its key file.
    fn choose_index_now_key(&mut self) -> (String, bool) {
        let key = detect_index_now_key(&self.root);
        if !key.is_empty() {
            say!(self.out, "IndexNow key found: {key}\n");
            return (key, false);
        }
        say!(
            self.out,
            "IndexNow enabled but no key found in .env files or web root\n  1. Paste existing key\n  2. Generate new key\n"
        );
        if self.with_default("  Choose", "2") == "1" {
            return (self.optional("  Paste your IndexNow key"), false);
        }
        let key = random_key();
        say!(self.out, "  Generated key: {key}\n");
        (key, true)
    }

    /// Writes `<key>.txt` where the site serves it from its root, or says
    /// where to put it.
    fn create_key_file(&mut self, stack: &str, key: &str) {
        let web_root = web_root(&self.root, stack);
        let name = format!("{key}.txt");
        let rel = if web_root == "." {
            name
        } else {
            format!("{web_root}{}{name}", std::path::MAIN_SEPARATOR)
        };
        let path = self.root.join(&rel);
        let dir = path.parent().unwrap_or(&self.root);
        // A cloned project can point its web root anywhere on the disk.
        if web_root != "." && fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
            say!(
                self.out,
                "  ⚠️  Could not create key file: refusing to write {}: {web_root} is a symlink\n     Create {rel} containing: {key}\n",
                path.display()
            );
            return;
        }
        if let Err(e) = fs::create_dir_all(dir) {
            say!(
                self.out,
                "  ⚠️  Could not create directory: mkdir {}: {}\n     Create {rel} containing: {key}\n",
                dir.display(),
                fsutil::errno_text(&e)
            );
            return;
        }
        if let Err(e) = ignore::write_file(&path, format!("{key}\n").as_bytes()) {
            say!(
                self.out,
                "  ⚠️  Could not create key file: {e}\n     Create {rel} containing: {key}\n"
            );
            return;
        }
        say!(self.out, "✅ Created {rel}\n");
        if stack == "eleventy" {
            say!(
                self.out,
                "   Eleventy copies only the files it is told to: add it with addPassthroughCopy in your config.\n"
            );
        }
    }

    /// Offers to list launchkit.yml in .gitignore, and reports whether it
    /// is listed there.
    fn offer_gitignore(&mut self) -> bool {
        let path = self.root.join(".gitignore");
        match fsutil::read_file(&path, 8 << 20) {
            Ok(content) => {
                if gitignore_covers_config(&content) {
                    return true;
                }
                if !self.yes_no("Add launchkit.yml to .gitignore?", false) {
                    return false;
                }
                let mut updated = content;
                if updated.last().is_some_and(|&b| b != b'\n') {
                    updated.push(b'\n');
                }
                updated.extend_from_slice(b"launchkit.yml\n");
                if let Err(e) = ignore::write_file(&path, &updated) {
                    say!(self.err, "⚠️  Could not update .gitignore: {e}\n");
                    return false;
                }
                say!(self.out, "✅ Added launchkit.yml to .gitignore\n");
                true
            }
            Err(ReadError::NotFound) => {
                if !self.yes_no("Create .gitignore with launchkit.yml?", false) {
                    return false;
                }
                if let Err(e) = ignore::write_file(&path, b"launchkit.yml\n") {
                    say!(self.err, "⚠️  Could not create .gitignore: {e}\n");
                    return false;
                }
                say!(self.out, "✅ Created .gitignore with launchkit.yml\n");
                true
            }
            Err(ReadError::Failed(_)) => false,
        }
    }

    /// Asks for a GitHub star the first time init runs for this user.
    fn star_once(&mut self) {
        let Some(dir) = self.home.as_ref().map(|h| h.join(".launchkit")) else {
            return;
        };
        let marker = dir.join("init_done");
        if !matches!(fs::metadata(&marker), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            return;
        }
        say!(
            self.out,
            "⭐ If you found this useful, please star us on GitHub:\n   https://github.com/afif1400/launchkit\n\n"
        );
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        if builder.create(&dir).is_ok() {
            let _ = fs::write(marker, b"");
        }
    }
}

fn url_text(answer: &str) -> String {
    String::from_utf8_lossy(&normalize_url(answer.as_bytes())).into_owned()
}

fn default_project_name(root: &Path) -> String {
    match root.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => "my-project".into(),
    }
}

/// ponytail: 16 bytes from the OS's random source without a new crate:
/// each `RandomState` is keyed from it, and SipHash under a secret key
/// gives unpredictable output.
fn random_key() -> String {
    use std::hash::BuildHasher;
    let state = std::collections::hash_map::RandomState::new();
    format!("{:016x}{:016x}", state.hash_one(0u8), state.hash_one(1u8))
}

/// launchkit.yml as init writes it: every field in a fixed order, with
/// two-space indents, the shape `ignore` then edits line by line.
fn config_text(
    root: &Path,
    project_name: &str,
    stack: &str,
    staging_url: &str,
    production_url: &str,
    declared: &BTreeSet<&str>,
    a: &Answers,
) -> String {
    let s = |v: &str| ignore::format_scalar(v, false).0;
    let mut t = format!("projectName: {}\nstack: {}\n", s(project_name), s(stack));
    if !staging_url.is_empty() || !production_url.is_empty() {
        t.push_str("urls:\n");
        if !staging_url.is_empty() {
            t += &format!("  staging: {}\n", s(staging_url));
        }
        if !production_url.is_empty() {
            t += &format!("  production: {}\n", s(production_url));
        }
    }
    t.push_str("services:\n");
    let mut ids: Vec<&str> = SERVICE_INFO
        .iter()
        .map(|(id, ..)| *id)
        .filter(|id| *id != "indexnow")
        .collect();
    ids.sort_unstable();
    for id in ids {
        t += &format!("  {id}:\n    declared: {}\n", declared.contains(id));
    }
    t.push_str("checks:\n  envParity:\n    enabled: true\n    envFile: .env\n    exampleFile: .env.example\n");
    if needs_health_endpoint(stack) {
        t.push_str("  healthEndpoint:\n    enabled: true\n    path: /health\n");
    }
    if declared.contains("stripe") {
        t.push_str("  stripeWebhook:\n    enabled: true\n    url: \"\"\n");
    }
    let layout = find_main_layout(root, stack);
    if !layout.is_empty() {
        t += &format!(
            "  seoMeta:\n    enabled: true\n    mainLayout: {}\n",
            s(&layout)
        );
    }
    // Left out without a URL, so the check turns on when one is added.
    if !a.production_url.is_empty() {
        t.push_str("  security:\n    enabled: true\n");
    }
    t += &format!(
        "  secrets:\n    enabled: true\n  adsTxt:\n    enabled: {}\n  license:\n    enabled: {}\n",
        a.ads, a.license
    );
    t += &format!(
        "  indexNow:\n    enabled: {}\n    key: {}\n  emailAuth:\n    enabled: {}\n",
        !a.index_now_key.is_empty(),
        s(&a.index_now_key),
        a.email_auth
    );
    if !a.mail_domain.is_empty() {
        t += &format!("    domain: {}\n", s(&a.mail_domain));
    }
    t += &format!("  humansTxt:\n    enabled: {}\n", a.humans_txt);
    t
}

/// App stacks are expected to expose /health. Other stacks get no
/// block, so the lenient health check runs whenever a URL is set.
fn needs_health_endpoint(stack: &str) -> bool {
    matches!(
        stack,
        "rails" | "node" | "next" | "laravel" | "django" | "python" | "go" | "rust"
    )
}

/// Whether a `.gitignore` has an effective rule for `launchkit.yml` at
/// the project root: comments, a leading `/`, `filepath.Match` globs and
/// `!` negations count, later rules overriding earlier ones. `**` is not
/// understood; a project that relies on it is just asked again.
fn gitignore_covers_config(content: &[u8]) -> bool {
    const TARGET: &str = "launchkit.yml";
    let mut ignored = false;
    for raw in content.split(|&b| b == b'\n') {
        let line = String::from_utf8_lossy(go_trim_space(raw));
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let negate = line.starts_with('!');
        let line = line.strip_prefix('!').unwrap_or(&line);
        let line = line.strip_prefix('/').unwrap_or(line);
        if line.ends_with('/') {
            continue;
        }
        if line == TARGET || path_match(line, TARGET) {
            ignored = !negate;
        }
    }
    ignored
}

const SEPARATOR: char = std::path::MAIN_SEPARATOR;
const ESCAPES: bool = !cfg!(windows);

/// `filepath.Match`, where a malformed pattern matches nothing.
fn path_match(pattern: &str, name: &str) -> bool {
    let mut pattern: &str = pattern;
    let mut name: &str = name;
    'pattern: while !pattern.is_empty() {
        let (star, chunk, rest) = scan_chunk(pattern);
        pattern = rest;
        if star && chunk.is_empty() {
            return !name.contains(SEPARATOR);
        }
        let first = match_chunk(chunk, name);
        if let Ok(Some(t)) = first {
            if t.is_empty() || !pattern.is_empty() {
                name = t;
                continue;
            }
        }
        if first.is_err() {
            return false;
        }
        if star {
            let mut i = 0;
            while i < name.len() && !name[i..].starts_with(SEPARATOR) {
                i += name[i..].chars().next().map_or(1, char::len_utf8);
                match match_chunk(chunk, &name[i..]) {
                    Ok(Some(t)) => {
                        if pattern.is_empty() && !t.is_empty() {
                            continue;
                        }
                        name = t;
                        continue 'pattern;
                    }
                    Ok(None) => {}
                    Err(()) => return false,
                }
            }
        }
        return false;
    }
    name.is_empty()
}

fn scan_chunk(pattern: &str) -> (bool, &str, &str) {
    let trimmed = pattern.trim_start_matches('*');
    let star = trimmed.len() != pattern.len();
    let bytes = trimmed.as_bytes();
    let mut in_range = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if ESCAPES && i + 1 < bytes.len() => i += 1,
            b'[' => in_range = true,
            b']' => in_range = false,
            b'*' if !in_range => break,
            _ => {}
        }
        i += 1;
    }
    (star, &trimmed[..i], &trimmed[i..])
}

/// The rest of `s` after `chunk` matches its start, None when it does
/// not, or Err for a malformed chunk.
fn match_chunk<'s>(mut chunk: &str, mut s: &'s str) -> Result<Option<&'s str>, ()> {
    let mut failed = false;
    while let Some(c) = chunk.chars().next() {
        if !failed && s.is_empty() {
            failed = true;
        }
        match c {
            '[' => {
                let mut r = '\0';
                if !failed {
                    r = s.chars().next().unwrap_or('\0');
                    s = &s[r.len_utf8()..];
                }
                chunk = &chunk[1..];
                let negated = chunk.starts_with('^');
                if negated {
                    chunk = &chunk[1..];
                }
                let mut matched = false;
                let mut ranges = 0;
                loop {
                    if ranges > 0 && chunk.starts_with(']') {
                        chunk = &chunk[1..];
                        break;
                    }
                    let lo;
                    (lo, chunk) = get_esc(chunk)?;
                    let mut hi = lo;
                    if let Some(after) = chunk.strip_prefix('-') {
                        (hi, chunk) = get_esc(after)?;
                    }
                    if lo <= r && r <= hi {
                        matched = true;
                    }
                    ranges += 1;
                }
                if matched == negated {
                    failed = true;
                }
            }
            '?' => {
                if !failed {
                    let r = s.chars().next().unwrap_or('\0');
                    if r == SEPARATOR {
                        failed = true;
                    }
                    s = &s[r.len_utf8()..];
                }
                chunk = &chunk[1..];
            }
            _ => {
                if c == '\\' && ESCAPES {
                    chunk = &chunk[1..];
                    if chunk.is_empty() {
                        return Err(());
                    }
                }
                let c = chunk.chars().next().unwrap_or('\0');
                if !failed {
                    if !s.starts_with(c) {
                        failed = true;
                        s = &s[s.chars().next().map_or(0, char::len_utf8)..];
                    } else {
                        s = &s[c.len_utf8()..];
                    }
                }
                chunk = &chunk[c.len_utf8()..];
            }
        }
    }
    Ok((!failed).then_some(s))
}

fn get_esc(chunk: &str) -> Result<(char, &str), ()> {
    let mut chunk = chunk;
    if chunk.is_empty() || chunk.starts_with(['-', ']']) {
        return Err(());
    }
    if ESCAPES && chunk.starts_with('\\') {
        chunk = &chunk[1..];
        if chunk.is_empty() {
            return Err(());
        }
    }
    let r = chunk.chars().next().unwrap_or('\0');
    let rest = &chunk[r.len_utf8()..];
    if rest.is_empty() || r == char::REPLACEMENT_CHARACTER {
        return Err(());
    }
    Ok((r, rest))
}

fn exists(root: &Path, rel: &str) -> bool {
    fs::metadata(root.join(rel)).is_ok()
}

fn read(root: &Path, rel: &str) -> Option<Vec<u8>> {
    fsutil::read_file(&root.join(rel), MAX_MANIFEST_BYTES).ok()
}

fn has(hay: &[u8], needle: &str) -> bool {
    let needle = needle.as_bytes();
    needle.is_empty() || hay.windows(needle.len()).any(|w| w == needle)
}

fn file_has(root: &Path, rel: &str, needle: &str) -> bool {
    read(root, rel).is_some_and(|c| has(&c, needle))
}

/// The subdirectories of `dir`, by name. Symlinks are not followed.
fn subdirs(dir: &Path) -> Vec<OsString> {
    let mut names: Vec<OsString> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name())
        .collect();
    names.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
    names
}

fn monorepo_apps(root: &Path) -> Vec<PathBuf> {
    MONOREPO_ROOTS
        .iter()
        .flat_map(|mono| {
            let dir = root.join(mono);
            subdirs(&dir).into_iter().map(move |name| dir.join(name))
        })
        .collect()
}

/// The project's stack, from the files present.
fn detect_stack(root: &Path) -> &'static str {
    let e = |rel: &str| exists(root, rel);
    let any = |rels: &[&str]| rels.iter().any(|r| exists(root, r));
    let pkg = |needle: &str| file_has(root, "package.json", needle);
    let next_configs = ["next.config.js", "next.config.mjs", "next.config.ts"];

    if e("Gemfile") && e("config/routes.rb") {
        return "rails";
    }
    if any(&next_configs)
        || monorepo_apps(root)
            .iter()
            .any(|app| next_configs.iter().any(|f| exists(app, f)))
    {
        return "next";
    }
    if e("artisan") && e("composer.json") {
        return "laravel";
    }
    if e("wp-config.php") || e("wp-content/themes") {
        return "wordpress";
    }
    // Craft ships a "craft" PHP console script at the root.
    if file_has(root, "craft", "Craft") || file_has(root, "composer.json", "craftcms/cms") {
        return "craft";
    }
    if any(&[
        "core/lib/Drupal.php",
        "web/core/lib/Drupal.php",
        "docroot/core/lib/Drupal.php",
    ]) || file_has(root, "composer.json", "drupal/core")
        || (e("sites/default") && e("core"))
    {
        return "drupal";
    }
    if pkg("\"ghost\"") || e("content/themes") {
        return "ghost";
    }
    if any(&["hugo.toml", "hugo.yaml", "hugo.json"])
        || (e("config.toml") && e("content") && e("themes"))
    {
        return "hugo";
    }
    if e("_config.yml") && (e("_posts") || e("_layouts")) {
        return "jekyll";
    }
    if any(&["gatsby-config.js", "gatsby-config.ts", "gatsby-config.mjs"]) {
        return "gatsby";
    }
    if any(&[".eleventy.js", "eleventy.config.js", "eleventy.config.mjs"]) || pkg("@11ty/eleventy")
    {
        return "eleventy";
    }
    if any(&["astro.config.mjs", "astro.config.ts", "astro.config.js"]) {
        return "astro";
    }
    if pkg("@strapi/strapi") || (e("src/api") && e("config/database.js")) {
        return "strapi";
    }
    // A headless CMS SDK inside a frontend app does not make it a CMS
    // project.
    let frontend = |with_bundler: bool| {
        let deps: &[&str] = &[
            "\"react\":",
            "\"next\":",
            "\"vue\":",
            "\"nuxt\":",
            "\"svelte\":",
            "\"@sveltejs/kit\":",
            "\"astro\":",
            "\"vite\":",
        ];
        let deps = if with_bundler { deps } else { &deps[..7] };
        deps.iter().any(|d| pkg(d))
    };
    if any(&["sanity.json", "sanity.config.ts", "sanity.config.js"])
        || (!frontend(true) && (pkg("\"sanity\":") || pkg("\"@sanity/")))
    {
        return "sanity";
    }
    if pkg("\"contentful\":") && !frontend(true) {
        return "contentful";
    }
    if any(&["prismicio.js", "slicemachine.config.json"]) || pkg("@prismicio") {
        return "prismic";
    }
    if e("go.mod") {
        return "go";
    }
    // A requirements.txt next to a frontend app does not make the
    // project a Python one.
    if any(&["requirements.txt", "pyproject.toml", "Pipfile"]) {
        if e("manage.py") {
            return "django";
        }
        if !frontend(false) {
            return "python";
        }
    }
    if e("Cargo.toml") {
        return "rust";
    }
    if any(&["public/index.php", "index.php", "web/index.php"]) {
        return "php";
    }
    if e("package.json") {
        if pkg("\"next\":") {
            return "next";
        }
        // Vite-based meta-frameworks before plain Vite: each has its own
        // layout file.
        if pkg("\"@sveltejs/kit\"") {
            return "svelte";
        }
        if pkg("\"@remix-run/") || any(&["remix.config.js", "remix.config.mjs"]) {
            return "remix";
        }
        if pkg("\"nuxt\"") || any(&["nuxt.config.ts", "nuxt.config.js", "nuxt.config.mjs"]) {
            return "nuxt";
        }
        if any(&["vite.config.js", "vite.config.ts", "vite.config.mjs"]) {
            return "vite";
        }
        if let Some(content) = read(root, "package.json") {
            for (needle, stack) in [
                ("\"react\"", "react"),
                ("\"vue\"", "vue"),
                ("\"svelte\"", "svelte"),
                ("\"@angular/core\"", "angular"),
            ] {
                if has(&content, needle) {
                    return stack;
                }
            }
            let lower = go_to_lower(&content);
            if has_html_files(root) && static_with_build_tools(lower.as_bytes()) {
                return "static";
            }
            if is_node_app(root, lower.as_bytes()) {
                return "node";
            }
        }
        if has_html_files(root) {
            return "static";
        }
        return "node";
    }
    if e("index.html") {
        return "static";
    }
    "unknown"
}

fn has_html_files(root: &Path) -> bool {
    [
        "", "public/", "dist/", "build/", "www/", "static/", "_site/", "out/",
    ]
    .iter()
    .any(|dir| exists(root, &format!("{dir}index.html")))
}

/// Whether a lowercased package.json holds only build tools such as
/// Tailwind, and nothing a Node app runs on.
fn static_with_build_tools(lower: &[u8]) -> bool {
    const APP: &[&str] = &[
        "express",
        "koa",
        "fastify",
        "hapi",
        "@hapi/hapi",
        "nest",
        "@nestjs/",
        "restify",
        "polka",
        "micro",
        "moleculer",
        "feathers",
        "@feathersjs/",
        "loopback",
        "adonis",
        "@adonisjs/",
        "sails",
        "meteor",
        "socket.io",
        "ws\"",
        "graphql",
        "apollo-server",
        "prisma",
        "sequelize",
        "typeorm",
        "mongoose",
        "mongodb",
        "pg\"",
        "mysql",
        "redis\"",
        "ioredis",
        "bull",
        "agenda",
        "node-cron",
        "puppeteer",
        "playwright",
        "electron",
        "\"react\"",
        "\"vue\"",
        "\"svelte\"",
        "\"@angular/core\"",
        "\"next\"",
        "nuxt",
        "gatsby",
        "remix",
        "@remix-run",
        "solid-js",
        "qwik",
        "preact",
    ];
    const BUILD: &[&str] = &[
        "tailwindcss",
        "postcss",
        "autoprefixer",
        "sass",
        "less",
        "stylus",
        "cssnano",
        "purgecss",
        "@tailwindcss/",
        "prettier",
        "eslint",
        "stylelint",
        "webpack",
        "parcel",
        "rollup",
        "esbuild",
        "terser",
        "uglify",
        "babel",
        "typescript",
        "live-server",
        "browser-sync",
        "http-server",
        "serve",
        "concurrently",
        "npm-run-all",
        "cross-env",
        "dotenv",
        "husky",
        "lint-staged",
    ];
    !APP.iter().any(|i| has(lower, i)) && BUILD.iter().any(|t| has(lower, t))
}

/// Whether the project looks like a Node application: an entry point, a
/// server framework, a script that runs node, or a JavaScript `main`.
fn is_node_app(root: &Path, lower: &[u8]) -> bool {
    const ENTRY_POINTS: &[&str] = &[
        "server.js",
        "server.ts",
        "app.js",
        "app.ts",
        "index.js",
        "index.ts",
        "main.js",
        "main.ts",
        "src/index.js",
        "src/index.ts",
        "src/server.js",
        "src/server.ts",
        "src/app.js",
        "src/app.ts",
    ];
    for entry in ENTRY_POINTS {
        if !exists(root, entry) {
            continue;
        }
        // index.js alone may be a build tool's config.
        if *entry != "index.js" && *entry != "index.ts" {
            return true;
        }
        if read(root, entry).is_some_and(|c| {
            [
                "listen(",
                "createServer",
                "express()",
                "new Koa",
                "fastify(",
            ]
            .iter()
            .any(|p| has(&c, p))
        }) {
            return true;
        }
    }
    const SERVERS: &[&str] = &[
        "\"express\"",
        "\"koa\"",
        "\"fastify\"",
        "\"hapi\"",
        "\"@hapi/hapi\"",
        "\"@nestjs/core\"",
        "\"restify\"",
        "\"polka\"",
        "\"micro\"",
        "\"moleculer\"",
        "\"@feathersjs/feathers\"",
        "\"loopback\"",
        "\"@adonisjs/core\"",
        "\"sails\"",
        "\"socket.io\"",
    ];
    if SERVERS.iter().any(|s| has(lower, s)) {
        return true;
    }
    let after = |key: &str, len: usize| -> Option<&[u8]> {
        let at = lower.windows(key.len()).position(|w| w == key.as_bytes())?;
        Some(&lower[at..lower.len().min(at + len)])
    };
    for script in ["\"start\":", "\"dev\":", "\"serve\":"] {
        if after(script, 150).is_some_and(|s| {
            ["node ", "ts-node", "nodemon", "tsx ", "npx ts-node"]
                .iter()
                .any(|p| has(s, p))
        }) {
            return true;
        }
    }
    after("\"main\":", 80).is_some_and(|s| has(s, ".js\"") && !has(s, ".d.ts"))
}

fn stack_name(stack: &str) -> &str {
    match stack {
        "rails" => "Ruby on Rails",
        "next" => "Next.js",
        "node" => "Node.js",
        "react" => "React",
        "vue" => "Vue.js",
        "vite" => "Vite",
        "svelte" => "Svelte",
        "angular" => "Angular",
        "remix" => "Remix",
        "nuxt" => "Nuxt",
        "laravel" => "Laravel",
        "django" => "Django",
        "python" => "Python",
        "go" => "Go",
        "rust" => "Rust",
        "php" => "PHP",
        "static" => "Static Site",
        "wordpress" => "WordPress",
        "craft" => "Craft CMS",
        "drupal" => "Drupal",
        "ghost" => "Ghost",
        "hugo" => "Hugo",
        "jekyll" => "Jekyll",
        "gatsby" => "Gatsby",
        "eleventy" => "Eleventy (11ty)",
        "astro" => "Astro",
        "strapi" => "Strapi",
        "sanity" => "Sanity",
        "contentful" => "Contentful",
        "prismic" => "Prismic",
        _ => stack,
    }
}

/// The framework's version, for the terminal.
fn stack_version(root: &Path, stack: &str) -> String {
    sanitize(&match stack {
        "craft" => composer_version(root, "craftcms/cms"),
        "laravel" => composer_version(root, "laravel/framework"),
        "drupal" => composer_version(root, "drupal/core"),
        "wordpress" => read(root, "wp-includes/version.php")
            .and_then(|c| {
                let re = Regex::new(r"\$wp_version\s*=\s*'([^']+)'").ok()?;
                Some(String::from_utf8_lossy(re.captures(&c)?.get(1)?.as_bytes()).into_owned())
            })
            .unwrap_or_default(),
        "next" => npm_version(root, "next"),
        "gatsby" => npm_version(root, "gatsby"),
        "astro" => npm_version(root, "astro"),
        "eleventy" => npm_version(root, "@11ty/eleventy"),
        "ghost" => npm_version(root, "ghost"),
        "strapi" => npm_version(root, "@strapi/strapi"),
        "sanity" => npm_version(root, "sanity"),
        "jekyll" => gem_version(root, "jekyll"),
        "rails" => gem_version(root, "rails"),
        _ => String::new(),
    })
}

type Versions = std::collections::HashMap<String, String>;

#[derive(serde::Deserialize)]
struct Package {
    name: Option<String>,
    version: Option<String>,
}

#[derive(serde::Deserialize)]
struct Version {
    version: Option<String>,
}

fn json<T: serde::de::DeserializeOwned>(root: &Path, rel: &str) -> Option<T> {
    serde_json::from_slice(&read(root, rel)?).ok()
}

fn composer_version(root: &Path, pkg: &str) -> String {
    #[derive(serde::Deserialize)]
    struct Lock {
        packages: Option<Vec<Package>>,
    }
    #[derive(serde::Deserialize)]
    struct Manifest {
        require: Option<Versions>,
    }
    if let Some(lock) = json::<Lock>(root, "composer.lock") {
        for p in lock.packages.unwrap_or_default() {
            if p.name.as_deref() == Some(pkg) {
                let v = p.version.unwrap_or_default();
                return v.strip_prefix('v').unwrap_or(&v).to_string();
            }
        }
    }
    json::<Manifest>(root, "composer.json")
        .and_then(|m| m.require?.remove(pkg))
        .map(|v| v.strip_prefix('^').unwrap_or(&v).to_string())
        .unwrap_or_default()
}

fn npm_version(root: &Path, pkg: &str) -> String {
    #[derive(serde::Deserialize)]
    struct Lock {
        packages: Option<std::collections::HashMap<String, Version>>,
        dependencies: Option<std::collections::HashMap<String, Version>>,
    }
    #[derive(serde::Deserialize)]
    struct Manifest {
        dependencies: Option<Versions>,
        #[serde(rename = "devDependencies")]
        dev_dependencies: Option<Versions>,
    }
    if let Some(mut lock) = json::<Lock>(root, "package-lock.json") {
        let found = lock
            .packages
            .as_mut()
            .and_then(|p| p.remove(&format!("node_modules/{pkg}")))
            .or_else(|| lock.dependencies.as_mut()?.remove(pkg));
        if let Some(found) = found {
            return found.version.unwrap_or_default();
        }
    }
    json::<Manifest>(root, "package.json")
        .and_then(|m| {
            m.dependencies
                .and_then(|mut d| d.remove(pkg))
                .or_else(|| m.dev_dependencies?.remove(pkg))
        })
        .map(|v| v.strip_prefix('^').unwrap_or(&v).to_string())
        .unwrap_or_default()
}

fn gem_version(root: &Path, gem: &str) -> String {
    let Some(content) = read(root, "Gemfile.lock") else {
        return String::new();
    };
    Regex::new(&format!(r"(?m)^\s+{} \(([^)]+)\)", regex::escape(gem)))
        .ok()
        .and_then(|re| re.captures(&content)?.get(1))
        .map(|m| String::from_utf8_lossy(m.as_bytes()).into_owned())
        .unwrap_or_default()
}

// PP-32 adds the scan's own layout table; after it merges, init should
// use that one table.

/// Where each stack keeps the file that holds the site's `<head>`. A `*`
/// stands for a directory named after the project's own theme.
#[rustfmt::skip]
const STACK_LAYOUTS: &[(&str, &[&str])] = &[
    ("rails", &["app/views/layouts/application.html.erb", "app/views/layouts/base.html.erb"]),
    ("next", &[
        "app/layout.tsx", "app/layout.js", "app/layout.jsx",
        "src/app/layout.tsx", "src/app/layout.js", "src/app/layout.jsx",
        "pages/_document.tsx", "pages/_document.js", "pages/_app.tsx", "pages/_app.js",
        "src/pages/_document.tsx", "src/pages/_document.js",
        "src/pages/_app.tsx", "src/pages/_app.js",
    ]),
    ("node", &["views/layout.ejs", "views/layout.pug", "views/layout.hbs"]),
    ("react", &["index.html", "public/index.html", "src/index.html"]),
    ("vite", &["index.html", "src/index.html"]),
    ("vue", &["index.html", "public/index.html", "src/App.vue"]),
    ("svelte", &["src/app.html", "index.html"]),
    ("angular", &["src/index.html"]),
    ("remix", &["app/root.tsx", "app/root.jsx"]),
    ("nuxt", &["app.vue", "app/app.vue", "layouts/default.vue", "nuxt.config.ts", "nuxt.config.js"]),
    ("laravel", &[
        "resources/views/layouts/app.blade.php",
        "resources/views/layouts/main.blade.php",
        "resources/views/layout.blade.php",
    ]),
    ("django", &["templates/base.html", "templates/layout.html"]),
    ("static", &["index.html"]),
    ("wordpress", &["wp-content/themes/*/header.php"]),
    ("craft", &[
        "templates/_layout.twig", "templates/_layout.html",
        "templates/_layouts/main.twig", "templates/_layouts/base.twig",
    ]),
    ("drupal", &[
        "web/themes/custom/*/templates/html.html.twig",
        "web/themes/custom/*/templates/layout/html.html.twig",
        "themes/custom/*/templates/html.html.twig",
        "themes/custom/*/templates/layout/html.html.twig",
    ]),
    ("ghost", &["content/themes/*/default.hbs"]),
    ("hugo", &["layouts/_default/baseof.html", "themes/*/layouts/_default/baseof.html"]),
    ("jekyll", &["_layouts/default.html", "_layouts/base.html", "_includes/head.html"]),
    ("gatsby", &[
        "src/components/layout.js", "src/components/layout.tsx",
        "src/components/Layout.js", "src/templates/page.js",
    ]),
    ("eleventy", &["_includes/layout.njk", "_includes/base.njk", "_includes/layout.liquid"]),
    ("astro", &["src/layouts/Layout.astro", "src/layouts/BaseLayout.astro", "src/layouts/Base.astro"]),
];

/// Tried for every stack after its own list.
#[rustfmt::skip]
const FALLBACK_LAYOUTS: &[&str] = &[
    "partials/header.php", "includes/header.php", "inc/header.php", "templates/header.php",
    "views/partials/header.php", "views/includes/header.php", "app/views/header.php",
    "resources/views/partials/header.php", "public/index.php", "index.php",
    "index.html", "public/index.html", "src/index.html",
    "views/layout.ejs", "views/layout.pug", "views/layout.hbs", "views/layouts/main.hbs",
    "views/layouts/main.ejs",
    "src/App.tsx", "src/App.jsx", "src/App.js", "src/App.vue", "src/App.svelte", "src/app.html",
    "app/root.tsx", "app/root.jsx", "src/main.tsx", "src/main.jsx", "src/main.js",
    "app/layout.tsx", "app/layout.jsx", "app/layout.js", "src/app/layout.tsx",
    "src/app/layout.js", "pages/_app.tsx", "pages/_app.jsx", "pages/_app.js",
    "pages/_document.tsx", "pages/_document.jsx", "pages/_document.js",
    "templates/base.twig", "templates/_layout.twig", "templates/layout.twig",
    "templates/base.html.twig",
    "resources/views/layouts/app.blade.php", "resources/views/layout.blade.php",
    "resources/views/layouts/main.blade.php",
    "app/views/layouts/application.html.erb",
    "templates/base.html", "templates/layout.html", "views/base.html", "views/layout.html",
    "_layouts/default.html", "_includes/head.html", "layouts/_default/baseof.html",
    "src/layouts/Layout.astro", "_includes/layout.njk",
];

/// The project-relative path of the file most likely to hold the site's
/// `<head>`, or "": the stack's own locations at the root, then in each
/// monorepo app, then the conventions every stack shares.
fn find_main_layout(root: &Path, stack: &str) -> String {
    let own = STACK_LAYOUTS
        .iter()
        .find(|(s, _)| *s == stack)
        .map_or(&[][..], |(_, l)| *l);
    if let Some(found) = first_existing(root, "", own) {
        return found;
    }
    for mono in MONOREPO_ROOTS {
        for app in subdirs(&root.join(mono)) {
            let prefix = format!("{mono}/{}", app.to_string_lossy());
            if let Some(found) = first_existing(root, &prefix, own) {
                return found;
            }
        }
    }
    first_existing(root, "", FALLBACK_LAYOUTS).unwrap_or_default()
}

fn first_existing(root: &Path, prefix: &str, candidates: &[&str]) -> Option<String> {
    let is_file = |rel: &str| fs::metadata(root.join(rel)).is_ok_and(|m| !m.is_dir());
    for candidate in candidates {
        let rel = if prefix.is_empty() {
            candidate.to_string()
        } else {
            format!("{prefix}/{candidate}")
        };
        let Some((dir, after)) = rel.split_once("/*/") else {
            if is_file(&rel) {
                return Some(rel);
            }
            continue;
        };
        let mut names: Vec<OsString> = fs::read_dir(root.join(dir))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        names.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
        for name in names {
            let found = format!("{dir}/{}/{after}", name.to_string_lossy());
            if is_file(&found) {
                return Some(found);
            }
        }
    }
    None
}

/// The directory, relative to the project root, whose files the site
/// serves at its own root. "." is the project root itself.
fn web_root(root: &Path, stack: &str) -> &'static str {
    // The source directory, never the build output.
    match stack {
        "rails" | "laravel" | "next" | "node" | "astro" => return "public",
        "craft" | "drupal" => return "web",
        "django" | "hugo" | "gatsby" => return "static",
        "jekyll" | "wordpress" => return ".",
        "ghost" => return "content",
        _ => {}
    }
    let is_dir = |d: &str| fs::metadata(root.join(d)).is_ok_and(|m| m.is_dir());
    if stack == "eleventy" {
        return ["src", "public"]
            .into_iter()
            .find(|d| is_dir(d))
            .unwrap_or(".");
    }
    [
        "public", "static", "web", "www", "dist", "build", "_site", "out",
    ]
    .into_iter()
    .find(|d| is_dir(d))
    .unwrap_or("public")
}

/// The services the project uses, by catalog ID, in ID order.
fn detect_services(root: &Path, err: &mut dyn Write) -> Vec<&'static str> {
    let mut found = BTreeSet::new();
    const NODE_KEYS: &[&str] = &[
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
    ];
    let manifests = std::iter::once(root.to_path_buf()).chain(monorepo_apps(root));
    for dir in manifests {
        if let Some(raw) = read(&dir, "package.json") {
            from_manifest(
                &go_to_lower(manifest_dependencies(&raw, NODE_KEYS)),
                &mut found,
            );
        }
    }
    if let Some(raw) = read(root, "Gemfile") {
        from_manifest(&go_to_lower(strip_hash_comments(&raw)), &mut found);
    }
    if let Some(raw) = read(root, "Gemfile.lock") {
        from_manifest(&go_to_lower(&raw), &mut found);
    }
    if let Some(raw) = read(root, "composer.json") {
        let deps = manifest_dependencies(&raw, &["require", "require-dev"]);
        from_manifest(&go_to_lower(deps), &mut found);
    }
    for dir in std::iter::once(root.to_path_buf()).chain(monorepo_apps(root)) {
        for name in ENV_FILES {
            from_env_file(&dir.join(name), &mut found);
        }
    }
    from_sources(root, &mut found, err);
    if !found.contains("indexnow") && (has_key_file(root) || dynamic_index_now(root).0) {
        found.insert("indexnow");
    }
    let mut ids: Vec<&'static str> = found.into_iter().collect();
    ids.sort_unstable();
    ids
}

fn from_manifest(content: &str, found: &mut BTreeSet<&'static str>) {
    for (id, needles) in MANIFEST_PATTERNS {
        if needles.iter().any(|n| content.contains(n)) {
            found.insert(id);
        }
    }
}

/// Just the dependency sections of a JSON manifest, compacted, so a
/// description or script name that mentions a service does not count.
/// A manifest that does not parse is returned whole.
fn manifest_dependencies(raw: &[u8], keys: &[&str]) -> Vec<u8> {
    type Sections<'a> = Option<std::collections::BTreeMap<String, &'a serde_json::value::RawValue>>;
    let Ok(manifest) = serde_json::from_slice::<Sections>(raw) else {
        return raw.to_vec();
    };
    let mut out = b"{".to_vec();
    for (key, section) in manifest.iter().flatten() {
        if !keys.contains(&key.as_str()) {
            continue;
        }
        if out.len() > 1 {
            out.push(b',');
        }
        out.extend_from_slice(format!("\"{key}\":").as_bytes());
        compact_json(section.get().as_bytes(), &mut out);
    }
    out.push(b'}');
    out
}

/// JSON without the whitespace between tokens.
fn compact_json(json: &[u8], out: &mut Vec<u8>) {
    let mut in_string = false;
    let mut escaped = false;
    for &b in json {
        if in_string {
            in_string = escaped || b != b'"';
            escaped = !escaped && b == b'\\';
        } else if b == b'"' {
            in_string = true;
        } else if b" \t\r\n".contains(&b) {
            continue;
        }
        out.push(b);
    }
}

/// A Gemfile without its `#` comments: a commented-out gem is not a
/// dependency. A `#` inside quotes stays.
fn strip_hash_comments(content: &[u8]) -> Vec<u8> {
    let lines: Vec<&[u8]> = content
        .split(|&b| b == b'\n')
        .map(|line| {
            if go_trim_space(line).starts_with(b"#") {
                return &line[..0];
            }
            let Some(at) = line.windows(2).position(|w| w == b" #") else {
                return line;
            };
            let count = |q: u8| line[..at].iter().filter(|&&b| b == q).count();
            if count(b'"') % 2 == 0 && count(b'\'') % 2 == 0 {
                &line[..at]
            } else {
                line
            }
        })
        .collect();
    lines.join(&b'\n')
}

/// bufio.Scanner's longest line; a longer one ends the scan.
const MAX_ENV_LINE: usize = 64 << 10;

fn from_env_file(path: &Path, found: &mut BTreeSet<&'static str>) {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return;
    }
    let Ok(file) = fs::File::open(path) else {
        return;
    };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return;
    }
    let mut reader = std::io::BufReader::new(file);
    let mut line = Vec::new();
    loop {
        line.clear();
        let limit = (MAX_ENV_LINE + 1) as u64;
        match reader.by_ref().take(limit).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let body = line.strip_suffix(b"\n").unwrap_or(&line);
        if body.len() >= MAX_ENV_LINE {
            return;
        }
        let key = env_line_key(body.strip_suffix(b"\r").unwrap_or(body));
        for (id, prefixes) in ENV_PATTERNS {
            if prefixes.iter().any(|p| key.starts_with(p)) {
                found.insert(id);
            }
        }
    }
}

/// The upper-cased start of an env line, without leading space or a
/// shell `export `. A comment yields "".
fn env_line_key(line: &[u8]) -> String {
    let line = line.strip_prefix("\u{feff}".as_bytes()).unwrap_or(line);
    let line = go_trim_space(line);
    if line.starts_with(b"#") {
        return String::new();
    }
    let line = match line.strip_prefix(b"export") {
        Some(rest) if rest.starts_with(b" ") || rest.starts_with(b"\t") => go_trim_space(rest),
        _ => line,
    };
    String::from_utf8_lossy(line).to_uppercase()
}

/// Directories no detection walk enters, at any depth: dependencies,
/// build output, caches and vendored agent tooling.
#[rustfmt::skip]
const SKIP_DIRS: &[&str] = &[
    "node_modules", "vendor", ".git", "dist", "out", "target", ".next", ".nuxt", ".svelte-kit",
    ".output", ".vercel", "coverage", "__pycache__", ".venv", "venv", "site-packages", ".cache",
    "tmp", "logs", "testdata", "cpresources", "wp-admin", "wp-includes", ".agents", ".claude",
];

/// Skipped only directly under the project root, where they hold a web
/// root's compiled assets, storage or build output.
const SKIP_ROOT_DIRS: &[&str] = &["web", "public", "storage", "log", "build"];

#[rustfmt::skip]
const SOURCE_EXTS: &[&str] = &[
    ".html", ".htm", ".erb", ".twig", ".vue", ".svelte", ".astro", ".php", ".tsx", ".ts",
    ".jsx", ".js", ".rb", ".py", ".go", ".rs", ".java", ".cs", ".yaml", ".yml", ".toml",
];

#[rustfmt::skip]
const HTML_LIKE_EXTS: &[&str] = &[
    ".html", ".htm", ".erb", ".twig", ".php", ".vue", ".svelte", ".astro", ".tsx", ".jsx",
];

/// The patterns also matched in a page's external scripts.
#[rustfmt::skip]
const SCRIPT_SERVICES: &[&str] = &[
    "plausible", "fathom", "umami", "fullres", "datafast", "google_analytics", "posthog",
    "hotjar", "mixpanel", "segment", "intercom", "crisp",
];

const MAX_EXTERNAL_SCRIPTS: usize = 10;

/// `filepath.Ext`, lowercased.
fn ext(name: &OsStr) -> String {
    let name = name.as_encoded_bytes();
    match name.iter().rposition(|&b| b == b'.') {
        Some(i) => String::from_utf8_lossy(&name[i..]).to_ascii_lowercase(),
        None => String::new(),
    }
}

/// Calls `visit` on every file under `root` in name order, entering a
/// directory only when `enter(path, name, depth)` allows. Symlinks are
/// not followed. `visit` returns false to stop the walk.
fn walk(
    root: &Path,
    enter: &dyn Fn(&Path, &OsStr, usize) -> bool,
    visit: &mut dyn FnMut(&Path, &OsStr) -> bool,
) {
    fn go(
        dir: &Path,
        depth: usize,
        enter: &dyn Fn(&Path, &OsStr, usize) -> bool,
        visit: &mut dyn FnMut(&Path, &OsStr) -> bool,
    ) -> bool {
        let Ok(entries) = fs::read_dir(dir) else {
            return true;
        };
        let mut entries: Vec<_> = entries
            .flatten()
            .map(|e| (e.file_name(), e.file_type().is_ok_and(|t| t.is_dir())))
            .collect();
        entries.sort_by(|a, b| a.0.as_encoded_bytes().cmp(b.0.as_encoded_bytes()));
        for (name, is_dir) in entries {
            let path = dir.join(&name);
            let more = if is_dir {
                !enter(&path, &name, depth + 1) || go(&path, depth + 1, enter, visit)
            } else {
                visit(&path, &name)
            };
            if !more {
                return false;
            }
        }
        true
    }
    if enter(root, root.as_os_str(), 0) {
        go(root, 0, enter, visit);
    }
}

fn source_patterns() -> &'static RegexSet {
    static SET: OnceLock<RegexSet> = OnceLock::new();
    SET.get_or_init(|| {
        RegexSet::new(SOURCE_PATTERNS.iter().map(|(_, p)| format!("(?-u){p}")))
            .expect("source patterns compile")
    })
}

/// Services named in templates and source files, and in the external
/// scripts those templates load.
fn from_sources(root: &Path, found: &mut BTreeSet<&'static str>, err: &mut dyn Write) {
    let patterns = source_patterns();
    static SCRIPT_SRC: OnceLock<Regex> = OnceLock::new();
    let script_src = SCRIPT_SRC.get_or_init(|| {
        Regex::new(r#"(?-u)<script[^>]+src=["']([^"']+)["']"#).expect("script pattern compiles")
    });
    let mut scripts: Vec<String> = Vec::new();
    let enter = |path: &Path, name: &OsStr, depth: usize| {
        let name = name.to_string_lossy();
        if depth > 0
            && (SKIP_DIRS.contains(&name.as_ref())
                || (depth == 1 && SKIP_ROOT_DIRS.contains(&name.as_ref())))
        {
            return false;
        }
        // Bundled WordPress plugins and uploads name services the site
        // only supports.
        let slashed = fsutil::to_slash(path.as_os_str().as_encoded_bytes().to_vec());
        let slashed = String::from_utf8_lossy(&slashed);
        !(slashed.contains("/wp-content/plugins")
            || slashed.contains("/wp-content/uploads")
            || slashed.ends_with("wp-content/plugins")
            || slashed.ends_with("wp-content/uploads"))
    };
    walk(root, &enter, &mut |path, name| {
        let ext = ext(name);
        if !SOURCE_EXTS.contains(&ext.as_str()) {
            return true;
        }
        let Ok(content) = fsutil::read_file(path, 1 << 20) else {
            return true;
        };
        for i in patterns.matches(&content) {
            found.insert(SOURCE_PATTERNS[i].0);
        }
        if HTML_LIKE_EXTS.contains(&ext.as_str()) {
            for c in script_src.captures_iter(&content) {
                let src = &c[1];
                if scripts.len() < MAX_EXTERNAL_SCRIPTS
                    && (src.starts_with(b"http://") || src.starts_with(b"https://"))
                {
                    scripts.push(String::from_utf8_lossy(src).into_owned());
                }
            }
        }
        true
    });
    if !scripts.is_empty() {
        from_external_scripts(&scripts, found, err);
    }
}

/// Fetches each script (they come from the project, so the client
/// refuses private addresses) and matches the analytics and chat
/// patterns in it.
fn from_external_scripts(urls: &[String], found: &mut BTreeSet<&'static str>, err: &mut dyn Write) {
    let client = http::Client::new(Duration::from_secs(5), &[]);
    let deadline = Instant::now() + Duration::from_secs(15);
    let patterns = source_patterns();
    say!(err, "Checking external scripts");
    for url in urls {
        if Instant::now() > deadline {
            say!(err, " (timeout)\n");
            return;
        }
        say!(err, ".");
        let response = match client.get(url) {
            Ok(r) => r,
            Err(e) => {
                let text = e.to_string();
                if text.starts_with("timeout") || text.contains("timed out") {
                    say!(err, "\n  ⚠️  {} timed out", sanitize(host_of(url)));
                }
                continue;
            }
        };
        if response.status != 200 {
            continue;
        }
        let mut body = Vec::new();
        if response
            .into_body()
            .take(100 << 10)
            .read_to_end(&mut body)
            .is_err()
        {
            continue;
        }
        let body = go_to_lower(&body);
        for i in patterns.matches(body.as_bytes()) {
            let id = SOURCE_PATTERNS[i].0;
            if SCRIPT_SERVICES.contains(&id) {
                found.insert(id);
            }
        }
    }
    say!(err, " done\n");
}

fn host_of(url: &str) -> &str {
    let rest = url.strip_prefix("https://").unwrap_or(url);
    let rest = rest.strip_prefix("http://").unwrap_or(rest);
    rest.split('/').next().unwrap_or(rest)
}

const KEY_FILE_DIRS: &[&str] = &["public", "web", "static", "_site", "dist", ""];

fn is_key_file_name(name: &[u8]) -> bool {
    name.len() == 36
        && name.ends_with(b".txt")
        && name[..32]
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
}

/// The `<key>.txt` files in the web roots, in directory then name order.
fn key_files(root: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for dir in KEY_FILE_DIRS {
        let dir = root.join(dir);
        let mut names: Vec<OsString> = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| !e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name())
            .filter(|n| is_key_file_name(n.as_encoded_bytes()))
            .collect();
        names.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
        for name in names {
            let key = name.to_string_lossy()[..32].to_string();
            out.push((dir.join(&name), key));
        }
    }
    out
}

fn has_key_file(root: &Path) -> bool {
    !key_files(root).is_empty()
}

/// The project's IndexNow key: from an env file, a key file in a web
/// root whose content is its name, or a dynamically served key.
fn detect_index_now_key(root: &Path) -> String {
    const NAMES: &[&str] = &["INDEXNOW_API_KEY=", "INDEXNOW_KEY=", "INDEX_NOW_KEY="];
    for name in ENV_FILES {
        let Some(content) = read(root, name) else {
            continue;
        };
        for line in content.split(|&b| b == b'\n') {
            let line = go_trim_space(line);
            let upper = String::from_utf8_lossy(line).to_uppercase();
            if !NAMES.iter().any(|n| upper.starts_with(n)) {
                continue;
            }
            let Some(at) = line.iter().position(|&b| b == b'=') else {
                continue;
            };
            let value = go_trim_space(&line[at + 1..]);
            let start = value.iter().position(|b| !b"\"'".contains(b));
            let end = value.iter().rposition(|b| !b"\"'".contains(b));
            let key = match (start, end) {
                (Some(s), Some(e)) => &value[s..=e],
                _ => &value[..0],
            };
            if !key.is_empty() && key != b"your_key_here" {
                return String::from_utf8_lossy(key).into_owned();
            }
        }
    }
    for (path, key) in key_files(root) {
        if fsutil::read_file(&path, 1024).is_ok_and(|c| go_trim_space(&c) == key.as_bytes()) {
            return key;
        }
    }
    dynamic_index_now(root).1
}

#[rustfmt::skip]
const INDEX_NOW_EXTS: &[&str] = &[
    ".go", ".rb", ".php", ".py", ".js", ".ts", ".jsx", ".tsx", ".mjs", ".cjs", ".cs", ".ex",
    ".exs", ".rs", ".java", ".kt", ".scala", ".sh", ".bash", ".yml", ".yaml", ".toml", ".cr",
    ".dart", "",
];

/// Caps each read so the walk never slurps a compiled binary.
const MAX_INDEX_NOW_SCAN_BYTES: u64 = 256 << 10;

/// Looks through source and script files for an IndexNow integration
/// with no key file: a route serving `{key}.txt`, the key as a constant,
/// or a deploy script pinging the API. Returns whether one was found,
/// and its lowercased key when it can be read.
fn dynamic_index_now(root: &Path) -> (bool, String) {
    let mut found = false;
    let mut key = String::new();
    let enter = |_: &Path, name: &OsStr, depth: usize| {
        let name = name.to_string_lossy();
        depth == 0 || !(SKIP_DIRS.contains(&name.as_ref()) || name == "build")
    };
    walk(root, &enter, &mut |path, name| {
        if !INDEX_NOW_EXTS.contains(&ext(name).as_str())
            || name == "launchkit.yml"
            || name == "launchkit.yaml"
        {
            return true;
        }
        let Ok(content) = fsutil::read_file(path, MAX_INDEX_NOW_SCAN_BYTES) else {
            return true;
        };
        let lower = content.to_ascii_lowercase();
        if !has(&lower, "indexnow") && !has(&lower, "index_now") {
            return true;
        }
        found = true;
        if key.is_empty() {
            key = extract_index_now_key(&content);
        }
        key.is_empty()
    });
    (found, key)
}

/// The 32-hex IndexNow key in a file that mentions IndexNow, most
/// telling form first: a served `{key}.txt`, an IndexNow-named
/// assignment, any `key` assignment, then the file's only hex token.
fn extract_index_now_key(content: &[u8]) -> String {
    static RES: OnceLock<[Regex; 4]> = OnceLock::new();
    let [file, assign, named, hex] = RES.get_or_init(|| {
        [
            r"(?-u)([a-f0-9]{32})\.txt",
            r#"(?i-u)index[_]?now[_a-z0-9]*["']?\s*[:=]\s*["']?([a-f0-9]{32})"#,
            r#"(?i-u)key["']?\s*[:=]\s*["']?([a-f0-9]{32})"#,
            r"(?-u)\b([a-f0-9]{32})\b",
        ]
        .map(|p| Regex::new(p).expect("IndexNow patterns compile"))
    });
    let text = |b: &[u8]| String::from_utf8_lossy(b).to_ascii_lowercase();
    let lower = content.to_ascii_lowercase();
    if let Some(c) = file.captures(&lower) {
        return text(&c[1]);
    }
    if let Some(c) = assign.captures(content) {
        return text(&c[1]);
    }
    if let Some(m) = named.captures(content).and_then(|c| c.get(1)) {
        if standalone(content, m.end()) {
            return text(m.as_bytes());
        }
    }
    let mut tokens: Vec<&[u8]> = Vec::new();
    for m in hex.find_iter(&lower) {
        let before_dash = m.start() > 0 && lower[m.start() - 1] == b'-';
        if standalone(&lower, m.end()) && !before_dash && !tokens.contains(&m.as_bytes()) {
            tokens.push(m.as_bytes());
        }
    }
    match tokens.as_slice() {
        [only] => text(only),
        _ => String::new(),
    }
}

/// Whether the token ending at `end` really ends there: a Mailchimp API
/// key is 32 hex characters followed by `-us6`.
fn standalone(s: &[u8], end: usize) -> bool {
    s.get(end)
        .is_none_or(|&c| !(c == b'-' || c == b'_' || c.is_ascii_alphanumeric()))
}

/// Dependency names and other text that show a service in a lowercased
/// manifest.
#[rustfmt::skip]
const MANIFEST_PATTERNS: &[(&str, &[&str])] = &[
    ("stripe", &["stripe"]),
    ("paypal", &["paypal", "@paypal"]),
    ("braintree", &["braintree/braintree", r#""braintree":"#, "gem 'braintree'", r#"gem "braintree""#, "    braintree (", r#"braintree\gateway"#, "braintree::", "braintree.braintreegateway", "braintree.environment", "braintreepayments", "braintree_merchant_id", "braintree_public_key", "braintree_private_key"]),
    ("paddle", &["@paddle/", "paddle-node", "paddle.com", r#""paddle":"#]),
    ("lemonsqueezy", &["@lemonsqueezy", "lemonsqueezy/"]),
    ("sentry", &["@sentry/", "sentry-", "sentry.io", r#""sentry":"#]),
    ("bugsnag", &["bugsnag"]),
    ("rollbar", &["rollbar"]),
    ("honeybadger", &["honeybadger"]),
    ("datadog", &["datadog", "dd-trace"]),
    ("newrelic", &["newrelic", "new-relic"]),
    ("logrocket", &["logrocket"]),
    ("postmark", &["postmarkapp", "postmark-", r#""postmark":"#, "@wildbit/postmark"]),
    ("sendgrid", &["sendgrid", "@sendgrid"]),
    ("mailgun", &["mailgun"]),
    ("aws_ses", &["aws-sdk-ses", "@aws-sdk/client-ses", "craft-amazon-ses", "amazon-ses"]),
    ("resend", &["resend.com", r#""resend":"#, "@resend/", "from resend"]),
    ("mailchimp", &["mailchimp", "@mailchimp"]),
    ("convertkit", &["convertkit", "app.kit.com"]),
    ("beehiiv", &["beehiiv"]),
    ("aweber", &["aweber"]),
    ("activecampaign", &["activecampaign"]),
    ("campaignmonitor", &["campaignmonitor", "campaign-monitor", "createsend"]),
    ("drip", &["getdrip", "drip.com"]),
    ("klaviyo", &["klaviyo"]),
    ("buttondown", &["buttondown"]),
    ("plausible", &["plausible-tracker", "plausible.io"]),
    ("fathom", &["usefathom", "fathom-client", r#""fathom":"#]),
    ("umami", &["@umami/", "umami-analytics"]),
    ("fullres", &["fullres"]),
    ("datafast", &["datafast", "datafa.st"]),
    ("mixpanel", &["mixpanel"]),
    ("amplitude", &["@amplitude/", "amplitude-js", "amplitude.com", r#""amplitude":"#]),
    ("segment", &["@segment/", "segment.com", "analytics-node", r#""@segment"#]),
    ("hotjar", &["hotjar"]),
    ("google_analytics", &["react-ga", "vue-gtag"]),
    ("posthog", &["posthog"]),
    ("auth0", &["auth0", "@auth0/"]),
    ("clerk", &["@clerk/", "clerk-sdk", "clerk.com", r#""@clerk"#]),
    ("workos", &["workos", "@workos"]),
    ("firebase", &["firebase"]),
    ("supabase", &["supabase", "@supabase"]),
    ("twilio", &["twilio", "@twilio/"]),
    ("slack", &["@slack/", "slack-ruby", "slack-notify", r#""slack":"#]),
    ("discord", &["discord.js", "discordrb", "discord.py", "disnake", "pycord", r#""discord":"#]),
    ("intercom", &["intercom.io", "@intercom/", "intercom-client", r#""intercom":"#]),
    ("crisp", &["crisp.chat", "crisp-sdk", r#""crisp":"#, "crisp_website_id"]),
    ("redis", &["redis", "ioredis"]),
    ("sidekiq", &["sidekiq"]),
    ("rabbitmq", &["amqplib", "gem 'bunny'", r#"gem "bunny""#, "    bunny (", "rabbitmq"]),
    ("elasticsearch", &["elasticsearch", "@elastic/"]),
    ("convex", &["@convex/", "convex.dev", "convex/_generated", r#""convex":"#]),
    ("aws_s3", &["aws-sdk-s3", "@aws-sdk/client-s3", "aws-sdk/s3"]),
    ("cloudinary", &["cloudinary"]),
    ("cloudflare", &["@cloudflare/", "cloudflare-workers", "wrangler"]),
    ("algolia", &["algoliasearch", "algolia"]),
    ("openai", &["openai"]),
    ("anthropic", &["anthropic", "@anthropic/"]),
    ("google_ai", &["@google/generative-ai", "google-generativeai", "@google/genai", "google-genai", "gemini-pro", "gemini-1.5", "generativelanguage.googleapis"]),
    ("mistral", &["mistralai", "@mistralai/"]),
    ("cohere", &["cohere-ai", "cohere.com", "cohere.ai", r#""cohere":"#]),
    ("replicate", &["replicate.com", "replicate/", r#""replicate":"#]),
    ("huggingface", &["huggingface", "@huggingface/", "huggingface.co"]),
    ("grok", &["xai/grok", "grok-beta", "api.x.ai", r#""grok":"#]),
    ("perplexity", &["perplexity.ai", "pplx-api", r#""perplexity":"#]),
    ("together_ai", &["together.ai", "@together-ai/", "together-ai", r#""together":"#]),
    ("indexnow", &["indexnow-js", "indexnow-sdk", r#""indexnow":"#, "'indexnow':"]),
];

/// Env key prefixes that show a service.
#[rustfmt::skip]
const ENV_PATTERNS: &[(&str, &[&str])] = &[
    ("stripe", &["STRIPE_"]),
    ("paypal", &["PAYPAL_"]),
    ("braintree", &["BRAINTREE_"]),
    ("paddle", &["PADDLE_"]),
    ("lemonsqueezy", &["LEMONSQUEEZY_", "LEMON_SQUEEZY_"]),
    ("sentry", &["SENTRY_DSN", "SENTRY_"]),
    ("bugsnag", &["BUGSNAG_"]),
    ("rollbar", &["ROLLBAR_"]),
    ("honeybadger", &["HONEYBADGER_"]),
    ("datadog", &["DD_", "DATADOG_"]),
    ("newrelic", &["NEW_RELIC_", "NEWRELIC_"]),
    ("logrocket", &["LOGROCKET_"]),
    ("postmark", &["POSTMARK_"]),
    ("sendgrid", &["SENDGRID_"]),
    ("mailgun", &["MAILGUN_"]),
    ("aws_ses", &["AWS_SES_", "SES_REGION"]),
    ("resend", &["RESEND_"]),
    ("mailchimp", &["MAILCHIMP_"]),
    ("convertkit", &["CONVERTKIT_", "KIT_API", "KIT_FORM"]),
    ("beehiiv", &["BEEHIIV_"]),
    ("aweber", &["AWEBER_"]),
    ("activecampaign", &["ACTIVECAMPAIGN_", "AC_API"]),
    ("campaignmonitor", &["CAMPAIGNMONITOR_", "CAMPAIGN_MONITOR_", "CREATESEND_"]),
    ("drip", &["DRIP_"]),
    ("klaviyo", &["KLAVIYO_"]),
    ("buttondown", &["BUTTONDOWN_"]),
    ("plausible", &["PLAUSIBLE_", "NEXT_PUBLIC_PLAUSIBLE"]),
    ("fathom", &["FATHOM_", "NEXT_PUBLIC_FATHOM"]),
    ("umami", &["UMAMI_", "NEXT_PUBLIC_UMAMI"]),
    ("fullres", &["FULLRES_", "NEXT_PUBLIC_FULLRES"]),
    ("datafast", &["DATAFAST_", "NEXT_PUBLIC_DATAFAST"]),
    ("google_analytics", &["GA_TRACKING_ID", "GOOGLE_ANALYTICS", "NEXT_PUBLIC_GA", "GA_MEASUREMENT_ID", "GTM_"]),
    ("posthog", &["POSTHOG_", "NEXT_PUBLIC_POSTHOG"]),
    ("mixpanel", &["MIXPANEL_"]),
    ("amplitude", &["AMPLITUDE_"]),
    ("segment", &["SEGMENT_"]),
    ("hotjar", &["HOTJAR_"]),
    ("auth0", &["AUTH0_"]),
    ("clerk", &["CLERK_", "NEXT_PUBLIC_CLERK"]),
    ("workos", &["WORKOS_"]),
    ("firebase", &["FIREBASE_", "NEXT_PUBLIC_FIREBASE"]),
    ("supabase", &["SUPABASE_", "NEXT_PUBLIC_SUPABASE"]),
    ("twilio", &["TWILIO_"]),
    ("slack", &["SLACK_"]),
    ("discord", &["DISCORD_"]),
    ("intercom", &["INTERCOM_"]),
    ("crisp", &["CRISP_"]),
    ("redis", &["REDIS_URL", "REDIS_HOST", "REDISCLOUD_URL", "UPSTASH_REDIS"]),
    ("sidekiq", &["SIDEKIQ_"]),
    ("rabbitmq", &["RABBITMQ_", "AMQP_URL", "CLOUDAMQP_URL"]),
    ("elasticsearch", &["ELASTICSEARCH_", "ELASTIC_"]),
    ("convex", &["CONVEX_", "NEXT_PUBLIC_CONVEX"]),
    ("aws_s3", &["AWS_S3_", "S3_BUCKET", "AWS_BUCKET"]),
    ("cloudinary", &["CLOUDINARY_"]),
    ("cloudflare", &["CLOUDFLARE_"]),
    ("algolia", &["ALGOLIA_"]),
    ("openai", &["OPENAI_"]),
    ("anthropic", &["ANTHROPIC_", "CLAUDE_"]),
    ("google_ai", &["GOOGLE_AI_", "GEMINI_", "GOOGLE_GENERATIVE_"]),
    ("mistral", &["MISTRAL_"]),
    ("cohere", &["COHERE_", "CO_API_KEY"]),
    ("replicate", &["REPLICATE_"]),
    ("huggingface", &["HUGGINGFACE_", "HF_TOKEN", "HF_API_"]),
    ("grok", &["GROK_", "XAI_"]),
    ("perplexity", &["PERPLEXITY_", "PPLX_"]),
    ("together_ai", &["TOGETHER_", "TOGETHER_AI_"]),
    ("indexnow", &["INDEXNOW_", "INDEX_NOW_"]),
    ("cookiebot", &["COOKIEBOT_"]),
    ("onetrust", &["ONETRUST_"]),
    ("termly", &["TERMLY_"]),
    ("iubenda", &["IUBENDA_"]),
];

/// Patterns that show a service in a template or source file.
#[rustfmt::skip]
const SOURCE_PATTERNS: &[(&str, &str)] = &[
    ("plausible", r#"(?i)plausible\.io/js/|plausible\.io/api"#),
    ("fathom", r#"(?i)cdn\.usefathom\.com|script\.src.*fathom"#),
    ("umami", r#"(?i)cloud\.umami\.is|analytics\.umami\.is|data-website-id=|umami\.track\("#),
    ("fullres", r#"(?i)window\.fullres|var fullres|fullres\.events|fullres\.src|fullres\.async"#),
    ("datafast", r#"(?i)datafa\.st/js/"#),
    ("google_analytics", r#"(?i)googletagmanager\.com|google-analytics\.com/|gtag\(['"]|monsterinsights"#),
    ("posthog", r#"(?i)posthog\.com|us\.i\.posthog\.com|eu\.i\.posthog\.com|posthog\.init"#),
    ("hotjar", r#"(?i)static\.hotjar\.com|hotjar\.com/"#),
    ("mixpanel", r#"(?i)cdn\.mxpnl\.com|mixpanel\.com/|mixpanel\.init"#),
    ("segment", r#"(?i)cdn\.segment\.com|analytics\.load\("#),
    ("amplitude", r#"(?i)cdn\.amplitude\.com|amplitude\.getInstance"#),
    ("intercom", r#"(?i)widget\.intercom\.io|Intercom\(['"]|intercom-client"#),
    ("crisp", r#"(?i)client\.crisp\.chat|CRISP_WEBSITE_ID"#),
    ("twilio", r#"(?i)twilio\.com|@twilio/|twilio-node"#),
    ("slack", r#"(?i)@slack/|slack-ruby|api\.slack\.com|hooks\.slack\.com"#),
    ("discord", r#"(?i)discord\.js|discordrb|discord\.py|disnake|discord\.com/api"#),
    ("stripe", r#"(?i)js\.stripe\.com|Stripe\(['"]|stripe/stripe-"#),
    ("paypal", r#"(?i)paypal\.com/sdk|paypalobjects\.com|@paypal/"#),
    ("paddle", r#"(?i)cdn\.paddle\.com|Paddle\.Setup|paddle\.com/paddlejs"#),
    ("lemonsqueezy", r#"(?i)lemonsqueezy\.com|@lemonsqueezy/"#),
    ("sentry", r#"(?i)@sentry/|sentry\.io/|Sentry\.init|dsn.*sentry"#),
    ("bugsnag", r#"(?i)bugsnag\.com|@bugsnag/|Bugsnag\.start"#),
    ("rollbar", r#"(?i)rollbar\.com/js|Rollbar\.init|@rollbar/"#),
    ("honeybadger", r#"(?i)@honeybadger-io/|honeybadger\.io/"#),
    ("datadog", r#"(?i)datadoghq\.com|dd-trace|@datadog/"#),
    ("newrelic", r#"(?i)newrelic\.com/|@newrelic/"#),
    ("logrocket", r#"(?i)cdn\.logrocket\.com|LogRocket\.init"#),
    ("postmark", r#"(?i)postmarkapp\.com|@postmark/|postmark-client"#),
    ("sendgrid", r#"(?i)@sendgrid/|sendgrid\.com/"#),
    ("mailgun", r#"(?i)mailgun\.com/|mailgun-js|@mailgun/"#),
    ("aws_ses", r#"(?i)ses\.amazonaws\.com|@aws-sdk/client-ses|aws-sdk-ses|craft-amazon-ses"#),
    ("resend", r#"(?i)api\.resend\.com|@resend/"#),
    ("mailchimp", r#"(?i)mailchimp\.com/|@mailchimp/|mailchimp-for-wp|mc4wp|list-manage\.com"#),
    ("convertkit", r#"(?i)convertkit\.com|@convertkit/|app\.kit\.com"#),
    ("beehiiv", r#"(?i)beehiiv\.com|embeds\.beehiiv\.com"#),
    ("aweber", r#"(?i)aweber\.com|forms\.aweber\.com"#),
    ("activecampaign", r#"(?i)activecampaign\.com|trackcmp\.net"#),
    ("campaignmonitor", r#"(?i)campaignmonitor\.com|createsend\.com"#),
    ("drip", r#"(?i)getdrip\.com|api\.getdrip\.com|tag\.getdrip\.com"#),
    ("klaviyo", r#"(?i)klaviyo\.com|static\.klaviyo\.com/onsite/js/klaviyo"#),
    ("buttondown", r#"(?i)buttondown\.email|buttondown\.com"#),
    ("auth0", r#"(?i)@auth0/|auth0\.com/"#),
    ("clerk", r#"(?i)@clerk/|clerk\.com/"#),
    ("workos", r#"(?i)@workos/|workos\.com/|api\.workos\.com"#),
    ("firebase", r#"(?i)firebase\.google\.com|firebaseapp\.com|@firebase/"#),
    ("supabase", r#"(?i)supabase\.co|@supabase/"#),
    ("redis", r#"(?i)redis://|rediss://|Redis\.new|ioredis"#),
    ("sidekiq", r#"(?i)Sidekiq::Worker|include Sidekiq|sidekiq\.yml"#),
    ("rabbitmq", r#"(?i)amqp://|amqps://|rabbitmq\.com|@rabbitmq/"#),
    ("elasticsearch", r#"(?i)@elastic/elasticsearch|elasticsearch\.org"#),
    ("convex", r#"(?i)convex\.dev|@convex/|convex/_generated"#),
    ("aws_s3", r#"(?i)s3\.amazonaws\.com|@aws-sdk/client-s3"#),
    ("cloudinary", r#"(?i)cloudinary\.com/|@cloudinary/"#),
    ("cloudflare", r#"(?i)cdn\.cloudflare\.com|@cloudflare/|cloudflare-workers"#),
    ("algolia", r#"(?i)algolia\.com/|@algolia/|algoliasearch"#),
    ("openai", r#"(?im)api\.openai\.com|openai\.ChatCompletion|^\s*from\s+openai\b|openai\.create"#),
    ("anthropic", r#"(?im)api\.anthropic\.com|anthropic\.Anthropic|^\s*from\s+anthropic\b|@anthropic/"#),
    ("google_ai", r#"(?im)@google/(?:generative-ai|genai)|generativelanguage\.googleapis\.com|\bgemini-(?:\d|pro|flash)|^\s*from\s+google\s+import\s+genai\b"#),
    ("mistral", r#"(?i)api\.mistral\.ai|@mistralai/"#),
    ("cohere", r#"(?i)api\.cohere\.ai|cohere\.Client|cohere-ai"#),
    ("replicate", r#"(?i)api\.replicate\.com|replicate\.run"#),
    ("huggingface", r#"(?i)huggingface\.co/|@huggingface/"#),
    ("grok", r#"(?i)api\.x\.ai|xai/grok|grok-beta"#),
    ("perplexity", r#"(?i)perplexity\.ai|pplx-api"#),
    ("together_ai", r#"(?i)together\.ai|@together-ai/|api\.together\.xyz"#),
    ("indexnow", r#"(?i)api\.indexnow\.org|indexnow\.org/key|indexnow-js|indexnow-sdk"#),
    ("cookieconsent", r#"cdn\.jsdelivr\.net.*cookieconsent|cookieconsent\.min\.js|osano.*cookieconsent|CookieConsent\.run\(|new CookieConsent\("#),
    ("cookiebot", r#"consent\.cookiebot\.com|Cookiebot\.consent|window\.Cookiebot"#),
    ("onetrust", r#"cdn\.cookielaw\.org|optanon-wrapper|OneTrust\.Init|window\.OneTrust"#),
    ("termly", r#"app\.termly\.io|termly\.min\.js|Termly\.initialize\("#),
    ("cookieyes", r#"cdn-cookieyes\.com|cookieyes\.min\.js"#),
    ("iubenda", r#"cdn\.iubenda\.com|_iub\.csConfiguration"#),
];

#[cfg(test)]
#[path = "init_tests.rs"]
mod tests;
