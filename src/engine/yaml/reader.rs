//! The input reader: BOM detection, UTF-8 and UTF-16 decoding into the
//! working buffer.
//!
//! Ported from gopkg.in/yaml.v3 v3.0.1 readerc.go, itself a port of libyaml,
//! Copyright (c) 2006-2010 Kirill Simonov and Copyright (c) 2011-2019
//! Canonical Ltd, under the MIT License in LICENSE-yaml at the repository
//! root.
//!
//! Comments were pruned in the port. `// PORT:` marks each deliberate
//! departure from Go.

use super::yamlh::{Encoding, ErrorType, Parser, INPUT_BUFFER_SIZE, INPUT_RAW_BUFFER_SIZE};

impl Parser {
    /// Go's `parser.buffer`: the backing array cut to its length.
    pub(super) fn buf(&self) -> &[u8] {
        self.buffer.get(..self.buffer_len).unwrap_or(&[])
    }
}

// PORT: where Go panics, record an error instead and make `parse` fail.
pub(super) fn yaml_parser_set_internal_error(
    parser: &mut Parser,
    typ: ErrorType,
    what: &str,
) -> bool {
    parser.error = typ;
    parser.problem = format!("internal error: {what}");
    parser.problem_mark = parser.mark;
    parser.panicked = true;
    false
}

fn yaml_parser_set_reader_error(
    parser: &mut Parser,
    problem: &str,
    offset: usize,
    value: i32,
) -> bool {
    parser.error = ErrorType::ReaderError;
    parser.problem = problem.to_string();
    parser.problem_offset = offset;
    parser.problem_value = value;
    false
}

const BOM_UTF8: &[u8] = b"\xef\xbb\xbf";
const BOM_UTF16LE: &[u8] = b"\xff\xfe";
const BOM_UTF16BE: &[u8] = b"\xfe\xff";

fn yaml_parser_determine_encoding(parser: &mut Parser) -> bool {
    while !parser.eof && parser.raw_buffer_len.saturating_sub(parser.raw_buffer_pos) < 3 {
        if !yaml_parser_update_raw_buffer(parser) {
            return false;
        }
    }

    let avail = parser
        .raw_buffer
        .get(parser.raw_buffer_pos..parser.raw_buffer_len)
        .unwrap_or(&[]);
    if avail.starts_with(BOM_UTF16LE) {
        parser.encoding = Encoding::Utf16Le;
        parser.raw_buffer_pos += 2;
        parser.offset += 2;
    } else if avail.starts_with(BOM_UTF16BE) {
        parser.encoding = Encoding::Utf16Be;
        parser.raw_buffer_pos += 2;
        parser.offset += 2;
    } else if avail.starts_with(BOM_UTF8) {
        parser.encoding = Encoding::Utf8;
        parser.raw_buffer_pos += 3;
        parser.offset += 3;
    } else {
        parser.encoding = Encoding::Utf8;
    }
    true
}

fn yaml_string_read_handler(parser: &mut Parser) -> Option<usize> {
    if parser.input_pos == parser.input.len() {
        return None;
    }
    let src = parser.input.get(parser.input_pos..).unwrap_or(&[]);
    let dst = parser
        .raw_buffer
        .get_mut(parser.raw_buffer_len..INPUT_RAW_BUFFER_SIZE)
        .unwrap_or(&mut []);
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    parser.input_pos += n;
    Some(n)
}

fn yaml_parser_update_raw_buffer(parser: &mut Parser) -> bool {
    if parser.raw_buffer_pos == 0 && parser.raw_buffer_len == INPUT_RAW_BUFFER_SIZE {
        return true;
    }

    if parser.eof {
        return true;
    }

    if parser.raw_buffer_pos > 0 && parser.raw_buffer_pos < parser.raw_buffer_len {
        parser
            .raw_buffer
            .copy_within(parser.raw_buffer_pos..parser.raw_buffer_len, 0);
    }
    parser.raw_buffer_len = parser.raw_buffer_len.saturating_sub(parser.raw_buffer_pos);
    parser.raw_buffer_pos = 0;

    match yaml_string_read_handler(parser) {
        Some(size_read) => parser.raw_buffer_len += size_read,
        None => parser.eof = true,
    }
    true
}

pub(super) fn yaml_parser_update_buffer(parser: &mut Parser, length: isize) -> bool {
    if parser.unread >= length {
        return true;
    }

    if parser.encoding == Encoding::Any && !yaml_parser_determine_encoding(parser) {
        return false;
    }

    let mut buffer_len = parser.buffer_len;
    if parser.buffer_pos > 0 && parser.buffer_pos < buffer_len {
        parser.buffer.copy_within(parser.buffer_pos..buffer_len, 0);
        buffer_len -= parser.buffer_pos;
        parser.buffer_pos = 0;
    } else if parser.buffer_pos == buffer_len {
        buffer_len = 0;
        parser.buffer_pos = 0;
    }

    // Open the whole buffer for writing, and cut it before returning. Error
    // returns below leave it open, as Go does.
    parser.buffer_len = INPUT_BUFFER_SIZE;

    let mut first = true;
    while parser.unread < length {
        if (!first || parser.raw_buffer_pos == parser.raw_buffer_len)
            && !yaml_parser_update_raw_buffer(parser)
        {
            parser.buffer_len = buffer_len;
            return false;
        }
        first = false;

        'inner: while parser.raw_buffer_pos != parser.raw_buffer_len {
            let raw_unread = parser.raw_buffer_len.saturating_sub(parser.raw_buffer_pos);
            let raw: [u8; 4] = std::array::from_fn(|k| {
                let i = parser.raw_buffer_pos + k;
                if i < parser.raw_buffer_len {
                    parser.raw_buffer.get(i).copied().unwrap_or(0)
                } else {
                    0
                }
            });
            let raw_at = |k: usize| raw.get(k).copied().unwrap_or(0);
            let mut value: u32;
            let width: usize;

            match parser.encoding {
                Encoding::Utf8 => {
                    let octet = raw_at(0);
                    width = match octet {
                        _ if octet & 0x80 == 0x00 => 1,
                        _ if octet & 0xE0 == 0xC0 => 2,
                        _ if octet & 0xF0 == 0xE0 => 3,
                        _ if octet & 0xF8 == 0xF0 => 4,
                        _ => {
                            return yaml_parser_set_reader_error(
                                parser,
                                "invalid leading UTF-8 octet",
                                parser.offset,
                                octet as i32,
                            );
                        }
                    };

                    if width > raw_unread {
                        if parser.eof {
                            return yaml_parser_set_reader_error(
                                parser,
                                "incomplete UTF-8 octet sequence",
                                parser.offset,
                                -1,
                            );
                        }
                        break 'inner;
                    }

                    value = match width {
                        1 => (octet & 0x7F) as u32,
                        2 => (octet & 0x1F) as u32,
                        3 => (octet & 0x0F) as u32,
                        _ => (octet & 0x07) as u32,
                    };

                    for k in 1..width {
                        let octet = raw_at(k);

                        if (octet & 0xC0) != 0x80 {
                            return yaml_parser_set_reader_error(
                                parser,
                                "invalid trailing UTF-8 octet",
                                parser.offset + k,
                                octet as i32,
                            );
                        }

                        value = (value << 6) + (octet & 0x3F) as u32;
                    }

                    let length_ok = match width {
                        1 => true,
                        2 => value >= 0x80,
                        3 => value >= 0x800,
                        _ => value >= 0x10000,
                    };
                    if !length_ok {
                        return yaml_parser_set_reader_error(
                            parser,
                            "invalid length of a UTF-8 sequence",
                            parser.offset,
                            -1,
                        );
                    }

                    if (0xD800..=0xDFFF).contains(&value) || value > 0x10FFFF {
                        return yaml_parser_set_reader_error(
                            parser,
                            "invalid Unicode character",
                            parser.offset,
                            value as i32,
                        );
                    }
                }

                Encoding::Utf16Le | Encoding::Utf16Be => {
                    let (low, high) = if parser.encoding == Encoding::Utf16Le {
                        (0, 1)
                    } else {
                        (1, 0)
                    };

                    if raw_unread < 2 {
                        if parser.eof {
                            return yaml_parser_set_reader_error(
                                parser,
                                "incomplete UTF-16 character",
                                parser.offset,
                                -1,
                            );
                        }
                        break 'inner;
                    }

                    value = raw_at(low) as u32 + ((raw_at(high) as u32) << 8);

                    if value & 0xFC00 == 0xDC00 {
                        return yaml_parser_set_reader_error(
                            parser,
                            "unexpected low surrogate area",
                            parser.offset,
                            value as i32,
                        );
                    }

                    if value & 0xFC00 == 0xD800 {
                        width = 4;

                        if raw_unread < 4 {
                            if parser.eof {
                                return yaml_parser_set_reader_error(
                                    parser,
                                    "incomplete UTF-16 surrogate pair",
                                    parser.offset,
                                    -1,
                                );
                            }
                            break 'inner;
                        }

                        let value2 = raw_at(low + 2) as u32 + ((raw_at(high + 2) as u32) << 8);

                        if value2 & 0xFC00 != 0xDC00 {
                            return yaml_parser_set_reader_error(
                                parser,
                                "expected low surrogate area",
                                parser.offset + 2,
                                value2 as i32,
                            );
                        }

                        value = 0x10000 + ((value & 0x3FF) << 10) + (value2 & 0x3FF);
                    } else {
                        width = 2;
                    }
                }

                Encoding::Any => {
                    return yaml_parser_set_internal_error(
                        parser,
                        ErrorType::ScannerError,
                        "impossible",
                    );
                }
            }

            let allowed = matches!(value,
                0x09 | 0x0A | 0x0D | 0x20..=0x7E | 0x85 | 0xA0..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF);
            if !allowed {
                return yaml_parser_set_reader_error(
                    parser,
                    "control characters are not allowed",
                    parser.offset,
                    value as i32,
                );
            }

            parser.raw_buffer_pos += width;
            parser.offset += width;

            let mut utf8 = [0u8; 4];
            let encoded: &[u8] = if value <= 0x7F {
                utf8[0] = value as u8;
                &utf8[..1]
            } else if value <= 0x7FF {
                utf8[0] = (0xC0 + (value >> 6)) as u8;
                utf8[1] = (0x80 + (value & 0x3F)) as u8;
                &utf8[..2]
            } else if value <= 0xFFFF {
                utf8[0] = (0xE0 + (value >> 12)) as u8;
                utf8[1] = (0x80 + ((value >> 6) & 0x3F)) as u8;
                utf8[2] = (0x80 + (value & 0x3F)) as u8;
                &utf8[..3]
            } else {
                utf8[0] = (0xF0 + (value >> 18)) as u8;
                utf8[1] = (0x80 + ((value >> 12) & 0x3F)) as u8;
                utf8[2] = (0x80 + ((value >> 6) & 0x3F)) as u8;
                utf8[3] = (0x80 + (value & 0x3F)) as u8;
                &utf8[..4]
            };
            let Some(dst) = parser
                .buffer
                .get_mut(buffer_len..buffer_len + encoded.len())
            else {
                return yaml_parser_set_internal_error(
                    parser,
                    ErrorType::ScannerError,
                    "index out of range",
                );
            };
            dst.copy_from_slice(encoded);
            buffer_len += encoded.len();

            parser.unread += 1;
        }

        if parser.eof {
            if !put_nul(parser, &mut buffer_len) {
                return false;
            }
            parser.unread += 1;
            break;
        }
    }
    // [Go] To return true, we need to have the given length in the buffer.
    while (buffer_len as isize) < length {
        if !put_nul(parser, &mut buffer_len) {
            return false;
        }
    }
    parser.buffer_len = buffer_len;
    true
}

fn put_nul(parser: &mut Parser, buffer_len: &mut usize) -> bool {
    let Some(b) = parser.buffer.get_mut(*buffer_len) else {
        return yaml_parser_set_internal_error(
            parser,
            ErrorType::ScannerError,
            "index out of range",
        );
    };
    *b = 0;
    *buffer_len += 1;
    true
}
