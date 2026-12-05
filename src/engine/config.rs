use super::catalog::{self, RenamedId};
use super::fsutil::{self, ReadError};
use super::yaml::{go_struct, Decode, Decoder, Fields, Kind, Step, Tree, TypeError};
use super::{go_quote, sanitize, sanitize_lines};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const EXIT_USAGE: u8 = 64;
const MAX_CONFIG_BYTES: u64 = 8 << 20;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreflightConfig {
    pub project_name: String,
    pub stack: String,
    pub urls: UrlConfig,
    pub services: BTreeMap<String, ServiceConfig>,
    pub checks: ChecksConfig,
    pub ignore: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UrlConfig {
    pub staging: String,
    pub production: String,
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
    pub env_file: String,
    pub example_file: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HealthEndpointConfig {
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StripeWebhookConfig {
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeoMetaConfig {
    pub main_layout: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SecurityConfig;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SecretsConfig {
    pub allowlist: Vec<SecretAllowlistEntry>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SecretAllowlistEntry {
    pub path: String,
    pub fingerprint: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdsTxtConfig;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LicenseConfig;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IndexNowConfig {
    pub key: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmailAuthConfig {
    pub domain: String,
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
/// Go engine prints when loading fails. The caller prints `cfg.notes` with
/// `render_notes`.
pub fn load_for_scan(project_dir: &Path, ci: bool) -> Result<PreflightConfig, ConfigExit> {
    let text = match load(project_dir) {
        Ok(cfg) => return Ok(cfg),
        Err(LoadError::Renamed(ids)) => format!("Error: {}", catalog::renamed_ids_message(&ids)),
        Err(LoadError::Failed(msg)) if ci => format!("Error: {msg}"),
        Err(LoadError::Failed(msg)) => {
            format!("Error: {msg}\nRun 'preflight init' to create a configuration file.")
        }
    };
    Err(ConfigExit {
        code: EXIT_USAGE,
        stderr: format!("{}\n", sanitize_lines(&text)),
    })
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

/// `load` after the read.
fn load_bytes(data: &[u8]) -> Result<PreflightConfig, LoadError> {
    let mut cfg = parse(data)
        .map_err(|e| LoadError::Failed(format!("failed to parse preflight.yml: {e}")))?;
    apply_defaults(&mut cfg);
    validate(&mut cfg).map_err(|e| match e {
        LoadError::Failed(msg) => LoadError::Failed(format!("invalid preflight.yml: {msg}")),
        renamed => renamed,
    })?;
    Ok(cfg)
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

#[cfg(not(unix))]
fn config_path(root: &Path) -> PathBuf {
    root.join("preflight.yml")
}

fn parse(data: &[u8]) -> Result<PreflightConfig, String> {
    let Some(tree) = Tree::parse(data)? else {
        return Ok(PreflightConfig::default());
    };
    let mut decoder = Decoder::new(&tree);
    let mut raw = RawConfig::default();
    decoder.unmarshal(tree.root(), &mut raw)?;
    if !decoder.terrors.is_empty() {
        return Err(describe_unknown_keys(&tree, decoder.terrors));
    }
    Ok(mark_explicit_enabled(raw, &tree))
}

/// A check block as Go decodes it, before `markExplicitEnabled` reads the
/// `enabled` key's presence from the document.
#[derive(Default)]
struct RawBlock<T> {
    enabled: bool,
    settings: T,
}

impl<T: Fields> Fields for RawBlock<T> {
    const NAME: &'static str = T::NAME;

    fn known(key: &str) -> bool {
        key == "enabled" || T::known(key)
    }

    fn field(&mut self, d: &mut Decoder, key: &str, value: usize) -> Result<(), String> {
        if key == "enabled" {
            d.unmarshal(value, &mut self.enabled)?;
            return Ok(());
        }
        self.settings.field(d, key, value)
    }
}

impl<T: Fields> Decode for RawBlock<T> {
    fn type_name() -> String {
        T::NAME.into()
    }

    fn decode(d: &mut Decoder, id: usize, out: &mut Self) -> Step {
        d.structure(id, out)
    }
}

#[derive(Default)]
struct RawConfig {
    project_name: String,
    stack: String,
    urls: UrlConfig,
    services: BTreeMap<String, ServiceConfig>,
    checks: RawChecks,
    ignore: Vec<String>,
}

#[derive(Default)]
struct RawChecks {
    env_parity: Option<RawBlock<EnvParityConfig>>,
    health_endpoint: Option<RawBlock<HealthEndpointConfig>>,
    stripe_webhook: Option<RawBlock<StripeWebhookConfig>>,
    seo_meta: Option<RawBlock<SeoMetaConfig>>,
    security: Option<RawBlock<SecurityConfig>>,
    secrets: Option<RawBlock<SecretsConfig>>,
    ads_txt: Option<RawBlock<AdsTxtConfig>>,
    license: Option<RawBlock<LicenseConfig>>,
    index_now: Option<RawBlock<IndexNowConfig>>,
    email_auth: Option<RawBlock<EmailAuthConfig>>,
    humans_txt: Option<RawBlock<HumansTxtConfig>>,
}

go_struct!(RawConfig, "config.PreflightConfig", {
    "projectName" => project_name,
    "stack" => stack,
    "urls" => urls,
    "services" => services,
    "checks" => checks,
    "ignore" => ignore,
});
go_struct!(UrlConfig, "config.URLConfig", { "staging" => staging, "production" => production });
go_struct!(ServiceConfig, "config.ServiceConfig", { "declared" => declared });
go_struct!(RawChecks, "config.ChecksConfig", {
    "envParity" => env_parity,
    "healthEndpoint" => health_endpoint,
    "stripeWebhook" => stripe_webhook,
    "seoMeta" => seo_meta,
    "security" => security,
    "secrets" => secrets,
    "adsTxt" => ads_txt,
    "license" => license,
    "indexNow" => index_now,
    "emailAuth" => email_auth,
    "humansTxt" => humans_txt,
});
go_struct!(EnvParityConfig, "config.EnvParityConfig", {
    "envFile" => env_file,
    "exampleFile" => example_file,
});
go_struct!(HealthEndpointConfig, "config.HealthEndpointConfig", { "path" => path });
go_struct!(StripeWebhookConfig, "config.StripeWebhookConfig", { "url" => url });
go_struct!(SeoMetaConfig, "config.SEOMetaConfig", { "mainLayout" => main_layout });
go_struct!(SecurityConfig, "config.SecurityConfig", {});
go_struct!(SecretsConfig, "config.SecretsConfig", { "allowlist" => allowlist });
go_struct!(SecretAllowlistEntry, "config.SecretAllowlistEntry", {
    "path" => path,
    "fingerprint" => fingerprint,
    "reason" => reason,
});
go_struct!(AdsTxtConfig, "config.AdsTxtConfig", {});
go_struct!(LicenseConfig, "config.LicenseConfig", {});
go_struct!(IndexNowConfig, "config.IndexNowConfig", { "key" => key });
go_struct!(EmailAuthConfig, "config.EmailAuthConfig", { "domain" => domain });
go_struct!(HumansTxtConfig, "config.HumansTxtConfig", {});

/// Go's `describeUnknownKeys`: names an unknown key by its place in the
/// file rather than by Go type. Other type errors pass through.
fn describe_unknown_keys(tree: &Tree, errors: Vec<TypeError>) -> String {
    let mut unknown = false;
    let lines: Vec<String> = errors
        .into_iter()
        .map(|e| match e {
            TypeError::Other(msg) => msg,
            TypeError::UnknownField { line, key } => {
                unknown = true;
                let quoted = go_quote(&key);
                match tree.key_path(&key, line) {
                    None => format!("unknown key {quoted} at line {line}"),
                    Some(path) if path.is_empty() => {
                        format!("unknown top-level key {quoted} at line {line}")
                    }
                    Some(path) => {
                        let mut msg = format!(
                            "unknown key {quoted} under {}: at line {line}",
                            path.join(".")
                        );
                        if path == ["checks"] && catalog::is_service(&key) {
                            msg.push_str(&format!(
                                " ({key} is a service; declare it under services:)"
                            ));
                        }
                        msg
                    }
                }
            }
        })
        .collect();
    let mut msg = lines.join("; ");
    if unknown {
        msg.push_str(
            ". Check the spelling; if this file was written by a newer Preflight, upgrade the CLI",
        );
    }
    msg
}

const LEGACY_HEALTH_NOTE: &str = "checks.healthEndpoint has enabled: false with the default path, which preflight init used to write for CMS and static sites. health_endpoint still runs when a URL is set, as it did before 0.24; run 'preflight ignore health_endpoint' to turn it off, or delete the block to silence this note.";

/// Go's `markExplicitEnabled`: settles each check block's state from
/// whether its `enabled` key is in the file, which the decode cannot see.
fn mark_explicit_enabled(raw: RawConfig, tree: &Tree) -> PreflightConfig {
    let mut notes = Vec::new();
    let checks = tree.node_at(Some(tree.root()), "checks");
    let c = raw.checks;

    let health_endpoint = c.health_endpoint.map(|block| {
        let node = tree.node_at(checks, "healthEndpoint");
        let mut explicit = tree.node_at(node, "enabled").is_some();
        let written_by_init =
            node.is_some_and(|n| tree.child_count(n) == 4) && block.settings.path == "/health";
        if explicit && !block.enabled && written_by_init {
            explicit = false;
            notes.push(LEGACY_HEALTH_NOTE.to_string());
        }
        default_on(block, explicit)
    });
    let seo_meta = c.seo_meta.map(|block| {
        let explicit = tree
            .node_at(tree.node_at(checks, "seoMeta"), "enabled")
            .is_some();
        default_on(block, explicit)
    });
    PreflightConfig {
        project_name: raw.project_name,
        stack: raw.stack,
        urls: raw.urls,
        services: raw.services,
        checks: ChecksConfig {
            env_parity: opt_in_block(c.env_parity, tree, checks, "envParity"),
            health_endpoint: health_endpoint.unwrap_or_default(),
            stripe_webhook: opt_in_block(c.stripe_webhook, tree, checks, "stripeWebhook"),
            seo_meta: seo_meta.unwrap_or_default(),
            security: opt_in_block(c.security, tree, checks, "security"),
            secrets: opt_in_block(c.secrets, tree, checks, "secrets"),
            ads_txt: opt_in_block(c.ads_txt, tree, checks, "adsTxt"),
            license: opt_in_block(c.license, tree, checks, "license"),
            index_now: opt_in_block(c.index_now, tree, checks, "indexNow"),
            email_auth: opt_in_block(c.email_auth, tree, checks, "emailAuth"),
            humans_txt: opt_in_block(c.humans_txt, tree, checks, "humansTxt"),
        },
        ignore: raw.ignore,
        notes,
    }
}

fn default_on<T>(block: RawBlock<T>, explicit: bool) -> DefaultOn<T> {
    match (explicit, block.enabled) {
        (_, true) => DefaultOn::Enabled(block.settings),
        (true, false) => DefaultOn::Disabled(block.settings),
        (false, false) => DefaultOn::Unset(block.settings),
    }
}

fn opt_in_block<T>(
    block: Option<RawBlock<T>>,
    tree: &Tree,
    checks: Option<usize>,
    key: &str,
) -> OptIn<T> {
    let Some(block) = block else {
        return OptIn::Absent;
    };
    let node = tree.node_at(checks, key);
    let asks =
        node.is_some_and(|n| tree.kind(n) == Kind::Map) && tree.node_at(node, "enabled").is_none();
    if block.enabled || asks {
        OptIn::Enabled(block.settings)
    } else {
        OptIn::Disabled(block.settings)
    }
}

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

pub fn normalize_url(url: &str) -> String {
    let url = url.trim();
    if url.is_empty() || url.contains("://") {
        return url.to_string();
    }
    if url.starts_with("localhost") || url.starts_with("127.0.0.1") {
        return format!("http://{url}");
    }
    format!("https://{url}")
}

/// Go's `Validate`: the checks that the YAML schema cannot express.
fn validate(cfg: &mut PreflightConfig) -> Result<(), LoadError> {
    validate_services(cfg).map_err(LoadError::Failed)?;
    let renamed = catalog::find_renamed("ignore", &cfg.ignore);
    if !renamed.is_empty() {
        return Err(LoadError::Renamed(renamed));
    }
    for id in &cfg.ignore {
        let current = catalog::canonical(id);
        if catalog::is_check(current) || catalog::is_service(current) {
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
        let quoted = go_quote(id);
        let mut note = format!("ignore entry {quoted} is not a check or service ID, so it only skips a file named {quoted} at the project root in source scans");
        match catalog::suggest(id) {
            Some(near) => note.push_str(&format!("; did you mean {}?", go_quote(near))),
            None => note.push_str(&format!(
                "; use {} to skip a directory",
                go_quote(&format!("{id}/**"))
            )),
        }
        cfg.notes.push(note);
    }
    validate_project_paths(cfg).map_err(LoadError::Failed)?;
    if let Some(c) = cfg.checks.secrets.block() {
        for entry in &c.allowlist {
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

pub fn looks_like_glob(s: &str) -> bool {
    s.contains(['/', '*', '?', '[', '.'])
}

/// doublestar v4's `ValidatePattern` with `/` as the separator.
fn valid_glob(s: &str) -> bool {
    let b = s.as_bytes();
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

// ponytail: Go's filepath.IsLocal for Unix. Windows also rejects drive
// letters, backslash roots and reserved names; port those with Windows support.
fn is_local(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') {
        return false;
    }
    let mut depth = 0usize;
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return false,
            },
            _ => depth += 1,
        }
    }
    true
}

pub fn normalize_mail_domain(raw: &str) -> Result<String, &'static str> {
    let lower = super::go_to_lower(raw.trim());
    let domain = lower.strip_suffix('.').unwrap_or(&lower).to_string();
    if domain.is_empty() {
        return Ok(domain);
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
    Ok(domain)
}

fn validate_services(cfg: &mut PreflightConfig) -> Result<(), String> {
    let ids: Vec<String> = cfg.services.keys().cloned().collect();
    let mut unknown = Vec::new();
    for id in ids {
        let svc = cfg.services.get(&id).copied().unwrap_or_default();
        if id == "groq" {
            cfg.services.entry("grok".into()).or_default().declared |= svc.declared;
            cfg.services.remove(&id);
            cfg.notes.push(format!(
                "service ID {} is now {}; rename it under services: in preflight.yml.",
                go_quote("groq"),
                go_quote("grok")
            ));
            continue;
        }
        if catalog::is_service(&id) {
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
        cfg.notes.push(format!(
            "skipping undeclared service IDs this version does not know: {} (a newer Preflight may support them).",
            unknown.join(", ")
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const NEWER: &str =
        ". Check the spelling; if this file was written by a newer Preflight, upgrade the CLI";

    fn project(body: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("preflight.yml"), body).unwrap();
        dir
    }

    fn load_body(body: &str) -> Result<PreflightConfig, LoadError> {
        load(project(body).path())
    }

    fn error(body: &str) -> String {
        load_body(body).unwrap_err().to_string()
    }

    #[test]
    fn applies_defaults() {
        let cfg = load_body("projectName: demo\nchecks:\n  healthEndpoint:\n    enabled: true\n")
            .unwrap();
        assert_eq!(cfg.stack, "unknown");
        assert_eq!(
            cfg.checks.health_endpoint,
            DefaultOn::Enabled(HealthEndpointConfig {
                path: "/health".into()
            })
        );
    }

    #[test]
    fn rejects_unknown_keys_in_config_terms() {
        let cases = [
            (
                "projectName: demo\nchecks:\n  healthEndpont:\n    enabled: true\n",
                r#"unknown key "healthEndpont" under checks: at line 3"#,
            ),
            (
                "projectName: demo\nchecks:\n  secrets:\n    enabled: true\n  sentry:\n    enabled: true\n",
                r#"unknown key "sentry" under checks: at line 5 (sentry is a service; declare it under services:)"#,
            ),
            (
                "projectName: demo\nprojctName: x\n",
                r#"unknown top-level key "projctName" at line 2"#,
            ),
            (
                "checks:\n  healthEndpoint:\n    enabeld: true\n",
                r#"unknown key "enabeld" under checks.healthEndpoint: at line 3"#,
            ),
            (
                "services:\n  stripe:\n    declard: true\n",
                r#"unknown key "declard" under services.stripe: at line 3"#,
            ),
            (
                "checks:\n  sentry:\n    enabled: true\n",
                r#"unknown key "sentry" under checks: at line 2 (sentry is a service; declare it under services:)"#,
            ),
        ];
        for (body, want) in cases {
            assert_eq!(
                error(body),
                format!("failed to parse preflight.yml: {want}{NEWER}"),
                "{body}"
            );
        }
    }

    #[test]
    fn loads_an_empty_file() {
        let cfg = load_body("").unwrap();
        assert_eq!(cfg.stack, "unknown");
        assert_eq!(cfg.checks, ChecksConfig::default());
    }

    #[test]
    fn normalizes_schemeless_urls() {
        let cfg = load_body(
            "projectName: p\nurls:\n  staging: localhost:3000\n  production: example.com\n",
        )
        .unwrap();
        assert_eq!(
            cfg.urls,
            UrlConfig {
                staging: "http://localhost:3000".into(),
                production: "https://example.com".into(),
            }
        );
    }

    #[test]
    fn validates_values() {
        let cases = [
            ("services:\n  sentyr:\n    declared: true\n", Some(r#"invalid preflight.yml: unknown service ID "sentyr" under services: (did you mean "sentry"?); run 'preflight checks' to list service IDs, or upgrade if this config came from a newer Preflight"#)),
            ("services:\n  newthing:\n    declared: false\n", None),
            ("ignore: [security_headerz]\n", None),
            ("ignore: ['web/[x']\n", Some(r#"invalid preflight.yml: invalid glob "web/[x" in ignore"#)),
            ("ignore: [seoMeta]\n", Some(r#"invalid preflight.yml: unknown check ID "seoMeta" in ignore: renamed to "seo_meta" in v0.22.0; run 'preflight ignore seo_meta' to update the ignore list"#)),
            ("ignore: [indexnow]\n", None),
            ("ignore: ['web/**/*.js']\n", None),
            ("checks:\n  emailAuth:\n    enabled: true\n", None),
            ("checks:\n  emailAuth:\n    enabled: true\n    domain: -mail.example.com\n", Some("invalid preflight.yml: invalid emailAuth.domain")),
            ("checks:\n  emailAuth:\n    enabled: true\n    domain: https://example.com\n", Some("invalid preflight.yml: emailAuth.domain must name the email sending domain, e.g. mail.example.com")),
            ("checks:\n  emailAuth:\n    enabled: true\n    domain: MAIL.example.com.\n", None),
            ("checks:\n  envParity:\n    envFile: config/.env\n", None),
            ("checks:\n  envParity:\n    envFile: ../.env\n", Some(r#"invalid preflight.yml: checks.envParity.envFile must be a path inside the project, without a leading / or any .. (got "../.env")"#)),
            ("checks:\n  envParity:\n    exampleFile: a/../../x\n", Some(r#"invalid preflight.yml: checks.envParity.exampleFile must be a path inside the project, without a leading / or any .. (got "a/../../x")"#)),
            ("checks:\n  envParity:\n    envFile: /etc/passwd\n", Some(r#"invalid preflight.yml: checks.envParity.envFile must be a path inside the project, without a leading / or any .. (got "/etc/passwd")"#)),
            ("checks:\n  seoMeta:\n    mainLayout: ../other/layout.html\n", Some(r#"invalid preflight.yml: checks.seoMeta.mainLayout must be a path inside the project, without a leading / or any .. (got "../other/layout.html")"#)),
            ("checks:\n  seoMeta:\n    mainLayout: /tmp/layout.html\n", Some(r#"invalid preflight.yml: checks.seoMeta.mainLayout must be a path inside the project, without a leading / or any .. (got "/tmp/layout.html")"#)),
            ("checks:\n  seoMeta:\n    mainLayout: app/layout.tsx\n", None),
        ];
        for (body, want) in cases {
            let got = load_body(body);
            assert_eq!(
                got.as_ref().err().map(ToString::to_string).as_deref(),
                want,
                "{body}"
            );
            if let Ok(OptIn::Enabled(c)) = got.map(|cfg| cfg.checks.email_auth) {
                assert!(
                    c.domain.is_empty() || c.domain == "mail.example.com",
                    "{body}"
                );
            }
        }
    }

    #[test]
    fn reads_groq_as_grok() {
        let cfg = load_body("services:\n  groq:\n    declared: true\n").unwrap();
        assert_eq!(
            cfg.services,
            BTreeMap::from([("grok".to_string(), ServiceConfig { declared: true })])
        );
        assert_eq!(
            cfg.notes,
            [r#"service ID "groq" is now "grok"; rename it under services: in preflight.yml."#]
        );

        let cfg =
            load_body("services:\n  groq:\n    declared: false\n  grok:\n    declared: true\n")
                .unwrap();
        assert_eq!(
            cfg.services,
            BTreeMap::from([("grok".to_string(), ServiceConfig { declared: true })])
        );
    }

    #[test]
    fn warns_on_bare_ignore_entries() {
        let cfg = load_body("ignore: [vendor, security_headerz]\n").unwrap();
        assert_eq!(
            cfg.notes,
            [
                r#"ignore entry "vendor" is not a check or service ID, so it only skips a file named "vendor" at the project root in source scans; use "vendor/**" to skip a directory"#,
                r#"ignore entry "security_headerz" is not a check or service ID, so it only skips a file named "security_headerz" at the project root in source scans; did you mean "security_headers"?"#,
            ]
        );
        assert_eq!(cfg.ignore, ["vendor", "security_headerz"]);
    }

    #[test]
    fn notes_undeclared_unknown_services_and_rejects_declared_ones() {
        let cfg = load_body("services:\n  newthing:\n    declared: false\n").unwrap();
        assert_eq!(
            cfg.notes,
            [
                r#"skipping undeclared service IDs this version does not know: "newthing" (a newer Preflight may support them)."#
            ]
        );
        assert!(cfg.services.is_empty());
        assert_eq!(
            error("services:\n  sentyr:\n    declared: true\n"),
            r#"invalid preflight.yml: unknown service ID "sentyr" under services: (did you mean "sentry"?); run 'preflight checks' to list service IDs, or upgrade if this config came from a newer Preflight"#
        );
    }

    #[test]
    fn handles_the_fuzz_seeds() {
        assert_eq!(
            load_body("projectName: demo\n").unwrap().project_name,
            "demo"
        );
        assert_eq!(
            load_body("ignore: [seoMeta]\n"),
            Err(LoadError::Renamed(vec![RenamedId {
                old: "seoMeta".into(),
                current: "seo_meta",
                place: "ignore",
            }]))
        );
        let cfg = load_body("checks:\n  secrets:\n    allowlist: [{path: '**'}]\n").unwrap();
        assert_eq!(
            cfg.checks.secrets,
            OptIn::Enabled(SecretsConfig {
                allowlist: vec![SecretAllowlistEntry {
                    path: "**".into(),
                    ..Default::default()
                }]
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_fifo_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preflight.yml");
        let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        assert_eq!(
            load(dir.path()).unwrap_err(),
            LoadError::Failed(format!(
                "failed to read config: {}: not a regular file",
                path.display()
            ))
        );
    }

    #[cfg(unix)]
    #[test]
    fn says_so_when_the_config_is_a_symlink() {
        let target = project("projectName: x\n");
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(
            target.path().join("preflight.yml"),
            dir.path().join("preflight.yml"),
        )
        .unwrap();
        assert_eq!(
            load(dir.path()).unwrap_err().to_string(),
            "preflight.yml is a symlink, which Preflight does not follow; replace it with a real file (copy the target into the project root)"
        );
    }

    #[test]
    fn quotes_undeclared_service_ids_in_notes() {
        let cfg = load_body("services:\n  \"\\e]0;x\\abogus\":\n    declared: false\n").unwrap();
        assert_eq!(
            cfg.notes,
            [
                r#"skipping undeclared service IDs this version does not know: "\x1b]0;x\abogus" (a newer Preflight may support them)."#
            ]
        );
    }

    #[test]
    fn settles_opt_in_blocks_from_the_enabled_key() {
        let cfg = load_body(
            "checks:\n  security:\n    enabled: true\n  license:\n    enabled: false\n  secrets:\n    allowlist: [{path: 'a/**'}]\n  emailAuth: {}\n  adsTxt: ~\n",
        )
        .unwrap();
        assert_eq!(cfg.checks.security, OptIn::Enabled(SecurityConfig));
        assert_eq!(cfg.checks.license, OptIn::Disabled(LicenseConfig));
        assert!(matches!(cfg.checks.secrets, OptIn::Enabled(_)));
        assert_eq!(
            cfg.checks.email_auth,
            OptIn::Enabled(EmailAuthConfig::default())
        );
        assert_eq!(cfg.checks.ads_txt, OptIn::Absent);
        assert_eq!(cfg.checks.humans_txt, OptIn::Absent);
    }

    #[test]
    fn keeps_the_default_for_default_on_blocks_without_an_enabled_key() {
        let cfg = load_body("checks:\n  healthEndpoint:\n    path: /up\n  seoMeta:\n    mainLayout: app/layout.tsx\n").unwrap();
        assert!(!cfg.checks.health_endpoint.runs(false));
        assert!(cfg.checks.health_endpoint.runs(true));
        assert!(cfg.checks.seo_meta.runs(false));

        let cfg =
            load_body("checks:\n  healthEndpoint:\n    enabled: false\n    path: /up\n").unwrap();
        assert!(!cfg.checks.health_endpoint.runs(true));
        assert!(cfg.notes.is_empty());

        let cfg = load_body("checks:\n  healthEndpoint:\n    enabled: false\n    path: /health\n")
            .unwrap();
        assert!(cfg.checks.health_endpoint.runs(true));
        assert_eq!(cfg.notes, [LEGACY_HEALTH_NOTE]);
    }

    #[test]
    fn merges_keys_like_yaml_v3() {
        let cfg = load_body(
            "services:\n  stripe: &a {declared: true}\n  sentry: &b {declared: false}\n  slack:\n    <<: [*b, *a]\n  resend:\n    declared: true\n    <<: *b\nchecks:\n  security: &off {enabled: false}\n  license:\n    <<: *off\n",
        )
        .unwrap();
        let declared: Vec<(&str, bool)> = cfg
            .services
            .iter()
            .map(|(id, svc)| (id.as_str(), svc.declared))
            .collect();
        assert_eq!(
            declared,
            [
                ("resend", true),
                ("sentry", false),
                ("slack", false),
                ("stripe", true)
            ]
        );
        assert_eq!(cfg.checks.security, OptIn::Disabled(SecurityConfig));
        assert_eq!(cfg.checks.license, OptIn::Enabled(LicenseConfig));
    }

    /// Seeded token soup through the loader: no input may panic or
    /// overflow. Release builds run 200,000 inputs.
    #[test]
    fn loader_never_panics_on_token_soup() {
        const TOKENS: &[&str] = &[
            "projectName",
            "ignore",
            "checks",
            "services",
            "emailAuth",
            "enabled",
            "declared",
            "a",
            "b:c",
            "http://x",
            "é",
            "İ",
            ":",
            ": ",
            " ",
            "  ",
            "\t",
            "\n",
            "\r\n",
            "\r",
            "\u{85}",
            "\u{2028}",
            "\u{feff}",
            "- ",
            "-",
            "[",
            "]",
            "{",
            "}",
            ",",
            "?",
            "? ",
            "!",
            "!a",
            "!!str",
            "!!binary ",
            "!<x>",
            "&a ",
            "*a",
            "<<: ",
            "'",
            "\"",
            "\\",
            "\\/",
            "\\x4",
            "\\u12",
            "#",
            " # c",
            "|",
            "|-",
            ">+2",
            "---",
            "...",
            "%YAML 1.2",
            "%TAG ! !x",
            "~",
            "0x1f",
            "1e3",
            "2001-01-01",
            "\u{0}",
            "\u{7}",
            "\u{1b}",
        ];
        const SEEDS: &[&str] = &[
            "ignore: [!a, b]",
            "ignore: [!a,b]",
            "x: [!,b]",
            "x: {!a,b: 1}",
            "projectName: \"\\",
            "projectName: \"\\/\"",
            "ignore: [!a[b]",
            "services: {a?b: {declared: false}}",
        ];
        let count = if cfg!(debug_assertions) {
            5_000
        } else {
            200_000
        };
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut inputs: Vec<Vec<u8>> = SEEDS
            .iter()
            .flat_map(|seed| (0..=seed.len()).map(|n| seed.as_bytes()[..n].to_vec()))
            .collect();
        while inputs.len() < count {
            let mut input = Vec::new();
            if next() % 4 == 0 {
                input.extend_from_slice(SEEDS[next() as usize % SEEDS.len()].as_bytes());
            }
            for _ in 0..next() % 24 {
                input.extend_from_slice(TOKENS[next() as usize % TOKENS.len()].as_bytes());
            }
            if next() % 16 == 0 {
                input.push(next() as u8);
            }
            inputs.push(input);
        }
        let panics: Vec<String> = inputs
            .iter()
            .filter(|input| std::panic::catch_unwind(|| load_bytes(input)).is_err())
            .map(|input| String::from_utf8_lossy(input).into_owned())
            .collect();
        assert!(
            panics.is_empty(),
            "{} inputs panicked: {panics:?}",
            panics.len()
        );
    }

    #[test]
    fn matches_the_go_engine_on_parity_cases() {
        let cases = Path::new("tests/parity/config");
        let mut dirs: Vec<PathBuf> = fs::read_dir(cases)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_dir())
            .collect();
        dirs.sort();
        let source = fs::read_to_string("tests/parity/GOLDEN_SOURCE").unwrap();
        let recorded = source
            .lines()
            .find_map(|line| line.strip_prefix("cases "))
            .unwrap();
        assert_eq!(dirs.len().to_string(), recorded, "case count");
        let mut failures = Vec::new();
        for dir in dirs {
            let golden: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(dir.join("golden.json")).unwrap())
                    .unwrap();
            for (mode, ci) in [("ci", true), ("local", false)] {
                let (code, stderr) = run_case(&dir, ci);
                let want = &golden[mode];
                if want["exit"] != code || want["stderr"] != stderr.as_str() {
                    failures.push(format!(
                        "{} ({mode})\n  go:   {} {:?}\n  rust: {code} {stderr:?}",
                        dir.display(),
                        want["exit"],
                        want["stderr"].as_str().unwrap_or_default()
                    ));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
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
        let oversized = dir.ends_with("oversized").then(|| {
            let tmp = tempfile::tempdir().unwrap();
            let project = tmp.path().join("oversized");
            fs::create_dir(&project).unwrap();
            fs::write(
                project.join("preflight.yml"),
                vec![b'#'; MAX_CONFIG_BYTES as usize + 1],
            )
            .unwrap();
            (tmp, project)
        });
        let project = oversized.as_ref().map_or(dir, |(_, p)| p.as_path());
        let (code, stderr) = match load_for_scan(project, ci) {
            Ok(cfg) => (0, render_notes(&cfg.notes)),
            Err(exit) => (i64::from(exit.code), exit.stderr),
        };
        let stderr = stderr.replace(&project.display().to_string(), &dir.display().to_string());
        let stderr = if cfg!(windows) {
            stderr.replace('\\', "/")
        } else {
            stderr
        };
        (code, stderr)
    }
}
