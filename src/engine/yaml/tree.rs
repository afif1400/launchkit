//! The node tree yaml.v3's decode.go builds from parser events.
//!
//! Translated to Rust from gopkg.in/yaml.v3 v3.0.1 decode.go (the parser
//! half), Copyright (c) 2011-2019 Canonical Ltd, under the Apache License 2.0
//! in LICENSE-yaml at the repository root. Modified: translated to Rust,
//! with nodes in an arena and comments pruned. `// PORT:` marks each
//! deliberate departure from Go.

use super::resolve::plain_tag;
use super::yamlh::{ErrorType, Event, EventType, Parser, ScalarStyle};
use std::collections::HashMap;

const QUOTED_OR_BLOCK: i8 = ScalarStyle::SINGLE_QUOTED.0
    | ScalarStyle::DOUBLE_QUOTED.0
    | ScalarStyle::LITERAL.0
    | ScalarStyle::FOLDED.0;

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
    /// yaml.v3's `Decoder.Decode` up to the node tree: the first document,
    /// or `None` for a stream with no document, which Go decodes as EOF.
    pub fn parse(data: &[u8]) -> Result<Option<Tree>, String> {
        let mut events = Events {
            parser: Parser::new(data),
            event: Event::default(),
        };
        events.expect(EventType::StreamStartEvent)?;
        match events.peek()? {
            EventType::StreamEndEvent => return Ok(None),
            EventType::DocumentStartEvent => events.expect(EventType::DocumentStartEvent)?,
            other => return Err(unexpected(other)),
        }
        let mut nodes: Vec<Node> = Vec::new();
        let mut anchors: HashMap<String, usize> = HashMap::new();
        let mut open: Vec<usize> = Vec::new();
        let mut after_value = false;
        loop {
            let typ = events.peek()?;
            let parent = open.last().map(|&id| (id, nodes[id].kind));
            match (typ, parent) {
                (EventType::SequenceEndEvent, Some((_, Kind::Seq)))
                | (EventType::MappingEndEvent, Some((_, Kind::Map))) => {
                    events.expect(typ)?;
                    open.pop();
                    if open.is_empty() {
                        break;
                    }
                    after_value = true;
                    continue;
                }
                (EventType::TailCommentEvent, Some((id, Kind::Map)))
                    if after_value && nodes[id].children.len().is_multiple_of(2) =>
                {
                    events.expect(typ)?;
                    after_value = false;
                    continue;
                }
                _ => {}
            }
            let event = &events.event;
            let line = event.start_mark.line + 1;
            let tag = String::from_utf8_lossy(&event.tag).into_owned();
            let value = match typ {
                EventType::AliasEvent => event.anchor.as_deref().unwrap_or_default(),
                _ => &event.value,
            };
            let value = String::from_utf8_lossy(value).into_owned();
            let explicit = !tag.is_empty() && tag != "!";
            let (kind, tag) = match typ {
                EventType::ScalarEvent => {
                    let tag = if explicit {
                        short_tag(&tag)
                    } else if event.scalar_style().0 & QUOTED_OR_BLOCK != 0 {
                        "!!str".into()
                    } else if value == "<<" {
                        "!!merge".into()
                    } else {
                        plain_tag(&value).into()
                    };
                    (Kind::Scalar, tag)
                }
                EventType::SequenceStartEvent if explicit => (Kind::Seq, short_tag(&tag)),
                EventType::SequenceStartEvent => (Kind::Seq, "!!seq".into()),
                EventType::MappingStartEvent if explicit => (Kind::Map, short_tag(&tag)),
                EventType::MappingStartEvent => (Kind::Map, "!!map".into()),
                EventType::AliasEvent => {
                    let Some(&target) = anchors.get(&value) else {
                        return Err(format!("yaml: unknown anchor '{value}' referenced"));
                    };
                    (Kind::Alias(target), String::new())
                }
                other => return Err(unexpected(other)),
            };
            let anchor = match typ {
                EventType::AliasEvent => None,
                _ => event
                    .anchor
                    .as_deref()
                    .map(|a| String::from_utf8_lossy(a).into_owned()),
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
            events.expect(typ)?;
            if matches!(kind, Kind::Seq | Kind::Map) {
                open.push(id);
                after_value = false;
            } else if open.is_empty() {
                break;
            } else {
                after_value = true;
            }
        }
        events.peek()?;
        events.expect(EventType::DocumentEndEvent)?;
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
    pub fn key_path(&self, key: &[u8], line: usize) -> Option<Vec<String>> {
        let mut stack = vec![(self.root, 0, false)];
        let mut parents: Vec<&str> = Vec::new();
        while let Some((id, next, _)) = stack.last_mut() {
            let node = &self.nodes[*id];
            let i = *next;
            let step = match node.kind {
                Kind::Seq => 1,
                Kind::Map => 2,
                Kind::Scalar | Kind::Alias(_) => 0,
            };
            if step == 0 || i + step > node.children.len() {
                if let Some((_, _, true)) = stack.pop() {
                    parents.pop();
                }
                continue;
            }
            *next += step;
            if step == 1 {
                stack.push((node.children[i], 0, false));
                continue;
            }
            let k = &self.nodes[node.children[i]];
            if k.value.as_bytes() == key && k.line == line {
                return Some(parents.iter().map(|p| p.to_string()).collect());
            }
            parents.push(&k.value);
            stack.push((node.children[i + 1], 0, true));
        }
        None
    }
}

fn short_tag(tag: &str) -> String {
    match tag.strip_prefix("tag:yaml.org,2002:") {
        Some(name) => format!("!!{name}"),
        None => tag.to_string(),
    }
}

/// yaml.v3's `parser.peek` and `parser.expect` over the event stream.
struct Events {
    parser: Parser,
    event: Event,
}

impl Events {
    fn peek(&mut self) -> Result<EventType, String> {
        if self.event.typ != EventType::NoEvent {
            return Ok(self.event.typ);
        }
        if !self.parser.parse(&mut self.event) || self.parser.error != ErrorType::NoError {
            return Err(self.fail());
        }
        Ok(self.event.typ)
    }

    fn expect(&mut self, want: EventType) -> Result<(), String> {
        if self.event.typ == EventType::NoEvent && !self.parser.parse(&mut self.event) {
            return Err(self.fail());
        }
        if self.event.typ == EventType::StreamEndEvent {
            return Err("yaml: attempted to go past the end of stream; corrupted value?".into());
        }
        if self.event.typ != want {
            self.parser.problem = format!("expected {want:?} but got {:?}", self.event.typ);
            return Err(self.fail());
        }
        self.event = Event::default();
        Ok(())
    }

    /// yaml.v3's `parser.fail`: the context line when there is one, else the
    /// problem line; scanner marks are one line behind.
    fn fail(&self) -> String {
        let p = &self.parser;
        let mark = if p.context_mark.line != 0 {
            p.context_mark.line
        } else {
            p.problem_mark.line
        };
        let place = match mark {
            0 => String::new(),
            line if p.error == ErrorType::ScannerError => format!("line {}: ", line + 1),
            line => format!("line {line}: "),
        };
        let problem = match p.problem.as_str() {
            "" => "unknown problem parsing YAML content",
            problem => problem,
        };
        format!("yaml: {place}{problem}")
    }
}

/// Go panics on an event its node builder does not expect.
fn unexpected(typ: EventType) -> String {
    format!("yaml: internal error: unexpected {typ:?}")
}
