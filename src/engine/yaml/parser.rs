//! The parser: turns the scanner's tokens into events, following the YAML
//! grammar as a state machine.
//!
//! Ported from gopkg.in/yaml.v3 v3.0.1 parserc.go, plus `yaml_insert_token`,
//! `yaml_parser_initialize` and `yaml_parser_set_input_string` from apic.go,
//! itself a port of libyaml, Copyright (c) 2006-2010 Kirill Simonov and
//! Copyright (c) 2011-2019 Canonical Ltd, under the MIT License in
//! LICENSE-yaml at the repository root.

use super::reader::yaml_parser_set_internal_error;
use super::scanner::yaml_parser_fetch_more_tokens;
use super::yamlh::{
    ErrorType, Event, EventType, MappingStyle, Mark, Parser, ParserState, ScalarStyle,
    SequenceStyle, StaleToken, TagDirective, Token, TokenType, VersionDirective, INPUT_BUFFER_SIZE,
    INPUT_RAW_BUFFER_SIZE,
};

impl Parser {
    /// `yaml_parser_initialize` then `yaml_parser_set_input_string`.
    pub fn new(input: &[u8]) -> Parser {
        Parser {
            raw_buffer: vec![0; INPUT_RAW_BUFFER_SIZE],
            buffer: vec![0; INPUT_BUFFER_SIZE],
            input: input.to_vec(),
            ..Parser::default()
        }
    }

    /// `yaml_parser_parse`. It also returns false where Go would have
    /// panicked, with an "internal error: ..." problem.
    pub fn parse(&mut self, event: &mut Event) -> bool {
        yaml_parser_parse(self, event) && !self.panicked
    }
}

/// `cap()` of Go 1.26's `append` growing a full `[]yaml_token_t` (144-byte
/// elements holding pointers) of capacity `old`. Up to 151 it is a
/// size-class table measured with go1.26.11; past that the backing array is a
/// large object rounded up to 8 KiB pages.
fn go_append_cap(old: usize) -> usize {
    const TOKEN_SIZE: usize = 144;
    const PAGE_SIZE: usize = 8192;
    match old {
        0 => 1,
        1 => 2,
        2 => 4,
        4 => 8,
        8 => 18,
        18 => 37,
        37 => 75,
        75 => 151,
        _ => {
            let newcap = if old < 256 {
                old * 2
            } else {
                old + (old + 768) / 4
            };
            (newcap * TOKEN_SIZE).div_ceil(PAGE_SIZE) * PAGE_SIZE / TOKEN_SIZE
        }
    }
}

// From apic.go. Inserts at `pos` past the queue head, or appends when `pos`
// is negative.
pub(super) fn yaml_insert_token(parser: &mut Parser, pos: isize, token: Token) -> bool {
    if parser.tokens_head > 0 && parser.tokens_len == parser.tokens.len() {
        if parser.tokens_head != parser.tokens_len {
            for i in parser.tokens_head..parser.tokens_len {
                parser.tokens[i - parser.tokens_head] = parser.tokens[i].clone();
            }
        }
        parser.tokens_len -= parser.tokens_head;
        parser.tokens_head = 0;
    }
    if parser.tokens_len == parser.tokens.len() {
        if let Some(stale) = parser.stale_token.as_mut() {
            if stale.frozen.is_none() {
                stale.frozen = Some(
                    parser
                        .tokens
                        .get(stale.slot)
                        .map(|t| t.start_mark)
                        .unwrap_or_default(),
                );
            }
        }
        let cap = go_append_cap(parser.tokens.len());
        parser.tokens.resize_with(cap, Token::default);
    }
    parser.tokens[parser.tokens_len] = token;
    parser.tokens_len += 1;
    if pos < 0 {
        return true;
    }
    let at = parser.tokens_head + pos as usize;
    if at >= parser.tokens_len {
        return yaml_parser_set_internal_error(
            parser,
            ErrorType::ScannerError,
            "slice bounds out of range",
        );
    }
    parser.tokens[at..parser.tokens_len].rotate_right(1);
    true
}

fn peek_token(parser: &mut Parser) -> Option<Token> {
    if parser.token_available || yaml_parser_fetch_more_tokens(parser) {
        let token = if parser.tokens_head < parser.tokens_len {
            parser.tokens.get(parser.tokens_head).cloned()
        } else {
            None
        };
        let Some(token) = token else {
            yaml_parser_set_internal_error(parser, ErrorType::ParserError, "index out of range");
            return None;
        };
        yaml_parser_unfold_comments(parser, &token);
        return Some(token);
    }
    None
}

fn yaml_parser_unfold_comments(parser: &mut Parser, token: &Token) {
    while let Some(comment) = parser.comments.get_mut(parser.comments_head) {
        if token.start_mark.index < comment.token_mark.index {
            break;
        }
        if !comment.head.is_empty() && token.typ == TokenType::BlockEnd {
            // No heads on ends, so keep comment.head for a follow up token.
            break;
        }
        let comment = std::mem::take(comment);
        if !comment.head.is_empty() {
            if !parser.head_comment.is_empty() {
                parser.head_comment.push(b'\n');
            }
            parser.head_comment.extend_from_slice(&comment.head);
        }
        if !comment.foot.is_empty() {
            if !parser.foot_comment.is_empty() {
                parser.foot_comment.push(b'\n');
            }
            parser.foot_comment.extend_from_slice(&comment.foot);
        }
        if !comment.line.is_empty() {
            if !parser.line_comment.is_empty() {
                parser.line_comment.push(b'\n');
            }
            parser.line_comment.extend_from_slice(&comment.line);
        }
        parser.comments_head += 1;
    }
}

fn skip_token(parser: &mut Parser) {
    parser.token_available = false;
    parser.tokens_parsed += 1;
    parser.stream_end_produced = parser
        .tokens
        .get(parser.tokens_head)
        .is_some_and(|t| t.typ == TokenType::StreamEnd);
    parser.tokens_head += 1;
}

/// Go's `parser.state = parser.states[len-1]; parser.states = parser.states[:len-1]`.
fn pop_state(parser: &mut Parser) -> bool {
    match parser.states.pop() {
        Some(state) => {
            parser.state = state;
            true
        }
        None => {
            yaml_parser_set_internal_error(parser, ErrorType::ParserError, "index out of range")
        }
    }
}

fn pop_mark(parser: &mut Parser) -> Option<Mark> {
    let mark = parser.marks.pop();
    if mark.is_none() {
        yaml_parser_set_internal_error(parser, ErrorType::ParserError, "index out of range");
    }
    mark
}

fn yaml_parser_parse(parser: &mut Parser, event: &mut Event) -> bool {
    *event = Event::default();

    if parser.stream_end_produced
        || parser.error != ErrorType::NoError
        || parser.state == ParserState::End
    {
        return true;
    }

    yaml_parser_state_machine(parser, event)
}

fn yaml_parser_set_parser_error(parser: &mut Parser, problem: &str, problem_mark: Mark) -> bool {
    parser.error = ErrorType::ParserError;
    parser.problem = problem.to_string();
    parser.problem_mark = problem_mark;
    false
}

fn yaml_parser_set_parser_error_context(
    parser: &mut Parser,
    context: &str,
    context_mark: Mark,
    problem: &str,
    problem_mark: Mark,
) -> bool {
    parser.error = ErrorType::ParserError;
    parser.context = context.to_string();
    parser.context_mark = context_mark;
    parser.problem = problem.to_string();
    parser.problem_mark = problem_mark;
    false
}

fn yaml_parser_state_machine(parser: &mut Parser, event: &mut Event) -> bool {
    match parser.state {
        ParserState::StreamStart => yaml_parser_parse_stream_start(parser, event),
        ParserState::ImplicitDocumentStart => yaml_parser_parse_document_start(parser, event, true),
        ParserState::DocumentStart => yaml_parser_parse_document_start(parser, event, false),
        ParserState::DocumentContent => yaml_parser_parse_document_content(parser, event),
        ParserState::DocumentEnd => yaml_parser_parse_document_end(parser, event),
        ParserState::BlockNode => yaml_parser_parse_node(parser, event, true, false),
        ParserState::BlockNodeOrIndentlessSequence => {
            yaml_parser_parse_node(parser, event, true, true)
        }
        ParserState::FlowNode => yaml_parser_parse_node(parser, event, false, false),
        ParserState::BlockSequenceFirstEntry => {
            yaml_parser_parse_block_sequence_entry(parser, event, true)
        }
        ParserState::BlockSequenceEntry => {
            yaml_parser_parse_block_sequence_entry(parser, event, false)
        }
        ParserState::IndentlessSequenceEntry => {
            yaml_parser_parse_indentless_sequence_entry(parser, event)
        }
        ParserState::BlockMappingFirstKey => {
            yaml_parser_parse_block_mapping_key(parser, event, true)
        }
        ParserState::BlockMappingKey => yaml_parser_parse_block_mapping_key(parser, event, false),
        ParserState::BlockMappingValue => yaml_parser_parse_block_mapping_value(parser, event),
        ParserState::FlowSequenceFirstEntry => {
            yaml_parser_parse_flow_sequence_entry(parser, event, true)
        }
        ParserState::FlowSequenceEntry => {
            yaml_parser_parse_flow_sequence_entry(parser, event, false)
        }
        ParserState::FlowSequenceEntryMappingKey => {
            yaml_parser_parse_flow_sequence_entry_mapping_key(parser, event)
        }
        ParserState::FlowSequenceEntryMappingValue => {
            yaml_parser_parse_flow_sequence_entry_mapping_value(parser, event)
        }
        ParserState::FlowSequenceEntryMappingEnd => {
            yaml_parser_parse_flow_sequence_entry_mapping_end(parser, event)
        }
        ParserState::FlowMappingFirstKey => yaml_parser_parse_flow_mapping_key(parser, event, true),
        ParserState::FlowMappingKey => yaml_parser_parse_flow_mapping_key(parser, event, false),
        ParserState::FlowMappingValue => yaml_parser_parse_flow_mapping_value(parser, event, false),
        ParserState::FlowMappingEmptyValue => {
            yaml_parser_parse_flow_mapping_value(parser, event, true)
        }
        ParserState::End => {
            yaml_parser_set_internal_error(parser, ErrorType::ParserError, "invalid parser state")
        }
    }
}

fn yaml_parser_parse_stream_start(parser: &mut Parser, event: &mut Event) -> bool {
    let Some(token) = peek_token(parser) else {
        return false;
    };
    if token.typ != TokenType::StreamStart {
        return yaml_parser_set_parser_error(
            parser,
            "did not find expected <stream-start>",
            token.start_mark,
        );
    }
    parser.state = ParserState::ImplicitDocumentStart;
    *event = Event {
        typ: EventType::StreamStartEvent,
        start_mark: token.start_mark,
        end_mark: token.end_mark,
        ..Event::default()
    };
    skip_token(parser);
    true
}

fn yaml_parser_parse_document_start(
    parser: &mut Parser,
    event: &mut Event,
    implicit: bool,
) -> bool {
    let Some(mut token) = peek_token(parser) else {
        return false;
    };

    if !implicit {
        while token.typ == TokenType::DocumentEnd {
            skip_token(parser);
            let Some(next) = peek_token(parser) else {
                return false;
            };
            token = next;
        }
    }

    if implicit
        && token.typ != TokenType::VersionDirective
        && token.typ != TokenType::TagDirective
        && token.typ != TokenType::DocumentStart
        && token.typ != TokenType::StreamEnd
    {
        if !yaml_parser_process_directives(parser, None, None) {
            return false;
        }
        parser.states.push(ParserState::DocumentEnd);
        parser.state = ParserState::BlockNode;

        let mut head_comment = Vec::new();
        if !parser.head_comment.is_empty() {
            // [Go] Scan the header comment backwards, and if an empty line is found, break
            //      the header so the part before the last empty line goes into the
            //      document header, while the bottom of it goes into a follow up event.
            let hc = &parser.head_comment;
            let mut split = None;
            for i in (1..hc.len()).rev() {
                if hc.get(i) == Some(&b'\n') {
                    if i == hc.len() - 1 {
                        split = Some((i, i + 1));
                        break;
                    } else if hc.get(i - 1) == Some(&b'\n') {
                        split = Some((i - 1, i + 1));
                        break;
                    }
                }
            }
            if let Some((end, start)) = split {
                let rest = parser.head_comment.split_off(start);
                parser.head_comment.truncate(end);
                head_comment = std::mem::replace(&mut parser.head_comment, rest);
            }
        }

        *event = Event {
            typ: EventType::DocumentStartEvent,
            start_mark: token.start_mark,
            end_mark: token.end_mark,
            head_comment,
            ..Event::default()
        };
    } else if token.typ != TokenType::StreamEnd {
        let mut version_directive = None;
        let mut tag_directives = Vec::new();
        let start_mark = token.start_mark;
        if !yaml_parser_process_directives(
            parser,
            Some(&mut version_directive),
            Some(&mut tag_directives),
        ) {
            return false;
        }
        let Some(token) = peek_token(parser) else {
            return false;
        };
        if token.typ != TokenType::DocumentStart {
            yaml_parser_set_parser_error(
                parser,
                "did not find expected <document start>",
                token.start_mark,
            );
            return false;
        }
        parser.states.push(ParserState::DocumentEnd);
        parser.state = ParserState::DocumentContent;
        let end_mark = token.end_mark;

        *event = Event {
            typ: EventType::DocumentStartEvent,
            start_mark,
            end_mark,
            version_directive,
            tag_directives,
            implicit: false,
            ..Event::default()
        };
        skip_token(parser);
    } else {
        parser.state = ParserState::End;
        *event = Event {
            typ: EventType::StreamEndEvent,
            start_mark: token.start_mark,
            end_mark: token.end_mark,
            ..Event::default()
        };
        skip_token(parser);
    }

    true
}

fn yaml_parser_parse_document_content(parser: &mut Parser, event: &mut Event) -> bool {
    let Some(token) = peek_token(parser) else {
        return false;
    };

    if token.typ == TokenType::VersionDirective
        || token.typ == TokenType::TagDirective
        || token.typ == TokenType::DocumentStart
        || token.typ == TokenType::DocumentEnd
        || token.typ == TokenType::StreamEnd
    {
        if !pop_state(parser) {
            return false;
        }
        return yaml_parser_process_empty_scalar(parser, event, token.start_mark);
    }
    yaml_parser_parse_node(parser, event, true, false)
}

fn yaml_parser_parse_document_end(parser: &mut Parser, event: &mut Event) -> bool {
    let Some(token) = peek_token(parser) else {
        return false;
    };

    let start_mark = token.start_mark;
    let mut end_mark = token.start_mark;

    let mut implicit = true;
    if token.typ == TokenType::DocumentEnd {
        end_mark = token.end_mark;
        skip_token(parser);
        implicit = false;
    }

    parser.tag_directives.clear();

    parser.state = ParserState::DocumentStart;
    *event = Event {
        typ: EventType::DocumentEndEvent,
        start_mark,
        end_mark,
        implicit,
        ..Event::default()
    };
    yaml_parser_set_event_comments(parser, event);
    if !event.head_comment.is_empty() && event.foot_comment.is_empty() {
        event.foot_comment = std::mem::take(&mut event.head_comment);
    }
    true
}

fn yaml_parser_set_event_comments(parser: &mut Parser, event: &mut Event) {
    event.head_comment = std::mem::take(&mut parser.head_comment);
    event.line_comment = std::mem::take(&mut parser.line_comment);
    event.foot_comment = std::mem::take(&mut parser.foot_comment);
    parser.tail_comment.clear();
    parser.stem_comment.clear();
}

fn yaml_parser_parse_node(
    parser: &mut Parser,
    event: &mut Event,
    block: bool,
    indentless_sequence: bool,
) -> bool {
    let Some(mut token) = peek_token(parser) else {
        return false;
    };

    if token.typ == TokenType::Alias {
        if !pop_state(parser) {
            return false;
        }
        *event = Event {
            typ: EventType::AliasEvent,
            start_mark: token.start_mark,
            end_mark: token.end_mark,
            anchor: Some(token.value),
            ..Event::default()
        };
        yaml_parser_set_event_comments(parser, event);
        skip_token(parser);
        return true;
    }

    let mut start_mark = token.start_mark;
    let mut end_mark = token.start_mark;

    let mut tag_token = false;
    let (mut tag_handle, mut tag_suffix, mut anchor) = (Vec::new(), Vec::new(), None);
    let mut tag_mark = Mark::default();
    if token.typ == TokenType::Anchor {
        anchor = Some(std::mem::take(&mut token.value));
        start_mark = token.start_mark;
        end_mark = token.end_mark;
        skip_token(parser);
        let Some(next) = peek_token(parser) else {
            return false;
        };
        token = next;
        if token.typ == TokenType::Tag {
            tag_token = true;
            tag_handle = std::mem::take(&mut token.value);
            tag_suffix = std::mem::take(&mut token.suffix);
            tag_mark = token.start_mark;
            end_mark = token.end_mark;
            skip_token(parser);
            let Some(next) = peek_token(parser) else {
                return false;
            };
            token = next;
        }
    } else if token.typ == TokenType::Tag {
        tag_token = true;
        tag_handle = std::mem::take(&mut token.value);
        tag_suffix = std::mem::take(&mut token.suffix);
        start_mark = token.start_mark;
        tag_mark = token.start_mark;
        end_mark = token.end_mark;
        skip_token(parser);
        let Some(next) = peek_token(parser) else {
            return false;
        };
        token = next;
        if token.typ == TokenType::Anchor {
            anchor = Some(std::mem::take(&mut token.value));
            end_mark = token.end_mark;
            skip_token(parser);
            let Some(next) = peek_token(parser) else {
                return false;
            };
            token = next;
        }
    }

    let mut tag = Vec::new();
    if tag_token {
        if tag_handle.is_empty() {
            tag = tag_suffix;
        } else {
            for directive in &parser.tag_directives {
                if directive.handle == tag_handle {
                    tag = directive.prefix.clone();
                    tag.extend_from_slice(&tag_suffix);
                    break;
                }
            }
            if tag.is_empty() {
                yaml_parser_set_parser_error_context(
                    parser,
                    "while parsing a node",
                    start_mark,
                    "found undefined tag handle",
                    tag_mark,
                );
                return false;
            }
        }
    }

    let implicit = tag.is_empty();
    if indentless_sequence && token.typ == TokenType::BlockEntry {
        end_mark = token.end_mark;
        parser.state = ParserState::IndentlessSequenceEntry;
        *event = Event {
            typ: EventType::SequenceStartEvent,
            start_mark,
            end_mark,
            anchor,
            tag,
            implicit,
            style: SequenceStyle::BLOCK.0,
            ..Event::default()
        };
        return true;
    }
    if token.typ == TokenType::Scalar {
        let (mut plain_implicit, mut quoted_implicit) = (false, false);
        end_mark = token.end_mark;
        if (tag.is_empty() && token.style == ScalarStyle::PLAIN) || tag == b"!" {
            plain_implicit = true;
        } else if tag.is_empty() {
            quoted_implicit = true;
        }
        if !pop_state(parser) {
            return false;
        }

        *event = Event {
            typ: EventType::ScalarEvent,
            start_mark,
            end_mark,
            anchor,
            tag,
            value: token.value,
            implicit: plain_implicit,
            quoted_implicit,
            style: token.style.0,
            ..Event::default()
        };
        yaml_parser_set_event_comments(parser, event);
        skip_token(parser);
        return true;
    }
    if token.typ == TokenType::FlowSequenceStart {
        end_mark = token.end_mark;
        parser.state = ParserState::FlowSequenceFirstEntry;
        *event = Event {
            typ: EventType::SequenceStartEvent,
            start_mark,
            end_mark,
            anchor,
            tag,
            implicit,
            style: SequenceStyle::FLOW.0,
            ..Event::default()
        };
        yaml_parser_set_event_comments(parser, event);
        return true;
    }
    if token.typ == TokenType::FlowMappingStart {
        end_mark = token.end_mark;
        parser.state = ParserState::FlowMappingFirstKey;
        *event = Event {
            typ: EventType::MappingStartEvent,
            start_mark,
            end_mark,
            anchor,
            tag,
            implicit,
            style: MappingStyle::FLOW.0,
            ..Event::default()
        };
        yaml_parser_set_event_comments(parser, event);
        return true;
    }
    if block && token.typ == TokenType::BlockSequenceStart {
        end_mark = token.end_mark;
        parser.state = ParserState::BlockSequenceFirstEntry;
        *event = Event {
            typ: EventType::SequenceStartEvent,
            start_mark,
            end_mark,
            anchor,
            tag,
            implicit,
            style: SequenceStyle::BLOCK.0,
            ..Event::default()
        };
        if !parser.stem_comment.is_empty() {
            event.head_comment = std::mem::take(&mut parser.stem_comment);
        }
        return true;
    }
    if block && token.typ == TokenType::BlockMappingStart {
        end_mark = token.end_mark;
        parser.state = ParserState::BlockMappingFirstKey;
        *event = Event {
            typ: EventType::MappingStartEvent,
            start_mark,
            end_mark,
            anchor,
            tag,
            implicit,
            style: MappingStyle::BLOCK.0,
            ..Event::default()
        };
        if !parser.stem_comment.is_empty() {
            event.head_comment = std::mem::take(&mut parser.stem_comment);
        }
        return true;
    }
    if anchor.as_ref().is_some_and(|a| !a.is_empty()) || !tag.is_empty() {
        if !pop_state(parser) {
            return false;
        }

        *event = Event {
            typ: EventType::ScalarEvent,
            start_mark,
            end_mark,
            anchor,
            tag,
            implicit,
            quoted_implicit: false,
            style: ScalarStyle::PLAIN.0,
            ..Event::default()
        };
        return true;
    }

    let context = if block {
        "while parsing a block node"
    } else {
        "while parsing a flow node"
    };
    yaml_parser_set_parser_error_context(
        parser,
        context,
        start_mark,
        "did not find expected node content",
        token.start_mark,
    );
    false
}

fn yaml_parser_parse_block_sequence_entry(
    parser: &mut Parser,
    event: &mut Event,
    first: bool,
) -> bool {
    if first {
        let Some(token) = peek_token(parser) else {
            return false;
        };
        parser.marks.push(token.start_mark);
        skip_token(parser);
    }

    let Some(token) = peek_token(parser) else {
        return false;
    };

    if token.typ == TokenType::BlockEntry {
        let mark = token.end_mark;
        let prior_head_len = parser.head_comment.len();
        skip_token(parser);
        yaml_parser_split_stem_comment(parser, prior_head_len);
        let Some(token) = peek_token(parser) else {
            return false;
        };
        if token.typ != TokenType::BlockEntry && token.typ != TokenType::BlockEnd {
            parser.states.push(ParserState::BlockSequenceEntry);
            return yaml_parser_parse_node(parser, event, true, false);
        } else {
            parser.state = ParserState::BlockSequenceEntry;
            return yaml_parser_process_empty_scalar(parser, event, mark);
        }
    }
    if token.typ == TokenType::BlockEnd {
        if !pop_state(parser) || pop_mark(parser).is_none() {
            return false;
        }

        *event = Event {
            typ: EventType::SequenceEndEvent,
            start_mark: token.start_mark,
            end_mark: token.end_mark,
            ..Event::default()
        };

        skip_token(parser);
        return true;
    }

    let Some(context_mark) = pop_mark(parser) else {
        return false;
    };
    yaml_parser_set_parser_error_context(
        parser,
        "while parsing a block collection",
        context_mark,
        "did not find expected '-' indicator",
        token.start_mark,
    )
}

fn yaml_parser_parse_indentless_sequence_entry(parser: &mut Parser, event: &mut Event) -> bool {
    let Some(token) = peek_token(parser) else {
        return false;
    };

    if token.typ == TokenType::BlockEntry {
        let mark = token.end_mark;
        let prior_head_len = parser.head_comment.len();
        skip_token(parser);
        yaml_parser_split_stem_comment(parser, prior_head_len);
        let Some(token) = peek_token(parser) else {
            return false;
        };
        if token.typ != TokenType::BlockEntry
            && token.typ != TokenType::Key
            && token.typ != TokenType::Value
            && token.typ != TokenType::BlockEnd
        {
            parser.states.push(ParserState::IndentlessSequenceEntry);
            return yaml_parser_parse_node(parser, event, true, false);
        }
        parser.state = ParserState::IndentlessSequenceEntry;
        return yaml_parser_process_empty_scalar(parser, event, mark);
    }
    if !pop_state(parser) {
        return false;
    }

    *event = Event {
        typ: EventType::SequenceEndEvent,
        start_mark: token.start_mark,
        end_mark: token.start_mark, // [Go] Shouldn't this be token.end_mark?
        ..Event::default()
    };
    true
}

// Split stem comment from head comment.
//
// When a sequence or map is found under a sequence entry, the former head comment
// is assigned to the underlying sequence or map as a whole, not the individual
// sequence or map entry as would be expected otherwise. To handle this case the
// previous head comment is moved aside as the stem comment.
fn yaml_parser_split_stem_comment(parser: &mut Parser, stem_len: usize) {
    if stem_len == 0 {
        return;
    }

    let Some(token) = peek_token(parser) else {
        return;
    };
    if token.typ != TokenType::BlockSequenceStart && token.typ != TokenType::BlockMappingStart {
        return;
    }

    let Some(stem) = parser.head_comment.get(..stem_len) else {
        yaml_parser_set_internal_error(parser, ErrorType::ParserError, "slice bounds out of range");
        return;
    };
    parser.stem_comment = stem.to_vec();
    if parser.head_comment.len() == stem_len {
        parser.head_comment = Vec::new();
    } else {
        // Copy suffix to prevent very strange bugs if someone ever appends
        // further bytes to the prefix in the stem_comment slice above.
        parser.head_comment = parser
            .head_comment
            .get(stem_len + 1..)
            .unwrap_or(&[])
            .to_vec();
    }
}

fn yaml_parser_parse_block_mapping_key(
    parser: &mut Parser,
    event: &mut Event,
    first: bool,
) -> bool {
    if first {
        let Some(token) = peek_token(parser) else {
            return false;
        };
        parser.marks.push(token.start_mark);
        skip_token(parser);
    }

    let Some(token) = peek_token(parser) else {
        return false;
    };

    // [Go] A tail comment was left from the prior mapping value processed. Emit an event
    //      as it needs to be processed with that value and not the following key.
    if !parser.tail_comment.is_empty() {
        *event = Event {
            typ: EventType::TailCommentEvent,
            start_mark: token.start_mark,
            end_mark: token.end_mark,
            foot_comment: std::mem::take(&mut parser.tail_comment),
            ..Event::default()
        };
        return true;
    }

    if token.typ == TokenType::Key {
        let mark = token.end_mark;
        skip_token(parser);
        let Some(token) = peek_token(parser) else {
            return false;
        };
        if token.typ != TokenType::Key
            && token.typ != TokenType::Value
            && token.typ != TokenType::BlockEnd
        {
            parser.states.push(ParserState::BlockMappingValue);
            return yaml_parser_parse_node(parser, event, true, true);
        } else {
            parser.state = ParserState::BlockMappingValue;
            return yaml_parser_process_empty_scalar(parser, event, mark);
        }
    } else if token.typ == TokenType::BlockEnd {
        if !pop_state(parser) || pop_mark(parser).is_none() {
            return false;
        }
        *event = Event {
            typ: EventType::MappingEndEvent,
            start_mark: token.start_mark,
            end_mark: token.end_mark,
            ..Event::default()
        };
        yaml_parser_set_event_comments(parser, event);
        skip_token(parser);
        return true;
    }

    let Some(context_mark) = pop_mark(parser) else {
        return false;
    };
    yaml_parser_set_parser_error_context(
        parser,
        "while parsing a block mapping",
        context_mark,
        "did not find expected key",
        token.start_mark,
    )
}

fn yaml_parser_parse_block_mapping_value(parser: &mut Parser, event: &mut Event) -> bool {
    let Some(token) = peek_token(parser) else {
        return false;
    };
    if token.typ == TokenType::Value {
        let mark = token.end_mark;
        skip_token(parser);
        let Some(token) = peek_token(parser) else {
            return false;
        };
        if token.typ != TokenType::Key
            && token.typ != TokenType::Value
            && token.typ != TokenType::BlockEnd
        {
            parser.states.push(ParserState::BlockMappingKey);
            return yaml_parser_parse_node(parser, event, true, true);
        }
        parser.state = ParserState::BlockMappingKey;
        return yaml_parser_process_empty_scalar(parser, event, mark);
    }
    parser.state = ParserState::BlockMappingKey;
    yaml_parser_process_empty_scalar(parser, event, token.start_mark)
}

fn yaml_parser_parse_flow_sequence_entry(
    parser: &mut Parser,
    event: &mut Event,
    first: bool,
) -> bool {
    if first {
        let Some(token) = peek_token(parser) else {
            return false;
        };
        parser.marks.push(token.start_mark);
        skip_token(parser);
    }
    let Some(mut token) = peek_token(parser) else {
        return false;
    };
    if token.typ != TokenType::FlowSequenceEnd {
        if !first {
            if token.typ == TokenType::FlowEntry {
                skip_token(parser);
                let Some(next) = peek_token(parser) else {
                    return false;
                };
                token = next;
            } else {
                let Some(context_mark) = pop_mark(parser) else {
                    return false;
                };
                return yaml_parser_set_parser_error_context(
                    parser,
                    "while parsing a flow sequence",
                    context_mark,
                    "did not find expected ',' or ']'",
                    token.start_mark,
                );
            }
        }

        if token.typ == TokenType::Key {
            parser.state = ParserState::FlowSequenceEntryMappingKey;
            *event = Event {
                typ: EventType::MappingStartEvent,
                start_mark: token.start_mark,
                end_mark: token.end_mark,
                implicit: true,
                style: MappingStyle::FLOW.0,
                ..Event::default()
            };
            skip_token(parser);
            return true;
        } else if token.typ != TokenType::FlowSequenceEnd {
            parser.states.push(ParserState::FlowSequenceEntry);
            return yaml_parser_parse_node(parser, event, false, false);
        }
    }

    if !pop_state(parser) || pop_mark(parser).is_none() {
        return false;
    }

    *event = Event {
        typ: EventType::SequenceEndEvent,
        start_mark: token.start_mark,
        end_mark: token.end_mark,
        ..Event::default()
    };
    yaml_parser_set_event_comments(parser, event);

    skip_token(parser);
    true
}

fn yaml_parser_parse_flow_sequence_entry_mapping_key(
    parser: &mut Parser,
    event: &mut Event,
) -> bool {
    let Some(token) = peek_token(parser) else {
        return false;
    };
    if token.typ != TokenType::Value
        && token.typ != TokenType::FlowEntry
        && token.typ != TokenType::FlowSequenceEnd
    {
        parser
            .states
            .push(ParserState::FlowSequenceEntryMappingValue);
        return yaml_parser_parse_node(parser, event, false, false);
    }
    let mark = token.end_mark;
    skip_token(parser);
    parser.state = ParserState::FlowSequenceEntryMappingValue;
    yaml_parser_process_empty_scalar(parser, event, mark)
}

fn yaml_parser_parse_flow_sequence_entry_mapping_value(
    parser: &mut Parser,
    event: &mut Event,
) -> bool {
    let Some(token) = peek_token(parser) else {
        return false;
    };
    let mut empty_mark = token.start_mark;
    if token.typ == TokenType::Value {
        parser.stale_token = Some(StaleToken {
            slot: parser.tokens_head,
            frozen: None,
        });
        skip_token(parser);
        let next = peek_token(parser);
        let stale = parser.stale_token.take();
        let Some(next) = next else {
            return false;
        };
        if next.typ != TokenType::FlowEntry && next.typ != TokenType::FlowSequenceEnd {
            parser.states.push(ParserState::FlowSequenceEntryMappingEnd);
            return yaml_parser_parse_node(parser, event, false, false);
        }
        // Go shadows `token` above, so the empty value takes its mark from
        // the skipped VALUE token through a pointer into the queue's backing
        // array, which the peek may have compacted or replaced.
        empty_mark = match stale {
            Some(StaleToken {
                frozen: Some(mark), ..
            }) => mark,
            Some(StaleToken { slot, .. }) => parser
                .tokens
                .get(slot)
                .map(|t| t.start_mark)
                .unwrap_or_default(),
            None => empty_mark,
        };
    }
    parser.state = ParserState::FlowSequenceEntryMappingEnd;
    yaml_parser_process_empty_scalar(parser, event, empty_mark)
}

fn yaml_parser_parse_flow_sequence_entry_mapping_end(
    parser: &mut Parser,
    event: &mut Event,
) -> bool {
    let Some(token) = peek_token(parser) else {
        return false;
    };
    parser.state = ParserState::FlowSequenceEntry;
    *event = Event {
        typ: EventType::MappingEndEvent,
        start_mark: token.start_mark,
        end_mark: token.start_mark, // [Go] Shouldn't this be end_mark?
        ..Event::default()
    };
    true
}

fn yaml_parser_parse_flow_mapping_key(parser: &mut Parser, event: &mut Event, first: bool) -> bool {
    if first {
        // Go dereferences this token without a nil check.
        let Some(token) = peek_token(parser) else {
            return yaml_parser_set_internal_error(
                parser,
                ErrorType::ParserError,
                "invalid memory address or nil pointer dereference",
            );
        };
        parser.marks.push(token.start_mark);
        skip_token(parser);
    }

    let Some(mut token) = peek_token(parser) else {
        return false;
    };

    if token.typ != TokenType::FlowMappingEnd {
        if !first {
            if token.typ == TokenType::FlowEntry {
                skip_token(parser);
                let Some(next) = peek_token(parser) else {
                    return false;
                };
                token = next;
            } else {
                let Some(context_mark) = pop_mark(parser) else {
                    return false;
                };
                return yaml_parser_set_parser_error_context(
                    parser,
                    "while parsing a flow mapping",
                    context_mark,
                    "did not find expected ',' or '}'",
                    token.start_mark,
                );
            }
        }

        if token.typ == TokenType::Key {
            skip_token(parser);
            let Some(token) = peek_token(parser) else {
                return false;
            };
            if token.typ != TokenType::Value
                && token.typ != TokenType::FlowEntry
                && token.typ != TokenType::FlowMappingEnd
            {
                parser.states.push(ParserState::FlowMappingValue);
                return yaml_parser_parse_node(parser, event, false, false);
            } else {
                parser.state = ParserState::FlowMappingValue;
                return yaml_parser_process_empty_scalar(parser, event, token.start_mark);
            }
        } else if token.typ != TokenType::FlowMappingEnd {
            parser.states.push(ParserState::FlowMappingEmptyValue);
            return yaml_parser_parse_node(parser, event, false, false);
        }
    }

    if !pop_state(parser) || pop_mark(parser).is_none() {
        return false;
    }
    *event = Event {
        typ: EventType::MappingEndEvent,
        start_mark: token.start_mark,
        end_mark: token.end_mark,
        ..Event::default()
    };
    yaml_parser_set_event_comments(parser, event);
    skip_token(parser);
    true
}

fn yaml_parser_parse_flow_mapping_value(
    parser: &mut Parser,
    event: &mut Event,
    empty: bool,
) -> bool {
    let Some(mut token) = peek_token(parser) else {
        return false;
    };
    if empty {
        parser.state = ParserState::FlowMappingKey;
        return yaml_parser_process_empty_scalar(parser, event, token.start_mark);
    }
    if token.typ == TokenType::Value {
        skip_token(parser);
        let Some(next) = peek_token(parser) else {
            return false;
        };
        token = next;
        if token.typ != TokenType::FlowEntry && token.typ != TokenType::FlowMappingEnd {
            parser.states.push(ParserState::FlowMappingKey);
            return yaml_parser_parse_node(parser, event, false, false);
        }
    }
    parser.state = ParserState::FlowMappingKey;
    yaml_parser_process_empty_scalar(parser, event, token.start_mark)
}

fn yaml_parser_process_empty_scalar(_parser: &mut Parser, event: &mut Event, mark: Mark) -> bool {
    *event = Event {
        typ: EventType::ScalarEvent,
        start_mark: mark,
        end_mark: mark,
        implicit: true,
        style: ScalarStyle::PLAIN.0,
        ..Event::default()
    };
    true
}

const DEFAULT_TAG_DIRECTIVES: [(&[u8], &[u8]); 2] = [(b"!", b"!"), (b"!!", b"tag:yaml.org,2002:")];

fn yaml_parser_process_directives(
    parser: &mut Parser,
    version_directive_ref: Option<&mut Option<VersionDirective>>,
    tag_directives_ref: Option<&mut Vec<TagDirective>>,
) -> bool {
    let mut version_directive = None;
    let mut tag_directives = Vec::new();

    let Some(mut token) = peek_token(parser) else {
        return false;
    };

    while token.typ == TokenType::VersionDirective || token.typ == TokenType::TagDirective {
        if token.typ == TokenType::VersionDirective {
            if version_directive.is_some() {
                yaml_parser_set_parser_error(
                    parser,
                    "found duplicate %YAML directive",
                    token.start_mark,
                );
                return false;
            }
            if token.major != 1 || token.minor != 1 {
                yaml_parser_set_parser_error(
                    parser,
                    "found incompatible YAML document",
                    token.start_mark,
                );
                return false;
            }
            version_directive = Some(VersionDirective {
                major: token.major,
                minor: token.minor,
            });
        } else if token.typ == TokenType::TagDirective {
            let value = TagDirective {
                handle: token.value,
                prefix: token.prefix,
            };
            if !yaml_parser_append_tag_directive(parser, value.clone(), false, token.start_mark) {
                return false;
            }
            tag_directives.push(value);
        }

        skip_token(parser);
        let Some(next) = peek_token(parser) else {
            return false;
        };
        token = next;
    }

    for (handle, prefix) in DEFAULT_TAG_DIRECTIVES {
        let value = TagDirective {
            handle: handle.to_vec(),
            prefix: prefix.to_vec(),
        };
        if !yaml_parser_append_tag_directive(parser, value, true, token.start_mark) {
            return false;
        }
    }

    if let Some(r) = version_directive_ref {
        *r = version_directive;
    }
    if let Some(r) = tag_directives_ref {
        *r = tag_directives;
    }
    true
}

fn yaml_parser_append_tag_directive(
    parser: &mut Parser,
    value: TagDirective,
    allow_duplicates: bool,
    mark: Mark,
) -> bool {
    for directive in &parser.tag_directives {
        if value.handle == directive.handle {
            if allow_duplicates {
                return true;
            }
            return yaml_parser_set_parser_error(parser, "found duplicate %TAG directive", mark);
        }
    }
    parser.tag_directives.push(value);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Event types with scalar values (alias events carry their anchor), and
    /// the parser error if parsing stopped on one.
    fn parse_all(input: &[u8]) -> (Vec<(EventType, String)>, Option<Parser>) {
        let mut parser = Parser::new(input);
        let mut events = Vec::new();
        loop {
            let mut event = Event::default();
            if !parser.parse(&mut event) {
                return (events, Some(parser));
            }
            let text = match event.typ {
                EventType::AliasEvent => event.anchor.clone().unwrap_or_default(),
                _ => event.value.clone(),
            };
            events.push((event.typ, String::from_utf8_lossy(&text).into_owned()));
            if event.typ == EventType::StreamEndEvent {
                return (events, None);
            }
        }
    }

    fn values(input: &[u8]) -> Vec<String> {
        let (events, err) = parse_all(input);
        assert!(
            err.is_none(),
            "unexpected error: {:?}",
            err.map(|p| p.problem)
        );
        events
            .into_iter()
            .filter(|(t, _)| *t == EventType::ScalarEvent || *t == EventType::AliasEvent)
            .map(|(_, v)| v)
            .collect()
    }

    /// (error type, problem, context, problem line, problem column).
    fn error(input: &[u8]) -> (ErrorType, String, String, usize, usize) {
        let (_, err) = parse_all(input);
        let p = err.expect("expected a parse error");
        (
            p.error,
            p.problem,
            p.context,
            p.problem_mark.line,
            p.problem_mark.column,
        )
    }

    use EventType::*;

    #[test]
    fn block_mapping() {
        let (events, err) = parse_all(b"a: b\nc: d\n");
        assert!(err.is_none());
        let s = |v: &str| (ScalarEvent, v.to_string());
        let e = |t| (t, String::new());
        assert_eq!(
            events,
            vec![
                e(StreamStartEvent),
                e(DocumentStartEvent),
                e(MappingStartEvent),
                s("a"),
                s("b"),
                s("c"),
                s("d"),
                e(MappingEndEvent),
                e(DocumentEndEvent),
                e(StreamEndEvent),
            ]
        );
    }

    #[test]
    fn flow_sequence() {
        let mut parser = Parser::new(b"[a, 'b']\n");
        let mut event = Event::default();
        for _ in 0..3 {
            assert!(parser.parse(&mut event));
        }
        assert_eq!(event.typ, SequenceStartEvent);
        assert_eq!(event.sequence_style(), SequenceStyle::FLOW);
        assert_eq!(values(b"[a, 'b']\n"), ["a", "b"]);
    }

    #[test]
    fn anchor_and_alias() {
        let mut parser = Parser::new(b"a: &x 1\nb: *x\n");
        let mut event = Event::default();
        let mut anchors = Vec::new();
        while parser.parse(&mut event) && event.typ != StreamEndEvent {
            if event.typ == ScalarEvent || event.typ == AliasEvent {
                anchors.push((event.typ, event.anchor.clone()));
            }
        }
        assert_eq!(
            anchors,
            vec![
                (ScalarEvent, None),
                (ScalarEvent, Some(b"x".to_vec())),
                (ScalarEvent, None),
                (AliasEvent, Some(b"x".to_vec())),
            ]
        );
    }

    #[test]
    fn explicit_documents() {
        let mut parser = Parser::new(b"---\na\n...\n---\nb\n");
        let mut event = Event::default();
        let mut seen = Vec::new();
        while parser.parse(&mut event) && event.typ != StreamEndEvent {
            if event.typ == DocumentStartEvent || event.typ == DocumentEndEvent {
                seen.push((event.typ, event.implicit, event.start_mark.line));
            }
        }
        assert_eq!(
            seen,
            vec![
                (DocumentStartEvent, false, 0),
                (DocumentEndEvent, false, 2),
                (DocumentStartEvent, false, 3),
                (DocumentEndEvent, true, 5),
            ]
        );
    }

    #[test]
    fn flow_pair_without_value_takes_the_colon_mark() {
        let mut parser = Parser::new(b"[a: ]\n");
        let mut event = Event::default();
        let mut marks = Vec::new();
        while parser.parse(&mut event) && event.typ != StreamEndEvent {
            if event.typ == ScalarEvent {
                marks.push(event.start_mark.index);
            }
        }
        assert_eq!(marks, [1, 2]);
    }

    #[test]
    fn go_behaviours() {
        // Go scans `!a,` as the tag of `b`.
        assert_eq!(values(b"x: [!a, b]\n"), ["x", "b"]);
        assert_eq!(values(b"[a:b, http://x, a:]\n"), ["a:b", "http://x", "a:"]);
        assert_eq!(values(b"a: \xef\xbb\xbfb\n"), ["a", "\u{feff}b"]);
        assert_eq!(
            values(&[b"[".repeat(10000), b"]".repeat(10000)].concat()),
            Vec::<String>::new()
        );
    }

    #[test]
    fn go_errors() {
        let scanner = ErrorType::ScannerError;
        assert_eq!(
            error(b"x: \"\\/\"\n"),
            (
                scanner,
                "found unknown escape character".into(),
                "while parsing a quoted scalar".into(),
                0,
                4
            )
        );
        assert_eq!(
            error(b"projectName: \"\\"),
            (
                scanner,
                "found unknown escape character".into(),
                "while parsing a quoted scalar".into(),
                0,
                14
            )
        );
        assert_eq!(
            error(b"{a?b: 1}\n"),
            (
                ErrorType::ParserError,
                "did not find expected ',' or '}'".into(),
                "while parsing a flow mapping".into(),
                0,
                2
            )
        );
        assert_eq!(
            error(b"%YAML 1.2\nprojectName: x\n"),
            (
                scanner,
                "mapping values are not allowed in this context".into(),
                "".into(),
                1,
                11
            )
        );
        assert_eq!(
            error(&[b"[".repeat(10001), b"]".repeat(10001)].concat()),
            (
                scanner,
                "exceeded max depth of 10000".into(),
                "while increasing flow level".into(),
                0,
                10000
            )
        );
        assert_eq!(
            error(&[b"- ".repeat(10001), b"a\n".to_vec()].concat()),
            (
                scanner,
                "exceeded max depth of 10000".into(),
                "while increasing indent level".into(),
                0,
                20000
            )
        );
        assert_eq!(error(b"a: \xc3\x28\n").1, "invalid trailing UTF-8 octet");
    }

    #[test]
    fn go_token_queue_growth() {
        let mut caps = vec![0];
        while caps.len() < 26 {
            caps.push(go_append_cap(caps[caps.len() - 1]));
        }
        assert_eq!(
            caps[1..],
            [
                1, 2, 4, 8, 18, 37, 75, 151, 341, 625, 1024, 1479, 2048, 2787, 3697, 4835, 6257,
                8021, 10240, 13027, 16497, 20821, 26225, 32995, 41472
            ]
        );
    }

    #[test]
    fn every_prefix_terminates_without_panicking() {
        let inputs: &[&[u8]] = &[
            b"x: [!a, b]\n",
            b"x: \"\\/\"\n",
            b"[a:b, http://x, a:]\n",
            b"{a?b: 1}\n",
            b"a: \xef\xbb\xbfb\n",
            b"%YAML 1.2\nprojectName: x\n",
            b"%YAML 1.1\n%TAG !e! tag:e.com,2000:\n--- !e!x\na: !!str b\n...\n",
            b"projectName: \"\\",
            b"ignore: [!a[b]",
            b"\xff\xfea\x00:\x00 \x00b\x00\n\x00\x3d\xd8\x00\xde",
            b"\xfe\xff\x00a\x00:\x00 \x00b\x00\n",
            b"a: \xc3\x28\nb: \xff\n",
            b"a: b\r\nc:\r\n  - d\r\n",
            b"a:\tb\n\tc: d\n",
            b"# head\na: b # line\n\n# foot\nc: [d, # e\n  f]\n",
            b"- # The comment\n  - Some data\n- \n  # c\n  k: v\n",
            b"key: |2-\n   x\n\n  y\nfold: >+\n a\n\n b\n\n",
            b"'it''s' : \"\\x41\\u00e9\\U0001F600\\N\\_\\L\\P\\\n  z\"\n",
            b"? complex\n: value\n? [a, b]\n: {c: d}\n",
            b"[\ra:\r, b\r]\n[a: , ? b : c, d:]\n",
            b"&a [*a, &b {*b : x}]\n",
            b"a: 'x\n  y'\nb: c\n  d\n---\n--- e\n...\n",
            b"a: @b\nc: `d\n%x\n",
            b"\xe2\x80\xa8a: b\xc2\x85c: d\n",
            b"seq:\n  - a # one\n  # two\n  - b\n# end\n",
            b"{a: [b, {c: d}], e: f}\n",
        ];
        for input in inputs {
            for end in 0..=input.len() {
                let mut parser = Parser::new(&input[..end]);
                let mut event = Event::default();
                let mut finished = false;
                for _ in 0..10_000 {
                    if !parser.parse(&mut event) || event.typ == StreamEndEvent {
                        finished = true;
                        break;
                    }
                }
                assert!(finished, "no end of stream for {:?}", &input[..end]);
                assert!(
                    !parser.problem.starts_with("internal error"),
                    "{:?}",
                    &input[..end]
                );
            }
        }
    }
}
