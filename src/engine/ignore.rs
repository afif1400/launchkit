//! `ignore` and `unignore`: edit the ignore list, or the secrets
//! allowlist, in launchkit.yml. An edit rewrites only the text of the
//! entries it adds, respells or removes, so comments, blank lines,
//! indentation and line endings elsewhere keep their bytes. The edited
//! text is parsed again and must hold exactly the intended change, or
//! nothing is written.

use super::{catalog, config, fsutil, go_quote, parse_args, yaml, CommandError};
use saphyr_parser::{Event, Parser, ScalarStyle};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_CONFIG_BYTES: u64 = 8 << 20;

pub const IGNORE_HELP: &str = r#"Add a check ID to the ignore list in launchkit.yml.
The check will be skipped in future scans.

Example:
  launchkit ignore sitemap
  launchkit ignore llms_txt
  launchkit ignore debug_statements

To allowlist a single file from the secrets scan (rather than silencing
the whole check), pass "secrets" and a project-relative path:

  launchkit ignore secrets web/js/golden-hour.js

Usage:
  launchkit ignore <check-id> [path] [flags]

Flags:
  -h, --help   help for ignore
"#;

pub const UNIGNORE_HELP: &str = "Remove a check ID from the ignore list in launchkit.yml.

Example:
  launchkit unignore sitemap

Usage:
  launchkit unignore <check-id> [flags]

Flags:
  -h, --help   help for unignore
";

#[derive(Clone, Debug, PartialEq)]
enum Shape {
    Scalar { value: String, plain: bool },
    Seq(Vec<Node>),
    Map(Vec<(Node, Node)>),
    Alias(usize),
}

/// A node of launchkit.yml and the byte range of its text. Two nodes are
/// equal when their content is, wherever it sits.
#[derive(Clone, Debug)]
struct Node {
    shape: Shape,
    flow: bool,
    tag: Option<String>,
    anchor: usize,
    start: usize,
    end: usize,
}

impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        self.shape == other.shape
            && self.flow == other.flow
            && self.tag == other.tag
            && self.anchor == other.anchor
    }
}

impl Node {
    fn new(shape: Shape, flow: bool) -> Node {
        Node {
            shape,
            flow,
            tag: None,
            anchor: 0,
            start: 0,
            end: 0,
        }
    }

    fn scalar(value: &str, plain: bool) -> Node {
        Node::new(
            Shape::Scalar {
                value: value.into(),
                plain,
            },
            false,
        )
    }

    /// The text a list entry holds: a scalar's value, nothing for any
    /// other node.
    fn value(&self) -> &str {
        match &self.shape {
            Shape::Scalar { value, .. } => value,
            _ => "",
        }
    }

    fn pairs(&self) -> &[(Node, Node)] {
        match &self.shape {
            Shape::Map(pairs) => pairs,
            _ => &[],
        }
    }

    fn pairs_mut(&mut self) -> &mut Vec<(Node, Node)> {
        match &mut self.shape {
            Shape::Map(pairs) => pairs,
            _ => unreachable!("only a mapping has pairs"),
        }
    }

    /// The first pair under `key`.
    fn pair(&self, key: &str) -> Option<usize> {
        self.pairs().iter().position(|(k, _)| k.value() == key)
    }

    fn get(&self, key: &str) -> Option<&Node> {
        self.pair(key).map(|i| &self.pairs()[i].1)
    }

    fn items(&self) -> &[Node] {
        match &self.shape {
            Shape::Seq(items) => items,
            _ => &[],
        }
    }

    fn items_mut(&mut self) -> &mut Vec<Node> {
        match &mut self.shape {
            Shape::Seq(items) => items,
            _ => unreachable!("only a list has items"),
        }
    }
}

/// launchkit.yml as text and as a node tree.
struct Doc {
    path: PathBuf,
    /// The file's text after any byte order mark, which `bom` keeps.
    text: String,
    bom: &'static str,
    root: Option<Node>,
    ending: &'static str,
    edits: Vec<Edit>,
}

/// Replace `text[start..end]` with `with`.
struct Edit {
    start: usize,
    end: usize,
    with: String,
}

fn failed(message: impl Into<String>) -> CommandError {
    CommandError::Failed(message.into())
}

fn refuse(why: &str) -> CommandError {
    failed(format!(
        "launchkit.yml could not be edited in place ({why}); edit the file by hand"
    ))
}

fn arg_text(arg: &OsString) -> String {
    String::from_utf8_lossy(arg.as_encoded_bytes()).into_owned()
}

fn project_dir() -> Result<PathBuf, CommandError> {
    std::env::current_dir()
        .map_err(|e| failed(format!("Error: failed to get current directory: {e}")))
}

pub fn ignore_command(args: &[OsString], out: &mut dyn Write) -> Result<u8, CommandError> {
    let parsed = parse_args(args, &[])?;
    if parsed.help {
        return super::write_out(out, IGNORE_HELP);
    }
    parsed.arg_count(1, 2)?;
    let words: Vec<String> = parsed.positional.iter().map(arg_text).collect();
    ignore(&project_dir()?, &words, out)
}

pub fn unignore_command(args: &[OsString], out: &mut dyn Write) -> Result<u8, CommandError> {
    let parsed = parse_args(args, &[])?;
    if parsed.help {
        return super::write_out(out, UNIGNORE_HELP);
    }
    parsed.arg_count(1, 1)?;
    unignore(&project_dir()?, &arg_text(&parsed.positional[0]), out)
}

fn say(out: &mut dyn Write, text: String) -> Result<(), CommandError> {
    out.write_all(text.as_bytes())
        .map_err(|e| failed(format!("Error: {e}")))
}

/// The check an ignore entry selects, following a pre-1.0 rename and a
/// service ID that a core check verifies.
fn entry_check(entry: &str) -> &str {
    catalog::canonical(catalog::renamed(entry).unwrap_or(entry))
}

fn ignore(root: &Path, args: &[String], out: &mut dyn Write) -> Result<u8, CommandError> {
    let id = args[0].as_str();
    if let Some(current) = catalog::renamed(id) {
        return Err(failed(format!(
            "unknown check ID {}: renamed to {} in v0.22.0",
            go_quote(id),
            go_quote(current)
        )));
    }
    let mut doc = Doc::load(root)?;
    if let Some(path) = args.get(1) {
        if id != "secrets" {
            return Err(failed(format!(
                "per-path ignore is only supported for 'secrets' (got {})",
                go_quote(id)
            )));
        }
        return add_allowlist_entry(&mut doc, path, out);
    }
    if !catalog::is_known(id) && !config::looks_like_glob(id.as_bytes()) {
        return Err(failed(format!(
            "unknown check ID {} (run 'launchkit checks' to list IDs)",
            go_quote(id)
        )));
    }
    let id = catalog::canonical(id);
    let mut expected = doc
        .root
        .clone()
        .unwrap_or(Node::new(Shape::Map(vec![]), false));
    let list = doc.root.as_ref().and_then(|r| r.get("ignore")).cloned();
    let Some(
        list @ Node {
            shape: Shape::Seq(_),
            ..
        },
    ) = list
    else {
        doc.set_key(&mut expected, "ignore", Value::Seq(vec![Value::Scalar(id)]))?;
        doc.save(&expected)?;
        say(out, format!("Added '{id}' to ignore list\n"))?;
        return Ok(0);
    };
    let (items, flow) = (list.items(), list.flow);
    let expected_items = expected_value_mut(&mut expected, "ignore").items_mut();
    expected_items.clear();
    let mut first: Option<&Node> = None;
    let mut renamed_from = None;
    let mut removed = Vec::new();
    for (i, item) in items.iter().enumerate() {
        if entry_check(item.value()) != id {
            expected_items.push(item.clone());
            continue;
        }
        if first.is_some() {
            removed.push(i);
            continue;
        }
        first = Some(item);
        let mut kept = item.clone();
        if item.value() != id && catalog::renamed(item.value()).is_some() {
            renamed_from = Some(item.value().to_string());
            let (text, plain) = format_scalar(id, flow);
            doc.replace(item, text)?;
            kept = Node::scalar(id, plain);
        }
        expected_items.push(kept);
    }
    let Some(first) = first else {
        expected_items.push(doc.append_item(&list, &Value::Scalar(id))?);
        doc.save(&expected)?;
        say(out, format!("Added '{id}' to ignore list\n"))?;
        return Ok(0);
    };
    if renamed_from.is_none() && removed.is_empty() {
        say(
            out,
            format!("'{}' is already in the ignore list\n", first.value()),
        )?;
        return Ok(0);
    }
    doc.remove_items(&list, &removed)?;
    doc.save(&expected)?;
    if let Some(old) = renamed_from {
        say(
            out,
            format!("Renamed '{old}' to '{id}' in the ignore list\n"),
        )?;
    }
    if !removed.is_empty() {
        say(
            out,
            format!(
                "Removed {} duplicate spelling(s) of '{id}' from the ignore list\n",
                removed.len()
            ),
        )?;
    }
    Ok(0)
}

fn unignore(root: &Path, arg: &str, out: &mut dyn Write) -> Result<u8, CommandError> {
    let id = entry_check(arg);
    let mut doc = Doc::load(root)?;
    let list = doc.root.as_ref().and_then(|r| r.get("ignore")).cloned();
    let Some(
        list @ Node {
            shape: Shape::Seq(_),
            ..
        },
    ) = list
    else {
        say(out, format!("'{id}' is not in the ignore list\n"))?;
        return Ok(0);
    };
    let (removed, kept): (Vec<usize>, Vec<usize>) =
        (0..list.items().len()).partition(|&i| entry_check(list.items()[i].value()) == id);
    if removed.is_empty() {
        say(out, format!("'{id}' is not in the ignore list\n"))?;
        return Ok(0);
    }
    let mut expected = doc.root.clone().expect("a list has a document");
    if kept.is_empty() {
        doc.drop_key(&mut expected, "ignore")?;
    } else {
        doc.remove_items(&list, &removed)?;
        *expected_value_mut(&mut expected, "ignore").items_mut() =
            kept.into_iter().map(|i| list.items()[i].clone()).collect();
    }
    doc.save(&expected)?;
    say(out, format!("Removed '{id}' from ignore list\n"))?;
    Ok(0)
}

/// Adds `{path: <path>}` to `checks.secrets.allowlist`, creating what is
/// missing on the way and turning the check on when no `enabled` is set.
fn add_allowlist_entry(doc: &mut Doc, path: &str, out: &mut dyn Write) -> Result<u8, CommandError> {
    let entry = Value::Map(vec![("path", Value::Scalar(path))]);
    let mut expected = doc
        .root
        .clone()
        .unwrap_or(Node::new(Shape::Map(vec![]), false));
    let root = doc.root.clone();
    let checks = root.as_ref().and_then(|r| r.get("checks"));
    let Some(
        checks @ Node {
            shape: Shape::Map(_),
            ..
        },
    ) = checks
    else {
        let secrets = Value::Map(vec![
            ("enabled", Value::Bool),
            ("allowlist", Value::Seq(vec![entry])),
        ]);
        let value = Value::Map(vec![("secrets", secrets)]);
        doc.set_key(&mut expected, "checks", value)?;
        return finish_allowlist(doc, &expected, path, out);
    };
    let expected_checks = expected_value_mut(&mut expected, "checks");
    let Some(
        secrets @ Node {
            shape: Shape::Map(_),
            ..
        },
    ) = checks.get("secrets")
    else {
        let secrets = Value::Map(vec![
            ("enabled", Value::Bool),
            ("allowlist", Value::Seq(vec![entry])),
        ]);
        doc.set_key_in(checks, expected_checks, "secrets", secrets)?;
        return finish_allowlist(doc, &expected, path, out);
    };
    let expected_secrets = expected_value_mut(expected_checks, "secrets");
    let mut added = Vec::new();
    if secrets.get("enabled").is_none() {
        added.push(("enabled", Value::Bool));
    }
    match secrets.get("allowlist") {
        Some(
            list @ Node {
                shape: Shape::Seq(items),
                ..
            },
        ) => {
            let has_path = |e: &Node| e.get("path").is_some_and(|p| p.value() == path);
            if items.iter().any(has_path) {
                say(
                    out,
                    format!("'{path}' is already in the secrets allowlist\n"),
                )?;
                return Ok(0);
            }
            let item = doc.append_item(list, &entry)?;
            expected_value_mut(expected_secrets, "allowlist")
                .items_mut()
                .push(item);
        }
        _ => added.push(("allowlist", Value::Seq(vec![entry]))),
    }
    for (key, value) in added {
        doc.set_key_in(secrets, expected_secrets, key, value)?;
    }
    finish_allowlist(doc, &expected, path, out)
}

fn finish_allowlist(
    doc: &mut Doc,
    expected: &Node,
    path: &str,
    out: &mut dyn Write,
) -> Result<u8, CommandError> {
    doc.save(expected)?;
    say(out, format!("Added '{path}' to secrets allowlist. Consider adding a fingerprint to re-alert on key rotation (see README).\n"))?;
    Ok(0)
}

fn expected_value_mut<'a>(map: &'a mut Node, key: &str) -> &'a mut Node {
    let at = map.pair(key).expect("the key was found in the parsed file");
    &mut map.pairs_mut()[at].1
}

/// New content an edit writes.
#[derive(Clone)]
enum Value<'a> {
    Scalar(&'a str),
    Bool,
    Seq(Vec<Value<'a>>),
    Map(Vec<(&'a str, Value<'a>)>),
}

impl Value<'_> {
    /// The node this content parses back to, written in flow style or not.
    fn node(&self, flow: bool) -> Node {
        match self {
            Value::Scalar(s) => Node::scalar(s, format_scalar(s, flow).1),
            Value::Bool => Node::scalar("true", true),
            Value::Seq(items) => Node::new(
                Shape::Seq(items.iter().map(|v| v.node(flow)).collect()),
                flow,
            ),
            Value::Map(pairs) => Node::new(
                Shape::Map(
                    pairs
                        .iter()
                        .map(|(k, v)| (Node::scalar(k, true), v.node(flow)))
                        .collect(),
                ),
                flow,
            ),
        }
    }

    fn flow(&self) -> String {
        match self {
            Value::Scalar(s) => format_scalar(s, true).0,
            Value::Bool => "true".into(),
            Value::Seq(items) => {
                let items: Vec<_> = items.iter().map(Value::flow).collect();
                format!("[{}]", items.join(", "))
            }
            Value::Map(pairs) => {
                let pairs: Vec<_> = pairs
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", v.flow()))
                    .collect();
                format!("{{{}}}", pairs.join(", "))
            }
        }
    }

    /// `key: value` as block lines at `indent`, with a list's items two
    /// spaces in from their key.
    fn block_pair(&self, key: &str, indent: usize, ending: &str) -> String {
        let pad = " ".repeat(indent);
        match self {
            Value::Scalar(_) | Value::Bool => format!("{pad}{key}: {}{ending}", self.inline()),
            Value::Seq(items) => {
                let mut text = format!("{pad}{key}:{ending}");
                for item in items {
                    text.push_str(&item.block_item(&format!("{pad}  - "), ending));
                }
                text
            }
            Value::Map(pairs) => {
                let mut text = format!("{pad}{key}:{ending}");
                for (k, v) in pairs {
                    text.push_str(&v.block_pair(k, indent + 2, ending));
                }
                text
            }
        }
    }

    /// A list item written after `prefix`, the `- ` and what precedes it.
    fn block_item(&self, prefix: &str, ending: &str) -> String {
        match self {
            Value::Map(pairs) if !pairs.is_empty() => {
                let indent = prefix.chars().count();
                let mut text = String::new();
                for (i, (k, v)) in pairs.iter().enumerate() {
                    let pair = v.block_pair(k, indent, ending);
                    if i == 0 {
                        text.push_str(prefix);
                        text.push_str(&pair[indent..]);
                    } else {
                        text.push_str(&pair);
                    }
                }
                text
            }
            _ => format!("{prefix}{}{ending}", self.inline()),
        }
    }

    /// The value written on its key's or dash's line in a block
    /// collection: a scalar by block rules, anything else in flow style.
    fn inline(&self) -> String {
        match self {
            Value::Scalar(s) => format_scalar(s, false).0,
            _ => self.flow(),
        }
    }
}

impl Doc {
    fn load(root: &Path) -> Result<Doc, CommandError> {
        let path = root.join("launchkit.yml");
        let data = match fsutil::read_file(&path, MAX_CONFIG_BYTES) {
            Ok(data) => data,
            Err(fsutil::ReadError::NotFound) => {
                return Err(failed(
                    "launchkit.yml not found. Run 'launchkit init' first",
                ))
            }
            Err(fsutil::ReadError::Failed(e)) => {
                return Err(failed(format!("failed to read config: {e}")))
            }
        };
        yaml::Tree::parse(&data)
            .map_err(|e| failed(format!("failed to parse launchkit.yml: {e}")))?;
        let mut text = String::from_utf8(data).map_err(|_| refuse("the file is not UTF-8 text"))?;
        let bom = if text.starts_with('\u{feff}') {
            text.drain(..3);
            "\u{feff}"
        } else {
            ""
        };
        let root = parse(&text)?;
        if root
            .as_ref()
            .is_some_and(|r| !matches!(r.shape, Shape::Map(_)))
        {
            return Err(failed("launchkit.yml is not a mapping"));
        }
        let ending = match text.split_inclusive('\n').next() {
            Some(line) if line.ends_with("\r\n") => "\r\n",
            _ => "\n",
        };
        Ok(Doc {
            path,
            text,
            bom,
            root,
            ending,
            edits: Vec::new(),
        })
    }

    fn line_start(&self, at: usize) -> usize {
        self.text[..at].rfind('\n').map_or(0, |i| i + 1)
    }

    /// Where the line holding the last byte before `end` ends, past its
    /// line break.
    fn line_end(&self, end: usize) -> usize {
        let end = end.min(self.text.len());
        if end > 0 && self.text.as_bytes()[end - 1] == b'\n' {
            return end;
        }
        self.text[end..]
            .find('\n')
            .map_or(self.text.len(), |i| end + i + 1)
    }

    /// The text from `end` to the end of its line holds nothing but a
    /// comment or space.
    fn rest_of_line_is_free(&self, end: usize) -> bool {
        let rest = &self.text[end..self.line_end(end)];
        let rest = rest.trim();
        rest.is_empty() || rest.starts_with('#')
    }

    /// Deletes the whole lines `start..end` covers when nothing else
    /// shares them: only `lead` (after trimming) precedes `start`.
    fn delete_lines(&mut self, start: usize, end: usize, lead: &str) -> Result<(), CommandError> {
        let from = self.line_start(start);
        if self.text[from..start].trim() != lead || !self.rest_of_line_is_free(end) {
            return Err(refuse("an entry shares its line with other content"));
        }
        let to = self.line_end(end);
        self.edits.push(Edit {
            start: from,
            end: to,
            with: String::new(),
        });
        Ok(())
    }

    fn replace(&mut self, node: &Node, with: String) -> Result<(), CommandError> {
        if self.text[node.start..node.end].contains('\n') {
            return Err(refuse("an entry spans lines"));
        }
        self.edits.push(Edit {
            start: node.start,
            end: node.end,
            with,
        });
        Ok(())
    }

    fn insert(&mut self, at: usize, with: String) {
        self.edits.push(Edit {
            start: at,
            end: at,
            with,
        });
    }

    /// Inserts whole lines at `at`, a line start, or at the end of a file
    /// whose last line has no line break.
    fn insert_lines(&mut self, at: usize, lines: String) {
        let needs_break =
            at == self.text.len() && !self.text.is_empty() && !self.text.ends_with('\n');
        let with = if needs_break {
            format!("{}{lines}", self.ending)
        } else {
            lines
        };
        self.insert(at, with);
    }

    /// Removes the items at `removed` from a list's text.
    fn remove_items(&mut self, list: &Node, removed: &[usize]) -> Result<(), CommandError> {
        let items = list.items();
        for &i in removed {
            let item = &items[i];
            if !list.flow {
                self.delete_lines(item.start, item.end, "-")?;
                continue;
            }
            // A flow entry goes with the comma after it, or with the one
            // before it when no kept entry follows.
            let kept_after = (i + 1..items.len()).any(|j| !removed.contains(&j));
            let (start, end) = match (kept_after, i.checked_sub(1)) {
                (true, _) => (item.start, items[i + 1].start),
                (false, Some(prev)) => (items[prev].end, item.end),
                (false, None) => (item.start, item.end),
            };
            self.edits.push(Edit {
                start,
                end,
                with: String::new(),
            });
        }
        Ok(())
    }

    /// Writes `value` after a list's last item and returns the node it
    /// parses back to.
    fn append_item(&mut self, list: &Node, value: &Value) -> Result<Node, CommandError> {
        let items = list.items();
        if list.flow {
            let (at, sep) = match items.last() {
                Some(last) => (last.end, ", "),
                None => (list.end - 1, ""),
            };
            self.insert(at, format!("{sep}{}", value.flow()));
            return Ok(value.node(true));
        }
        let last = items.last().ok_or_else(|| refuse("the list is empty"))?;
        let from = self.line_start(last.start);
        let prefix = self.text[from..last.start].to_string();
        if prefix.trim() != "-" {
            return Err(refuse("a list item shares its line with other content"));
        }
        let at = self.line_end(self.block_end(last));
        let text = value.block_item(&prefix, self.ending);
        self.insert_lines(at, text);
        Ok(value.node(false))
    }

    /// Where a block node's text ends: past its last scalar.
    fn block_end(&self, node: &Node) -> usize {
        match &node.shape {
            _ if node.flow => node.end,
            Shape::Seq(items) => items.last().map_or(node.end, |n| self.block_end(n)),
            Shape::Map(pairs) => pairs.last().map_or(node.end, |(k, v)| self.pair_end(k, v)),
            _ => node.end,
        }
    }

    /// Sets the root's `key` to `value`. A key that holds something else,
    /// such as nothing at all, is removed and written again at the end.
    fn set_key(
        &mut self,
        expected: &mut Node,
        key: &str,
        value: Value,
    ) -> Result<(), CommandError> {
        match self.root.clone() {
            Some(root) => self.set_key_in(&root, expected, key, value),
            None => {
                let mut text = self.text.trim().to_string();
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&value.block_pair(key, 0, "\n"));
                self.edits.push(Edit {
                    start: 0,
                    end: self.text.len(),
                    with: text,
                });
                expected
                    .pairs_mut()
                    .push((Node::scalar(key, true), value.node(false)));
                Ok(())
            }
        }
    }

    /// Sets `key` in `map`, whose expected form is `expected`. The pair
    /// goes after the mapping's last other pair, or at the end of the file
    /// for the root.
    fn set_key_in(
        &mut self,
        map: &Node,
        expected: &mut Node,
        key: &str,
        value: Value,
    ) -> Result<(), CommandError> {
        let replaced = map.pair(key);
        if let Some(i) = replaced {
            let (k, v) = &map.pairs()[i];
            if map.flow || !matches!(v.shape, Shape::Scalar { .. }) {
                return Err(refuse(&format!(
                    "{key} holds a value that cannot be replaced"
                )));
            }
            self.delete_lines(k.start, self.pair_end(k, v), "")?;
            let at = expected.pair(key).expect("expected follows the file");
            expected.pairs_mut().remove(at);
        }
        if map.flow {
            let sep = if expected.pairs().is_empty() {
                ""
            } else {
                ", "
            };
            self.insert(map.end - 1, format!("{sep}{key}: {}", value.flow()));
            expected
                .pairs_mut()
                .push((Node::scalar(key, true), value.node(true)));
            return Ok(());
        }
        let is_root = self
            .root
            .as_ref()
            .is_some_and(|r| r.start == map.start && r.end == map.end);
        let last = map
            .pairs()
            .iter()
            .enumerate()
            .rev()
            .find(|(i, _)| Some(*i) != replaced)
            .or_else(|| map.pairs().iter().enumerate().next_back());
        let at = match last {
            Some((_, (k, v))) if !is_root => self.line_end(self.pair_end(k, v)),
            _ => self.text.len(),
        };
        let indent = map
            .pairs()
            .first()
            .map_or(0, |(k, _)| k.start - self.line_start(k.start));
        let lines = value.block_pair(key, indent, self.ending);
        self.insert_lines(at, lines);
        expected
            .pairs_mut()
            .push((Node::scalar(key, true), value.node(false)));
        Ok(())
    }

    /// Removes the root's `key` and its value. A root left with no pairs
    /// is written `{}`, since a file of nothing reads as no mapping.
    fn drop_key(&mut self, expected: &mut Node, key: &str) -> Result<(), CommandError> {
        let root = self.root.clone().expect("the key was found");
        let (k, v) = &root.pairs()[root.pair(key).expect("the key was found")];
        if root.flow {
            return Err(refuse(&format!("{key} sits in a flow mapping")));
        }
        self.delete_lines(k.start, self.pair_end(k, v), "")?;
        let at = expected.pair(key).expect("expected follows the file");
        expected.pairs_mut().remove(at);
        if expected.pairs().is_empty() {
            self.insert(self.line_start(k.start), format!("{{}}{}", self.ending));
            expected.flow = true;
        }
        Ok(())
    }

    /// Where a pair's text ends: past its value, or past the colon after
    /// its key when the value is empty.
    fn pair_end(&self, key: &Node, value: &Node) -> usize {
        let colon = self.text[key.end..]
            .find(':')
            .map_or(key.end, |i| key.end + i + 1);
        self.block_end(value).max(colon)
    }

    /// Applies the edits and writes the file when it parses to `expected`.
    fn save(&mut self, expected: &Node) -> Result<(), CommandError> {
        // Applied from the end back; of two inserts at one offset the later
        // goes in first, so the earlier one ends up before it.
        let mut edits: Vec<(usize, Edit)> = std::mem::take(&mut self.edits)
            .into_iter()
            .enumerate()
            .collect();
        edits.sort_by_key(|(i, e)| std::cmp::Reverse((e.start, e.end, *i)));
        let mut text = self.text.clone();
        let mut floor = usize::MAX;
        for (_, edit) in edits {
            if edit.end > floor {
                return Err(refuse("two changes overlap"));
            }
            text.replace_range(edit.start..edit.end, &edit.with);
            floor = edit.start;
        }
        let parsed = parse(&text).ok().flatten();
        if parsed.as_ref() != Some(expected) {
            return Err(refuse("the edited file would not read back as intended"));
        }
        write_file(&self.path, format!("{}{text}", self.bom).as_bytes())
            .map_err(|e| failed(format!("Error: failed to write config: {e}")))
    }
}

/// The one document in `text`, with byte ranges. A second document is
/// refused: writing the file back would keep it, but scans read only the
/// first.
fn parse(text: &str) -> Result<Option<Node>, CommandError> {
    let multi = || {
        failed("launchkit.yml holds more than one YAML document (a \"---\" separator); Launchkit reads only the first, so edit the file by hand or remove the extra documents")
    };
    let bom = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let body = &text[bom..];
    let offsets: Option<Vec<usize>> = (!body.is_ascii()).then(|| {
        body.char_indices()
            .map(|(b, _)| b)
            .chain([body.len()])
            .collect()
    });
    let byte = |at: usize| bom + offsets.as_ref().map_or(at, |o| o[at.min(o.len() - 1)]);
    let mut open: Vec<Node> = Vec::new();
    let mut keys: Vec<Option<Node>> = Vec::new();
    let mut root = None;
    let mut ended = false;
    for event in Parser::new_from_str(body) {
        let (event, span) = match event {
            Ok(e) => e,
            Err(_) if ended => return Err(multi()),
            Err(e) => return Err(failed(format!("failed to parse launchkit.yml: {e}"))),
        };
        let (start, end) = (byte(span.start.index()), byte(span.end.index()));
        let tag = |t: Option<std::borrow::Cow<saphyr_parser::Tag>>| {
            t.map(|t| format!("{}{}", t.handle, t.suffix))
        };
        let is_seq = matches!(event, Event::SequenceStart(..));
        let node = match event {
            Event::DocumentStart(_) if ended || root.is_some() => return Err(multi()),
            Event::DocumentEnd => {
                ended = true;
                continue;
            }
            Event::Scalar(value, style, anchor, t) => Node {
                shape: Shape::Scalar {
                    value: value.into_owned(),
                    plain: style == ScalarStyle::Plain,
                },
                flow: false,
                tag: tag(t),
                anchor,
                start,
                end,
            },
            Event::Alias(id) => Node {
                start,
                end,
                ..Node::new(Shape::Alias(id), false)
            },
            Event::SequenceStart(anchor, t) | Event::MappingStart(anchor, t) => {
                let shape = if is_seq {
                    Shape::Seq(vec![])
                } else {
                    Shape::Map(vec![])
                };
                let bracket = if is_seq { b'[' } else { b'{' };
                open.push(Node {
                    shape,
                    flow: text.as_bytes().get(start) == Some(&bracket),
                    tag: tag(t),
                    anchor,
                    start,
                    end: start,
                });
                keys.push(None);
                continue;
            }
            Event::SequenceEnd | Event::MappingEnd => {
                let mut node = open.pop().expect("an end follows its start");
                keys.pop();
                node.end = if node.flow {
                    end
                } else {
                    node.start.max(last_end(&node))
                };
                node
            }
            _ => continue,
        };
        match (open.last_mut(), keys.last_mut()) {
            (
                Some(Node {
                    shape: Shape::Seq(items),
                    ..
                }),
                _,
            ) => items.push(node),
            (
                Some(Node {
                    shape: Shape::Map(pairs),
                    ..
                }),
                Some(key),
            ) => match key.take() {
                Some(k) => pairs.push((k, node)),
                None => *key = Some(node),
            },
            _ => root = Some(node),
        }
    }
    Ok(root)
}

fn last_end(node: &Node) -> usize {
    match &node.shape {
        Shape::Seq(items) => items.last().map_or(node.start, |n| n.end),
        Shape::Map(pairs) => pairs.last().map_or(node.start, |(k, v)| v.end.max(k.end)),
        _ => node.end,
    }
}

/// How a string is written as YAML: plain when it reads back as the same
/// string, double-quoted when it would read as another type or holds a
/// character only escapes can carry, else single-quoted. Returns the text
/// and whether it is plain.
pub(super) fn format_scalar(value: &str, flow: bool) -> (String, bool) {
    if looks_typed(value) || value.chars().any(|c| c == '\n' || !printable(c)) {
        return (double_quoted(value), false);
    }
    if reads_back_plain(value, flow) {
        return (value.to_string(), true);
    }
    (format!("'{}'", value.replace('\'', "''")), false)
}

fn reads_back_plain(value: &str, flow: bool) -> bool {
    if value.is_empty() || value.contains(['\n', '\r']) {
        return false;
    }
    let text = if flow {
        format!("[{value}]\n")
    } else {
        format!("- {value}\n")
    };
    matches!(parse(&text), Ok(Some(Node { shape: Shape::Seq(items), .. }))
        if matches!(items.as_slice(), [n] if n.tag.is_none() && n.shape == Shape::Scalar { value: value.into(), plain: true }))
}

/// Whether a plain scalar with this text would read as something other
/// than a string: null, a bool (including the YAML 1.1 words), a number
/// or a date.
fn looks_typed(value: &str) -> bool {
    const WORDS: &[&str] = &[
        "", "~", "null", "Null", "NULL", "true", "True", "TRUE", "false", "False", "FALSE", "y",
        "Y", "yes", "Yes", "YES", "n", "N", "no", "No", "NO", "on", "On", "ON", "off", "Off",
        "OFF", ".nan", ".NaN", ".NAN", ".inf", ".Inf", ".INF", "+.inf", "+.Inf", "+.INF", "-.inf",
        "-.Inf", "-.INF", "<<",
    ];
    static NUMBER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let number = NUMBER.get_or_init(|| {
        regex::Regex::new(concat!(
            r"^(?:[-+]?(?:[0-9_]+|0x[0-9a-fA-F_]+|0o[0-7_]+|0b[01_]+)",
            r"|[-+]?(?:\.[0-9]+|[0-9]+(?:\.[0-9]*)?)(?:[eE][-+]?[0-9]+)?",
            r"|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+(?:\.[0-9_]*)?",
            r"|[0-9]{4}-[0-9]{1,2}-[0-9]{1,2}(?:[Tt ].*)?)$"
        ))
        .expect("the pattern is valid")
    });
    WORDS.contains(&value)
        || (value.contains(|c: char| c.is_ascii_digit()) && number.is_match(value))
}

/// The characters a quoted YAML scalar may hold as they are.
fn printable(c: char) -> bool {
    matches!(c, '\n' | '\u{20}'..='\u{7e}' | '\u{85}' | '\u{a0}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
        && c != '\u{feff}'
}

fn double_quoted(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\0' => out.push_str("\\0"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\x1b' => out.push_str("\\e"),
            '\u{85}' => out.push_str("\\N"),
            '\u{a0}' => out.push_str("\\_"),
            '\u{2028}' => out.push_str("\\L"),
            '\u{2029}' => out.push_str("\\P"),
            c if printable(c) => out.push(c),
            c if (c as u32) <= 0xff => out.push_str(&format!("\\x{:02X}", c as u32)),
            c if (c as u32) <= 0xffff => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push_str(&format!("\\U{:08X}", c as u32)),
        }
    }
    out.push('"');
    out
}

/// Writes `data` to `path` without following a symlink there: a cloned
/// project can plant `launchkit.yml -> ~/.bashrc`. The data goes to a
/// temporary file in the same directory that is renamed into place, so a
/// crash never leaves half a file. An existing file keeps its permissions;
/// a new one gets 0644.
pub fn write_file(path: &Path, data: &[u8]) -> Result<(), String> {
    use std::fs;
    let shown = path.display();
    let permissions = match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            return Err(format!("refusing to write {shown}: it is a symlink"))
        }
        Ok(m) if !m.is_file() => {
            return Err(format!(
                "refusing to write {shown}: it is not a regular file"
            ))
        }
        Ok(m) => Some(m.permissions()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("lstat {shown}: {}", fsutil::errno_text(&e))),
    };
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let os_error =
        |op: &str, e: std::io::Error| format!("{op} {shown}: {}", fsutil::errno_text(&e));
    let mut tmp = tempfile::Builder::new()
        .prefix(&format!(".{name}.tmp-"))
        .tempfile_in(dir)
        .map_err(|e| os_error("open", e))?;
    tmp.write_all(data).map_err(|e| os_error("write", e))?;
    #[cfg(unix)]
    let permissions = permissions.or_else(|| {
        use std::os::unix::fs::PermissionsExt;
        Some(fs::Permissions::from_mode(0o644))
    });
    if let Some(p) = permissions {
        fs::set_permissions(tmp.path(), p).map_err(|e| os_error("chmod", e))?;
    }
    tmp.persist(path).map_err(|e| os_error("rename", e.error))?;
    Ok(())
}

#[cfg(test)]
#[path = "ignore_tests.rs"]
mod tests;
