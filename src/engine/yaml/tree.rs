//! The node tree yaml.v3's decode.go builds from parser events.

use super::resolve::plain_tag;
use libyaml_safer::{ErrorKind, EventData, Parser, ScalarStyle};
use std::borrow::Cow;
use std::collections::HashMap;

const MAX_DEPTH: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Scalar,
    Seq,
    Map,
    Alias(usize),
}

/// A yaml.v3 node: `tag` is the short tag yaml.v3 stores (`!!str`,
/// `!!int`, `!!map`, or an explicit one), `line` is 1-based.
#[derive(Debug)]
pub(super) struct Node {
    pub(super) kind: Kind,
    pub(super) tag: String,
    pub(super) value: String,
    pub(super) line: usize,
    pub(super) children: Vec<usize>,
}

/// The first YAML document as yaml.v3 builds it, with nodes in an arena so
/// an alias can point at an anchor whose node is still open.
pub struct Tree {
    pub(super) nodes: Vec<Node>,
    root: usize,
}

impl Tree {
    /// `None` for a stream with no document, which yaml.v3 decodes as EOF.
    pub fn parse(data: &[u8]) -> Result<Option<Tree>, String> {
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

    pub fn root(&self) -> usize {
        self.root
    }

    pub fn kind(&self, id: usize) -> Kind {
        self.nodes[id].kind
    }

    /// Items of a sequence, or keys and values of a mapping.
    pub fn child_count(&self, id: usize) -> usize {
        self.nodes[id].children.len()
    }

    pub(super) fn target(&self, id: usize) -> usize {
        match self.nodes[id].kind {
            Kind::Alias(target) => target,
            _ => id,
        }
    }

    pub(super) fn short_tag(&self, id: usize) -> &str {
        &self.nodes[self.target(id)].tag
    }

    pub(super) fn is_merge(&self, id: usize) -> bool {
        let node = &self.nodes[id];
        node.kind == Kind::Scalar && node.value == "<<" && node.tag == "!!merge"
    }

    /// Go's `nodeAt`: the value under `key` in a mapping node. Aliases are
    /// not followed.
    pub fn node_at(&self, id: Option<usize>, key: &str) -> Option<usize> {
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
    pub fn key_path(&self, key: &str, line: usize) -> Option<Vec<String>> {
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
