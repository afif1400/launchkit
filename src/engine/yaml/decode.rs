//! yaml.v3's typed decoder (decode.go) with `KnownFields(true)`, for the
//! Go structs the config declares with `go_struct!`.

use super::resolve::{decode_base64, resolve, Resolved};
use super::tree::{Kind, Node, Tree};
use crate::engine::go_quote;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug)]
pub enum TypeError {
    UnknownField { line: usize, key: String },
    Other(String),
}

pub type Step = Result<bool, String>;

/// yaml.v3's typed decoder with `KnownFields(true)`. Type errors collect in
/// `terrors` and decoding goes on; anything else is fatal.
pub struct Decoder<'t> {
    tree: &'t Tree,
    pub terrors: Vec<TypeError>,
    decode_count: usize,
    alias_count: usize,
    alias_depth: usize,
    expanding: Vec<usize>,
    merged: Option<HashSet<String>>,
}

pub trait Decode: Default {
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
    fn known(key: &str) -> bool;
    /// Decodes `value` into the field for `key`, a key `known` accepts.
    fn field(&mut self, d: &mut Decoder, key: &str, value: usize) -> Result<(), String>;
}

impl<'t> Decoder<'t> {
    pub fn new(tree: &'t Tree) -> Self {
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

    pub fn unmarshal<T: Decode>(&mut self, id: usize, out: &mut T) -> Step {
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

    pub fn structure<T: Fields + Decode>(&mut self, id: usize, out: &mut T) -> Step {
        let mut done: HashSet<String> = HashSet::new();
        self.mapping(id, T::NAME, out, |d, out, name, key, value| {
            let line = d.tree.nodes[key].line;
            if !T::known(&name) {
                // Go's describeUnknownKeys regex needs a one-line, non-empty
                // key, so other keys keep yaml.v3's raw message.
                d.terrors.push(if name.is_empty() || name.contains('\n') {
                    TypeError::Other(format!(
                        "line {line}: field {name} not found in type {}",
                        T::NAME
                    ))
                } else {
                    TypeError::UnknownField { line, key: name }
                });
                return Ok(());
            }
            if !done.insert(name.clone()) {
                d.terrors.push(TypeError::Other(format!(
                    "line {line}: field {name} already set in type {}",
                    T::NAME
                )));
                return Ok(());
            }
            out.field(d, &name, value)
        })
    }

    fn map<T: Decode>(&mut self, id: usize, out: &mut BTreeMap<String, T>) -> Step {
        let tree = self.tree;
        let type_name = BTreeMap::<String, T>::type_name();
        self.mapping(id, &type_name, out, |d, out, name, _, value| {
            let mut entry = T::default();
            if d.unmarshal(value, &mut entry)?
                || (tree.short_tag(value) == "!!null" && !out.contains_key(&name))
            {
                out.insert(name, entry);
            }
            Ok(())
        })
    }

    /// The walk yaml.v3's mappingStruct and mapping share: duplicate keys
    /// first, then each key decoded as a string and handed to `entry` with
    /// its key and value nodes, skipping keys an outer mapping already set
    /// while merging, and the `<<` merge last.
    fn mapping<T: Decode>(
        &mut self,
        id: usize,
        type_name: &str,
        out: &mut T,
        mut entry: impl FnMut(&mut Self, &mut T, String, usize, usize) -> Result<(), String>,
    ) -> Step {
        let tree = self.tree;
        let node = &tree.nodes[id];
        if node.kind != Kind::Map {
            return self.wrong_kind(id, type_name);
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
            entry(self, out, name, key, value)?;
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
            Resolved::Null | Resolved::Other => None,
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

/// Declares a Go struct's YAML fields: `go_struct!(Rust type, "Go type
/// name", { "yamlKey" => rust_field, ... })`.
macro_rules! go_struct {
    ($ty:ty, $name:literal, { $($key:literal => $field:ident),* $(,)? }) => {
        impl $crate::engine::yaml::Fields for $ty {
            const NAME: &'static str = $name;

            fn known(key: &str) -> bool {
                [$($key),*].contains(&key)
            }

            fn field(
                &mut self,
                _d: &mut $crate::engine::yaml::Decoder,
                key: &str,
                _value: usize,
            ) -> Result<(), String> {
                match key {
                    $($key => {
                        _d.unmarshal(_value, &mut self.$field)?;
                    })*
                    _ => debug_assert!(false, "{key} is not a field of {}", $name),
                }
                Ok(())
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
