//! The config file's text, parsed by saphyr-parser into a node tree in
//! which every alias points at the node it names, so a value used through
//! an alias is stored once.

mod resolve;

#[cfg(test)]
pub use resolve::decode_base64;

use saphyr_parser::{Event, Parser, ScalarStyle, ScanError, Span, Tag};
use std::borrow::Cow;
use std::collections::HashMap;

/// saphyr copies a `%TAG` prefix into every tag that names its handle, so
/// a 1 MiB prefix on each node of an 8 MiB file would copy terabytes. The
/// parse stops once the tags it has read pass this many bytes.
pub const MAX_TAG_BYTES: usize = 64 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Quoted,
    Seq,
    Map,
}

/// A child as the document writes it: a node, reached directly or through
/// an alias.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ref(u32);

const ALIAS: u32 = 1 << 31;

impl Ref {
    pub fn id(self) -> usize {
        (self.0 & !ALIAS) as usize
    }

    pub fn via_alias(self) -> bool {
        self.0 & ALIAS != 0
    }
}

/// A scalar's bytes, or a collection's children (keys and values in turn
/// for a mapping), as a range of `Tree::bytes` or `Tree::children`.
#[derive(Clone, Copy)]
struct Node {
    line: u32,
    kind: Kind,
    tag: u32,
    start: u32,
    len: u32,
}

pub struct Tree {
    nodes: Vec<Node>,
    children: Vec<Ref>,
    bytes: Vec<u8>,
    /// Short tags such as `!!str`; index 0 is no tag.
    tags: Vec<Box<str>>,
    root: Ref,
}

impl Tree {
    pub fn root(&self) -> Ref {
        self.root
    }

    pub fn line(&self, id: usize) -> usize {
        self.nodes[id].line as usize
    }

    pub fn kind(&self, id: usize) -> Kind {
        self.nodes[id].kind
    }

    pub fn tag(&self, id: usize) -> Option<&str> {
        let tag = self.nodes[id].tag as usize;
        (tag != 0).then(|| &*self.tags[tag])
    }

    pub fn text(&self, id: usize) -> &[u8] {
        match self.nodes[id] {
            Node {
                kind: Kind::Plain | Kind::Quoted,
                start,
                len,
                ..
            } => &self.bytes[start as usize..][..len as usize],
            _ => b"",
        }
    }

    pub fn children(&self, id: usize) -> &[Ref] {
        match self.nodes[id] {
            Node {
                kind: Kind::Seq | Kind::Map,
                start,
                len,
                ..
            } => &self.children[start as usize..][..len as usize],
            _ => &[],
        }
    }

    pub fn pairs(&self, id: usize) -> impl Iterator<Item = (Ref, Ref)> + '_ {
        self.children(id).chunks_exact(2).map(|p| (p[0], p[1]))
    }

    pub fn is_null(&self, id: usize) -> bool {
        match (self.kind(id), self.tag(id)) {
            (Kind::Plain | Kind::Quoted, Some(tag)) => tag == "!!null",
            (Kind::Plain, None) => {
                matches!(self.text(id), b"" | b"~" | b"null" | b"Null" | b"NULL")
            }
            _ => false,
        }
    }

    /// The value under `key` among the mapping's own keys, as yaml.v3's
    /// `nodeAt` finds it: merged keys do not count and aliases are not
    /// followed.
    pub fn own(&self, map: Option<Ref>, key: &str) -> Option<Ref> {
        let map = map.filter(|m| !m.via_alias() && self.kind(m.id()) == Kind::Map)?;
        self.pairs(map.id())
            .find(|(k, _)| !k.via_alias() && self.text(k.id()) == key.as_bytes())
            .map(|(_, v)| v)
    }

    /// The first document of `data`, or `None` when it has none.
    pub fn parse(data: &[u8]) -> Result<Option<Tree>, String> {
        let text = decode_text(data)?;
        Builder::default().build(&text)
    }
}

/// A collection whose end event has not come yet.
struct Open {
    kind: Kind,
    line: u32,
    anchor: usize,
    children: Vec<Ref>,
    /// Where its `[` or `{` is, for a flow collection.
    bracket: Option<Span>,
}

#[derive(Default)]
struct Builder {
    nodes: Vec<Node>,
    children: Vec<Ref>,
    bytes: Vec<u8>,
    tags: Vec<Box<str>>,
    tag_ids: HashMap<Box<str>, u32>,
    tag_bytes: usize,
    anchors: HashMap<usize, u32>,
    open: Vec<Open>,
}

impl Builder {
    fn build(mut self, text: &str) -> Result<Option<Tree>, String> {
        self.tags.push("".into());
        let mut root = None;
        for event in Parser::new_from_str(text) {
            let (event, span) = event.map_err(|e| self.syntax_error(text, &e))?;
            let line = span.start.line() as u32;
            let done = match event {
                Event::DocumentEnd => break,
                Event::Alias(anchor) => match self.anchors.get(&anchor) {
                    Some(&id) => Ref(id | ALIAS),
                    None => {
                        return Err(format!(
                            "line {line}: this alias names the mapping or list that contains it"
                        ))
                    }
                },
                Event::Scalar(value, style, anchor, tag) => {
                    let tag = self.tag(tag, line)?;
                    let bytes = match self.tags[tag as usize].as_ref() {
                        "" => Cow::Borrowed(value.as_bytes()),
                        short => {
                            resolve::resolve(short, &value)
                                .map_err(|e| format!("line {line}: {e}"))?;
                            match short {
                                "!!binary" => {
                                    Cow::Owned(resolve::decode_base64(&value).ok_or_else(|| {
                                        format!(
                                            "line {line}: this !!binary value is not valid base64"
                                        )
                                    })?)
                                }
                                _ => Cow::Borrowed(value.as_bytes()),
                            }
                        }
                    };
                    let kind = match style {
                        ScalarStyle::Plain => Kind::Plain,
                        _ => Kind::Quoted,
                    };
                    let start = self.bytes.len() as u32;
                    self.bytes.extend_from_slice(&bytes);
                    self.push(
                        Node {
                            line,
                            kind,
                            tag,
                            start,
                            len: bytes.len() as u32,
                        },
                        anchor,
                    )
                }
                Event::SequenceStart(anchor, tag) => {
                    self.open(Kind::Seq, anchor, tag, line, span)?;
                    continue;
                }
                Event::MappingStart(anchor, tag) => {
                    self.open(Kind::Map, anchor, tag, line, span)?;
                    continue;
                }
                Event::SequenceEnd | Event::MappingEnd => {
                    let Some(open) = self.open.pop() else {
                        continue;
                    };
                    let start = self.children.len() as u32;
                    self.children.extend_from_slice(&open.children);
                    self.push(
                        Node {
                            line: open.line,
                            kind: open.kind,
                            tag: 0,
                            start,
                            len: open.children.len() as u32,
                        },
                        open.anchor,
                    )
                }
                _ => continue,
            };
            match self.open.last_mut() {
                Some(parent) => parent.children.push(done),
                None => root = Some(done),
            }
        }
        Ok(root.map(|root| Tree {
            nodes: self.nodes,
            children: self.children,
            bytes: self.bytes,
            tags: self.tags,
            root,
        }))
    }

    fn open(
        &mut self,
        kind: Kind,
        anchor: usize,
        tag: Option<Cow<Tag>>,
        line: u32,
        span: Span,
    ) -> Result<(), String> {
        self.tag(tag, line)?;
        self.open.push(Open {
            kind,
            line,
            anchor,
            children: Vec::new(),
            bracket: (span.end.index() > span.start.index()).then_some(span),
        });
        Ok(())
    }

    fn push(&mut self, node: Node, anchor: usize) -> Ref {
        let id = self.nodes.len() as u32;
        self.nodes.push(node);
        if anchor > 0 {
            self.anchors.insert(anchor, id);
        }
        Ref(id)
    }

    /// The tag's index in the tag table, as `!!x` for the core schema.
    fn tag(&mut self, tag: Option<Cow<Tag>>, line: u32) -> Result<u32, String> {
        let Some(tag) = tag else { return Ok(0) };
        self.tag_bytes += tag.handle.len() + tag.suffix.len();
        if self.tag_bytes > MAX_TAG_BYTES {
            return Err(format!(
                "line {line}: the tags in this file add up to more than {MAX_TAG_BYTES} bytes"
            ));
        }
        let full = format!("{}{}", tag.handle, tag.suffix);
        if full == "!" {
            return Ok(0);
        }
        let short: Box<str> = match full.strip_prefix("tag:yaml.org,2002:") {
            Some(core) => format!("!!{core}").into(),
            None => full.into(),
        };
        if let Some(&id) = self.tag_ids.get(&short) {
            return Ok(id);
        }
        let id = self.tags.len() as u32;
        self.tags.push(short.clone());
        self.tag_ids.insert(short, id);
        Ok(id)
    }

    fn syntax_error(&self, text: &str, e: &ScanError) -> String {
        let at = e.marker();
        let info = match e.info() {
            "invalid indentation in quoted scalar"
            | "while scanning a quoted scalar, found unexpected end of stream" => {
                "this quoted value is never closed; add the closing quote, and indent any line it continues onto"
            }
            info => info,
        };
        let mut msg = format!("line {} column {}: {info}", at.line(), at.col() + 1);
        if let Some((line, column, open)) = self.open_bracket(text).filter(|o| o.0 < at.line()) {
            let close = if open == '[' { ']' } else { '}' };
            msg.push_str(&format!(
                " (the {open} at line {line} column {column} is still open here; is a {close} or a comma missing?)"
            ));
        }
        msg
    }

    /// The innermost `[` or `{` not yet closed: its line, column and
    /// character. Named only for an error on a later line, where a missing
    /// `]` or `}` is the likely cause.
    fn open_bracket(&self, text: &str) -> Option<(usize, usize, char)> {
        let span = self.open.iter().rev().find_map(|o| o.bracket)?;
        let at = text.chars().nth(span.end.index().checked_sub(1)?)?;
        matches!(at, '[' | '{').then(|| (span.end.line(), span.end.col(), at))
    }
}

/// The file as UTF-8 text without a leading byte order mark. UTF-16 with a
/// byte order mark is read too, as yaml.v3 does.
fn decode_text(data: &[u8]) -> Result<Cow<'_, str>, String> {
    let text = match data {
        [0xff, 0xfe, rest @ ..] | [0xfe, 0xff, rest @ ..] => {
            if rest.len() % 2 == 1 {
                return Err("the file is UTF-16 and ends in half a character; save it as UTF-8".into());
            }
            let big_endian = data[0] == 0xfe;
            let units = rest.chunks_exact(2).map(|c| match big_endian {
                true => u16::from_be_bytes([c[0], c[1]]),
                false => u16::from_le_bytes([c[0], c[1]]),
            });
            let text: String = char::decode_utf16(units)
                .collect::<Result<_, _>>()
                .map_err(|_| "the file is UTF-16 with an unpaired surrogate; save it as UTF-8")?;
            Cow::Owned(text)
        }
        _ => Cow::Borrowed(std::str::from_utf8(data).map_err(|e| {
            let good = &data[..e.valid_up_to()];
            let line = good.iter().filter(|&&b| b == b'\n').count() + 1;
            format!(
                "line {line}: the file is not valid UTF-8 (byte {} is not part of a character); save it as UTF-8",
                e.valid_up_to() + 1
            )
        })?),
    };
    if let Some(at) = text.find(|c: char| {
        !matches!(c as u32, 0x09 | 0x0A | 0x0D | 0x20..=0x7E | 0x85 | 0xA0..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
    }) {
        let line = text[..at].matches('\n').count() + 1;
        let c = text[at..].chars().next().unwrap_or_default();
        return Err(format!(
            "line {line}: control characters are not allowed (U+{:04X})",
            c as u32
        ));
    }
    Ok(match text {
        Cow::Borrowed(s) => Cow::Borrowed(s.strip_prefix('\u{feff}').unwrap_or(s)),
        Cow::Owned(s) => match s.strip_prefix('\u{feff}') {
            Some(rest) => Cow::Owned(rest.to_owned()),
            None => Cow::Owned(s),
        },
    })
}
