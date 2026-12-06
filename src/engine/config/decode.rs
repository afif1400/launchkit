//! Decodes the node tree into a `PreflightConfig`, naming each problem by
//! the line it is written on and the config path it was read under.

use super::*;
use crate::engine::yaml::{Kind, Ref, Tree};
use std::rc::Rc;

/// A mapping the config reads, and the keys it may hold.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Schema {
    Top,
    Urls,
    Services,
    Service,
    Checks,
    EnvParity,
    HealthEndpoint,
    StripeWebhook,
    SeoMeta,
    Secrets,
    AllowlistEntry,
    IndexNow,
    EmailAuth,
    EnabledOnly,
}

impl Schema {
    /// `None` for a mapping whose keys are names the user picks.
    fn keys(self) -> Option<&'static [&'static str]> {
        Some(match self {
            Schema::Top => &[
                "projectName",
                "stack",
                "urls",
                "services",
                "checks",
                "ignore",
            ],
            Schema::Urls => &["staging", "production"],
            Schema::Services => return None,
            Schema::Service => &["declared"],
            Schema::Checks => &[
                "envParity",
                "healthEndpoint",
                "stripeWebhook",
                "seoMeta",
                "security",
                "secrets",
                "adsTxt",
                "license",
                "indexNow",
                "emailAuth",
                "humansTxt",
            ],
            Schema::EnvParity => &["enabled", "envFile", "exampleFile"],
            Schema::HealthEndpoint => &["enabled", "path"],
            Schema::StripeWebhook => &["enabled", "url"],
            Schema::SeoMeta => &["enabled", "mainLayout"],
            Schema::Secrets => &["enabled", "allowlist"],
            Schema::AllowlistEntry => &["path", "fingerprint", "reason"],
            Schema::IndexNow => &["enabled", "key"],
            Schema::EmailAuth => &["enabled", "domain"],
            Schema::EnabledOnly => &["enabled"],
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Want {
    Mapping,
    List,
    Value,
    Bool,
}

impl Want {
    fn text(self) -> &'static str {
        match self {
            Want::Mapping => "a mapping",
            Want::List => "a list",
            Want::Value => "a single value",
            Want::Bool => "true or false",
        }
    }
}

/// What is wrong at a node. Each is reported once per node, however many
/// aliases reach it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Problem {
    Wrong(Want),
    UnknownKey,
    Repeated,
    KeyNotScalar,
    MergeNotMapping,
}

/// A key's text and its value.
type Entry<'t> = (&'t [u8], Ref);

const ONLY_KNOWN_KEYS: &str = "map() keeps only the keys Schema::keys names";

thread_local! {
    /// Bytes of config strings made so far, which tests hold to a multiple
    /// of the input size.
    #[cfg(test)]
    pub static DECODED_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Decoder<'t> {
    tree: &'t Tree,
    problems: Vec<String>,
    text: TextCap,
    reported: HashSet<(usize, Problem)>,
    unknown_key: bool,
    /// A mapping's keys with its `<<` merges applied, per node and schema,
    /// so each further alias use costs the same whatever the mapping's size.
    entries: HashMap<(usize, Schema), Rc<[Entry<'t>]>>,
    strings: HashMap<usize, GoString>,
    /// A number per distinct key text, found once per node, so a long key
    /// reached through many aliases is hashed once.
    key_ids: HashMap<usize, u32>,
    key_texts: HashMap<&'t [u8], u32>,
}

fn join(path: &str, key: &[u8]) -> String {
    let key = String::from_utf8_lossy(key);
    match path {
        "" => key.into_owned(),
        _ => format!("{path}.{key}"),
    }
}

fn kind_text(kind: Kind) -> &'static str {
    match kind {
        Kind::Plain | Kind::Quoted => "a single value",
        Kind::Seq => "a list",
        Kind::Map => "a mapping",
    }
}

const NEWER: &str =
    ". Check the spelling; if this file was written by a newer Preflight, upgrade the CLI";

/// The config the tree holds, or every problem found, joined by `; `.
pub(super) fn decode(tree: &Tree) -> Result<PreflightConfig, String> {
    let mut d = Decoder {
        tree,
        problems: Vec::new(),
        text: TextCap::default(),
        reported: HashSet::new(),
        unknown_key: false,
        entries: HashMap::new(),
        strings: HashMap::new(),
        key_ids: HashMap::new(),
        key_texts: HashMap::new(),
    };
    let cfg = d.config();
    if d.problems.is_empty() {
        return Ok(cfg);
    }
    if d.text.left_out > 0 {
        d.problems
            .push(format!("{} more errors left out", d.text.left_out));
    }
    let mut msg = d.problems.join("; ");
    if d.unknown_key {
        msg.push_str(NEWER);
    }
    Err(msg)
}

impl<'t> Decoder<'t> {
    fn report(&mut self, id: usize, problem: Problem, msg: impl FnOnce() -> String) {
        if problem == Problem::UnknownKey {
            self.unknown_key = true;
        }
        if !self.reported.insert((id, problem)) {
            return;
        }
        let line = self.tree.line(id);
        if let Some(msg) = self.text.keep(|| format!("line {line}: {}", msg())) {
            self.problems.push(msg);
        }
    }

    fn wrong(&mut self, id: usize, path: &str, want: Want) {
        let got = kind_text(self.tree.kind(id));
        self.report(id, Problem::Wrong(want), || {
            let path = if path.is_empty() { "the file" } else { path };
            format!("{path} must be {}, got {got}", want.text())
        });
    }

    /// The mapping's keys and values, merges applied, or `None` when it is
    /// null or not a mapping.
    fn map(&mut self, r: Ref, path: &str, schema: Schema) -> Option<Rc<[Entry<'t>]>> {
        let id = r.id();
        if self.tree.is_null(id) {
            return None;
        }
        if self.tree.kind(id) != Kind::Map {
            self.wrong(id, path, Want::Mapping);
            return None;
        }
        if let Some(entries) = self.entries.get(&(id, schema)) {
            return Some(entries.clone());
        }
        let entries: Rc<[Entry<'t>]> = match schema.keys() {
            Some(_) => self.merged(id, path, schema),
            None => self.walk(id, path).into(),
        };
        self.entries.insert((id, schema), entries.clone());
        Some(entries)
    }

    /// Keys of a mapping with a fixed schema. Each merge source's own
    /// entries are worked out first, on a heap stack, so a long `<<`
    /// chain neither recurses nor is walked again from each mapping that
    /// merges it. A fixed schema keeps at most its few known keys.
    fn merged(&mut self, root: usize, path: &str, schema: Schema) -> Rc<[Entry<'t>]> {
        let tree = self.tree;
        let mut stack = vec![(root, None)];
        while let Some((id, read)) = stack.pop() {
            if self.entries.contains_key(&(id, schema)) {
                continue;
            }
            let (own, sources) = match read {
                Some(read) => read,
                None => {
                    let (own, sources) = self.own_entries(id, path, schema.keys());
                    let pending: Vec<usize> = sources
                        .iter()
                        .copied()
                        .filter(|s| !self.entries.contains_key(&(*s, schema)))
                        .collect();
                    if !pending.is_empty() {
                        stack.push((id, Some((own, sources))));
                        stack.extend(pending.into_iter().rev().map(|s| (s, None)));
                        continue;
                    }
                    (own, sources)
                }
            };
            let mut own: Vec<Entry<'t>> = own.into_iter().map(|(k, v)| (tree.text(k), v)).collect();
            let mut seen: HashSet<&[u8]> = own.iter().map(|(k, _)| *k).collect();
            for source in sources {
                for &(key, value) in self.entries[&(source, schema)].iter() {
                    if seen.insert(key) {
                        own.push((key, value));
                    }
                }
            }
            self.entries.insert((id, schema), own.into());
        }
        self.entries[&(root, schema)].clone()
    }

    /// Keys of a mapping whose keys the user names, read once: its own
    /// keys, then each merge source's in order, the first of a key kept.
    fn walk(&mut self, root: usize, path: &str) -> Vec<Entry<'t>> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut visited = HashSet::new();
        let mut work = vec![root];
        while let Some(id) = work.pop() {
            if !visited.insert(id) {
                continue;
            }
            let (own, sources) = self.own_entries(id, path, None);
            for (key, value) in own {
                if seen.insert(self.key_id(key)) {
                    out.push((self.tree.text(key), value));
                }
            }
            work.extend(sources.into_iter().rev());
        }
        out
    }

    fn key_id(&mut self, id: usize) -> u32 {
        if let Some(&key) = self.key_ids.get(&id) {
            return key;
        }
        let next = u32::try_from(self.key_texts.len()).unwrap();
        let key = *self.key_texts.entry(self.tree.text(id)).or_insert(next);
        self.key_ids.insert(id, key);
        key
    }

    /// A mapping's own known keys in order as (key node, value), reporting
    /// repeated, unknown and non-scalar keys, and what its `<<` keys
    /// merge. A `<<` list is one source with no keys of its own whose
    /// sources are its mappings, so every mapping merging one aliased list
    /// reuses its entries.
    fn own_entries(
        &mut self,
        id: usize,
        path: &str,
        known: Option<&'static [&'static str]>,
    ) -> (Vec<(usize, Ref)>, Vec<usize>) {
        let tree = self.tree;
        let mut own = Vec::new();
        let mut sources = Vec::new();
        if tree.kind(id) == Kind::Seq {
            for item in tree.children(id) {
                if tree.kind(item.id()) == Kind::Map {
                    sources.push(item.id());
                } else {
                    self.report(item.id(), Problem::MergeNotMapping, || {
                        format!("<< under {path} must merge a mapping or a list of mappings")
                    });
                }
            }
            return (own, sources);
        }
        let mut first: HashMap<u32, usize> = HashMap::new();
        let (mut null_key, mut merge_key) = (None, None);
        for (k, v) in tree.pairs(id) {
            let key_id = k.id();
            if tree.is_null(key_id) {
                if let Some(earlier) = null_key.replace(key_id) {
                    let at = tree.line(earlier);
                    self.report(key_id, Problem::Repeated, || {
                        format!("a null key is already set at line {at}")
                    });
                }
                continue;
            }
            let kind = tree.kind(key_id);
            if !matches!(kind, Kind::Plain | Kind::Quoted) {
                self.report(key_id, Problem::KeyNotScalar, || {
                    let place = if path.is_empty() {
                        "the top level"
                    } else {
                        path
                    };
                    format!("keys under {place} must be plain names")
                });
                continue;
            }
            let key = tree.text(key_id);
            let tag = tree.tag(key_id);
            if key == b"<<" && (tag == Some("!!merge") || (tag.is_none() && kind == Kind::Plain)) {
                if merge_key.replace(key_id).is_some() {
                    self.report(key_id, Problem::Repeated, || {
                        format!("{} is already set", join(path, b"<<"))
                    });
                }
                let value = v.id();
                if matches!(tree.kind(value), Kind::Map | Kind::Seq) {
                    sources.push(value);
                } else {
                    self.report(value, Problem::MergeNotMapping, || {
                        format!("<< under {path} must merge a mapping or a list of mappings")
                    });
                }
                continue;
            }
            if let Some(earlier) = first.insert(self.key_id(key_id), key_id) {
                let at = tree.line(earlier);
                self.report(key_id, Problem::Repeated, || {
                    format!("{} is already set at line {at}", join(path, key))
                });
                continue;
            }
            if let Some(known) = known.filter(|known| !known.iter().any(|k| k.as_bytes() == key)) {
                self.report(key_id, Problem::UnknownKey, || {
                    unknown_key(path, key, known)
                });
                continue;
            }
            own.push((key_id, v));
        }
        (own, sources)
    }

    fn scalar(&mut self, r: Ref, path: &str, want: Want) -> Option<&'t [u8]> {
        let id = r.id();
        if self.tree.is_null(id) {
            return None;
        }
        match self.tree.kind(id) {
            Kind::Plain | Kind::Quoted => Some(self.tree.text(id)),
            _ => {
                self.wrong(id, path, want);
                None
            }
        }
    }

    fn str(&mut self, r: Ref, path: &str) -> GoString {
        let Some(text) = self.scalar(r, path, Want::Value) else {
            return GoString::default();
        };
        self.strings
            .entry(r.id())
            .or_insert_with(|| {
                #[cfg(test)]
                DECODED_BYTES.set(DECODED_BYTES.get() + text.len());
                text.into()
            })
            .clone()
    }

    fn bool(&mut self, r: Ref, path: &str) -> bool {
        let id = r.id();
        let quoted =
            (self.tree.tag(id)).map_or(self.tree.kind(id) == Kind::Quoted, |tag| tag != "!!bool");
        let Some(text) = self.scalar(r, path, Want::Bool) else {
            return false;
        };
        match text {
            b"true" | b"True" | b"TRUE" if !quoted => true,
            b"false" | b"False" | b"FALSE" if !quoted => false,
            b"y" | b"Y" | b"yes" | b"Yes" | b"YES" | b"on" | b"On" | b"ON" => true,
            b"n" | b"N" | b"no" | b"No" | b"NO" | b"off" | b"Off" | b"OFF" => false,
            _ => {
                let unquote = if quoted { " without quotes" } else { "" };
                self.report(id, Problem::Wrong(Want::Bool), || {
                    format!(
                        "{path} must be true or false{unquote}, got {}",
                        go_quote(text)
                    )
                });
                false
            }
        }
    }

    /// A list's entries, nulls left out.
    fn list(&mut self, r: Ref, path: &str) -> Vec<Ref> {
        let id = r.id();
        match self.tree.kind(id) {
            Kind::Seq => self
                .tree
                .children(id)
                .iter()
                .copied()
                .filter(|item| !self.tree.is_null(item.id()))
                .collect(),
            _ if self.tree.is_null(id) => Vec::new(),
            _ => {
                self.wrong(id, path, Want::List);
                Vec::new()
            }
        }
    }

    fn config(&mut self) -> PreflightConfig {
        let mut cfg = PreflightConfig::default();
        let root = self.tree.root();
        for &(key, value) in self
            .map(root, "", Schema::Top)
            .as_deref()
            .unwrap_or_default()
        {
            match key {
                b"projectName" => cfg.project_name = self.str(value, "projectName"),
                b"stack" => cfg.stack = self.str(value, "stack"),
                b"urls" => {
                    for &(key, value) in self
                        .map(value, "urls", Schema::Urls)
                        .as_deref()
                        .unwrap_or_default()
                    {
                        let url = self.str(value, &join("urls", key));
                        match key {
                            b"staging" => cfg.urls.staging = url,
                            b"production" => cfg.urls.production = url,
                            _ => unreachable!("{ONLY_KNOWN_KEYS}"),
                        }
                    }
                }
                b"services" => {
                    let services = self.map(value, "services", Schema::Services);
                    for &(id, value) in services.as_deref().unwrap_or_default() {
                        let path = join("services", id);
                        let mut service = ServiceConfig::default();
                        for &(_, value) in self
                            .map(value, &path, Schema::Service)
                            .as_deref()
                            .unwrap_or_default()
                        {
                            service.declared = self.bool(value, &join(&path, b"declared"));
                        }
                        cfg.services.insert(id.into(), service);
                    }
                }
                b"ignore" => {
                    for item in self.list(value, "ignore") {
                        let id = self.str(item, "each ignore entry");
                        cfg.ignore.push(id);
                    }
                }
                b"checks" => self.checks(value, root, &mut cfg),
                _ => unreachable!("{ONLY_KNOWN_KEYS}"),
            }
        }
        cfg
    }

    /// A check block's `enabled` value, if it has one, and its settings.
    fn block<T: Default>(
        &mut self,
        r: Ref,
        path: &str,
        schema: Schema,
        mut setting: impl FnMut(&mut Self, &[u8], Ref, &str, &mut T),
    ) -> Option<(bool, T)> {
        let entries = self.map(r, path, schema)?;
        let (mut enabled, mut settings) = (false, T::default());
        for &(key, value) in entries.iter() {
            let path = join(path, key);
            match key {
                b"enabled" => enabled = self.bool(value, &path),
                _ => setting(self, key, value, &path, &mut settings),
            }
        }
        Some((enabled, settings))
    }

    fn opt_in<T: Default>(
        &mut self,
        r: Ref,
        written: Option<Ref>,
        path: &str,
        schema: Schema,
        setting: impl FnMut(&mut Self, &[u8], Ref, &str, &mut T),
    ) -> OptIn<T> {
        let Some((enabled, settings)) = self.block(r, path, schema, setting) else {
            return OptIn::Absent;
        };
        // yaml.v3's markExplicitEnabled: a block written as a mapping
        // with no `enabled` key of its own asks to run, even when a `<<`
        // merge brings `enabled: false`.
        let asks = written.is_some_and(|w| !w.via_alias() && self.tree.kind(w.id()) == Kind::Map)
            && self.tree.own(written, "enabled").is_none();
        if enabled || asks {
            OptIn::Enabled(settings)
        } else {
            OptIn::Disabled(settings)
        }
    }

    fn checks(&mut self, r: Ref, root: Ref, cfg: &mut PreflightConfig) {
        let Some(entries) = self.map(r, "checks", Schema::Checks) else {
            return;
        };
        let written = self.tree.own(Some(root), "checks");
        let c = &mut cfg.checks;
        for &(key, value) in entries.iter() {
            let path = join("checks", key);
            let own = self
                .tree
                .own(written, std::str::from_utf8(key).unwrap_or_default());
            let explicit = self.tree.own(own, "enabled").is_some();
            match key {
                b"envParity" => {
                    c.env_parity = self.opt_in(
                        value,
                        own,
                        &path,
                        Schema::EnvParity,
                        |d, key, value, path, t: &mut EnvParityConfig| {
                            let file = d.str(value, path);
                            match key {
                                b"envFile" => t.env_file = file,
                                b"exampleFile" => t.example_file = file,
                                _ => unreachable!("{ONLY_KNOWN_KEYS}"),
                            }
                        },
                    )
                }
                b"stripeWebhook" => {
                    c.stripe_webhook = self.opt_in(
                        value,
                        own,
                        &path,
                        Schema::StripeWebhook,
                        |d, _, value, path, t: &mut StripeWebhookConfig| t.url = d.str(value, path),
                    )
                }
                b"security" => {
                    c.security = self.opt_in(
                        value,
                        own,
                        &path,
                        Schema::EnabledOnly,
                        |_, _, _, _, _: &mut SecurityConfig| {},
                    )
                }
                b"adsTxt" => {
                    c.ads_txt = self.opt_in(
                        value,
                        own,
                        &path,
                        Schema::EnabledOnly,
                        |_, _, _, _, _: &mut AdsTxtConfig| {},
                    )
                }
                b"license" => {
                    c.license = self.opt_in(
                        value,
                        own,
                        &path,
                        Schema::EnabledOnly,
                        |_, _, _, _, _: &mut LicenseConfig| {},
                    )
                }
                b"humansTxt" => {
                    c.humans_txt = self.opt_in(
                        value,
                        own,
                        &path,
                        Schema::EnabledOnly,
                        |_, _, _, _, _: &mut HumansTxtConfig| {},
                    )
                }
                b"indexNow" => {
                    c.index_now = self.opt_in(
                        value,
                        own,
                        &path,
                        Schema::IndexNow,
                        |d, _, value, path, t: &mut IndexNowConfig| t.key = d.str(value, path),
                    )
                }
                b"emailAuth" => {
                    c.email_auth = self.opt_in(
                        value,
                        own,
                        &path,
                        Schema::EmailAuth,
                        |d, _, value, path, t: &mut EmailAuthConfig| t.domain = d.str(value, path),
                    )
                }
                b"secrets" => {
                    c.secrets = self.opt_in(
                        value,
                        own,
                        &path,
                        Schema::Secrets,
                        |d, _, value, path, t: &mut SecretsConfig| {
                            for item in d.list(value, path) {
                                let entry_path = format!("{path} entry");
                                let mut entry = SecretAllowlistEntry::default();
                                for &(key, value) in d
                                    .map(item, &entry_path, Schema::AllowlistEntry)
                                    .as_deref()
                                    .unwrap_or_default()
                                {
                                    let text = d.str(value, &join(&entry_path, key));
                                    match key {
                                        b"path" => entry.path = text,
                                        b"fingerprint" => entry.fingerprint = text,
                                        b"reason" => entry.reason = text,
                                        _ => unreachable!("{ONLY_KNOWN_KEYS}"),
                                    }
                                }
                                t.allowlist.push(entry);
                            }
                        },
                    )
                }
                b"healthEndpoint" => {
                    let Some((enabled, settings)) = self.block(
                        value,
                        &path,
                        Schema::HealthEndpoint,
                        |d, _, value, path, t: &mut HealthEndpointConfig| {
                            t.path = d.str(value, path)
                        },
                    ) else {
                        continue;
                    };
                    let written_by_init = own
                        .is_some_and(|o| !o.via_alias() && self.tree.pairs(o.id()).count() == 2)
                        && settings.path == "/health";
                    let explicit = if explicit && !enabled && written_by_init {
                        cfg.notes.push(LEGACY_HEALTH_NOTE.to_string());
                        false
                    } else {
                        explicit
                    };
                    c.health_endpoint = default_on(enabled, explicit, settings);
                }
                b"seoMeta" => {
                    if let Some((enabled, settings)) = self.block(
                        value,
                        &path,
                        Schema::SeoMeta,
                        |d, _, value, path, t: &mut SeoMetaConfig| {
                            t.main_layout = d.str(value, path)
                        },
                    ) {
                        c.seo_meta = default_on(enabled, explicit, settings);
                    }
                }
                _ => unreachable!("{ONLY_KNOWN_KEYS}"),
            }
        }
    }
}

fn default_on<T>(enabled: bool, explicit: bool, settings: T) -> DefaultOn<T> {
    match (explicit, enabled) {
        (_, true) => DefaultOn::Enabled(settings),
        (true, false) => DefaultOn::Disabled(settings),
        (false, false) => DefaultOn::Unset(settings),
    }
}

fn unknown_key(path: &str, key: &[u8], known: &[&str]) -> String {
    let quoted = go_quote(key);
    let mut msg = match path {
        "" => format!("unknown top-level key {quoted}"),
        _ => format!("unknown key {quoted} under {path}"),
    };
    if let Some(near) = catalog::nearest(key, known.iter().copied()) {
        msg.push_str(&format!(" (did you mean {}?)", go_quote(near)));
    } else if let Some(service) = std::str::from_utf8(key)
        .ok()
        .filter(|k| path == "checks" && catalog::is_service(k))
    {
        msg.push_str(&format!(
            " ({service} is a service; declare it under services:)"
        ));
    }
    msg
}
