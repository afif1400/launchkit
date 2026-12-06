use super::catalog::{self, RenamedId};
use super::fsutil::{self, ReadError};
use super::yaml::Tree;
use super::{go_quote, go_to_lower, go_trim_space, sanitize, sanitize_lines, GoString, TextCap};

mod decode;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const EXIT_USAGE: u8 = 64;
const MAX_CONFIG_BYTES: u64 = 8 << 20;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreflightConfig {
    pub project_name: GoString,
    pub stack: GoString,
    pub urls: UrlConfig,
    pub services: BTreeMap<GoString, ServiceConfig>,
    pub checks: ChecksConfig,
    pub ignore: Vec<GoString>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UrlConfig {
    pub staging: GoString,
    pub production: GoString,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ServiceConfig {
    pub declared: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChecksConfig {
    pub env_parity: OptIn<EnvParityConfig>,
    pub health_endpoint: DefaultOn<HealthEndpointConfig>,
    pub stripe_webhook: OptIn<StripeWebhookConfig>,
    pub seo_meta: DefaultOn<SeoMetaConfig>,
    pub security: OptIn<SecurityConfig>,
    pub secrets: OptIn<SecretsConfig>,
    pub ads_txt: OptIn<AdsTxtConfig>,
    pub license: OptIn<LicenseConfig>,
    pub index_now: OptIn<IndexNowConfig>,
    pub email_auth: OptIn<EmailAuthConfig>,
    pub humans_txt: OptIn<HumansTxtConfig>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum OptIn<T> {
    #[default]
    Absent,
    Enabled(T),
    Disabled(T),
}

impl<T> OptIn<T> {
    pub fn block(&self) -> Option<&T> {
        match self {
            OptIn::Absent => None,
            OptIn::Enabled(c) | OptIn::Disabled(c) => Some(c),
        }
    }

    fn block_mut(&mut self) -> Option<&mut T> {
        match self {
            OptIn::Absent => None,
            OptIn::Enabled(c) | OptIn::Disabled(c) => Some(c),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum DefaultOn<T> {
    #[default]
    Absent,
    Unset(T),
    Enabled(T),
    Disabled(T),
}

impl<T> DefaultOn<T> {
    fn block_mut(&mut self) -> Option<&mut T> {
        match self {
            DefaultOn::Absent => None,
            DefaultOn::Unset(c) | DefaultOn::Enabled(c) | DefaultOn::Disabled(c) => Some(c),
        }
    }
}

impl DefaultOn<HealthEndpointConfig> {
    pub fn runs(&self, by_default: bool) -> bool {
        match self {
            DefaultOn::Absent | DefaultOn::Unset(_) => by_default,
            DefaultOn::Enabled(_) => true,
            DefaultOn::Disabled(_) => false,
        }
    }
}

impl DefaultOn<SeoMetaConfig> {
    pub fn runs(&self, by_default: bool) -> bool {
        match self {
            DefaultOn::Absent => by_default,
            DefaultOn::Unset(c) => by_default || !c.main_layout.is_empty(),
            DefaultOn::Enabled(_) => true,
            DefaultOn::Disabled(_) => false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnvParityConfig {
    pub env_file: GoString,
    pub example_file: GoString,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HealthEndpointConfig {
    pub path: GoString,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StripeWebhookConfig {
    pub url: GoString,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeoMetaConfig {
    pub main_layout: GoString,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SecurityConfig;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SecretsConfig {
    pub allowlist: Vec<SecretAllowlistEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct SecretAllowlistEntry {
    pub path: GoString,
    pub fingerprint: GoString,
    pub reason: GoString,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdsTxtConfig;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LicenseConfig;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IndexNowConfig {
    pub key: GoString,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmailAuthConfig {
    pub domain: GoString,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HumansTxtConfig;

#[derive(Debug, PartialEq)]
pub enum LoadError {
    Renamed(Vec<RenamedId>),
    Failed(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Renamed(ids) => write!(
                f,
                "invalid preflight.yml: {}",
                catalog::renamed_ids_message(ids)
            ),
            LoadError::Failed(msg) => f.write_str(msg),
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct ConfigExit {
    pub code: u8,
    pub stderr: String,
}

/// `scan`'s config step: the config, or the stderr text and exit code the
/// Go engine prints when loading fails. A renamed ID in the config is
/// reported together with `flag_renamed`, the ones in `--only` and
/// `--skip`. The caller prints `cfg.notes` with `render_notes`.
pub fn load_for_scan(
    project_dir: &Path,
    ci: bool,
    flag_renamed: &[RenamedId],
) -> Result<PreflightConfig, ConfigExit> {
    load(project_dir).map_err(|e| config_exit(&e, ci, flag_renamed))
}

fn config_exit(error: &LoadError, ci: bool, flag_renamed: &[RenamedId]) -> ConfigExit {
    let text = match error {
        LoadError::Renamed(ids) => {
            let all = [ids.as_slice(), flag_renamed].concat();
            format!("Error: {}", catalog::renamed_ids_message(&all))
        }
        LoadError::Failed(msg) if ci => format!("Error: {msg}"),
        LoadError::Failed(msg) => {
            format!("Error: {msg}\nRun 'preflight init' to create a configuration file.")
        }
    };
    ConfigExit {
        code: EXIT_USAGE,
        stderr: format!("{}\n", sanitize_lines(&text)),
    }
}

/// The stderr lines the Go engine prints for config notes.
pub fn render_notes(notes: &[String]) -> String {
    notes
        .iter()
        .map(|note| format!("Note: {}\n", sanitize(note)))
        .collect()
}

/// Go's `config.Load`: reads, decodes, defaults and validates
/// `<root>/preflight.yml`.
pub fn load(root: &Path) -> Result<PreflightConfig, LoadError> {
    let path = config_path(root);
    let data = match fsutil::read_file(&path, MAX_CONFIG_BYTES) {
        Ok(data) => data,
        Err(ReadError::NotFound) => {
            return Err(LoadError::Failed(format!(
                "preflight.yml not found in {}",
                root.display()
            )))
        }
        Err(ReadError::Failed(msg)) => {
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(LoadError::Failed("preflight.yml is a symlink, which Preflight does not follow; replace it with a real file (copy the target into the project root)".into()));
            }
            return Err(LoadError::Failed(format!("failed to read config: {msg}")));
        }
    };
    load_bytes(&data)
}

fn load_bytes(data: &[u8]) -> Result<PreflightConfig, LoadError> {
    let mut cfg = parse(data)
        .map_err(|e| LoadError::Failed(format!("failed to parse preflight.yml: {e}")))?;
    drop_repeats(&mut cfg);
    apply_defaults(&mut cfg);
    validate(&mut cfg).map_err(|e| match e {
        LoadError::Failed(msg) => LoadError::Failed(format!("invalid preflight.yml: {msg}")),
        renamed => renamed,
    })?;
    Ok(cfg)
}

// PORT: Go keeps every entry and validates each, so an `ignore:` list that
// repeats an alias repeats its note and its renamed-ID line for each use.
fn drop_repeats(cfg: &mut PreflightConfig) {
    let mut symbols = Symbols::default();
    let mut seen = HashSet::new();
    cfg.ignore.retain(|id| seen.insert(symbols.of(id)));
    if let Some(c) = cfg.checks.secrets.block_mut() {
        let mut seen = HashSet::new();
        c.allowlist.retain(|e| {
            seen.insert([
                symbols.of(&e.path),
                symbols.of(&e.fingerprint),
                symbols.of(&e.reason),
            ])
        });
    }
}

#[derive(Default)]
struct Symbols {
    /// Holds each string it has seen, so no address is freed and reused.
    by_address: HashMap<usize, (GoString, u32)>,
    by_text: HashMap<GoString, u32>,
}

impl Symbols {
    fn of(&mut self, s: &GoString) -> u32 {
        let address = s.as_ptr() as usize;
        if let Some(&(_, symbol)) = self.by_address.get(&address) {
            return symbol;
        }
        let next = self.by_text.len() as u32;
        let symbol = *self.by_text.entry(s.clone()).or_insert(next);
        self.by_address.insert(address, (s.clone(), symbol));
        symbol
    }
}

/// Go's `filepath.Join`, which cleans the path, so the messages name the
/// file as the Go engine does.
#[cfg(unix)]
fn config_path(root: &Path) -> PathBuf {
    let joined = format!("{}/preflight.yml", root.display());
    let rooted = joined.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            ".." if rooted => {}
            _ => parts.push(part),
        }
    }
    let body = parts.join("/");
    PathBuf::from(if rooted { format!("/{body}") } else { body })
}

// PORT: Go's filepath.Join also cleans the path on Windows, so a root
// with `.` or `..` parts reads the same file but is named differently in
// messages; port Clean's volume handling with Windows support.
#[cfg(not(unix))]
fn config_path(root: &Path) -> PathBuf {
    root.join("preflight.yml")
}

fn parse(data: &[u8]) -> Result<PreflightConfig, String> {
    match Tree::parse(data)? {
        Some(tree) => decode::decode(&tree),
        None => Ok(PreflightConfig::default()),
    }
}

const LEGACY_HEALTH_NOTE: &str = "checks.healthEndpoint has enabled: false with the default path, which preflight init used to write for CMS and static sites. health_endpoint still runs when a URL is set, as it did before 0.24; run 'preflight ignore health_endpoint' to turn it off, or delete the block to silence this note.";

fn apply_defaults(cfg: &mut PreflightConfig) {
    cfg.urls.staging = normalize_url(&cfg.urls.staging);
    cfg.urls.production = normalize_url(&cfg.urls.production);
    if cfg.stack.is_empty() {
        cfg.stack = "unknown".into();
    }
    if let Some(c) = cfg.checks.env_parity.block_mut() {
        if c.env_file.is_empty() {
            c.env_file = ".env".into();
        }
        if c.example_file.is_empty() {
            c.example_file = ".env.example".into();
        }
    }
    if let Some(c) = cfg.checks.health_endpoint.block_mut() {
        if c.path.is_empty() {
            c.path = "/health".into();
        }
    }
}

pub fn normalize_url(url: &[u8]) -> GoString {
    let url = go_trim_space(url);
    let scheme: &[u8] = if url.is_empty() || url.windows(3).any(|w| w == b"://") {
        b""
    } else if url.starts_with(b"localhost") || url.starts_with(b"127.0.0.1") {
        b"http://"
    } else {
        b"https://"
    };
    [scheme, url].concat().into()
}

/// Go's `Validate`: the checks that the YAML schema cannot express.
fn validate(cfg: &mut PreflightConfig) -> Result<(), LoadError> {
    let mut notes = Notes::default();
    for note in std::mem::take(&mut cfg.notes) {
        notes.push(|| note);
    }
    validate_services(cfg, &mut notes).map_err(LoadError::Failed)?;
    let renamed = catalog::find_renamed("ignore", cfg.ignore.iter().filter_map(|id| id.as_str()));
    if !renamed.is_empty() {
        return Err(LoadError::Renamed(renamed));
    }
    for id in &cfg.ignore {
        let known = id.as_str().is_some_and(|id| {
            let current = catalog::canonical(id);
            catalog::is_check(current) || catalog::is_service(current)
        });
        if known {
            continue;
        }
        if looks_like_glob(id) {
            if !valid_glob(id) {
                return Err(LoadError::Failed(format!(
                    "invalid glob {} in ignore",
                    go_quote(id)
                )));
            }
            continue;
        }
        notes.push(|| {
            let quoted = go_quote(id);
            let mut note = format!("ignore entry {quoted} is not a check or service ID, so it only skips a file named {quoted} at the project root in source scans");
            match catalog::suggest(id) {
                Some(near) => note.push_str(&format!("; did you mean {}?", go_quote(near))),
                None => note.push_str(&format!(
                    "; use {} to skip a directory",
                    go_quote([id, &b"/**"[..]].concat())
                )),
            }
            note
        });
    }
    cfg.notes = notes.into_list();
    validate_project_paths(cfg).map_err(LoadError::Failed)?;
    if let Some(c) = cfg.checks.secrets.block() {
        let mut checked = HashSet::new();
        for entry in &c.allowlist {
            if !checked.insert(entry.path.as_ptr()) {
                continue;
            }
            if entry.path.is_empty() || !valid_glob(&entry.path) {
                return Err(LoadError::Failed(format!(
                    "invalid secrets allowlist path {}",
                    go_quote(&entry.path)
                )));
            }
        }
    }
    if let OptIn::Enabled(c) = &mut cfg.checks.email_auth {
        c.domain = normalize_mail_domain(&c.domain).map_err(|e| LoadError::Failed(e.into()))?;
    }
    Ok(())
}

pub fn looks_like_glob(s: &[u8]) -> bool {
    s.iter().any(|c| b"/*?[.".contains(c))
}

/// `doublestar.ValidatePattern(filepath.ToSlash(b))`. ValidatePattern
/// v4.10.4 with `/` as the separator is ported from
/// github.com/bmatcuk/doublestar, Copyright (c) 2014 Bob Matcuk, under the
/// MIT License in LICENSE-doublestar at the repository root.
fn valid_glob(b: &[u8]) -> bool {
    let b = &fsutil::to_slash(b.to_vec())[..];
    let mut alt_depth = 0usize;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => {
                i += 1;
                if i >= b.len() {
                    return false;
                }
            }
            b'[' => {
                i += 1;
                if i < b.len() && (b[i] == b'^' || b[i] == b'!') {
                    i += 1;
                }
                if i >= b.len() || b[i] == b']' {
                    return false;
                }
                loop {
                    if i >= b.len() {
                        return false;
                    }
                    if b[i] == b'\\' {
                        i += 1;
                    } else if b[i] == b']' {
                        break;
                    }
                    i += 1;
                }
            }
            b'{' => alt_depth += 1,
            b'}' => match alt_depth.checked_sub(1) {
                Some(depth) => alt_depth = depth,
                None => return false,
            },
            _ => {}
        }
        i += 1;
    }
    alt_depth == 0
}

fn validate_project_paths(cfg: &PreflightConfig) -> Result<(), String> {
    let mut paths = Vec::new();
    if let Some(c) = cfg.checks.env_parity.block() {
        paths.push(("checks.envParity.envFile", &c.env_file));
        paths.push(("checks.envParity.exampleFile", &c.example_file));
    }
    if let DefaultOn::Unset(c) | DefaultOn::Enabled(c) | DefaultOn::Disabled(c) =
        &cfg.checks.seo_meta
    {
        paths.push(("checks.seoMeta.mainLayout", &c.main_layout));
    }
    for (key, value) in paths {
        if !value.is_empty() && !is_local(value) {
            return Err(format!(
                "{key} must be a path inside the project, without a leading / or any .. (got {})",
                go_quote(value)
            ));
        }
    }
    Ok(())
}

// PORT: Go's filepath.IsLocal for Unix. Windows also rejects drive
// letters, backslash roots and reserved names; port those with Windows support.
fn is_local(path: &[u8]) -> bool {
    if path.is_empty() || path.starts_with(b"/") {
        return false;
    }
    let mut depth = 0usize;
    for part in path.split(|&c| c == b'/') {
        match part {
            b"" | b"." => {}
            b".." => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return false,
            },
            _ => depth += 1,
        }
    }
    true
}

pub fn normalize_mail_domain(raw: &[u8]) -> Result<GoString, &'static str> {
    let lower = go_to_lower(go_trim_space(raw));
    let domain = lower.strip_suffix('.').unwrap_or(&lower);
    if domain.is_empty() {
        return Ok(GoString::default());
    }
    if domain.contains(['/', ':', '@', ' ', '?', '#']) || !domain.contains('.') {
        return Err("emailAuth.domain must name the email sending domain, e.g. mail.example.com");
    }
    for label in domain.split('.') {
        if label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-') {
            return Err("invalid emailAuth.domain");
        }
        if !label
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err("emailAuth.domain must be an ASCII DNS name");
        }
    }
    Ok(domain.into())
}

// PORT: ignore-note-text-cap in tests/parity/known_differences.json.
#[derive(Default)]
struct Notes {
    kept: Vec<String>,
    text: TextCap,
}

impl Notes {
    fn push(&mut self, build: impl FnOnce() -> String) {
        self.kept.extend(self.text.keep(build));
    }

    fn into_list(mut self) -> Vec<String> {
        if self.text.left_out > 0 {
            let left_out = format!("{} more notes left out", self.text.left_out);
            self.kept.push(left_out);
        }
        self.kept
    }
}

fn validate_services(cfg: &mut PreflightConfig, notes: &mut Notes) -> Result<(), String> {
    let ids: Vec<GoString> = cfg.services.keys().cloned().collect();
    let mut unknown = Vec::new();
    for id in ids {
        let svc = cfg.services.get(&id).copied().unwrap_or_default();
        if id == "groq" {
            cfg.services.entry("grok".into()).or_default().declared |= svc.declared;
            cfg.services.remove(&id);
            notes.push(|| {
                format!(
                    "service ID {} is now {}; rename it under services: in preflight.yml.",
                    go_quote("groq"),
                    go_quote("grok")
                )
            });
            continue;
        }
        if id.as_str().is_some_and(catalog::is_service) {
            continue;
        }
        if svc.declared {
            let mut msg = format!("unknown service ID {} under services:", go_quote(&id));
            if let Some(near) = catalog::suggest(&id) {
                msg.push_str(&format!(" (did you mean {}?)", go_quote(near)));
            }
            return Err(format!("{msg}; run 'preflight checks' to list service IDs, or upgrade if this config came from a newer Preflight"));
        }
        cfg.services.remove(&id);
        unknown.push(go_quote(&id));
    }
    if !unknown.is_empty() {
        notes.push(|| {
            format!(
                "skipping undeclared service IDs this version does not know: {} (a newer Preflight may support them).",
                unknown.join(", ")
            )
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
