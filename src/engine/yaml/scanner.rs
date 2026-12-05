//! The scanner: turns the decoded character buffer into tokens, and gathers
//! the comments that the parser attaches to events.
//!
//! Ported from gopkg.in/yaml.v3 v3.0.1 scannerc.go, itself a port of libyaml,
//! Copyright (c) 2006-2010 Kirill Simonov and Copyright (c) 2011-2019
//! Canonical Ltd, under the MIT License in LICENSE-yaml at the repository
//! root.
//!
//! Comments were pruned in the port. `// PORT:` marks each deliberate
//! departure from Go.

use super::parser::yaml_insert_token;
use super::reader::{yaml_parser_set_internal_error, yaml_parser_update_buffer};
use super::yamlh::{
    as_digit, as_hex, at, is_alpha, is_blank, is_blankz, is_bom, is_break, is_breakz, is_crlf,
    is_digit, is_hex, is_space, is_tab, is_z, width, Comment, ErrorType, Mark, Parser, ScalarStyle,
    SimpleKey, Token, TokenType,
};
use std::collections::HashMap;

/// Go's `int(mark.column)`, for comparisons with signed indents.
fn col(mark: Mark) -> isize {
    mark.column as isize
}

/// Go's `parser.buffer[parser.buffer_pos+k]`.
fn b(parser: &Parser, k: usize) -> u8 {
    at(parser.buf(), parser.buffer_pos + k)
}

fn last_token(parser: &Parser, back: usize) -> Option<&Token> {
    let i = parser.tokens_len.checked_sub(back)?;
    parser.tokens.get(i)
}

fn queue_len(parser: &Parser) -> usize {
    parser.tokens_len.saturating_sub(parser.tokens_head)
}

fn skip(parser: &mut Parser) {
    if !is_blank(parser.buf(), parser.buffer_pos) {
        parser.newlines = 0;
    }
    parser.mark.index += 1;
    parser.mark.column += 1;
    parser.unread -= 1;
    parser.buffer_pos += width(b(parser, 0));
}

fn skip_line(parser: &mut Parser) {
    if is_crlf(parser.buf(), parser.buffer_pos) {
        parser.mark.index += 2;
        parser.mark.column = 0;
        parser.mark.line += 1;
        parser.unread -= 2;
        parser.buffer_pos += 2;
        parser.newlines += 1;
    } else if is_break(parser.buf(), parser.buffer_pos) {
        parser.mark.index += 1;
        parser.mark.column = 0;
        parser.mark.line += 1;
        parser.unread -= 1;
        parser.buffer_pos += width(b(parser, 0));
        parser.newlines += 1;
    }
}

fn read(parser: &mut Parser, s: &mut Vec<u8>) {
    if !is_blank(parser.buf(), parser.buffer_pos) {
        parser.newlines = 0;
    }
    let mut w = width(b(parser, 0));
    if w == 0 {
        yaml_parser_set_internal_error(
            parser,
            ErrorType::ScannerError,
            "invalid character sequence",
        );
        w = 1;
    }
    let end = parser.buffer_pos + w;
    match parser.buf().get(parser.buffer_pos..end) {
        Some(bytes) => s.extend_from_slice(bytes),
        None => {
            yaml_parser_set_internal_error(
                parser,
                ErrorType::ScannerError,
                "slice bounds out of range",
            );
        }
    }
    parser.buffer_pos = end;
    parser.mark.index += 1;
    parser.mark.column += 1;
    parser.unread -= 1;
}

fn read_line(parser: &mut Parser, s: &mut Vec<u8>) {
    let (c0, c1, c2) = (b(parser, 0), b(parser, 1), b(parser, 2));
    if c0 == b'\r' && c1 == b'\n' {
        s.push(b'\n');
        parser.buffer_pos += 2;
        parser.mark.index += 1;
        parser.unread -= 1;
    } else if c0 == b'\r' || c0 == b'\n' {
        s.push(b'\n');
        parser.buffer_pos += 1;
    } else if c0 == 0xC2 && c1 == 0x85 {
        s.push(b'\n');
        parser.buffer_pos += 2;
    } else if c0 == 0xE2 && c1 == 0x80 && (c2 == 0xA8 || c2 == 0xA9) {
        s.extend_from_slice(&[c0, c1, c2]);
        parser.buffer_pos += 3;
    } else {
        return;
    }
    parser.mark.index += 1;
    parser.mark.column = 0;
    parser.mark.line += 1;
    parser.unread -= 1;
    parser.newlines += 1;
}

fn yaml_parser_set_scanner_error(
    parser: &mut Parser,
    context: &str,
    context_mark: Mark,
    problem: &str,
) -> bool {
    parser.error = ErrorType::ScannerError;
    parser.context = context.to_string();
    parser.context_mark = context_mark;
    parser.problem = problem.to_string();
    parser.problem_mark = parser.mark;
    false
}

fn yaml_parser_set_scanner_tag_error(
    parser: &mut Parser,
    directive: bool,
    context_mark: Mark,
    problem: &str,
) -> bool {
    let context = if directive {
        "while parsing a %TAG directive"
    } else {
        "while parsing a tag"
    };
    yaml_parser_set_scanner_error(parser, context, context_mark, problem)
}

pub(super) fn yaml_parser_fetch_more_tokens(parser: &mut Parser) -> bool {
    loop {
        // [Go] The comment parsing logic requires a lookahead of two tokens
        // so that foot comments may be parsed in time of associating them
        // with the tokens that are parsed before them, and also for line
        // comments to be transformed into head comments in some edge cases.
        if parser.tokens_head + 2 < parser.tokens_len {
            let Some(&head_tok_idx) = parser.simple_keys_by_tok.get(&parser.tokens_parsed) else {
                break;
            };
            let (valid, ok) = yaml_simple_key_is_valid(parser, head_tok_idx);
            if !ok {
                return false;
            } else if !valid {
                break;
            }
        }
        if !yaml_parser_fetch_next_token(parser) {
            return false;
        }
    }

    parser.token_available = true;
    true
}

fn yaml_parser_fetch_next_token(parser: &mut Parser) -> bool {
    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }

    if !parser.stream_start_produced {
        return yaml_parser_fetch_stream_start(parser);
    }

    let scan_mark = parser.mark;

    if !yaml_parser_scan_to_next_token(parser) {
        return false;
    }

    // [Go] While unrolling indents, transform the head comments of prior
    // indentation levels observed after scan_start into foot comments at
    // the respective indexes.

    if !yaml_parser_unroll_indent(parser, col(parser.mark), scan_mark) {
        return false;
    }

    // Ensure that the buffer contains at least 4 characters.  4 is the length
    // of the longest indicators ('--- ' and '... ').
    if parser.unread < 4 && !yaml_parser_update_buffer(parser, 4) {
        return false;
    }

    let pos = parser.buffer_pos;

    if is_z(parser.buf(), pos) {
        return yaml_parser_fetch_stream_end(parser);
    }

    if parser.mark.column == 0 && b(parser, 0) == b'%' {
        return yaml_parser_fetch_directive(parser);
    }

    if parser.mark.column == 0
        && b(parser, 0) == b'-'
        && b(parser, 1) == b'-'
        && b(parser, 2) == b'-'
        && is_blankz(parser.buf(), pos + 3)
    {
        return yaml_parser_fetch_document_indicator(parser, TokenType::DocumentStart);
    }

    if parser.mark.column == 0
        && b(parser, 0) == b'.'
        && b(parser, 1) == b'.'
        && b(parser, 2) == b'.'
        && is_blankz(parser.buf(), pos + 3)
    {
        return yaml_parser_fetch_document_indicator(parser, TokenType::DocumentEnd);
    }

    let c = b(parser, 0);
    let mut comment_mark = parser.mark;
    if parser.tokens_len > 0
        && (parser.flow_level == 0 && c == b':' || parser.flow_level > 0 && c == b',')
    {
        if let Some(token) = last_token(parser, 1) {
            comment_mark = token.start_mark;
        }
    }

    // PORT: Go runs the line comment scan below in a defer, after any of these
    // fetchers succeeds.
    let ok = 'fetch: {
        if c == b'[' {
            break 'fetch yaml_parser_fetch_flow_collection_start(
                parser,
                TokenType::FlowSequenceStart,
            );
        }

        if c == b'{' {
            break 'fetch yaml_parser_fetch_flow_collection_start(
                parser,
                TokenType::FlowMappingStart,
            );
        }

        if c == b']' {
            break 'fetch yaml_parser_fetch_flow_collection_end(parser, TokenType::FlowSequenceEnd);
        }

        if c == b'}' {
            break 'fetch yaml_parser_fetch_flow_collection_end(parser, TokenType::FlowMappingEnd);
        }

        if c == b',' {
            break 'fetch yaml_parser_fetch_flow_entry(parser);
        }

        if c == b'-' && is_blankz(parser.buf(), pos + 1) {
            break 'fetch yaml_parser_fetch_block_entry(parser);
        }

        if c == b'?' && (parser.flow_level > 0 || is_blankz(parser.buf(), pos + 1)) {
            break 'fetch yaml_parser_fetch_key(parser);
        }

        if c == b':' && (parser.flow_level > 0 || is_blankz(parser.buf(), pos + 1)) {
            break 'fetch yaml_parser_fetch_value(parser);
        }

        if c == b'*' {
            break 'fetch yaml_parser_fetch_anchor(parser, TokenType::Alias);
        }

        if c == b'&' {
            break 'fetch yaml_parser_fetch_anchor(parser, TokenType::Anchor);
        }

        if c == b'!' {
            break 'fetch yaml_parser_fetch_tag(parser);
        }

        if c == b'|' && parser.flow_level == 0 {
            break 'fetch yaml_parser_fetch_block_scalar(parser, true);
        }

        if c == b'>' && parser.flow_level == 0 {
            break 'fetch yaml_parser_fetch_block_scalar(parser, false);
        }

        if c == b'\'' {
            break 'fetch yaml_parser_fetch_flow_scalar(parser, true);
        }

        if c == b'"' {
            break 'fetch yaml_parser_fetch_flow_scalar(parser, false);
        }

        // Is it a plain scalar?
        //
        // A plain scalar may start with any non-blank characters except
        //
        //      '-', '?', ':', ',', '[', ']', '{', '}',
        //      '#', '&', '*', '!', '|', '>', '\'', '\"',
        //      '%', '@', '`'.
        //
        // In the block context (and, for the '-' indicator, in the flow context
        // too), it may also start with the characters
        //
        //      '-', '?', ':'
        //
        // if it is followed by a non-space character.
        //
        // The last rule is more restrictive than the specification requires.
        if !(is_blankz(parser.buf(), pos)
            || matches!(
                c,
                b'-' | b'?'
                    | b':'
                    | b','
                    | b'['
                    | b']'
                    | b'{'
                    | b'}'
                    | b'#'
                    | b'&'
                    | b'*'
                    | b'!'
                    | b'|'
                    | b'>'
                    | b'\''
                    | b'"'
                    | b'%'
                    | b'@'
                    | b'`'
            ))
            || (c == b'-' && !is_blank(parser.buf(), pos + 1))
            || (parser.flow_level == 0
                && (c == b'?' || c == b':')
                && !is_blankz(parser.buf(), pos + 1))
        {
            break 'fetch yaml_parser_fetch_plain_scalar(parser);
        }

        yaml_parser_set_scanner_error(
            parser,
            "while scanning for the next token",
            parser.mark,
            "found character that cannot start any token",
        )
    };
    if !ok {
        return false;
    }
    if last_token(parser, 1).is_some_and(|t| t.typ == TokenType::BlockEntry) {
        // Sequence indicators alone have no line comments. It becomes
        // a head comment for whatever follows.
        return true;
    }
    yaml_parser_scan_line_comment(parser, comment_mark)
}

/// Go's `yaml_simple_key_is_valid(parser, &parser.simple_keys[i])`, returning
/// (valid, ok).
fn yaml_simple_key_is_valid(parser: &mut Parser, i: usize) -> (bool, bool) {
    let Some(simple_key) = parser.simple_keys.get(i).copied() else {
        return (
            false,
            yaml_parser_set_internal_error(parser, ErrorType::ScannerError, "index out of range"),
        );
    };
    if !simple_key.possible {
        return (false, true);
    }

    // The 1.2 specification says:
    //
    //     "If the ? indicator is omitted, parsing needs to see past the
    //     implicit key to recognize it as such. To limit the amount of
    //     lookahead required, the “:” indicator must appear at most 1024
    //     Unicode characters beyond the start of the key. In addition, the key
    //     is restricted to a single line."
    //
    if simple_key.mark.line < parser.mark.line || simple_key.mark.index + 1024 < parser.mark.index {
        if simple_key.required {
            return (
                false,
                yaml_parser_set_scanner_error(
                    parser,
                    "while scanning a simple key",
                    simple_key.mark,
                    "could not find expected ':'",
                ),
            );
        }
        if let Some(key) = parser.simple_keys.get_mut(i) {
            key.possible = false;
        }
        return (false, true);
    }
    (true, true)
}

fn yaml_parser_save_simple_key(parser: &mut Parser) -> bool {
    // A simple key is required at the current position if the scanner is in
    // the block context and the current column coincides with the indentation
    // level.

    let required = parser.flow_level == 0 && parser.indent == col(parser.mark);

    if parser.simple_key_allowed {
        let simple_key = SimpleKey {
            possible: true,
            required,
            token_number: parser.tokens_parsed + queue_len(parser),
            mark: parser.mark,
        };

        if !yaml_parser_remove_simple_key(parser) {
            return false;
        }
        let i = parser.simple_keys.len() - 1;
        parser.simple_keys[i] = simple_key;
        parser.simple_keys_by_tok.insert(simple_key.token_number, i);
    }
    true
}

fn yaml_parser_remove_simple_key(parser: &mut Parser) -> bool {
    let Some(key) = parser.simple_keys.last_mut() else {
        return yaml_parser_set_internal_error(
            parser,
            ErrorType::ScannerError,
            "index out of range",
        );
    };
    if key.possible {
        if key.required {
            let mark = key.mark;
            return yaml_parser_set_scanner_error(
                parser,
                "while scanning a simple key",
                mark,
                "could not find expected ':'",
            );
        }
        key.possible = false;
        let token_number = key.token_number;
        parser.simple_keys_by_tok.remove(&token_number);
    }
    true
}

const MAX_FLOW_LEVEL: isize = 10000;

fn yaml_parser_increase_flow_level(parser: &mut Parser) -> bool {
    parser.simple_keys.push(SimpleKey {
        possible: false,
        required: false,
        token_number: parser.tokens_parsed + queue_len(parser),
        mark: parser.mark,
    });

    parser.flow_level += 1;
    if parser.flow_level > MAX_FLOW_LEVEL {
        let mark = parser.mark;
        return yaml_parser_set_scanner_error(
            parser,
            "while increasing flow level",
            mark,
            &format!("exceeded max depth of {MAX_FLOW_LEVEL}"),
        );
    }
    true
}

fn yaml_parser_decrease_flow_level(parser: &mut Parser) -> bool {
    if parser.flow_level > 0 {
        parser.flow_level -= 1;
        let Some(key) = parser.simple_keys.pop() else {
            return yaml_parser_set_internal_error(
                parser,
                ErrorType::ScannerError,
                "index out of range",
            );
        };
        parser.simple_keys_by_tok.remove(&key.token_number);
    }
    true
}

const MAX_INDENTS: usize = 10000;

fn yaml_parser_roll_indent(
    parser: &mut Parser,
    column: isize,
    number: isize,
    typ: TokenType,
    mark: Mark,
) -> bool {
    if parser.flow_level > 0 {
        return true;
    }

    if parser.indent < column {
        parser.indents.push(parser.indent);
        parser.indent = column;
        if parser.indents.len() > MAX_INDENTS {
            let Some(key_mark) = parser.simple_keys.last().map(|k| k.mark) else {
                return yaml_parser_set_internal_error(
                    parser,
                    ErrorType::ScannerError,
                    "index out of range",
                );
            };
            return yaml_parser_set_scanner_error(
                parser,
                "while increasing indent level",
                key_mark,
                &format!("exceeded max depth of {MAX_INDENTS}"),
            );
        }

        let token = Token {
            typ,
            start_mark: mark,
            end_mark: mark,
            ..Token::default()
        };
        let mut number = number;
        if number > -1 {
            number -= parser.tokens_parsed as isize;
        }
        if !yaml_insert_token(parser, number, token) {
            return false;
        }
    }
    true
}

fn yaml_parser_unroll_indent(parser: &mut Parser, column: isize, scan_mark: Mark) -> bool {
    if parser.flow_level > 0 {
        return true;
    }

    // Go's index goes to -1 here only before any indent was rolled, when the
    // loop below cannot run.
    let mut block_mark = scan_mark;
    block_mark.index = block_mark.index.saturating_sub(1);

    // PORT: Go searches the recent comments again for each level it closes,
    // which is levels times comments; the search gives the same comments
    // every time, so this indexes them by column once.
    let mut recent: Option<HashMap<isize, Mark>> = None;
    while parser.indent > column {
        // [Go] Reposition the end token before potential following
        //      foot comments of parent blocks. For that, search
        //      backwards for recent comments that were at the same
        //      indent as the block that is ending now.
        let newest_end = parser.comments.last().map(|c| c.end_mark.index);
        if newest_end.is_some_and(|end| end >= block_mark.index) {
            let recent = recent.get_or_insert_with(|| recent_comments_by_column(&parser.comments));
            if let Some(&mark) = recent.get(&(parser.indent + 1)) {
                block_mark = mark;
            }
        }

        let token = Token {
            typ: TokenType::BlockEnd,
            start_mark: block_mark,
            end_mark: block_mark,
            ..Token::default()
        };
        yaml_insert_token(parser, -1, token);

        let Some(indent) = parser.indents.pop() else {
            return yaml_parser_set_internal_error(
                parser,
                ErrorType::ScannerError,
                "index out of range",
            );
        };
        parser.indent = indent;
    }
    true
}

/// The start of the oldest comment at each column in the newest run of
/// comments with nothing between them. The caller has checked that the
/// newest comment ends within the current scan.
fn recent_comments_by_column(comments: &[Comment]) -> HashMap<isize, Mark> {
    let mut by_column = HashMap::new();
    let mut stop_index = 0;
    for comment in comments.iter().rev() {
        if comment.end_mark.index < stop_index {
            break;
        }
        by_column.insert(col(comment.start_mark), comment.start_mark);
        // [Go] While the end of the former comment matches with
        //      the start of the following one, we know there's
        //      nothing in between and scanning is still safe.
        stop_index = comment.scan_mark.index;
    }
    by_column
}

fn yaml_parser_fetch_stream_start(parser: &mut Parser) -> bool {
    parser.indent = -1;

    parser.simple_keys.push(SimpleKey::default());

    parser.simple_keys_by_tok.clear();

    parser.simple_key_allowed = true;

    parser.stream_start_produced = true;

    let token = Token {
        typ: TokenType::StreamStart,
        start_mark: parser.mark,
        end_mark: parser.mark,
        ..Token::default()
    };
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_stream_end(parser: &mut Parser) -> bool {
    if parser.mark.column != 0 {
        parser.mark.column = 0;
        parser.mark.line += 1;
    }

    if !yaml_parser_unroll_indent(parser, -1, parser.mark) {
        return false;
    }

    if !yaml_parser_remove_simple_key(parser) {
        return false;
    }

    parser.simple_key_allowed = false;

    let token = Token {
        typ: TokenType::StreamEnd,
        start_mark: parser.mark,
        end_mark: parser.mark,
        ..Token::default()
    };
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_directive(parser: &mut Parser) -> bool {
    if !yaml_parser_unroll_indent(parser, -1, parser.mark) {
        return false;
    }

    if !yaml_parser_remove_simple_key(parser) {
        return false;
    }

    parser.simple_key_allowed = false;

    let mut token = Token::default();
    if !yaml_parser_scan_directive(parser, &mut token) {
        return false;
    }
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_document_indicator(parser: &mut Parser, typ: TokenType) -> bool {
    if !yaml_parser_unroll_indent(parser, -1, parser.mark) {
        return false;
    }

    if !yaml_parser_remove_simple_key(parser) {
        return false;
    }

    parser.simple_key_allowed = false;

    let start_mark = parser.mark;

    skip(parser);
    skip(parser);
    skip(parser);

    let end_mark = parser.mark;

    let token = Token {
        typ,
        start_mark,
        end_mark,
        ..Token::default()
    };
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_flow_collection_start(parser: &mut Parser, typ: TokenType) -> bool {
    if !yaml_parser_save_simple_key(parser) {
        return false;
    }

    if !yaml_parser_increase_flow_level(parser) {
        return false;
    }

    parser.simple_key_allowed = true;

    let start_mark = parser.mark;
    skip(parser);
    let end_mark = parser.mark;

    let token = Token {
        typ,
        start_mark,
        end_mark,
        ..Token::default()
    };
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_flow_collection_end(parser: &mut Parser, typ: TokenType) -> bool {
    if !yaml_parser_remove_simple_key(parser) {
        return false;
    }

    if !yaml_parser_decrease_flow_level(parser) {
        return false;
    }

    parser.simple_key_allowed = false;

    let start_mark = parser.mark;
    skip(parser);
    let end_mark = parser.mark;

    let token = Token {
        typ,
        start_mark,
        end_mark,
        ..Token::default()
    };
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_flow_entry(parser: &mut Parser) -> bool {
    if !yaml_parser_remove_simple_key(parser) {
        return false;
    }

    parser.simple_key_allowed = true;

    let start_mark = parser.mark;
    skip(parser);
    let end_mark = parser.mark;

    let token = Token {
        typ: TokenType::FlowEntry,
        start_mark,
        end_mark,
        ..Token::default()
    };
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_block_entry(parser: &mut Parser) -> bool {
    if parser.flow_level == 0 {
        if !parser.simple_key_allowed {
            return yaml_parser_set_scanner_error(
                parser,
                "",
                parser.mark,
                "block sequence entries are not allowed in this context",
            );
        }
        if !yaml_parser_roll_indent(
            parser,
            col(parser.mark),
            -1,
            TokenType::BlockSequenceStart,
            parser.mark,
        ) {
            return false;
        }
    } else {
        // It is an error for the '-' indicator to occur in the flow context,
        // but we let the Parser detect and report about it because the Parser
        // is able to point to the context.
    }

    if !yaml_parser_remove_simple_key(parser) {
        return false;
    }

    parser.simple_key_allowed = true;

    let start_mark = parser.mark;
    skip(parser);
    let end_mark = parser.mark;

    let token = Token {
        typ: TokenType::BlockEntry,
        start_mark,
        end_mark,
        ..Token::default()
    };
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_key(parser: &mut Parser) -> bool {
    if parser.flow_level == 0 {
        if !parser.simple_key_allowed {
            return yaml_parser_set_scanner_error(
                parser,
                "",
                parser.mark,
                "mapping keys are not allowed in this context",
            );
        }
        if !yaml_parser_roll_indent(
            parser,
            col(parser.mark),
            -1,
            TokenType::BlockMappingStart,
            parser.mark,
        ) {
            return false;
        }
    }

    if !yaml_parser_remove_simple_key(parser) {
        return false;
    }

    parser.simple_key_allowed = parser.flow_level == 0;

    let start_mark = parser.mark;
    skip(parser);
    let end_mark = parser.mark;

    let token = Token {
        typ: TokenType::Key,
        start_mark,
        end_mark,
        ..Token::default()
    };
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_value(parser: &mut Parser) -> bool {
    let Some(i) = parser.simple_keys.len().checked_sub(1) else {
        return yaml_parser_set_internal_error(
            parser,
            ErrorType::ScannerError,
            "index out of range",
        );
    };

    let (valid, ok) = yaml_simple_key_is_valid(parser, i);
    if !ok {
        return false;
    } else if valid {
        let simple_key = parser.simple_keys[i];

        let token = Token {
            typ: TokenType::Key,
            start_mark: simple_key.mark,
            end_mark: simple_key.mark,
            ..Token::default()
        };
        let pos = simple_key.token_number as isize - parser.tokens_parsed as isize;
        if !yaml_insert_token(parser, pos, token) {
            return false;
        }

        if !yaml_parser_roll_indent(
            parser,
            col(simple_key.mark),
            simple_key.token_number as isize,
            TokenType::BlockMappingStart,
            simple_key.mark,
        ) {
            return false;
        }

        parser.simple_keys[i].possible = false;
        parser.simple_keys_by_tok.remove(&simple_key.token_number);

        parser.simple_key_allowed = false;
    } else {
        if parser.flow_level == 0 {
            if !parser.simple_key_allowed {
                return yaml_parser_set_scanner_error(
                    parser,
                    "",
                    parser.mark,
                    "mapping values are not allowed in this context",
                );
            }

            if !yaml_parser_roll_indent(
                parser,
                col(parser.mark),
                -1,
                TokenType::BlockMappingStart,
                parser.mark,
            ) {
                return false;
            }
        }

        parser.simple_key_allowed = parser.flow_level == 0;
    }

    let start_mark = parser.mark;
    skip(parser);
    let end_mark = parser.mark;

    let token = Token {
        typ: TokenType::Value,
        start_mark,
        end_mark,
        ..Token::default()
    };
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_anchor(parser: &mut Parser, typ: TokenType) -> bool {
    if !yaml_parser_save_simple_key(parser) {
        return false;
    }

    parser.simple_key_allowed = false;

    let mut token = Token::default();
    if !yaml_parser_scan_anchor(parser, &mut token, typ) {
        return false;
    }
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_tag(parser: &mut Parser) -> bool {
    if !yaml_parser_save_simple_key(parser) {
        return false;
    }

    parser.simple_key_allowed = false;

    let mut token = Token::default();
    if !yaml_parser_scan_tag(parser, &mut token) {
        return false;
    }
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_block_scalar(parser: &mut Parser, literal: bool) -> bool {
    if !yaml_parser_remove_simple_key(parser) {
        return false;
    }

    parser.simple_key_allowed = true;

    let mut token = Token::default();
    if !yaml_parser_scan_block_scalar(parser, &mut token, literal) {
        return false;
    }
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_flow_scalar(parser: &mut Parser, single: bool) -> bool {
    if !yaml_parser_save_simple_key(parser) {
        return false;
    }

    parser.simple_key_allowed = false;

    let mut token = Token::default();
    if !yaml_parser_scan_flow_scalar(parser, &mut token, single) {
        return false;
    }
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_fetch_plain_scalar(parser: &mut Parser) -> bool {
    if !yaml_parser_save_simple_key(parser) {
        return false;
    }

    parser.simple_key_allowed = false;

    let mut token = Token::default();
    if !yaml_parser_scan_plain_scalar(parser, &mut token) {
        return false;
    }
    yaml_insert_token(parser, -1, token);
    true
}

fn yaml_parser_scan_to_next_token(parser: &mut Parser) -> bool {
    let scan_mark = parser.mark;

    loop {
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
        if parser.mark.column == 0 && is_bom(parser.buf(), parser.buffer_pos) {
            skip(parser);
        }

        // Eat whitespaces.
        // Tabs are allowed:
        //  - in the flow context
        //  - in the block context, but not at the beginning of the line or
        //  after '-', '?', or ':' (complex value).
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }

        while b(parser, 0) == b' '
            || ((parser.flow_level > 0 || !parser.simple_key_allowed) && b(parser, 0) == b'\t')
        {
            skip(parser);
            if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
                return false;
            }
        }

        // Check if we just had a line comment under a sequence entry that
        // looks more like a header to the following content. Similar to this:
        //
        // - # The comment
        //   - Some data
        //
        // If so, transform the line comment to a head comment and reposition.
        if !parser.comments.is_empty() && parser.tokens_len > 1 {
            let type_a = last_token(parser, 2).map(|t| t.typ);
            let type_b = last_token(parser, 1).map(|t| t.typ);
            let at_break = is_break(parser.buf(), parser.buffer_pos);
            let mark = parser.mark;
            if let Some(comment) = parser.comments.last_mut() {
                if type_a == Some(TokenType::BlockSequenceStart)
                    && type_b == Some(TokenType::BlockEntry)
                    && !comment.line.is_empty()
                    && !at_break
                {
                    // If it was in the prior line, reposition so it becomes a
                    // header of the follow up token. Otherwise, keep it in place
                    // so it becomes a header of the former.
                    comment.head = std::mem::take(&mut comment.line);
                    if comment.start_mark.line + 1 == mark.line {
                        comment.token_mark = mark;
                    }
                }
            }
        }

        if b(parser, 0) == b'#' && !yaml_parser_scan_comments(parser, scan_mark) {
            return false;
        }

        if is_break(parser.buf(), parser.buffer_pos) {
            if parser.unread < 2 && !yaml_parser_update_buffer(parser, 2) {
                return false;
            }
            skip_line(parser);

            if parser.flow_level == 0 {
                parser.simple_key_allowed = true;
            }
        } else {
            break; // We have found a token.
        }
    }

    true
}

fn yaml_parser_scan_directive(parser: &mut Parser, token: &mut Token) -> bool {
    let start_mark = parser.mark;
    skip(parser);

    let mut name = Vec::new();
    if !yaml_parser_scan_directive_name(parser, start_mark, &mut name) {
        return false;
    }

    if name == b"YAML" {
        let (mut major, mut minor) = (0i8, 0i8);
        if !yaml_parser_scan_version_directive_value(parser, start_mark, &mut major, &mut minor) {
            return false;
        }
        let end_mark = parser.mark;

        *token = Token {
            typ: TokenType::VersionDirective,
            start_mark,
            end_mark,
            major,
            minor,
            ..Token::default()
        };
    } else if name == b"TAG" {
        let (mut handle, mut prefix) = (Vec::new(), Vec::new());
        if !yaml_parser_scan_tag_directive_value(parser, start_mark, &mut handle, &mut prefix) {
            return false;
        }
        let end_mark = parser.mark;

        *token = Token {
            typ: TokenType::TagDirective,
            start_mark,
            end_mark,
            value: handle,
            prefix,
            ..Token::default()
        };
    } else {
        yaml_parser_set_scanner_error(
            parser,
            "while scanning a directive",
            start_mark,
            "found unknown directive name",
        );
        return false;
    }

    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }

    while is_blank(parser.buf(), parser.buffer_pos) {
        skip(parser);
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
    }

    if b(parser, 0) == b'#' {
        // [Go] Discard this inline comment for the time being.
        while !is_breakz(parser.buf(), parser.buffer_pos) {
            skip(parser);
            if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
                return false;
            }
        }
    }

    if !is_breakz(parser.buf(), parser.buffer_pos) {
        yaml_parser_set_scanner_error(
            parser,
            "while scanning a directive",
            start_mark,
            "did not find expected comment or line break",
        );
        return false;
    }

    if is_break(parser.buf(), parser.buffer_pos) {
        if parser.unread < 2 && !yaml_parser_update_buffer(parser, 2) {
            return false;
        }
        skip_line(parser);
    }

    true
}

fn yaml_parser_scan_directive_name(
    parser: &mut Parser,
    start_mark: Mark,
    name: &mut Vec<u8>,
) -> bool {
    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }

    let mut s = Vec::new();
    while is_alpha(parser.buf(), parser.buffer_pos) {
        read(parser, &mut s);
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
    }

    if s.is_empty() {
        yaml_parser_set_scanner_error(
            parser,
            "while scanning a directive",
            start_mark,
            "could not find expected directive name",
        );
        return false;
    }

    if !is_blankz(parser.buf(), parser.buffer_pos) {
        yaml_parser_set_scanner_error(
            parser,
            "while scanning a directive",
            start_mark,
            "found unexpected non-alphabetical character",
        );
        return false;
    }
    *name = s;
    true
}

fn yaml_parser_scan_version_directive_value(
    parser: &mut Parser,
    start_mark: Mark,
    major: &mut i8,
    minor: &mut i8,
) -> bool {
    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }
    while is_blank(parser.buf(), parser.buffer_pos) {
        skip(parser);
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
    }

    if !yaml_parser_scan_version_directive_number(parser, start_mark, major) {
        return false;
    }

    if b(parser, 0) != b'.' {
        return yaml_parser_set_scanner_error(
            parser,
            "while scanning a %YAML directive",
            start_mark,
            "did not find expected digit or '.' character",
        );
    }

    skip(parser);

    yaml_parser_scan_version_directive_number(parser, start_mark, minor)
}

const MAX_NUMBER_LENGTH: i8 = 2;

fn yaml_parser_scan_version_directive_number(
    parser: &mut Parser,
    start_mark: Mark,
    number: &mut i8,
) -> bool {
    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }
    let (mut value, mut length) = (0i8, 0i8);
    while is_digit(parser.buf(), parser.buffer_pos) {
        length += 1;
        if length > MAX_NUMBER_LENGTH {
            return yaml_parser_set_scanner_error(
                parser,
                "while scanning a %YAML directive",
                start_mark,
                "found extremely long version number",
            );
        }
        value = value
            .wrapping_mul(10)
            .wrapping_add(as_digit(parser.buf(), parser.buffer_pos) as i8);
        skip(parser);
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
    }

    if length == 0 {
        return yaml_parser_set_scanner_error(
            parser,
            "while scanning a %YAML directive",
            start_mark,
            "did not find expected version number",
        );
    }
    *number = value;
    true
}

fn yaml_parser_scan_tag_directive_value(
    parser: &mut Parser,
    start_mark: Mark,
    handle: &mut Vec<u8>,
    prefix: &mut Vec<u8>,
) -> bool {
    let (mut handle_value, mut prefix_value) = (Vec::new(), Vec::new());

    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }

    while is_blank(parser.buf(), parser.buffer_pos) {
        skip(parser);
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
    }

    if !yaml_parser_scan_tag_handle(parser, true, start_mark, &mut handle_value) {
        return false;
    }

    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }
    if !is_blank(parser.buf(), parser.buffer_pos) {
        yaml_parser_set_scanner_error(
            parser,
            "while scanning a %TAG directive",
            start_mark,
            "did not find expected whitespace",
        );
        return false;
    }

    while is_blank(parser.buf(), parser.buffer_pos) {
        skip(parser);
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
    }

    if !yaml_parser_scan_tag_uri(parser, true, &[], start_mark, &mut prefix_value) {
        return false;
    }

    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }
    if !is_blankz(parser.buf(), parser.buffer_pos) {
        yaml_parser_set_scanner_error(
            parser,
            "while scanning a %TAG directive",
            start_mark,
            "did not find expected whitespace or line break",
        );
        return false;
    }

    *handle = handle_value;
    *prefix = prefix_value;
    true
}

fn yaml_parser_scan_anchor(parser: &mut Parser, token: &mut Token, typ: TokenType) -> bool {
    let mut s = Vec::new();

    let start_mark = parser.mark;
    skip(parser);

    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }

    while is_alpha(parser.buf(), parser.buffer_pos) {
        read(parser, &mut s);
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
    }

    let end_mark = parser.mark;

    if s.is_empty()
        || !(is_blankz(parser.buf(), parser.buffer_pos)
            || matches!(
                b(parser, 0),
                b'?' | b':' | b',' | b']' | b'}' | b'%' | b'@' | b'`'
            ))
    {
        let context = if typ == TokenType::Anchor {
            "while scanning an anchor"
        } else {
            "while scanning an alias"
        };
        yaml_parser_set_scanner_error(
            parser,
            context,
            start_mark,
            "did not find expected alphabetic or numeric character",
        );
        return false;
    }

    *token = Token {
        typ,
        start_mark,
        end_mark,
        value: s,
        ..Token::default()
    };

    true
}

fn yaml_parser_scan_tag(parser: &mut Parser, token: &mut Token) -> bool {
    let (mut handle, mut suffix) = (Vec::new(), Vec::new());

    let start_mark = parser.mark;

    if parser.unread < 2 && !yaml_parser_update_buffer(parser, 2) {
        return false;
    }

    if b(parser, 1) == b'<' {
        skip(parser);
        skip(parser);

        if !yaml_parser_scan_tag_uri(parser, false, &[], start_mark, &mut suffix) {
            return false;
        }

        if b(parser, 0) != b'>' {
            yaml_parser_set_scanner_error(
                parser,
                "while scanning a tag",
                start_mark,
                "did not find the expected '>'",
            );
            return false;
        }

        skip(parser);
    } else {
        if !yaml_parser_scan_tag_handle(parser, false, start_mark, &mut handle) {
            return false;
        }

        if handle.first() == Some(&b'!') && handle.len() > 1 && handle.last() == Some(&b'!') {
            if !yaml_parser_scan_tag_uri(parser, false, &[], start_mark, &mut suffix) {
                return false;
            }
        } else {
            if !yaml_parser_scan_tag_uri(parser, false, &handle, start_mark, &mut suffix) {
                return false;
            }

            handle = vec![b'!'];

            if suffix.is_empty() {
                std::mem::swap(&mut handle, &mut suffix);
            }
        }
    }

    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }
    if !is_blankz(parser.buf(), parser.buffer_pos) {
        yaml_parser_set_scanner_error(
            parser,
            "while scanning a tag",
            start_mark,
            "did not find expected whitespace or line break",
        );
        return false;
    }

    let end_mark = parser.mark;

    *token = Token {
        typ: TokenType::Tag,
        start_mark,
        end_mark,
        value: handle,
        suffix,
        ..Token::default()
    };
    true
}

fn yaml_parser_scan_tag_handle(
    parser: &mut Parser,
    directive: bool,
    start_mark: Mark,
    handle: &mut Vec<u8>,
) -> bool {
    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }
    if b(parser, 0) != b'!' {
        yaml_parser_set_scanner_tag_error(
            parser,
            directive,
            start_mark,
            "did not find expected '!'",
        );
        return false;
    }

    let mut s = Vec::new();

    read(parser, &mut s);

    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }
    while is_alpha(parser.buf(), parser.buffer_pos) {
        read(parser, &mut s);
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
    }

    if b(parser, 0) == b'!' {
        read(parser, &mut s);
    } else if directive && s != b"!" {
        // It's either the '!' tag or not really a tag handle.  If it's a %TAG
        // directive, it's an error.  If it's a tag token, it must be a part of URI.
        yaml_parser_set_scanner_tag_error(
            parser,
            directive,
            start_mark,
            "did not find expected '!'",
        );
        return false;
    }

    *handle = s;
    true
}

fn yaml_parser_scan_tag_uri(
    parser: &mut Parser,
    directive: bool,
    head: &[u8],
    start_mark: Mark,
    uri: &mut Vec<u8>,
) -> bool {
    let mut s = Vec::new();
    let mut has_tag = !head.is_empty();

    if let Some(rest) = head.get(1..) {
        s.extend_from_slice(rest);
    }

    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }

    // The set of characters that may appear in URI is as follows:
    //
    //      '0'-'9', 'A'-'Z', 'a'-'z', '_', '-', ';', '/', '?', ':', '@', '&',
    //      '=', '+', '$', ',', '.', '!', '~', '*', '\'', '(', ')', '[', ']',
    //      '%'.
    while is_alpha(parser.buf(), parser.buffer_pos)
        || matches!(
            b(parser, 0),
            b';' | b'/'
                | b'?'
                | b':'
                | b'@'
                | b'&'
                | b'='
                | b'+'
                | b'$'
                | b','
                | b'.'
                | b'!'
                | b'~'
                | b'*'
                | b'\''
                | b'('
                | b')'
                | b'['
                | b']'
                | b'%'
        )
    {
        if b(parser, 0) == b'%' {
            if !yaml_parser_scan_uri_escapes(parser, directive, start_mark, &mut s) {
                return false;
            }
        } else {
            read(parser, &mut s);
        }
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
        has_tag = true;
    }

    if !has_tag {
        yaml_parser_set_scanner_tag_error(
            parser,
            directive,
            start_mark,
            "did not find expected tag URI",
        );
        return false;
    }
    *uri = s;
    true
}

fn yaml_parser_scan_uri_escapes(
    parser: &mut Parser,
    directive: bool,
    start_mark: Mark,
    s: &mut Vec<u8>,
) -> bool {
    let mut w = 1024;
    while w > 0 {
        if parser.unread < 3 && !yaml_parser_update_buffer(parser, 3) {
            return false;
        }

        if !(b(parser, 0) == b'%'
            && is_hex(parser.buf(), parser.buffer_pos + 1)
            && is_hex(parser.buf(), parser.buffer_pos + 2))
        {
            return yaml_parser_set_scanner_tag_error(
                parser,
                directive,
                start_mark,
                "did not find URI escaped octet",
            );
        }

        let octet = ((as_hex(parser.buf(), parser.buffer_pos + 1) << 4)
            + as_hex(parser.buf(), parser.buffer_pos + 2)) as u8;

        if w == 1024 {
            w = width(octet);
            if w == 0 {
                return yaml_parser_set_scanner_tag_error(
                    parser,
                    directive,
                    start_mark,
                    "found an incorrect leading UTF-8 octet",
                );
            }
        } else if octet & 0xC0 != 0x80 {
            return yaml_parser_set_scanner_tag_error(
                parser,
                directive,
                start_mark,
                "found an incorrect trailing UTF-8 octet",
            );
        }

        s.push(octet);
        skip(parser);
        skip(parser);
        skip(parser);
        w -= 1;
    }
    true
}

fn yaml_parser_scan_block_scalar(parser: &mut Parser, token: &mut Token, literal: bool) -> bool {
    let start_mark = parser.mark;
    skip(parser);

    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }

    let (mut chomping, mut increment): (isize, isize) = (0, 0);
    if b(parser, 0) == b'+' || b(parser, 0) == b'-' {
        chomping = if b(parser, 0) == b'+' { 1 } else { -1 };
        skip(parser);

        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
        if is_digit(parser.buf(), parser.buffer_pos) {
            if b(parser, 0) == b'0' {
                yaml_parser_set_scanner_error(
                    parser,
                    "while scanning a block scalar",
                    start_mark,
                    "found an indentation indicator equal to 0",
                );
                return false;
            }

            increment = as_digit(parser.buf(), parser.buffer_pos);
            skip(parser);
        }
    } else if is_digit(parser.buf(), parser.buffer_pos) {
        if b(parser, 0) == b'0' {
            yaml_parser_set_scanner_error(
                parser,
                "while scanning a block scalar",
                start_mark,
                "found an indentation indicator equal to 0",
            );
            return false;
        }
        increment = as_digit(parser.buf(), parser.buffer_pos);
        skip(parser);

        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
        if b(parser, 0) == b'+' || b(parser, 0) == b'-' {
            chomping = if b(parser, 0) == b'+' { 1 } else { -1 };
            skip(parser);
        }
    }

    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }
    while is_blank(parser.buf(), parser.buffer_pos) {
        skip(parser);
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
    }
    if b(parser, 0) == b'#' {
        if !yaml_parser_scan_line_comment(parser, start_mark) {
            return false;
        }
        while !is_breakz(parser.buf(), parser.buffer_pos) {
            skip(parser);
            if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
                return false;
            }
        }
    }

    if !is_breakz(parser.buf(), parser.buffer_pos) {
        yaml_parser_set_scanner_error(
            parser,
            "while scanning a block scalar",
            start_mark,
            "did not find expected comment or line break",
        );
        return false;
    }

    if is_break(parser.buf(), parser.buffer_pos) {
        if parser.unread < 2 && !yaml_parser_update_buffer(parser, 2) {
            return false;
        }
        skip_line(parser);
    }

    let mut end_mark = parser.mark;

    let mut indent: isize = 0;
    if increment > 0 {
        indent = if parser.indent >= 0 {
            parser.indent + increment
        } else {
            increment
        };
    }

    let (mut s, mut leading_break, mut trailing_breaks) = (Vec::new(), Vec::new(), Vec::new());
    if !yaml_parser_scan_block_scalar_breaks(
        parser,
        &mut indent,
        &mut trailing_breaks,
        start_mark,
        &mut end_mark,
    ) {
        return false;
    }

    if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
        return false;
    }
    let mut leading_blank = false;
    while col(parser.mark) == indent && !is_z(parser.buf(), parser.buffer_pos) {
        let trailing_blank = is_blank(parser.buf(), parser.buffer_pos);

        if !literal && !leading_blank && !trailing_blank && leading_break.first() == Some(&b'\n') {
            if trailing_breaks.is_empty() {
                s.push(b' ');
            }
        } else {
            s.extend_from_slice(&leading_break);
        }
        leading_break.clear();

        s.append(&mut trailing_breaks);

        leading_blank = is_blank(parser.buf(), parser.buffer_pos);

        while !is_breakz(parser.buf(), parser.buffer_pos) {
            read(parser, &mut s);
            if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
                return false;
            }
        }

        if parser.unread < 2 && !yaml_parser_update_buffer(parser, 2) {
            return false;
        }

        read_line(parser, &mut leading_break);

        if !yaml_parser_scan_block_scalar_breaks(
            parser,
            &mut indent,
            &mut trailing_breaks,
            start_mark,
            &mut end_mark,
        ) {
            return false;
        }
    }

    if chomping != -1 {
        s.extend_from_slice(&leading_break);
    }
    if chomping == 1 {
        s.extend_from_slice(&trailing_breaks);
    }

    *token = Token {
        typ: TokenType::Scalar,
        start_mark,
        end_mark,
        value: s,
        style: if literal {
            ScalarStyle::LITERAL
        } else {
            ScalarStyle::FOLDED
        },
        ..Token::default()
    };
    true
}

fn yaml_parser_scan_block_scalar_breaks(
    parser: &mut Parser,
    indent: &mut isize,
    breaks: &mut Vec<u8>,
    start_mark: Mark,
    end_mark: &mut Mark,
) -> bool {
    *end_mark = parser.mark;

    let mut max_indent: isize = 0;
    loop {
        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }
        while (*indent == 0 || col(parser.mark) < *indent)
            && is_space(parser.buf(), parser.buffer_pos)
        {
            skip(parser);
            if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
                return false;
            }
        }
        if col(parser.mark) > max_indent {
            max_indent = col(parser.mark);
        }

        if (*indent == 0 || col(parser.mark) < *indent) && is_tab(parser.buf(), parser.buffer_pos) {
            return yaml_parser_set_scanner_error(
                parser,
                "while scanning a block scalar",
                start_mark,
                "found a tab character where an indentation space is expected",
            );
        }

        if !is_break(parser.buf(), parser.buffer_pos) {
            break;
        }

        if parser.unread < 2 && !yaml_parser_update_buffer(parser, 2) {
            return false;
        }
        read_line(parser, breaks);
        *end_mark = parser.mark;
    }

    if *indent == 0 {
        *indent = max_indent;
        if *indent < parser.indent + 1 {
            *indent = parser.indent + 1;
        }
        if *indent < 1 {
            *indent = 1;
        }
    }
    true
}

fn yaml_parser_scan_flow_scalar(parser: &mut Parser, token: &mut Token, single: bool) -> bool {
    let start_mark = parser.mark;
    skip(parser);

    let (mut s, mut leading_break, mut trailing_breaks, mut whitespaces) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    loop {
        if parser.unread < 4 && !yaml_parser_update_buffer(parser, 4) {
            return false;
        }

        if parser.mark.column == 0
            && ((b(parser, 0) == b'-' && b(parser, 1) == b'-' && b(parser, 2) == b'-')
                || (b(parser, 0) == b'.' && b(parser, 1) == b'.' && b(parser, 2) == b'.'))
            && is_blankz(parser.buf(), parser.buffer_pos + 3)
        {
            yaml_parser_set_scanner_error(
                parser,
                "while scanning a quoted scalar",
                start_mark,
                "found unexpected document indicator",
            );
            return false;
        }

        if is_z(parser.buf(), parser.buffer_pos) {
            yaml_parser_set_scanner_error(
                parser,
                "while scanning a quoted scalar",
                start_mark,
                "found unexpected end of stream",
            );
            return false;
        }

        let mut leading_blanks = false;
        while !is_blankz(parser.buf(), parser.buffer_pos) {
            if single && b(parser, 0) == b'\'' && b(parser, 1) == b'\'' {
                s.push(b'\'');
                skip(parser);
                skip(parser);
            } else if b(parser, 0) == if single { b'\'' } else { b'"' } {
                // It is a right quote.
                break;
            } else if !single
                && b(parser, 0) == b'\\'
                && is_break(parser.buf(), parser.buffer_pos + 1)
            {
                if parser.unread < 3 && !yaml_parser_update_buffer(parser, 3) {
                    return false;
                }
                skip(parser);
                skip_line(parser);
                leading_blanks = true;
                break;
            } else if !single && b(parser, 0) == b'\\' {
                let mut code_length: isize = 0;

                match b(parser, 1) {
                    b'0' => s.push(0),
                    b'a' => s.push(b'\x07'),
                    b'b' => s.push(b'\x08'),
                    b't' | b'\t' => s.push(b'\x09'),
                    b'n' => s.push(b'\x0A'),
                    b'v' => s.push(b'\x0B'),
                    b'f' => s.push(b'\x0C'),
                    b'r' => s.push(b'\x0D'),
                    b'e' => s.push(b'\x1B'),
                    b' ' => s.push(b'\x20'),
                    b'"' => s.push(b'"'),
                    b'\'' => s.push(b'\''),
                    b'\\' => s.push(b'\\'),
                    b'N' => s.extend_from_slice(b"\xC2\x85"),
                    b'_' => s.extend_from_slice(b"\xC2\xA0"),
                    b'L' => s.extend_from_slice(b"\xE2\x80\xA8"),
                    b'P' => s.extend_from_slice(b"\xE2\x80\xA9"),
                    b'x' => code_length = 2,
                    b'u' => code_length = 4,
                    b'U' => code_length = 8,
                    _ => {
                        yaml_parser_set_scanner_error(
                            parser,
                            "while parsing a quoted scalar",
                            start_mark,
                            "found unknown escape character",
                        );
                        return false;
                    }
                }

                skip(parser);
                skip(parser);

                if code_length > 0 {
                    let mut value: u32 = 0;

                    if parser.unread < code_length
                        && !yaml_parser_update_buffer(parser, code_length)
                    {
                        return false;
                    }
                    for k in 0..code_length as usize {
                        if !is_hex(parser.buf(), parser.buffer_pos + k) {
                            yaml_parser_set_scanner_error(
                                parser,
                                "while parsing a quoted scalar",
                                start_mark,
                                "did not find expected hexdecimal number",
                            );
                            return false;
                        }
                        value = (value << 4) + as_hex(parser.buf(), parser.buffer_pos + k);
                    }

                    if (0xD800..=0xDFFF).contains(&value) || value > 0x10FFFF {
                        yaml_parser_set_scanner_error(
                            parser,
                            "while parsing a quoted scalar",
                            start_mark,
                            "found invalid Unicode character escape code",
                        );
                        return false;
                    }
                    if value <= 0x7F {
                        s.push(value as u8);
                    } else if value <= 0x7FF {
                        s.push((0xC0 + (value >> 6)) as u8);
                        s.push((0x80 + (value & 0x3F)) as u8);
                    } else if value <= 0xFFFF {
                        s.push((0xE0 + (value >> 12)) as u8);
                        s.push((0x80 + ((value >> 6) & 0x3F)) as u8);
                        s.push((0x80 + (value & 0x3F)) as u8);
                    } else {
                        s.push((0xF0 + (value >> 18)) as u8);
                        s.push((0x80 + ((value >> 12) & 0x3F)) as u8);
                        s.push((0x80 + ((value >> 6) & 0x3F)) as u8);
                        s.push((0x80 + (value & 0x3F)) as u8);
                    }

                    for _ in 0..code_length {
                        skip(parser);
                    }
                }
            } else {
                read(parser, &mut s);
            }
            if parser.unread < 2 && !yaml_parser_update_buffer(parser, 2) {
                return false;
            }
        }

        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }

        if b(parser, 0) == if single { b'\'' } else { b'"' } {
            break;
        }

        while is_blank(parser.buf(), parser.buffer_pos) || is_break(parser.buf(), parser.buffer_pos)
        {
            if is_blank(parser.buf(), parser.buffer_pos) {
                if !leading_blanks {
                    read(parser, &mut whitespaces);
                } else {
                    skip(parser);
                }
            } else {
                if parser.unread < 2 && !yaml_parser_update_buffer(parser, 2) {
                    return false;
                }

                if !leading_blanks {
                    whitespaces.clear();
                    read_line(parser, &mut leading_break);
                    leading_blanks = true;
                } else {
                    read_line(parser, &mut trailing_breaks);
                }
            }
            if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
                return false;
            }
        }

        if leading_blanks {
            if leading_break.first() == Some(&b'\n') {
                if trailing_breaks.is_empty() {
                    s.push(b' ');
                } else {
                    s.extend_from_slice(&trailing_breaks);
                }
            } else {
                s.extend_from_slice(&leading_break);
                s.extend_from_slice(&trailing_breaks);
            }
            trailing_breaks.clear();
            leading_break.clear();
        } else {
            s.append(&mut whitespaces);
        }
    }

    skip(parser);
    let end_mark = parser.mark;

    *token = Token {
        typ: TokenType::Scalar,
        start_mark,
        end_mark,
        value: s,
        style: if single {
            ScalarStyle::SINGLE_QUOTED
        } else {
            ScalarStyle::DOUBLE_QUOTED
        },
        ..Token::default()
    };
    true
}

fn yaml_parser_scan_plain_scalar(parser: &mut Parser, token: &mut Token) -> bool {
    let (mut s, mut leading_break, mut trailing_breaks, mut whitespaces) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut leading_blanks = false;
    let indent = parser.indent + 1;

    let start_mark = parser.mark;
    let mut end_mark = parser.mark;

    loop {
        if parser.unread < 4 && !yaml_parser_update_buffer(parser, 4) {
            return false;
        }
        if parser.mark.column == 0
            && ((b(parser, 0) == b'-' && b(parser, 1) == b'-' && b(parser, 2) == b'-')
                || (b(parser, 0) == b'.' && b(parser, 1) == b'.' && b(parser, 2) == b'.'))
            && is_blankz(parser.buf(), parser.buffer_pos + 3)
        {
            break;
        }

        if b(parser, 0) == b'#' {
            break;
        }

        while !is_blankz(parser.buf(), parser.buffer_pos) {
            if (b(parser, 0) == b':' && is_blankz(parser.buf(), parser.buffer_pos + 1))
                || (parser.flow_level > 0
                    && matches!(b(parser, 0), b',' | b'?' | b'[' | b']' | b'{' | b'}'))
            {
                break;
            }

            if leading_blanks || !whitespaces.is_empty() {
                if leading_blanks {
                    if leading_break.first() == Some(&b'\n') {
                        if trailing_breaks.is_empty() {
                            s.push(b' ');
                        } else {
                            s.extend_from_slice(&trailing_breaks);
                        }
                    } else {
                        s.extend_from_slice(&leading_break);
                        s.extend_from_slice(&trailing_breaks);
                    }
                    trailing_breaks.clear();
                    leading_break.clear();
                    leading_blanks = false;
                } else {
                    s.append(&mut whitespaces);
                }
            }

            read(parser, &mut s);

            end_mark = parser.mark;
            if parser.unread < 2 && !yaml_parser_update_buffer(parser, 2) {
                return false;
            }
        }

        if !(is_blank(parser.buf(), parser.buffer_pos) || is_break(parser.buf(), parser.buffer_pos))
        {
            break;
        }

        if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
            return false;
        }

        while is_blank(parser.buf(), parser.buffer_pos) || is_break(parser.buf(), parser.buffer_pos)
        {
            if is_blank(parser.buf(), parser.buffer_pos) {
                if leading_blanks
                    && col(parser.mark) < indent
                    && is_tab(parser.buf(), parser.buffer_pos)
                {
                    yaml_parser_set_scanner_error(
                        parser,
                        "while scanning a plain scalar",
                        start_mark,
                        "found a tab character that violates indentation",
                    );
                    return false;
                }

                if !leading_blanks {
                    read(parser, &mut whitespaces);
                } else {
                    skip(parser);
                }
            } else {
                if parser.unread < 2 && !yaml_parser_update_buffer(parser, 2) {
                    return false;
                }

                if !leading_blanks {
                    whitespaces.clear();
                    read_line(parser, &mut leading_break);
                    leading_blanks = true;
                } else {
                    read_line(parser, &mut trailing_breaks);
                }
            }
            if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
                return false;
            }
        }

        if parser.flow_level == 0 && col(parser.mark) < indent {
            break;
        }
    }

    *token = Token {
        typ: TokenType::Scalar,
        start_mark,
        end_mark,
        value: s,
        style: ScalarStyle::PLAIN,
        ..Token::default()
    };

    if leading_blanks {
        parser.simple_key_allowed = true;
    }
    true
}

fn yaml_parser_scan_line_comment(parser: &mut Parser, token_mark: Mark) -> bool {
    if parser.newlines > 0 {
        return true;
    }

    let mut start_mark = Mark::default();
    let mut text = Vec::new();

    let mut peek: usize = 0;
    while peek < 512 {
        if parser.unread < peek as isize + 1
            && !yaml_parser_update_buffer(parser, peek as isize + 1)
        {
            break;
        }
        if is_blank(parser.buf(), parser.buffer_pos + peek) {
            peek += 1;
            continue;
        }
        if b(parser, peek) == b'#' {
            let seen = parser.mark.index + peek;
            loop {
                if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
                    return false;
                }
                if is_breakz(parser.buf(), parser.buffer_pos) {
                    if parser.mark.index >= seen {
                        break;
                    }
                    if parser.unread < 2 && !yaml_parser_update_buffer(parser, 2) {
                        return false;
                    }
                    skip_line(parser);
                } else if parser.mark.index >= seen {
                    if text.is_empty() {
                        start_mark = parser.mark;
                    }
                    read(parser, &mut text);
                } else {
                    skip(parser);
                }
            }
        }
        break;
    }
    if !text.is_empty() {
        parser.comments.push(Comment {
            token_mark,
            start_mark,
            line: text,
            ..Comment::default()
        });
    }
    true
}

fn yaml_parser_scan_comments(parser: &mut Parser, scan_mark: Mark) -> bool {
    let Some(last) = last_token(parser, 1) else {
        return yaml_parser_set_internal_error(
            parser,
            ErrorType::ScannerError,
            "index out of range",
        );
    };
    let (mut token_typ, mut token_start) = (last.typ, last.start_mark);

    if token_typ == TokenType::FlowEntry && parser.tokens_len > 1 {
        if let Some(prior) = last_token(parser, 2) {
            (token_typ, token_start) = (prior.typ, prior.start_mark);
        }
    }

    let mut scan_mark = scan_mark;
    let mut token_mark = token_start;
    let mut start_mark = Mark::default();
    let mut next_indent = parser.indent.max(0);

    let mut recent_empty = false;
    let mut first_empty = parser.newlines <= 1;

    let mut line = parser.mark.line as isize;
    let mut column = col(parser.mark);

    let mut text: Vec<u8> = Vec::new();

    // The foot line is the place where a comment must start to
    // still be considered as a foot of the prior content.
    // If there's some content in the currently parsed line, then
    // the foot is the line below it.
    let mut foot_line: isize = -1;
    if scan_mark.line > 0 {
        foot_line = parser.mark.line as isize - parser.newlines + 1;
        if parser.newlines == 0 && parser.mark.column > 1 {
            foot_line += 1;
        }
    }

    let mark_at = |parser: &Parser, peek: usize, line: isize, column: isize| Mark {
        index: parser.mark.index + peek,
        line: line as usize,
        column: column as usize,
    };

    let mut peek: usize = 0;
    while peek < 512 {
        if parser.unread < peek as isize + 1
            && !yaml_parser_update_buffer(parser, peek as isize + 1)
        {
            break;
        }
        column += 1;
        if is_blank(parser.buf(), parser.buffer_pos + peek) {
            peek += 1;
            continue;
        }
        let c = b(parser, peek);
        let close_flow = parser.flow_level > 0 && (c == b']' || c == b'}');
        if close_flow || is_breakz(parser.buf(), parser.buffer_pos + peek) {
            if close_flow || !recent_empty {
                if close_flow
                    || first_empty
                        && (start_mark.line as isize == foot_line && token_typ != TokenType::Value
                            || col(start_mark) - 1 < next_indent)
                {
                    // This is the first empty line and there were no empty lines before,
                    // so this initial part of the comment is a foot of the prior token
                    // instead of being a head for the following one. Split it up.
                    // Alternatively, this might also be the last comment inside a flow
                    // scope, so it must be a footer.
                    if !text.is_empty() {
                        if col(start_mark) - 1 < next_indent {
                            // If dedented it's unrelated to the prior token.
                            token_mark = start_mark;
                        }
                        parser.comments.push(Comment {
                            scan_mark,
                            token_mark,
                            start_mark,
                            end_mark: mark_at(parser, peek, line, column),
                            foot: std::mem::take(&mut text),
                            ..Comment::default()
                        });
                        scan_mark = mark_at(parser, peek, line, column);
                        token_mark = scan_mark;
                    }
                } else if !text.is_empty() && b(parser, peek) != 0 {
                    text.push(b'\n');
                }
            }
            if !is_break(parser.buf(), parser.buffer_pos + peek) {
                break;
            }
            first_empty = false;
            recent_empty = true;
            column = 0;
            line += 1;
            peek += 1;
            continue;
        }

        if !text.is_empty() && (close_flow || column - 1 < next_indent && column != col(start_mark))
        {
            // The comment at the different indentation is a foot of the
            // preceding data rather than a head of the upcoming one.
            parser.comments.push(Comment {
                scan_mark,
                token_mark,
                start_mark,
                end_mark: mark_at(parser, peek, line, column),
                foot: std::mem::take(&mut text),
                ..Comment::default()
            });
            scan_mark = mark_at(parser, peek, line, column);
            token_mark = scan_mark;
        }

        if b(parser, peek) != b'#' {
            break;
        }

        if text.is_empty() {
            start_mark = mark_at(parser, peek, line, column);
        } else {
            text.push(b'\n');
        }

        recent_empty = false;

        let seen = parser.mark.index + peek;
        loop {
            if parser.unread < 1 && !yaml_parser_update_buffer(parser, 1) {
                return false;
            }
            if is_breakz(parser.buf(), parser.buffer_pos) {
                if parser.mark.index >= seen {
                    break;
                }
                if parser.unread < 2 && !yaml_parser_update_buffer(parser, 2) {
                    return false;
                }
                skip_line(parser);
            } else if parser.mark.index >= seen {
                read(parser, &mut text);
            } else {
                skip(parser);
            }
        }

        // Go's loop post statement then makes peek 1.
        peek = 0;
        column = 0;
        line = parser.mark.line as isize;
        next_indent = parser.indent.max(0);
        peek += 1;
    }

    if !text.is_empty() {
        parser.comments.push(Comment {
            scan_mark,
            token_mark: start_mark,
            start_mark,
            end_mark: Mark {
                index: (parser.mark.index + peek).saturating_sub(1),
                line: line as usize,
                column: column as usize,
            },
            head: text,
            ..Comment::default()
        });
    }
    true
}
