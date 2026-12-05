//! The types of the YAML parser, and the character classes of yamlprivateh.go.
//!
//! Ported from gopkg.in/yaml.v3 v3.0.1 yamlh.go and yamlprivateh.go, itself a
//! port of libyaml, Copyright (c) 2006-2010 Kirill Simonov and Copyright (c)
//! 2011-2019 Canonical Ltd, under the MIT License in LICENSE-yaml at the
//! repository root.
//!
//! Comments were pruned in the port. `// PORT:` marks each deliberate
//! departure from Go.

use std::collections::HashMap;

/// The version directive data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VersionDirective {
    pub major: i8,
    pub minor: i8,
}

/// The tag directive data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagDirective {
    pub handle: Vec<u8>,
    pub prefix: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Encoding {
    #[default]
    Any,
    Utf8,
    Utf16Le,
    Utf16Be,
}

/// Many bad things could happen with the parser.
#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ErrorType {
    #[default]
    NoError,
    MemoryError,
    ReaderError,
    ScannerError,
    ParserError,
    ComposerError,
}

/// The pointer position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    pub index: usize,
    pub line: usize,
    pub column: usize,
}

/// Scalar styles, a bit set like Go's `yaml_scalar_style_t`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScalarStyle(pub i8);

impl ScalarStyle {
    pub const ANY: ScalarStyle = ScalarStyle(0);
    pub const PLAIN: ScalarStyle = ScalarStyle(2);
    pub const SINGLE_QUOTED: ScalarStyle = ScalarStyle(4);
    pub const DOUBLE_QUOTED: ScalarStyle = ScalarStyle(8);
    pub const LITERAL: ScalarStyle = ScalarStyle(16);
    pub const FOLDED: ScalarStyle = ScalarStyle(32);
}

/// Sequence styles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SequenceStyle(pub i8);

impl SequenceStyle {
    pub const ANY: SequenceStyle = SequenceStyle(0);
    pub const BLOCK: SequenceStyle = SequenceStyle(1);
    pub const FLOW: SequenceStyle = SequenceStyle(2);
}

/// Mapping styles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MappingStyle(pub i8);

impl MappingStyle {
    pub const ANY: MappingStyle = MappingStyle(0);
    pub const BLOCK: MappingStyle = MappingStyle(1);
    pub const FLOW: MappingStyle = MappingStyle(2);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TokenType {
    #[default]
    NoToken,
    StreamStart,
    StreamEnd,
    VersionDirective,
    TagDirective,
    DocumentStart,
    DocumentEnd,
    BlockSequenceStart,
    BlockMappingStart,
    BlockEnd,
    FlowSequenceStart,
    FlowSequenceEnd,
    FlowMappingStart,
    FlowMappingEnd,
    BlockEntry,
    FlowEntry,
    Key,
    Value,
    Alias,
    Anchor,
    Tag,
    Scalar,
}

/// The token structure.
#[derive(Clone, Debug, Default)]
pub(super) struct Token {
    pub(super) typ: TokenType,
    pub(super) start_mark: Mark,
    pub(super) end_mark: Mark,
    /// The alias, anchor, scalar, tag handle or %TAG handle.
    pub(super) value: Vec<u8>,
    /// The tag suffix.
    pub(super) suffix: Vec<u8>,
    /// The %TAG prefix.
    pub(super) prefix: Vec<u8>,
    pub(super) style: ScalarStyle,
    pub(super) major: i8,
    pub(super) minor: i8,
}

#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EventType {
    #[default]
    NoEvent,
    StreamStartEvent,
    StreamEndEvent,
    DocumentStartEvent,
    DocumentEndEvent,
    AliasEvent,
    ScalarEvent,
    SequenceStartEvent,
    SequenceEndEvent,
    MappingStartEvent,
    MappingEndEvent,
    TailCommentEvent,
}

/// The event structure.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    pub typ: EventType,
    pub start_mark: Mark,
    pub end_mark: Mark,
    /// The version directive (for DocumentStartEvent).
    pub version_directive: Option<VersionDirective>,
    /// The list of tag directives (for DocumentStartEvent).
    pub tag_directives: Vec<TagDirective>,
    pub head_comment: Vec<u8>,
    pub line_comment: Vec<u8>,
    pub foot_comment: Vec<u8>,
    pub tail_comment: Vec<u8>,
    /// The anchor (for ScalarEvent, SequenceStartEvent, MappingStartEvent,
    /// AliasEvent). None where Go's is nil.
    pub anchor: Option<Vec<u8>>,
    /// The tag (for ScalarEvent, SequenceStartEvent, MappingStartEvent).
    pub tag: Vec<u8>,
    /// The scalar value (for ScalarEvent).
    pub value: Vec<u8>,
    /// Is the document start/end indicator implicit, or the tag optional?
    /// (for DocumentStartEvent, DocumentEndEvent, SequenceStartEvent,
    /// MappingStartEvent, ScalarEvent).
    pub implicit: bool,
    /// Is the tag optional for any non-plain style? (for ScalarEvent).
    pub quoted_implicit: bool,
    /// The style (for ScalarEvent, SequenceStartEvent, MappingStartEvent).
    pub style: i8,
}

impl Event {
    pub fn scalar_style(&self) -> ScalarStyle {
        ScalarStyle(self.style)
    }
    pub fn sequence_style(&self) -> SequenceStyle {
        SequenceStyle(self.style)
    }
    pub fn mapping_style(&self) -> MappingStyle {
        MappingStyle(self.style)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SimpleKey {
    pub(super) possible: bool,
    pub(super) required: bool,
    pub(super) token_number: usize,
    pub(super) mark: Mark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ParserState {
    #[default]
    StreamStart,
    ImplicitDocumentStart,
    DocumentStart,
    DocumentContent,
    DocumentEnd,
    BlockNode,
    BlockNodeOrIndentlessSequence,
    FlowNode,
    BlockSequenceFirstEntry,
    BlockSequenceEntry,
    IndentlessSequenceEntry,
    BlockMappingFirstKey,
    BlockMappingKey,
    BlockMappingValue,
    FlowSequenceFirstEntry,
    FlowSequenceEntry,
    FlowSequenceEntryMappingKey,
    FlowSequenceEntryMappingValue,
    FlowSequenceEntryMappingEnd,
    FlowMappingFirstKey,
    FlowMappingKey,
    FlowMappingValue,
    FlowMappingEmptyValue,
    End,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Comment {
    /// Position where scanning for comments started.
    pub(super) scan_mark: Mark,
    /// Position after which tokens will be associated with this comment.
    pub(super) token_mark: Mark,
    /// Position of '#' comment mark.
    pub(super) start_mark: Mark,
    /// Position where comment terminated.
    pub(super) end_mark: Mark,
    pub(super) head: Vec<u8>,
    pub(super) line: Vec<u8>,
    pub(super) foot: Vec<u8>,
}

/// A token slot that the parser still reads after skipping it, the way Go's
/// `yaml_parser_parse_flow_sequence_entry_mapping_value` keeps a pointer into
/// the token queue's backing array.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct StaleToken {
    pub(super) slot: usize,
    /// The slot's start mark when the backing array was replaced, after
    /// which Go's pointer reads the abandoned array.
    pub(super) frozen: Option<Mark>,
}

/// The parser structure, `yaml_parser_t`.
#[derive(Debug, Default)]
pub struct Parser {
    pub error: ErrorType,
    pub problem: String,
    /// The byte about which the problem occurred.
    pub problem_offset: usize,
    /// The problematic value (-1 is none).
    pub problem_value: i32,
    pub problem_mark: Mark,
    pub context: String,
    pub context_mark: Mark,
    // PORT: set where Go would have panicked; `parse` then returns false.
    pub(super) panicked: bool,

    pub(super) input: Vec<u8>,
    pub(super) input_pos: usize,
    pub(super) eof: bool,

    /// The working buffer, `input_buffer_size` long like Go's backing array;
    /// `buffer_len` is Go's `len(parser.buffer)`.
    pub(super) buffer: Vec<u8>,
    pub(super) buffer_len: usize,
    pub(super) buffer_pos: usize,
    /// The number of unread characters in the buffer.
    pub(super) unread: isize,
    /// The number of line breaks since last non-break/non-blank character.
    pub(super) newlines: isize,

    /// The raw buffer, `input_raw_buffer_size` long; `raw_buffer_len` is
    /// Go's `len(parser.raw_buffer)`.
    pub(super) raw_buffer: Vec<u8>,
    pub(super) raw_buffer_len: usize,
    pub(super) raw_buffer_pos: usize,

    pub(super) encoding: Encoding,
    /// The offset of the current position (in bytes).
    pub(super) offset: usize,
    pub(super) mark: Mark,

    pub(super) head_comment: Vec<u8>,
    pub(super) line_comment: Vec<u8>,
    pub(super) foot_comment: Vec<u8>,
    /// Foot comment that happens at the end of a block.
    pub(super) tail_comment: Vec<u8>,
    /// Comment in item preceding a nested structure (list inside list item,
    /// etc).
    pub(super) stem_comment: Vec<u8>,
    /// The folded comments for all parsed tokens.
    pub(super) comments: Vec<Comment>,
    pub(super) comments_head: usize,

    pub(super) stream_start_produced: bool,
    pub(super) stream_end_produced: bool,

    /// The number of unclosed '[' and '{' indicators.
    pub(super) flow_level: isize,

    /// The tokens queue's backing array: its length is Go's
    /// `cap(parser.tokens)` and `tokens_len` is Go's `len(parser.tokens)`.
    /// The parser reads a skipped token through a pointer into this array,
    /// so when Go compacts or regrows it is observable.
    pub(super) tokens: Vec<Token>,
    pub(super) tokens_len: usize,
    pub(super) tokens_head: usize,
    /// The number of tokens fetched from the queue.
    pub(super) tokens_parsed: usize,
    pub(super) token_available: bool,
    pub(super) stale_token: Option<StaleToken>,

    /// The current indentation level.
    pub(super) indent: isize,
    pub(super) indents: Vec<isize>,

    pub(super) simple_key_allowed: bool,
    pub(super) simple_keys: Vec<SimpleKey>,
    /// Possible simple_key indexes indexed by token_number.
    pub(super) simple_keys_by_tok: HashMap<usize, usize>,

    pub(super) state: ParserState,
    pub(super) states: Vec<ParserState>,
    pub(super) marks: Vec<Mark>,
    // PORT: Go keeps a list and scans it for each directive and each tagged
    // node, which is quadratic in the number of %TAG directives.
    pub(super) tag_directives: HashMap<Vec<u8>, Vec<u8>>,
    pub(super) tag_prefix_bytes: usize,
}

pub(super) const INPUT_RAW_BUFFER_SIZE: usize = 512;

// The size of the input buffer. It should be possible to decode the whole
// raw buffer.
pub(super) const INPUT_BUFFER_SIZE: usize = INPUT_RAW_BUFFER_SIZE * 3;

/// The byte at `i`.
// PORT: NUL past the end, where Go would panic.
#[inline]
pub(super) fn at(b: &[u8], i: usize) -> u8 {
    b.get(i).copied().unwrap_or(0)
}

pub(super) fn is_alpha(b: &[u8], i: usize) -> bool {
    let c = at(b, i);
    c.is_ascii_digit() || c.is_ascii_uppercase() || c.is_ascii_lowercase() || c == b'_' || c == b'-'
}

pub(super) fn is_digit(b: &[u8], i: usize) -> bool {
    at(b, i).is_ascii_digit()
}

pub(super) fn as_digit(b: &[u8], i: usize) -> isize {
    at(b, i) as isize - b'0' as isize
}

pub(super) fn is_hex(b: &[u8], i: usize) -> bool {
    at(b, i).is_ascii_hexdigit()
}

pub(super) fn as_hex(b: &[u8], i: usize) -> u32 {
    let bi = at(b, i);
    if bi.is_ascii_uppercase() && bi <= b'F' {
        return (bi - b'A' + 10) as u32;
    }
    if bi.is_ascii_lowercase() && bi <= b'f' {
        return (bi - b'a' + 10) as u32;
    }
    (bi as u32).wrapping_sub(b'0' as u32)
}

pub(super) fn is_z(b: &[u8], i: usize) -> bool {
    at(b, i) == 0x00
}

// Check if the beginning of the buffer is a BOM. Go ignores `i` here.
pub(super) fn is_bom(b: &[u8], _i: usize) -> bool {
    at(b, 0) == 0xEF && at(b, 1) == 0xBB && at(b, 2) == 0xBF
}

pub(super) fn is_space(b: &[u8], i: usize) -> bool {
    at(b, i) == b' '
}

pub(super) fn is_tab(b: &[u8], i: usize) -> bool {
    at(b, i) == b'\t'
}

pub(super) fn is_blank(b: &[u8], i: usize) -> bool {
    let c = at(b, i);
    c == b' ' || c == b'\t'
}

pub(super) fn is_break(b: &[u8], i: usize) -> bool {
    let c = at(b, i);
    c == b'\r'
        || c == b'\n'
        || c == 0xC2 && at(b, i + 1) == 0x85
        || c == 0xE2 && at(b, i + 1) == 0x80 && at(b, i + 2) == 0xA8
        || c == 0xE2 && at(b, i + 1) == 0x80 && at(b, i + 2) == 0xA9
}

pub(super) fn is_crlf(b: &[u8], i: usize) -> bool {
    at(b, i) == b'\r' && at(b, i + 1) == b'\n'
}

pub(super) fn is_breakz(b: &[u8], i: usize) -> bool {
    is_break(b, i) || is_z(b, i)
}

pub(super) fn is_blankz(b: &[u8], i: usize) -> bool {
    is_blank(b, i) || is_breakz(b, i)
}

pub(super) fn width(b: u8) -> usize {
    if b & 0x80 == 0x00 {
        return 1;
    }
    if b & 0xE0 == 0xC0 {
        return 2;
    }
    if b & 0xF0 == 0xE0 {
        return 3;
    }
    if b & 0xF8 == 0xF0 {
        return 4;
    }
    0
}
