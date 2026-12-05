//! yaml.v3's typed decoder (decode.go) with `KnownFields(true)`, for the
//! Go structs the config declares with `go_struct!`.
//!
//! Translated to Rust from gopkg.in/yaml.v3 v3.0.1 decode.go, Copyright (c)
//! 2011-2019 Canonical Ltd, under the Apache License 2.0 in LICENSE-yaml at
//! the repository root. Modified: translated to Rust, cut to the decoding
//! the config needs, and with comments pruned. `// PORT:` marks each
//! deliberate departure from Go.

use super::resolve::{decode_base64, resolve, Resolved};
use super::tree::{Kind, Node, Tree};
use crate::engine::{go_quote, valid_text, GoString, TextCap};
use std::any::TypeId;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug)]
pub enum TypeError {
    UnknownField { line: usize, key: GoString },
    Other(String),
}

pub type Step = Result<bool, String>;

/// yaml.v3's typed decoder with `KnownFields(true)`. Type errors collect in
/// `terrors` and decoding goes on; anything else is fatal.
// PORT: Go decodes a node again at each use of an alias that reaches it,
// copying its strings and repeating its errors. Rust works out what each
// node under an alias decodes to once and shares it, reports each problem
// once at the node it is written at, and compares keys by symbol, so a use
// of an alias costs the same however large its value is.
pub struct Decoder<'t> {
    tree: &'t Tree,
    pub terrors: Vec<TypeError>,
    /// The problems reported so far, by node and the index in `types` of
    /// the type it decoded into.
    reported: HashSet<(u32, u16)>,
    types: Vec<TypeId>,
    /// Whether each mapping that repeats a key, or sits under an alias,
    /// repeats a key.
    duplicates: HashMap<usize, bool>,
    // PORT: Go lists every pair of equal keys, so a mapping with n copies
    // of a key costs n² time and output: 45 copies of a 186 KB key write
    // 552 MB. The other type errors have their own cap.
    duplicate_text: TextCap,
    type_text: TextCap,
    /// The scalars decoded under an alias, by node.
    scalars: HashMap<usize, Scalar>,
    /// A number for each distinct key text a `<<` merge compared.
    symbols: HashMap<GoString, u32>,
    decode_count: usize,
    alias_count: usize,
    alias_depth: usize,
    expanding: HashSet<usize>,
}

/// What a scalar node decodes to, worked out once per node.
#[derive(Clone)]
struct Scalar {
    resolved: Resolved,
    text: GoString,
    symbol: Option<u32>,
}

pub trait Decode: Default + 'static {
    fn type_name() -> String;
    fn decode(d: &mut Decoder, id: usize, out: &mut Self) -> Step;
    /// yaml.v3 sets pointers, maps and slices to nil on null and leaves
    /// anything else unchanged, without an error.
    fn null(_out: &mut Self) -> bool {
        false
    }
}

pub trait Fields: Default {
    const NAME: &'static str;
    fn known(key: &[u8]) -> bool;
    /// Decodes `value` into the field for `key`, a key `known` accepts.
    fn field(&mut self, d: &mut Decoder, key: &[u8], value: usize) -> Result<(), String>;
}

/// The merge walk's pending steps.
// PORT: Go recurses through unmarshal, mapping and merge, and its stacks
// grow; these steps live on the heap so a long `<<` chain cannot overflow.
enum Work {
    Keys(usize),
    Source(usize),
    EndAlias(usize),
}

impl<'t> Decoder<'t> {
    pub fn new(tree: &'t Tree) -> Self {
        Decoder {
            tree,
            terrors: Vec::new(),
            reported: HashSet::new(),
            types: Vec::new(),
            duplicates: HashMap::new(),
            duplicate_text: TextCap::default(),
            type_text: TextCap::default(),
            scalars: HashMap::new(),
            symbols: HashMap::new(),
            decode_count: 0,
            alias_count: 0,
            alias_depth: 0,
            expanding: HashSet::new(),
        }
    }

    /// How many type errors the caps left out of `terrors`.
    pub fn left_out(&self) -> u64 {
        self.duplicate_text.left_out + self.type_text.left_out
    }

    fn type_error(&mut self, build: impl FnOnce() -> String) {
        if let Some(msg) = self.type_text.keep(build) {
            self.terrors.push(TypeError::Other(msg));
        }
    }

    /// The count and aliasing limit at the top of Go's `unmarshal`.
    fn count(&mut self) -> Result<(), String> {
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
        Ok(())
    }

    fn enter_alias(&mut self, id: usize) -> Result<(), String> {
        if !self.expanding.insert(id) {
            return Err(format!(
                "yaml: anchor '{}' value contains itself",
                self.tree.nodes[id].value
            ));
        }
        self.alias_depth += 1;
        Ok(())
    }

    fn leave_alias(&mut self, id: usize) {
        self.alias_depth -= 1;
        self.expanding.remove(&id);
    }

    pub fn unmarshal<T: Decode>(&mut self, id: usize, out: &mut T) -> Step {
        self.count()?;
        let tree = self.tree;
        let node = &tree.nodes[id];
        if let Kind::Alias(target) = node.kind {
            self.enter_alias(id)?;
            let good = self.unmarshal(target as usize, out);
            self.leave_alias(id);
            return good;
        }
        if node.tag == "!!null" && node.kind == Kind::Scalar {
            resolve(&node.tag, &node.value)?;
            return Ok(T::null(out));
        }
        if node.kind == Kind::Map && self.duplicate_keys(id) {
            return Ok(false);
        }
        T::decode(self, id, out)
    }

    /// A scalar's tag resolution and its text as a Go string. Under an
    /// alias they are worked out once and shared by every later use.
    fn scalar(&mut self, id: usize) -> Result<(Resolved, GoString), String> {
        if let Some(done) = self.scalars.get(&id) {
            return Ok((done.resolved, done.text.clone()));
        }
        let node = &self.tree.nodes[id];
        let resolved = resolve(&node.tag, &node.value)?;
        let text = if node.tag == "!!binary" {
            decode_base64(&node.value).ok_or("yaml: !!binary value contains invalid base64 data")?
        } else {
            node.value.as_bytes().to_vec()
        };
        let text = new_string(text);
        if self.alias_depth > 0 {
            let done = Scalar {
                resolved,
                text: text.clone(),
                symbol: None,
            };
            self.scalars.insert(id, done);
        }
        Ok((resolved, text))
    }

    /// The symbol for `text`, the key at `key` decoded as a string: equal
    /// texts get equal symbols. A key under an alias keeps its symbol, so
    /// only its first use reads the text.
    fn symbol(&mut self, key: usize, text: &GoString) -> u32 {
        let target = self.tree.target(key);
        if let Some(symbol) = self.scalars.get(&target).and_then(|s| s.symbol) {
            return symbol;
        }
        let next = self.symbols.len() as u32;
        let symbol = *self.symbols.entry(text.clone()).or_insert(next);
        if let Some(scalar) = self.scalars.get_mut(&target) {
            scalar.symbol = Some(symbol);
        }
        symbol
    }

    /// Whether the node at `id` has not yet reported a problem decoding
    /// into `T`.
    fn first_report<T: Decode>(&mut self, id: usize) -> bool {
        let ty = TypeId::of::<T>();
        let index = match self.types.iter().position(|&t| t == ty) {
            Some(index) => index,
            None => {
                self.types.push(ty);
                self.types.len() - 1
            }
        };
        self.reported.insert((id as u32, index as u16))
    }

    fn terror<T: Decode>(&mut self, id: usize) {
        if !self.first_report::<T>(id) {
            return;
        }
        let node = &self.tree.nodes[id];
        self.type_error(|| {
            let value = if node.tag == "!!seq" || node.tag == "!!map" {
                node.value.to_string()
            } else if node.value.len() > 10 {
                format!(" `{}...`", byte_prefix(&node.value, 7))
            } else {
                format!(" `{}`", node.value)
            };
            format!(
                "line {}: cannot unmarshal {}{value} into {}",
                node.line,
                node.tag,
                T::type_name()
            )
        });
    }

    fn wrong_kind<T: Decode>(&mut self, id: usize) -> Step {
        if self.tree.nodes[id].kind == Kind::Scalar {
            self.scalar(id)?;
        }
        self.terror::<T>(id);
        Ok(false)
    }

    /// yaml.v3 rejects a mapping that repeats a key before decoding any of
    /// it, with one error for each pair of equal keys.
    fn duplicate_keys(&mut self, id: usize) -> bool {
        if let Some(&found) = self.duplicates.get(&id) {
            return found;
        }
        let found = self.find_duplicate_keys(id);
        if found || self.alias_depth > 0 {
            self.duplicates.insert(id, found);
        }
        found
    }

    fn find_duplicate_keys(&mut self, id: usize) -> bool {
        let tree = self.tree;
        let keys: Vec<&Node> = tree.nodes[id]
            .children
            .iter()
            .step_by(2)
            .map(|&k| &tree.nodes[k])
            .collect();
        let mut index = HashMap::with_capacity(keys.len());
        let mut groups: Vec<Vec<usize>> = Vec::new();
        let mut group_of = Vec::with_capacity(keys.len());
        for (i, key) in keys.iter().enumerate() {
            let group = *index
                .entry((std::mem::discriminant(&key.kind), &*key.value))
                .or_insert_with(|| {
                    groups.push(Vec::new());
                    groups.len() - 1
                });
            groups[group].push(i);
            group_of.push(group);
        }
        if groups.len() == keys.len() {
            return false;
        }
        let pairs: u64 = groups
            .iter()
            .map(|g| g.len() as u64 * (g.len() as u64 - 1) / 2)
            .sum();
        let mut written = 0;
        let mut seen = vec![0; groups.len()];
        for (first, &group) in keys.iter().zip(&group_of) {
            seen[group] += 1;
            for &later in &groups[group][seen[group]..] {
                if self.duplicate_text.is_full() {
                    self.duplicate_text.left_out += pairs - written;
                    return true;
                }
                let later = keys[later];
                let msg = self.duplicate_text.keep(|| {
                    format!(
                        "line {}: mapping key {} already defined at line {}",
                        later.line,
                        go_quote(later.value.as_bytes()),
                        first.line
                    )
                });
                self.terrors.extend(msg.map(TypeError::Other));
                written += 1;
            }
        }
        true
    }

    pub fn structure<T: Fields + Decode>(&mut self, id: usize, out: &mut T) -> Step {
        self.mapping(id, out, |d, out, done, name, key, value| {
            let tree = d.tree;
            let line = tree.nodes[key].line as usize;
            if !T::known(&name) {
                // Go's describeUnknownKeys regex needs a one-line, non-empty
                // key, so other keys keep yaml.v3's raw message. Go writes
                // the key's raw bytes there and its stderr sanitizer drops
                // each invalid one; spaces border the key, so dropping them
                // here gives the same text.
                if !d.first_report::<T>(tree.target(key)) {
                    return Ok(());
                }
                if name.is_empty() || name.contains(&b'\n') {
                    d.type_error(|| {
                        format!(
                            "line {line}: field {} not found in type {}",
                            valid_text(&name),
                            T::NAME
                        )
                    });
                } else {
                    d.terrors.push(TypeError::UnknownField { line, key: name });
                }
                return Ok(());
            }
            if !done.insert(name.clone()) {
                if d.first_report::<T>(tree.target(key)) {
                    d.type_error(|| {
                        format!(
                            "line {line}: field {} already set in type {}",
                            valid_text(&name),
                            T::NAME
                        )
                    });
                }
                return Ok(());
            }
            out.field(d, &name, value)
        })
    }

    fn map<T: Decode>(&mut self, id: usize, out: &mut BTreeMap<GoString, T>) -> Step {
        let tree = self.tree;
        self.mapping(id, out, |d, out, _, name, _, value| {
            let mut entry = T::default();
            if d.unmarshal(value, &mut entry)?
                || (tree.short_tag(value) == "!!null" && !out.contains_key(&name))
            {
                out.insert(name, entry);
            }
            Ok(())
        })
    }

    /// The walk yaml.v3's mappingStruct, mapping and merge share: each key
    /// decoded as a string and handed to `entry` with the keys this node
    /// already set, then the `<<` merge sources depth first, where a key set
    /// earlier wins.
    fn mapping<T: Decode>(
        &mut self,
        id: usize,
        out: &mut T,
        mut entry: impl FnMut(
            &mut Self,
            &mut T,
            &mut HashSet<GoString>,
            GoString,
            usize,
            usize,
        ) -> Result<(), String>,
    ) -> Step {
        let tree = self.tree;
        if tree.nodes[id].kind != Kind::Map {
            return self.wrong_kind::<T>(id);
        }
        let is_map = |id: usize| tree.nodes[tree.target(id)].kind == Kind::Map;
        let mut merged: Option<HashSet<u32>> = None;
        let mut work = vec![Work::Keys(id)];
        while let Some(step) = work.pop() {
            match step {
                Work::Keys(node) => {
                    let mut done = HashSet::new();
                    let mut merge = None;
                    for pair in tree.nodes[node].children.chunks(2) {
                        let (key, value) = (pair[0], pair[1]);
                        if tree.is_merge(key) {
                            merge = Some(value);
                            continue;
                        }
                        let mut name = GoString::default();
                        if !self.unmarshal(key, &mut name)? {
                            continue;
                        }
                        if merged.is_some() {
                            let symbol = self.symbol(key, &name);
                            if merged.as_mut().is_some_and(|seen| !seen.insert(symbol)) {
                                continue;
                            }
                        }
                        entry(self, out, &mut done, name, key, value)?;
                    }
                    let Some(merge) = merge else { continue };
                    if merged.is_none() {
                        merged = Some(self.merge_keys(node)?);
                    }
                    match tree.nodes[merge].kind {
                        Kind::Seq => work.extend(
                            tree.nodes[merge]
                                .children
                                .iter()
                                .rev()
                                .map(|&item| Work::Source(item)),
                        ),
                        _ => work.push(Work::Source(merge)),
                    }
                }
                Work::Source(mut node) => {
                    if !is_map(node) {
                        return Err(
                            "yaml: map merge requires map or sequence of maps as the value".into(),
                        );
                    }
                    self.count()?;
                    if let Kind::Alias(target) = tree.nodes[node].kind {
                        self.enter_alias(node)?;
                        work.push(Work::EndAlias(node));
                        self.count()?;
                        node = target as usize;
                    }
                    if !self.duplicate_keys(node) {
                        work.push(Work::Keys(node));
                    }
                }
                Work::EndAlias(node) => self.leave_alias(node),
            }
        }
        Ok(true)
    }

    /// The keys of the mapping that holds the first `<<`, which Go decodes
    /// into `interface{}` to seed its merged set; only string keys can
    /// match a later key, so only they are kept.
    fn merge_keys(&mut self, parent: usize) -> Result<HashSet<u32>, String> {
        let tree = self.tree;
        let mut keys = HashSet::new();
        for &key in tree.nodes[parent].children.iter().step_by(2) {
            self.count()?;
            let target = tree.target(key);
            if target != key {
                self.alias_depth += 1;
                let counted = self.count();
                self.alias_depth -= 1;
                counted?;
            }
            // PORT: a key that is itself a mapping or sequence counts as
            // one decode here; Go decodes its contents too.
            if tree.nodes[target].kind == Kind::Scalar {
                let (resolved, text) = self.scalar(target)?;
                if resolved == Resolved::Str {
                    keys.insert(self.symbol(target, &text));
                }
            }
        }
        Ok(keys)
    }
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

fn new_string(text: Vec<u8>) -> GoString {
    #[cfg(test)]
    DECODED_BYTES.set(DECODED_BYTES.get() + text.len());
    text.into()
}

#[cfg(test)]
thread_local! {
    /// The bytes of every string this thread's decoders have made.
    pub static DECODED_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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

impl Decode for GoString {
    fn type_name() -> String {
        "string".into()
    }

    fn decode(d: &mut Decoder, id: usize, out: &mut Self) -> Step {
        if d.tree.nodes[id].kind != Kind::Scalar {
            return d.wrong_kind::<Self>(id);
        }
        *out = d.scalar(id)?.1;
        Ok(true)
    }
}

impl Decode for bool {
    fn type_name() -> String {
        "bool".into()
    }

    fn decode(d: &mut Decoder, id: usize, out: &mut Self) -> Step {
        if d.tree.nodes[id].kind != Kind::Scalar {
            return d.wrong_kind::<Self>(id);
        }
        let (resolved, text) = d.scalar(id)?;
        let value = match resolved {
            Resolved::Bool(b) => Some(b),
            Resolved::Str => match text.as_ref() {
                b"y" | b"Y" | b"yes" | b"Yes" | b"YES" | b"on" | b"On" | b"ON" => Some(true),
                b"n" | b"N" | b"no" | b"No" | b"NO" | b"off" | b"Off" | b"OFF" => Some(false),
                _ => None,
            },
            _ => None,
        };
        match value {
            Some(b) => {
                *out = b;
                Ok(true)
            }
            None => {
                d.terror::<Self>(id);
                Ok(false)
            }
        }
    }
}

impl<T: Decode> Decode for Option<T> {
    fn type_name() -> String {
        format!("*{}", T::type_name())
    }

    /// A `!!null` mapping or sequence leaves Go's pointer nil, and the
    /// mapping or sequence then cannot decode into it.
    fn decode(d: &mut Decoder, id: usize, out: &mut Self) -> Step {
        if d.tree.nodes[id].tag == "!!null" {
            d.terror::<Self>(id);
            return Ok(false);
        }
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
            return d.wrong_kind::<Self>(id);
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

impl<T: Decode> Decode for BTreeMap<GoString, T> {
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

/// Declares a Go struct's YAML fields: `go_struct!(Rust type, "Go type
/// name", { "yamlKey" => rust_field, ... })`.
macro_rules! go_struct {
    ($ty:ty, $name:literal, { $($key:literal => $field:ident),* $(,)? }) => {
        impl $crate::engine::yaml::Fields for $ty {
            const NAME: &'static str = $name;

            fn known(key: &[u8]) -> bool {
                [$($key.as_bytes()),*].contains(&key)
            }

            #[allow(unused_variables)]
            fn field(
                &mut self,
                d: &mut $crate::engine::yaml::Decoder,
                key: &[u8],
                value: usize,
            ) -> Result<(), String> {
                $(if key == $key.as_bytes() {
                    d.unmarshal(value, &mut self.$field)?;
                    return Ok(());
                })*
                unreachable!("{} is not a field of {}", String::from_utf8_lossy(key), $name)
            }
        }

        impl $crate::engine::yaml::Decode for $ty {
            fn type_name() -> String {
                $name.into()
            }

            fn decode(
                d: &mut $crate::engine::yaml::Decoder,
                id: usize,
                out: &mut Self,
            ) -> $crate::engine::yaml::Step {
                d.structure(id, out)
            }
        }
    };
}
pub(crate) use go_struct;
