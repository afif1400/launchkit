//! The head-level signals the checks read from a served page, taken from a
//! real HTML tokenizer so attribute order, quoting, whitespace and case do
//! not matter.

use std::collections::HashMap;
use std::sync::Arc;

use html5gum::emitters::callback::{CallbackEmitter, CallbackEvent};
use html5gum::{Span, State, Tokenizer};

#[derive(Debug, Default, PartialEq)]
pub struct RenderedDoc {
    /// `<meta name=K content=V>`, keys lowercased.
    pub meta_name: HashMap<String, String>,
    /// `<meta property=K content=V>`, keys lowercased.
    pub meta_property: HashMap<String, String>,
    /// `<meta http-equiv=K content=V>`, keys lowercased.
    pub http_equiv: HashMap<String, String>,
    /// rel token, lowercased, to the first non-empty href carrying it,
    /// trimmed. The tokens of one tag share their href.
    pub link_rels: HashMap<String, Arc<str>>,
    /// Trimmed text of the first non-empty `<title>` in the head.
    pub title: String,
    pub html_lang: String,
    /// A `<script type="application/ld+json">` holds schema data.
    pub has_json_ld: bool,
}

/// Name and value of each attribute, repeats included, in source order.
type Attrs = Vec<(Vec<u8>, Vec<u8>)>;

enum Token {
    Start {
        name: Vec<u8>,
        attrs: Attrs,
        self_closing: bool,
    },
    End(Vec<u8>),
    Text(Vec<u8>),
}

/// The elements whose content is text, not markup, until their end tag.
fn text_state(tag: &[u8]) -> Option<State> {
    match tag {
        b"title" | b"textarea" => Some(State::RcData),
        b"script" => Some(State::ScriptData),
        b"plaintext" => Some(State::PlainText),
        b"iframe" | b"noembed" | b"noframes" | b"noscript" | b"style" | b"xmp" => {
            Some(State::RawText)
        }
        _ => None,
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Never fails: broken markup yields whatever could be read.
pub fn parse_rendered_html(doc: &[u8]) -> RenderedDoc {
    let mut d = RenderedDoc::default();
    let mut open: Option<(Vec<u8>, Attrs)> = None;
    let emitter = CallbackEmitter::new(move |event: CallbackEvent<'_>, _: Span<()>| match event {
        CallbackEvent::OpenStartTag { name } => {
            open = Some((name.to_vec(), Vec::new()));
            None
        }
        CallbackEvent::AttributeName { name } => {
            if let Some((_, attrs)) = &mut open {
                attrs.push((name.to_vec(), Vec::new()));
            }
            None
        }
        CallbackEvent::AttributeValue { value } => {
            if let Some((_, value_slot)) = open.as_mut().and_then(|(_, a)| a.last_mut()) {
                *value_slot = value.to_vec();
            }
            None
        }
        CallbackEvent::CloseStartTag { self_closing } => {
            open.take().map(|(name, attrs)| Token::Start {
                name,
                attrs,
                self_closing,
            })
        }
        CallbackEvent::EndTag { name } => Some(Token::End(name.to_vec())),
        CallbackEvent::String { value } => Some(Token::Text(value.to_vec())),
        _ => None,
    });
    let mut tokenizer = Tokenizer::new_with_emitter(doc, emitter);

    let mut in_title = false;
    let mut in_json_ld = false;
    // A <title> after <body> opens is an SVG's accessible name, not the page's.
    let mut in_body = false;
    while let Some(Ok(token)) = tokenizer.next() {
        match token {
            Token::Text(t) => {
                if in_title && d.title.is_empty() {
                    d.title = text(&t).trim().to_string();
                }
                if in_json_ld && !d.has_json_ld {
                    d.has_json_ld = valid_json_ld(&t);
                }
            }
            Token::Start {
                name,
                attrs,
                self_closing,
            } => {
                if let Some(state) = text_state(&name) {
                    tokenizer.set_state(state);
                }
                let attrs: HashMap<String, String> = attrs
                    .into_iter()
                    .map(|(k, v)| (text(&k).to_lowercase(), text(&v)))
                    .collect();
                let attr = |key: &str| attrs.get(key).map(String::as_str).unwrap_or_default();
                match name.as_slice() {
                    b"meta" => {
                        for (key, map) in [
                            ("name", &mut d.meta_name),
                            ("property", &mut d.meta_property),
                            ("http-equiv", &mut d.http_equiv),
                        ] {
                            let k = attr(key).trim().to_lowercase();
                            if !k.is_empty() {
                                keep_first_non_empty(map, k, attr("content"));
                            }
                        }
                    }
                    b"link" => {
                        let href: Arc<str> = attr("href").trim().into();
                        if !href.is_empty() {
                            for rel in attr("rel").to_lowercase().split_whitespace() {
                                if !d.link_rels.contains_key(rel) {
                                    d.link_rels.insert(rel.to_string(), href.clone());
                                }
                            }
                        }
                    }
                    b"html" if d.html_lang.is_empty() => {
                        d.html_lang = attr("lang").trim().to_string();
                    }
                    b"body" => in_body = true,
                    b"title" if !self_closing && !in_body => in_title = true,
                    b"script"
                        if !self_closing
                            && attr("type").to_lowercase().contains("application/ld+json") =>
                    {
                        in_json_ld = true;
                    }
                    _ => {}
                }
            }
            Token::End(name) => match name.as_slice() {
                b"title" => in_title = false,
                b"script" => in_json_ld = false,
                _ => {}
            },
        }
    }
    d
}

fn keep_first_non_empty(map: &mut HashMap<String, String>, key: String, value: &str) {
    let current = map.entry(key).or_default();
    if current.trim().is_empty() {
        *current = value.to_string();
    }
}

fn valid_json_ld(raw: &[u8]) -> bool {
    let text = text(raw);
    let text = text.trim();
    !text.is_empty()
        && serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok()
        && (text.contains("\"@context\"") || text.contains("\"@type\""))
}

impl RenderedDoc {
    /// The trimmed content of the meta tag for `name`, from property= or
    /// name=, since plugins emit OG and Twitter tags under either.
    pub fn meta(&self, name: &str) -> &str {
        let key = name.to_lowercase();
        match self.meta_property.get(&key).map(|v| v.trim()) {
            Some(v) if !v.is_empty() => v,
            _ => self.meta_name.get(&key).map_or("", |v| v.trim()),
        }
    }

    pub fn has_meta(&self, name: &str) -> bool {
        !self.meta(name).is_empty()
    }

    /// The first non-empty href of a `<link>` with the given rel token.
    pub fn link_href(&self, rel: &str) -> &str {
        self.link_rels.get(&rel.to_lowercase()).map_or("", |h| h)
    }

    pub fn has_link_rel(&self, rel: &str) -> bool {
        !self.link_href(rel).is_empty()
    }
}

#[cfg(test)]
#[path = "html_tests.rs"]
mod tests;
