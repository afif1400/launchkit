use super::catalog::{self, RenamedId};
use super::fsutil::{self, ReadError};
use super::{go_quote, sanitize, sanitize_lines};
use libyaml_safer::{ErrorKind, EventData, Parser, ScalarStyle};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const EXIT_USAGE: u8 = 64;
const MAX_CONFIG_BYTES: u64 = 8 << 20;
const MAX_DEPTH: usize = 10_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreflightConfig {
    pub project_name: String,
    pub stack: String,
    pub urls: UrlConfig,
    pub services: BTreeMap<String, ServiceConfig>,
    pub checks: ChecksConfig,
    pub ignore: Vec<String>,
    /// Messages about how the file was read, for the caller to print on
    /// stderr. They are never written back to the file.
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

/// A check that runs only when its block asks for it. A block without an
/// `enabled` key asks: someone who wrote `secrets.allowlist` wants the check.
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

/// A check that runs by default under its own conditions. `Unset` is a
/// block without an `enabled` key, which keeps the default.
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
    /// A block that names a layout without an `enabled` key runs the checks.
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
    /// Pre-1.0 check IDs in `ignore:`. The scan reports them together with
    /// any in `--only` and `--skip`.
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

/// What the scan prints and exits with when the config does not load.
#[derive(Debug, PartialEq)]
pub struct ConfigExit {
    pub code: u8,
    pub stderr: String,
}

/// The config load at the start of `scan`: the config and the stderr notes
/// to print, or the stderr text and exit code of a failed load.
pub fn load_for_scan(
    project_dir: &Path,
    ci: bool,
) -> Result<(PreflightConfig, String), ConfigExit> {
    match load(project_dir) {
        Ok(cfg) => {
            let notes = cfg
                .notes
                .iter()
                .map(|note| format!("Note: {}\n", sanitize(note)))
                .collect();
            Ok((cfg, notes))
        }
        Err(LoadError::Renamed(ids)) => Err(ConfigExit {
            code: EXIT_USAGE,
            stderr: format!(
                "{}\n",
                sanitize_lines(&format!("Error: {}", catalog::renamed_ids_message(&ids)))
            ),
        }),
        Err(LoadError::Failed(msg)) => {
            let mut text = format!("Error: {msg}");
            if !ci {
                text.push_str("\nRun 'preflight init' to create a configuration file.");
            }
            Err(ConfigExit {
                code: EXIT_USAGE,
                stderr: format!("{}\n", sanitize_lines(&text)),
            })
        }
    }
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
    let mut cfg = parse(&data)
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
    decoder.unmarshal(tree.root, &mut raw)?;
    if !decoder.terrors.is_empty() {
        return Err(describe_unknown_keys(&tree, decoder.terrors));
    }
    Ok(mark_explicit_enabled(raw, &tree))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Scalar,
    Seq,
    Map,
    Alias(usize),
}

/// A yaml.v3 node: `tag` is the short tag yaml.v3 stores (`!!str`,
/// `!!int`, `!!map`, or an explicit one), `line` is 1-based.
#[derive(Debug)]
struct Node {
    kind: Kind,
    tag: String,
    value: String,
    line: usize,
    children: Vec<usize>,
}

/// The first YAML document as yaml.v3 builds it, with nodes in an arena so
/// an alias can point at an anchor whose node is still open.
struct Tree {
    nodes: Vec<Node>,
    root: usize,
}

impl Tree {
    /// `None` for a stream with no document, which yaml.v3 decodes as EOF.
    fn parse(data: &[u8]) -> Result<Option<Tree>, String> {
        let input = utf8_input(data)?;
        let mut parser = Parser::new();
        parser.set_input(std::io::BufReader::with_capacity(512, &input[..]));
        let mut next = move || parser.parse().map_err(|e| parser_failure(&e, data));
        next()?;
        let start = next()?;
        match start.data {
            EventData::StreamEnd => return Ok(None),
            EventData::DocumentStart {
                version_directive: Some(v),
                ..
            } if (v.major, v.minor) != (1, 1) => {
                let line = start.start_mark.line;
                let place = if line != 0 {
                    format!("line {line}: ")
                } else {
                    String::new()
                };
                return Err(format!("yaml: {place}found incompatible YAML document"));
            }
            _ => {}
        }
        let mut nodes: Vec<Node> = Vec::new();
        let mut anchors: HashMap<String, usize> = HashMap::new();
        let mut open: Vec<usize> = Vec::new();
        loop {
            let event = next()?;
            let line = event.start_mark.line as usize + 1;
            let (kind, tag, value, anchor) = match event.data {
                EventData::Scalar {
                    anchor,
                    tag,
                    value,
                    style,
                    ..
                } => {
                    let tag = match tag {
                        Some(tag) if tag != "!" => short_tag(&tag),
                        _ if style != ScalarStyle::Plain => "!!str".into(),
                        _ if value == "<<" => "!!merge".into(),
                        _ => plain_tag(&value).into(),
                    };
                    (Kind::Scalar, tag, value, anchor)
                }
                EventData::SequenceStart { anchor, tag, .. } => (
                    Kind::Seq,
                    collection_tag(tag, "!!seq"),
                    String::new(),
                    anchor,
                ),
                EventData::MappingStart { anchor, tag, .. } => (
                    Kind::Map,
                    collection_tag(tag, "!!map"),
                    String::new(),
                    anchor,
                ),
                EventData::Alias { anchor } => {
                    let Some(&target) = anchors.get(&anchor) else {
                        return Err(format!("yaml: unknown anchor '{anchor}' referenced"));
                    };
                    (Kind::Alias(target), String::new(), anchor, None)
                }
                EventData::SequenceEnd | EventData::MappingEnd => {
                    open.pop();
                    if open.is_empty() {
                        break;
                    }
                    continue;
                }
                other => return Err(format!("yaml: unexpected event {other:?}")),
            };
            let id = nodes.len();
            nodes.push(Node {
                kind,
                tag,
                value,
                line,
                children: Vec::new(),
            });
            if let Some(anchor) = anchor {
                anchors.insert(anchor, id);
            }
            if let Some(&parent) = open.last() {
                nodes[parent].children.push(id);
            }
            if matches!(kind, Kind::Seq | Kind::Map) {
                if open.len() == MAX_DEPTH {
                    let place = if line > 1 {
                        format!("line {line}: ")
                    } else {
                        String::new()
                    };
                    return Err(format!("yaml: {place}exceeded max depth of {MAX_DEPTH}"));
                }
                open.push(id);
            } else if open.is_empty() {
                break;
            }
        }
        next()?;
        Ok(Some(Tree { nodes, root: 0 }))
    }

    fn target(&self, id: usize) -> usize {
        match self.nodes[id].kind {
            Kind::Alias(target) => target,
            _ => id,
        }
    }

    fn short_tag(&self, id: usize) -> &str {
        &self.nodes[self.target(id)].tag
    }

    fn is_merge(&self, id: usize) -> bool {
        let node = &self.nodes[id];
        node.kind == Kind::Scalar && node.value == "<<" && node.tag == "!!merge"
    }

    /// Go's `nodeAt`: the value under `key` in a mapping node. Aliases are
    /// not followed.
    fn node_at(&self, id: Option<usize>, key: &str) -> Option<usize> {
        let node = &self.nodes[id?];
        if node.kind != Kind::Map {
            return None;
        }
        node.children
            .chunks(2)
            .find(|pair| self.nodes[pair[0]].value == key)
            .map(|pair| pair[1])
    }

    /// Go's `keyPath`: the keys of the mappings above the mapping key named
    /// `key` on `line`, searched depth-first in document order.
    fn key_path(&self, key: &str, line: usize) -> Option<Vec<String>> {
        enum Step {
            Visit(usize, Vec<String>),
            Check(usize, Vec<String>),
        }
        let mut stack = vec![Step::Visit(self.root, Vec::new())];
        while let Some(step) = stack.pop() {
            match step {
                Step::Check(id, parents) => {
                    let node = &self.nodes[id];
                    if node.value == key && node.line == line {
                        return Some(parents);
                    }
                }
                Step::Visit(id, parents) => {
                    let node = &self.nodes[id];
                    match node.kind {
                        Kind::Seq => {
                            for &child in node.children.iter().rev() {
                                stack.push(Step::Visit(child, parents.clone()));
                            }
                        }
                        Kind::Map => {
                            for pair in node.children.chunks(2).rev() {
                                let mut below = parents.clone();
                                below.push(self.nodes[pair[0]].value.clone());
                                stack.push(Step::Visit(pair[1], below));
                                stack.push(Step::Check(pair[0], parents.clone()));
                            }
                        }
                        Kind::Scalar | Kind::Alias(_) => {}
                    }
                }
            }
        }
        None
    }
}

/// The input as UTF-8 behind a byte order mark. The Rust parser misreads
/// UTF-16, and without a mark it rejects a first byte of 0xEF that yaml.v3
/// reads as UTF-8.
fn utf8_input(data: &[u8]) -> Result<Cow<'_, [u8]>, String> {
    const BOM: &[u8] = b"\xef\xbb\xbf";
    let big_endian = match data {
        [0xfe, 0xff, ..] => true,
        [0xff, 0xfe, ..] => false,
        _ if data.starts_with(BOM) => return Ok(Cow::Borrowed(data)),
        _ => return Ok(Cow::Owned([BOM, data].concat())),
    };
    let unit = |pair: &[u8]| match pair {
        [a, b] if big_endian => Some(u16::from_be_bytes([*a, *b])),
        [a, b] => Some(u16::from_le_bytes([*a, *b])),
        _ => None,
    };
    let mut text = String::from("\u{feff}");
    let mut units = data[2..].chunks(2);
    while let Some(pair) = units.next() {
        let value = unit(pair).ok_or("yaml: incomplete UTF-16 character")?;
        let c = match value & 0xFC00 {
            0xDC00 => return Err("yaml: unexpected low surrogate area".into()),
            0xD800 => {
                let low = units
                    .next()
                    .and_then(unit)
                    .ok_or("yaml: incomplete UTF-16 surrogate pair")?;
                if low & 0xFC00 != 0xDC00 {
                    return Err("yaml: expected low surrogate area".into());
                }
                0x10000 + ((u32::from(value) & 0x3FF) << 10) + (u32::from(low) & 0x3FF)
            }
            _ => u32::from(value),
        };
        text.extend(char::from_u32(c));
    }
    Ok(Cow::Owned(text.into_bytes()))
}

/// yaml.v3's `parser.fail`: the context line when there is one, else the
/// problem line, as the 0-based mark (1-based for scanner errors).
fn parser_failure(err: &libyaml_safer::Error, data: &[u8]) -> String {
    if matches!(err.kind(), ErrorKind::Reader | ErrorKind::Io)
        && err.problem() != "control characters are not allowed"
    {
        if let Some(problem) = utf8_problem(data) {
            return format!("yaml: {problem}");
        }
    }
    let context = err.context_mark().map_or(0, |m| m.line);
    let problem = err.problem_mark().map_or(0, |m| m.line);
    let mut line = if context != 0 { context } else { problem };
    if line != 0 && err.kind() == ErrorKind::Scanner {
        line += 1;
    }
    let place = if line != 0 {
        format!("line {line}: ")
    } else {
        String::new()
    };
    let problem = match err.problem() {
        "" => "unknown problem parsing YAML content",
        problem => problem,
    };
    format!("yaml: {place}{problem}")
}

/// libyaml's wording for the first invalid UTF-8 sequence in `data`, which
/// the Rust parser reports only as "invalid UTF-8".
fn utf8_problem(data: &[u8]) -> Option<&'static str> {
    let mut i = 0;
    while i < data.len() {
        let lead = data[i];
        let (width, mut value) = match lead {
            _ if lead & 0x80 == 0 => (1, u32::from(lead)),
            _ if lead & 0xE0 == 0xC0 => (2, u32::from(lead & 0x1F)),
            _ if lead & 0xF0 == 0xE0 => (3, u32::from(lead & 0x0F)),
            _ if lead & 0xF8 == 0xF0 => (4, u32::from(lead & 0x07)),
            _ => return Some("invalid leading UTF-8 octet"),
        };
        let Some(trail) = data.get(i + 1..i + width) else {
            return Some("incomplete UTF-8 octet sequence");
        };
        for &octet in trail {
            if octet & 0xC0 != 0x80 {
                return Some("invalid trailing UTF-8 octet");
            }
            value = (value << 6) | u32::from(octet & 0x3F);
        }
        let shortest = match width {
            1 => true,
            2 => value >= 0x80,
            3 => value >= 0x800,
            _ => value >= 0x10000,
        };
        if !shortest {
            return Some("invalid length of a UTF-8 sequence");
        }
        if (0xD800..=0xDFFF).contains(&value) || value > 0x10FFFF {
            return Some("invalid Unicode character");
        }
        i += width;
    }
    None
}

fn short_tag(tag: &str) -> String {
    match tag.strip_prefix("tag:yaml.org,2002:") {
        Some(name) => format!("!!{name}"),
        None => tag.to_string(),
    }
}

fn collection_tag(tag: Option<String>, default: &str) -> String {
    match tag {
        Some(tag) if tag != "!" => short_tag(&tag),
        _ => default.to_string(),
    }
}

#[derive(Debug, PartialEq)]
enum Resolved {
    Null,
    Bool(bool),
    /// A string, or a value under a tag yaml.v3 does not resolve.
    Str,
    /// An int, float or timestamp, none of which this schema accepts as a bool.
    Number,
}

fn plain_tag(value: &str) -> &'static str {
    resolve_plain("", value).0
}

/// yaml.v3's `resolve`. An explicit tag the value does not fit is fatal.
fn resolve(tag: &str, value: &str) -> Result<(String, Resolved), String> {
    if !matches!(
        tag,
        "" | "!!str" | "!!bool" | "!!int" | "!!float" | "!!null" | "!!timestamp"
    ) {
        return Ok((tag.to_string(), Resolved::Str));
    }
    let (rtag, resolved) = resolve_plain(tag, value);
    if tag.is_empty() || tag == rtag || tag == "!!str" {
        return Ok((rtag.to_string(), resolved));
    }
    if tag == "!!float" && rtag == "!!int" {
        return Ok((tag.to_string(), Resolved::Number));
    }
    Err(format!("yaml: cannot decode {rtag} `{value}` as a {tag}"))
}

fn resolve_plain(tag: &str, value: &str) -> (&'static str, Resolved) {
    let hint = match value.as_bytes().first() {
        None => b'N',
        Some(b'+' | b'-') => b'S',
        Some(b'0'..=b'9') => b'D',
        Some(b'y' | b'Y' | b'n' | b'N' | b't' | b'T' | b'f' | b'F' | b'o' | b'O' | b'~') => b'M',
        Some(b'.') => b'.',
        Some(_) => 0,
    };
    if hint == 0 || tag == "!!str" {
        return ("!!str", Resolved::Str);
    }
    match value {
        "true" | "True" | "TRUE" => return ("!!bool", Resolved::Bool(true)),
        "false" | "False" | "FALSE" => return ("!!bool", Resolved::Bool(false)),
        "" | "~" | "null" | "Null" | "NULL" => return ("!!null", Resolved::Null),
        ".nan" | ".NaN" | ".NAN" | ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF"
        | "-.inf" | "-.Inf" | "-.INF" => return ("!!float", Resolved::Number),
        _ => {}
    }
    match hint {
        b'.' if value.parse::<f64>().is_ok_and(f64::is_finite) => ("!!float", Resolved::Number),
        b'D' | b'S' => {
            if (tag.is_empty() || tag == "!!timestamp") && is_timestamp(value) {
                return ("!!timestamp", Resolved::Number);
            }
            let plain = value.replace('_', "");
            if is_go_int(&plain) {
                ("!!int", Resolved::Number)
            } else if is_yaml_float(&plain) && plain.parse::<f64>().is_ok_and(f64::is_finite) {
                ("!!float", Resolved::Number)
            } else {
                ("!!str", Resolved::Str)
            }
        }
        _ => ("!!str", Resolved::Str),
    }
}

/// Go's `strconv.ParseInt(s, 0, 64)` or `ParseUint(s, 0, 64)` succeeds.
fn is_go_int(s: &str) -> bool {
    let (sign, digits) = match s.as_bytes().first() {
        Some(b'-') => (Some(true), &s[1..]),
        Some(b'+') => (Some(false), &s[1..]),
        _ => (None, s),
    };
    let b = digits.as_bytes();
    let (radix, body) = match b {
        [b'0', p, _, ..] if p.eq_ignore_ascii_case(&b'x') => (16, &digits[2..]),
        [b'0', p, _, ..] if p.eq_ignore_ascii_case(&b'o') => (8, &digits[2..]),
        [b'0', p, _, ..] if p.eq_ignore_ascii_case(&b'b') => (2, &digits[2..]),
        [b'0', ..] => (8, &digits[1..]),
        [] => return false,
        _ => (10, digits),
    };
    if !body.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    let value = if body.is_empty() {
        Some(0)
    } else {
        u64::from_str_radix(body, radix).ok()
    };
    match (value, sign) {
        (None, _) => false,
        (Some(v), Some(true)) => v <= 1 << 63,
        (Some(v), Some(false)) => v <= i64::MAX as u64,
        (Some(_), None) => true,
    }
}

/// `^[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?$`
fn is_yaml_float(s: &str) -> bool {
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    let digits = |t: &str| t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (mantissa, exponent) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    let mantissa_ok = match mantissa.split_once('.') {
        Some(("", frac)) => !frac.is_empty() && digits(frac) == frac.len(),
        Some((int, frac)) => digits(int) == int.len() && digits(frac) == frac.len(),
        None => !mantissa.is_empty() && digits(mantissa) == mantissa.len(),
    };
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['-', '+']).unwrap_or(e);
        !e.is_empty() && digits(e) == e.len()
    });
    mantissa_ok && exponent_ok
}

// ponytail: checks yaml.v3's timestamp layouts by shape and date range only;
// a time-of-day or zone out of range still reads as a timestamp.
fn is_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 5 || !b[..4].iter().all(u8::is_ascii_digit) || b[4] != b'-' {
        return false;
    }
    let mut rest = &s[5..];
    let number = |rest: &mut &str| -> Option<u32> {
        let n = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let n = n.min(2);
        let value = rest.get(..n)?.parse().ok()?;
        *rest = &rest[n..];
        Some(value)
    };
    let year: u32 = s[..4].parse().unwrap_or(0);
    let Some(month) = number(&mut rest) else {
        return false;
    };
    let Some(day) = rest.strip_prefix('-').and_then(|r| {
        rest = r;
        number(&mut rest)
    }) else {
        return false;
    };
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    if day == 0 || day > days {
        return false;
    }
    let Some(separator) = rest.chars().next() else {
        return true;
    };
    if !matches!(separator, 'T' | 't' | ' ') {
        return false;
    }
    rest = &rest[1..];
    for (i, limit) in [24, 60, 60].into_iter().enumerate() {
        if i > 0 {
            match rest.strip_prefix(':') {
                Some(r) => rest = r,
                None => return false,
            }
        }
        if number(&mut rest).is_none_or(|v| v >= limit) {
            return false;
        }
    }
    if let Some(r) = rest.strip_prefix(['.', ',']) {
        if r.starts_with(|c: char| c.is_ascii_digit()) {
            rest = r.trim_start_matches(|c: char| c.is_ascii_digit());
        }
    }
    if separator == ' ' {
        return rest.is_empty();
    }
    if rest == "Z" {
        return true;
    }
    let zone = rest.as_bytes();
    zone.len() == 6
        && matches!(zone[0], b'+' | b'-')
        && zone[3] == b':'
        && [1, 2, 4, 5].iter().all(|&i| zone[i].is_ascii_digit())
}

#[derive(Debug)]
enum TypeError {
    UnknownField { line: usize, key: String },
    Other(String),
}

type Step = Result<bool, String>;

/// yaml.v3's typed decoder with `KnownFields(true)`. Type errors collect in
/// `terrors` and decoding goes on; anything else is fatal.
struct Decoder<'t> {
    tree: &'t Tree,
    terrors: Vec<TypeError>,
    decode_count: usize,
    alias_count: usize,
    alias_depth: usize,
    expanding: Vec<usize>,
    merged: Option<HashSet<String>>,
}

trait Decode: Default {
    fn type_name() -> String;
    /// Decodes a node that is neither an alias nor null.
    fn decode(d: &mut Decoder, id: usize, out: &mut Self) -> Step;
    /// yaml.v3 sets pointers, maps and slices to nil on null and leaves
    /// anything else unchanged, without an error.
    fn null(_out: &mut Self) -> bool {
        false
    }
}

/// A Go struct: its YAML keys and how to decode each.
trait Fields: Default {
    const NAME: &'static str;
    fn known(key: &str) -> bool;
    fn field(&mut self, d: &mut Decoder, key: &str, value: usize) -> Result<(), String>;
}

impl<'t> Decoder<'t> {
    fn new(tree: &'t Tree) -> Self {
        Decoder {
            tree,
            terrors: Vec::new(),
            decode_count: 0,
            alias_count: 0,
            alias_depth: 0,
            expanding: Vec::new(),
            merged: None,
        }
    }

    fn unmarshal<T: Decode>(&mut self, id: usize, out: &mut T) -> Step {
        self.decode_count += 1;
        if self.alias_depth > 0 {
            self.alias_count += 1;
        }
        if self.alias_count > 100
            && self.decode_count > 1000
            && self.alias_count as f64 / self.decode_count as f64
                > allowed_alias_ratio(self.decode_count)
        {
            return Err("yaml: document contains excessive aliasing".into());
        }
        let tree = self.tree;
        let node = &tree.nodes[id];
        if let Kind::Alias(target) = node.kind {
            if self.expanding.contains(&id) {
                return Err(format!(
                    "yaml: anchor '{}' value contains itself",
                    node.value
                ));
            }
            self.expanding.push(id);
            self.alias_depth += 1;
            let good = self.unmarshal(target, out);
            self.alias_depth -= 1;
            self.expanding.pop();
            return good;
        }
        if node.tag == "!!null" {
            if node.kind == Kind::Scalar {
                resolve(&node.tag, &node.value)?;
            }
            return Ok(T::null(out));
        }
        T::decode(self, id, out)
    }

    /// The scalar's resolved kind and its text, which for `!!binary` is
    /// the decoded data.
    fn scalar(&self, id: usize) -> Result<(Resolved, Cow<'t, str>), String> {
        let node = &self.tree.nodes[id];
        let resolved = resolve(&node.tag, &node.value)?.1;
        if node.tag != "!!binary" {
            return Ok((resolved, Cow::Borrowed(&node.value)));
        }
        // ponytail: Go keeps invalid UTF-8 from the data; it is replaced here.
        let data = decode_base64(&node.value)
            .ok_or("yaml: !!binary value contains invalid base64 data")?;
        Ok((
            resolved,
            Cow::Owned(String::from_utf8_lossy(&data).into_owned()),
        ))
    }

    fn terror(&mut self, id: usize, type_name: &str) {
        let node = &self.tree.nodes[id];
        let value = if node.tag == "!!seq" || node.tag == "!!map" {
            String::new()
        } else if node.value.len() > 10 {
            format!(" `{}...`", byte_prefix(&node.value, 7))
        } else {
            format!(" `{}`", node.value)
        };
        self.terrors.push(TypeError::Other(format!(
            "line {}: cannot unmarshal {}{value} into {type_name}",
            node.line, node.tag
        )));
    }

    fn wrong_kind(&mut self, id: usize, type_name: &str) -> Step {
        if self.tree.nodes[id].kind == Kind::Scalar {
            self.scalar(id)?;
        }
        self.terror(id, type_name);
        Ok(false)
    }

    /// yaml.v3 rejects a mapping that repeats a key before decoding any of it.
    fn duplicate_keys(&mut self, id: usize) -> bool {
        let tree = self.tree;
        let keys: Vec<&Node> = tree.nodes[id]
            .children
            .iter()
            .step_by(2)
            .map(|&k| &tree.nodes[k])
            .collect();
        let before = self.terrors.len();
        for (i, first) in keys.iter().enumerate() {
            for later in &keys[i + 1..] {
                let same_kind =
                    std::mem::discriminant(&first.kind) == std::mem::discriminant(&later.kind);
                if same_kind && first.value == later.value {
                    self.terrors.push(TypeError::Other(format!(
                        "line {}: mapping key {} already defined at line {}",
                        later.line,
                        go_quote(&later.value),
                        first.line
                    )));
                }
            }
        }
        self.terrors.len() > before
    }

    fn structure<T: Fields + Decode>(&mut self, id: usize, out: &mut T) -> Step {
        let tree = self.tree;
        let node = &tree.nodes[id];
        if node.kind != Kind::Map {
            return self.wrong_kind(id, T::NAME);
        }
        if self.duplicate_keys(id) {
            return Ok(false);
        }
        let mut merged = self.merged.take();
        let mut done: HashSet<String> = HashSet::new();
        let mut merge = None;
        for pair in node.children.chunks(2) {
            let (key, value) = (pair[0], pair[1]);
            if tree.is_merge(key) {
                merge = Some(value);
                continue;
            }
            let mut name = String::new();
            if !self.unmarshal(key, &mut name)? {
                continue;
            }
            if let Some(seen) = merged.as_mut() {
                if !seen.insert(name.clone()) {
                    continue;
                }
            }
            let line = tree.nodes[key].line;
            if !T::known(&name) {
                self.terrors.push(if name.contains('\n') {
                    TypeError::Other(format!(
                        "line {line}: field {name} not found in type {}",
                        T::NAME
                    ))
                } else {
                    TypeError::UnknownField { line, key: name }
                });
                continue;
            }
            if !done.insert(name.clone()) {
                self.terrors.push(TypeError::Other(format!(
                    "line {line}: field {name} already set in type {}",
                    T::NAME
                )));
                continue;
            }
            out.field(self, &name, value)?;
        }
        self.merged = merged;
        if let Some(merge) = merge {
            self.merge(id, merge, out)?;
        }
        Ok(true)
    }

    fn map<T: Decode>(&mut self, id: usize, out: &mut BTreeMap<String, T>) -> Step {
        let tree = self.tree;
        let node = &tree.nodes[id];
        if node.kind != Kind::Map {
            return self.wrong_kind(id, &BTreeMap::<String, T>::type_name());
        }
        if self.duplicate_keys(id) {
            return Ok(false);
        }
        let mut merged = self.merged.take();
        let mut merge = None;
        for pair in node.children.chunks(2) {
            let (key, value) = (pair[0], pair[1]);
            if tree.is_merge(key) {
                merge = Some(value);
                continue;
            }
            let mut name = String::new();
            if !self.unmarshal(key, &mut name)? {
                continue;
            }
            if let Some(seen) = merged.as_mut() {
                if !seen.insert(name.clone()) {
                    continue;
                }
            }
            let mut entry = T::default();
            if self.unmarshal(value, &mut entry)?
                || (tree.short_tag(value) == "!!null" && !out.contains_key(&name))
            {
                out.insert(name, entry);
            }
        }
        self.merged = merged;
        if let Some(merge) = merge {
            self.merge(id, merge, out)?;
        }
        Ok(true)
    }

    /// yaml.v3's `<<` merge: keys already in the mapping, or merged from an
    /// earlier source, win.
    fn merge<T: Decode>(&mut self, parent: usize, merge: usize, out: &mut T) -> Result<(), String> {
        let tree = self.tree;
        let created = self.merged.is_none();
        if created {
            let mut keys = HashSet::new();
            for &key in tree.nodes[parent].children.iter().step_by(2) {
                let key = tree.target(key);
                let node = &tree.nodes[key];
                if node.kind == Kind::Scalar && self.scalar(key)?.0 == Resolved::Str {
                    keys.insert(node.value.clone());
                }
            }
            self.merged = Some(keys);
        }
        let is_map = |id: usize| tree.nodes[tree.target(id)].kind == Kind::Map;
        let want_map =
            || Err("yaml: map merge requires map or sequence of maps as the value".to_string());
        match tree.nodes[merge].kind {
            Kind::Map | Kind::Alias(_) if is_map(merge) => {
                self.unmarshal(merge, out)?;
            }
            Kind::Seq => {
                for &item in &tree.nodes[merge].children {
                    if !is_map(item) {
                        return want_map();
                    }
                    self.unmarshal(item, out)?;
                }
            }
            _ => return want_map(),
        }
        if created {
            self.merged = None;
        }
        Ok(())
    }
}

/// Go's `base64.StdEncoding.DecodeString`, which skips line breaks.
fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = s.bytes().filter(|b| !matches!(b, b'\r' | b'\n')).collect();
    if !clean.len().is_multiple_of(4) {
        return None;
    }
    let sextet = |b: u8| match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let quads = clean.len() / 4;
    let mut out = Vec::with_capacity(quads * 3);
    for (i, quad) in clean.chunks(4).enumerate() {
        let pad = quad.iter().rev().take_while(|&&b| b == b'=').count();
        if pad > 2 || (pad > 0 && i + 1 != quads) {
            return None;
        }
        let mut bits = 0u32;
        for &b in &quad[..4 - pad] {
            bits = bits << 6 | u32::from(sextet(b)?);
        }
        bits <<= 6 * pad;
        out.extend_from_slice(&bits.to_be_bytes()[1..4 - pad]);
    }
    Some(out)
}

fn allowed_alias_ratio(decode_count: usize) -> f64 {
    const LOW: usize = 400_000;
    const HIGH: usize = 4_000_000;
    if decode_count <= LOW {
        0.99
    } else if decode_count >= HIGH {
        0.10
    } else {
        0.99 - 0.89 * ((decode_count - LOW) as f64 / (HIGH - LOW) as f64)
    }
}

/// The first `n` bytes of `s`, less any character cut in half. Go slices
/// the bytes, and the sanitizer then drops the broken character.
fn byte_prefix(s: &str, n: usize) -> &str {
    let mut end = n.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

impl Decode for String {
    fn type_name() -> String {
        "string".into()
    }

    fn decode(d: &mut Decoder, id: usize, out: &mut Self) -> Step {
        if d.tree.nodes[id].kind != Kind::Scalar {
            return d.wrong_kind(id, "string");
        }
        *out = d.scalar(id)?.1.into_owned();
        Ok(true)
    }
}

impl Decode for bool {
    fn type_name() -> String {
        "bool".into()
    }

    fn decode(d: &mut Decoder, id: usize, out: &mut Self) -> Step {
        let node = &d.tree.nodes[id];
        if node.kind != Kind::Scalar {
            return d.wrong_kind(id, "bool");
        }
        let (resolved, text) = d.scalar(id)?;
        let value = match resolved {
            Resolved::Bool(b) => Some(b),
            Resolved::Str => match text.as_ref() {
                "y" | "Y" | "yes" | "Yes" | "YES" | "on" | "On" | "ON" => Some(true),
                "n" | "N" | "no" | "No" | "NO" | "off" | "Off" | "OFF" => Some(false),
                _ => None,
            },
            Resolved::Null | Resolved::Number => None,
        };
        match value {
            Some(b) => {
                *out = b;
                Ok(true)
            }
            None => {
                d.terror(id, "bool");
                Ok(false)
            }
        }
    }
}

impl<T: Decode> Decode for Option<T> {
    fn type_name() -> String {
        T::type_name()
    }

    fn decode(d: &mut Decoder, id: usize, out: &mut Self) -> Step {
        T::decode(d, id, out.get_or_insert_with(T::default))
    }

    fn null(out: &mut Self) -> bool {
        *out = None;
        true
    }
}

impl<T: Decode> Decode for Vec<T> {
    fn type_name() -> String {
        format!("[]{}", T::type_name())
    }

    fn decode(d: &mut Decoder, id: usize, out: &mut Self) -> Step {
        let tree = d.tree;
        if tree.nodes[id].kind != Kind::Seq {
            return d.wrong_kind(id, &Self::type_name());
        }
        let mut items = Vec::new();
        for &child in &tree.nodes[id].children {
            let mut item = T::default();
            if d.unmarshal(child, &mut item)? {
                items.push(item);
            }
        }
        *out = items;
        Ok(true)
    }

    fn null(out: &mut Self) -> bool {
        out.clear();
        true
    }
}

impl<T: Decode> Decode for BTreeMap<String, T> {
    fn type_name() -> String {
        format!("map[string]{}", T::type_name())
    }

    fn decode(d: &mut Decoder, id: usize, out: &mut Self) -> Step {
        d.map(id, out)
    }

    fn null(out: &mut Self) -> bool {
        out.clear();
        true
    }
}

macro_rules! go_struct {
    ($ty:ty, $name:literal, { $($key:literal => $field:ident),* $(,)? }) => {
        impl Fields for $ty {
            const NAME: &'static str = $name;

            fn known(key: &str) -> bool {
                [$($key),*].contains(&key)
            }

            fn field(&mut self, _d: &mut Decoder, key: &str, _value: usize) -> Result<(), String> {
                match key {
                    $($key => {
                        _d.unmarshal(_value, &mut self.$field)?;
                    })*
                    _ => {}
                }
                Ok(())
            }
        }

        impl Decode for $ty {
            fn type_name() -> String {
                $name.into()
            }

            fn decode(d: &mut Decoder, id: usize, out: &mut Self) -> Step {
                d.structure(id, out)
            }
        }
    };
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
    let checks = tree.node_at(Some(tree.root), "checks");
    let c = raw.checks;

    let health_endpoint = c.health_endpoint.map(|block| {
        let node = tree.node_at(checks, "healthEndpoint");
        let mut explicit = tree.node_at(node, "enabled").is_some();
        // preflight init wrote exactly this block for CMS and static stacks,
        // and before 0.24 it did not stop the check when a URL was set.
        let written_by_init = node.is_some_and(|n| tree.nodes[n].children.len() == 4)
            && block.settings.path == "/health";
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

/// The opt-in checks are off unless their block asks for them. A block
/// that holds settings but no `enabled` key is asking; an explicit
/// `enabled: false` still wins.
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
    let asks = node.is_some_and(|n| tree.nodes[n].kind == Kind::Map)
        && tree.node_at(node, "enabled").is_none();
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

/// Adds a scheme to a URL written without one: http:// for localhost and
/// 127.0.0.1, https:// for everything else.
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
        // v0.23 loaded any entry and the source scans read it as a path
        // pattern, so a bare word still loads, with a note.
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
        let (domain, checked) = normalize_mail_domain(&c.domain);
        c.domain = domain;
        checked.map_err(|e| LoadError::Failed(e.into()))?;
    }
    Ok(())
}

/// An ignore entry is a file pattern rather than a check ID when it has a
/// path separator, a glob metacharacter or an extension.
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

/// Rejects configured file paths that leave the project: the checks read
/// these files and put what they find in messages that can be published.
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

/// Lowercases and trims an email sending domain and rejects one that is not
/// a plain ASCII DNS name. An empty domain is valid. The normalized domain
/// comes back either way, as Go's does.
pub fn normalize_mail_domain(raw: &str) -> (String, Result<(), &'static str>) {
    let lower = raw.trim().to_lowercase();
    let domain = lower.strip_suffix('.').unwrap_or(&lower).to_string();
    if domain.is_empty() {
        return (domain, Ok(()));
    }
    if domain.contains(['/', ':', '@', ' ', '?', '#']) || !domain.contains('.') {
        return (
            domain,
            Err("emailAuth.domain must name the email sending domain, e.g. mail.example.com"),
        );
    }
    for label in domain.split('.') {
        if label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-') {
            return (domain, Err("invalid emailAuth.domain"));
        }
        if !label
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return (domain, Err("emailAuth.domain must be an ASCII DNS name"));
        }
    }
    (domain, Ok(()))
}

/// Service IDs are map keys, not schema keys: init writes every service it
/// knows with `declared: false`, so a config from a newer Preflight lists
/// services this one has never heard of. Only a declared unknown service,
/// most likely a typo, fails.
fn validate_services(cfg: &mut PreflightConfig) -> Result<(), String> {
    let ids: Vec<String> = cfg.services.keys().cloned().collect();
    let mut unknown = Vec::new();
    for id in ids {
        let svc = cfg.services.get(&id).copied().unwrap_or_default();
        // init v0.2.1 through v0.3.0 wrote the xAI service as groq.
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

    /// Every case under tests/parity/config must print what the Go engine
    /// printed when capture_config.py ran it.
    #[test]
    fn matches_the_go_engine_on_parity_cases() {
        let cases = Path::new("tests/parity/config");
        fs::write(
            cases.join("oversized/preflight.yml"),
            vec![b'#'; MAX_CONFIG_BYTES as usize + 1],
        )
        .unwrap();
        let mut dirs: Vec<PathBuf> = fs::read_dir(cases)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_dir())
            .collect();
        dirs.sort();
        assert!(dirs.len() >= 50, "found {} cases", dirs.len());
        let mut failures = Vec::new();
        for dir in dirs {
            let symlink_lost = dir.ends_with("symlinked_file")
                && !fs::symlink_metadata(dir.join("preflight.yml")).is_ok_and(|m| m.is_symlink());
            if symlink_lost {
                continue;
            }
            let golden: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(dir.join("golden.json")).unwrap())
                    .unwrap();
            for (mode, ci) in [("ci", true), ("local", false)] {
                let (code, stderr) = match load_for_scan(&dir, ci) {
                    Ok((_, notes)) => (0, notes),
                    Err(exit) => (i64::from(exit.code), exit.stderr),
                };
                let stderr = if cfg!(windows) {
                    stderr.replace('\\', "/")
                } else {
                    stderr
                };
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
}
