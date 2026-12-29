//! Adds hooks to the text of a Claude Code settings file and takes them out
//! again. Every other byte stays as the user wrote it.

use serde_json::{json, value::RawValue, Error, Value};
use std::collections::BTreeMap;
use std::ops::Range;

type Members<'a> = BTreeMap<String, &'a RawValue>;

/// `text` with `handler` run on `event`, or None when it is there already.
/// One that Claude Code would not run each time, or not wait for, is not.
pub fn add(text: &str, event: &str, handler: &Value) -> Result<Option<String>, Error> {
    let there = find(text, |on, group, one| {
        // Claude Code ignores a matcher on Stop.
        let matcher = group.get("matcher").filter(|_| event != "Stop");
        on == event
            && matcher.is_none_or(|m| matches!(m.get(), r#""""# | r#""*""#))
            && ["type", "command"].iter().all(|k| one[k] == handler[k])
            && one
                .as_object()
                .is_some_and(|o| o.keys().all(|k| handler.get(k).is_some()))
    })?;
    if there.is_some() {
        return Ok(None);
    }
    let group = json!({ "hooks": [handler] });
    let top: Members = serde_json::from_str(text)?;
    let Some(hooks) = top.get("hooks") else {
        let item = member("hooks", &json!({ event: [group] }));
        return Ok(Some(insert(text, whole(text), 1, &item)));
    };
    let events: Members = serde_json::from_str(hooks.get())?;
    let Some(groups) = events.get(event) else {
        let item = member(event, &json!([group]));
        return Ok(Some(insert(text, span(text, hooks), 2, &item)));
    };
    let _: Vec<&RawValue> = serde_json::from_str(groups.get())?;
    let item = format!("{group:#}");
    Ok(Some(insert(text, span(text, groups), 3, &item)))
}

/// `text` without `handler`, and without the group, event and `hooks` that
/// held nothing else.
pub fn remove(text: &str, handler: &Value) -> Result<String, Error> {
    let mut text = text.to_string();
    while let Some(path) = find(&text, |_, _, one| one["command"] == handler["command"])? {
        // From the handler outwards, up to a container that holds more.
        let (within, items, at) = path
            .iter()
            .rev()
            .find(|(_, items, _)| items.len() > 1)
            .unwrap_or(&path[0]);
        text.replace_range(cut(within, items, *at), "");
    }
    Ok(text)
}

/// A container, its items, and which of them to follow.
type Step = (Range<usize>, Vec<Range<usize>>, usize);

/// The way to the first handler that is `wanted`, given its event and group:
/// through the settings, `hooks`, an event, a group and its handlers.
fn find(
    text: &str,
    wanted: impl Fn(&str, &Members, &Value) -> bool,
) -> Result<Option<Vec<Step>>, Error> {
    let top: Members = serde_json::from_str(text)?;
    let Some(hooks) = top.get("hooks") else {
        return Ok(None);
    };
    let events: Members = serde_json::from_str(hooks.get())?;
    for (event, groups) in &events {
        let list: Vec<&RawValue> = serde_json::from_str(groups.get())?;
        for group in &list {
            let fields: Members = serde_json::from_str(group.get())?;
            let Some(handlers) = fields.get("hooks") else {
                continue;
            };
            let each: Vec<&RawValue> = serde_json::from_str(handlers.get())?;
            for one in &each {
                let value: Value = serde_json::from_str(one.get())?;
                if wanted(event, &fields, &value) {
                    return Ok(Some(vec![
                        step(text, whole(text), top.values(), hooks, true),
                        step(text, span(text, hooks), events.values(), groups, true),
                        step(text, span(text, groups), list.iter(), group, false),
                        step(text, span(text, handlers), each.iter(), one, false),
                    ]));
                }
            }
        }
    }
    Ok(None)
}

fn step<'a>(
    text: &str,
    within: Range<usize>,
    values: impl Iterator<Item = &'a &'a RawValue>,
    follow: &RawValue,
    named: bool,
) -> Step {
    let mut items: Vec<_> = values.map(|v| span(text, v)).collect();
    items.sort_by_key(|item| item.start);
    let follow = span(text, follow).start;
    let at = items.iter().position(|i| i.start == follow).unwrap_or(0);
    if named {
        // An object's item starts at its name.
        let mut from = within.start + 1;
        for item in &mut items {
            item.start = from + text[from..].find('"').unwrap_or(0);
            from = item.end;
        }
    }
    (within, items, at)
}

/// What to delete for `items[at]` to go, with one comma beside it.
fn cut(within: &Range<usize>, items: &[Range<usize>], at: usize) -> Range<usize> {
    if at > 0 {
        items[at - 1].end..items[at].end
    } else if items.len() > 1 {
        items[0].start..items[1].start
    } else {
        within.start + 1..within.end - 1
    }
}

/// `item` as the last item of the object or array at `within`.
fn insert(text: &str, within: Range<usize>, depth: usize, item: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    // The settings' own indent: what stands before their first name.
    let unit = text[whole(text).start + 1..]
        .split_once('"')
        .and_then(|(before, _)| before.rsplit_once('\n'))
        .map_or("  ", |(_, indent)| indent);
    let line = |depth: usize, rest: &str| format!("{newline}{}{rest}", unit.repeat(depth));
    let item: String = item
        .lines()
        .map(|l| {
            let rest = l.trim_start();
            line(depth + (l.len() - rest.len()) / 2, rest)
        })
        .collect();
    let inner = text[within.start + 1..within.end - 1].trim_end();
    let end = within.start + 1 + inner.len();
    if inner.is_empty() {
        let close = line(depth - 1, "");
        format!("{}{item}{close}{}", &text[..end], &text[within.end - 1..])
    } else {
        format!("{},{item}{}", &text[..end], &text[end..])
    }
}

fn member(name: &str, value: &Value) -> String {
    format!("\"{name}\": {value:#}")
}

/// The settings object itself.
fn whole(text: &str) -> Range<usize> {
    text.find('{').unwrap_or(0)..text.rfind('}').map_or(text.len(), |i| i + 1)
}

/// Where `part`, which was borrowed from `text`, stands in it.
fn span(text: &str, part: &RawValue) -> Range<usize> {
    let start = part.get().as_ptr() as usize - text.as_ptr() as usize;
    start..start + part.get().len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handler(command: &str) -> Value {
        json!({ "type": "command", "command": command })
    }

    #[test]
    fn adding_and_removing_leaves_the_text_as_it_was() {
        let (start, stop) = (
            handler("launchkit hook start"),
            handler("launchkit hook stop"),
        );
        for text in [
            "{\n  \"model\": \"opus\"\n}\n",
            "{\n\t\"model\": \"opus\",\n\t\"permissions\": {\"allow\": [\"Bash(ls)\", \"Read\"]}\n}",
            "{\r\n    \"a\": 1\r\n}\r\n",
            "{\"a\":{\"hooks\":1}}",
            "{\n  \"hooks\": {\n    \"Stop\": [\n      { \"hooks\": [{ \"type\": \"command\", \"command\": \"say } done\" }] }\n    ]\n  },\n  \"z\": [ 1,2 ]\n}\n",
            "{\n  \"hooks\": {\n    \"PreToolUse\": [{\"matcher\": \"Bash\", \"hooks\": []}]\n  }\n}\n",
        ] {
            let one = add(text, "SessionStart", &start).unwrap().unwrap();
            let both = add(&one, "Stop", &stop).unwrap().unwrap();
            let read: Value = serde_json::from_str(&both).unwrap();
            assert_eq!(read["hooks"]["SessionStart"][0]["hooks"][0], start, "{both}");
            let stops = read["hooks"]["Stop"].as_array().unwrap();
            assert_eq!(stops.last().unwrap()["hooks"][0], stop, "{both}");
            assert_eq!(add(&both, "Stop", &stop).unwrap(), None);
            for order in [[&start, &stop], [&stop, &start]] {
                let left = remove(&both, order[0]).unwrap();
                assert_eq!(remove(&left, order[1]).unwrap(), text);
            }
        }
    }

    #[test]
    fn a_new_file_reads_like_one_claude_code_writes() {
        let text = add("{}\n", "Stop", &handler("x")).unwrap().unwrap();
        let read: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(text, format!("{read:#}\n"));
        assert_eq!(remove(&text, &handler("x")).unwrap(), "{}\n");
    }

    #[test]
    fn removing_finds_a_handler_the_user_moved() {
        let text = r#"{"hooks": {"Stop": [{"hooks": [{"command": "x"}, {"command": "mine"}]}], "Other": [{"hooks": [{"command": "x"}]}]}}"#;
        assert_eq!(
            remove(text, &handler("x")).unwrap(),
            r#"{"hooks": {"Stop": [{"hooks": [{"command": "mine"}]}]}}"#
        );
    }

    #[test]
    fn a_handler_that_would_not_run_each_time_does_not_count() {
        let ours = json!({ "type": "command", "command": "x", "timeout": 60 });
        let groups = |event: &str, group: &str| format!(r#"{{"hooks": {{"{event}": [{group}]}}}}"#);
        let plain = r#"{"hooks": [{"type": "command", "command": "x"}]}"#;
        for (event, on, group, there) in [
            ("Stop", "Stop", plain, true),
            (
                "Stop",
                "Stop",
                r#"{"hooks": [{"type": "command", "command": "x", "timeout": 120}]}"#,
                true,
            ),
            (
                "Stop",
                "Stop",
                r#"{"matcher": "a", "hooks": [{"type": "command", "command": "x"}]}"#,
                true,
            ),
            (
                "SessionStart",
                "SessionStart",
                r#"{"matcher": "", "hooks": [{"type": "command", "command": "x"}]}"#,
                true,
            ),
            (
                "SessionStart",
                "SessionStart",
                r#"{"matcher": "clear", "hooks": [{"type": "command", "command": "x"}]}"#,
                false,
            ),
            ("Stop", "PreCompact", plain, false),
            (
                "Stop",
                "Stop",
                r#"{"hooks": [{"type": "command", "command": "x", "async": true}]}"#,
                false,
            ),
            (
                "Stop",
                "Stop",
                r#"{"hooks": [{"type": "command", "command": "x", "args": []}]}"#,
                false,
            ),
            (
                "Stop",
                "Stop",
                r#"{"hooks": [{"type": "prompt", "command": "x"}]}"#,
                false,
            ),
        ] {
            let text = groups(on, group);
            let added = add(&text, event, &ours).unwrap();
            assert_eq!(added.is_none(), there, "{event}: {text}");
            if let Some(added) = added {
                assert_eq!(add(&added, event, &ours).unwrap(), None, "{added}");
                // Taking it out also takes out the one that did not run.
                assert_eq!(remove(&added, &ours).unwrap(), "{}", "{added}");
            }
        }
    }

    #[test]
    fn text_that_is_not_settings_is_an_error() {
        for text in [
            "",
            "[]",
            "{\"hooks\": []}",
            "{\"hooks\": {\"Stop\": {}}}",
            "{ // note\n}",
        ] {
            assert!(add(text, "Stop", &handler("x")).is_err(), "{text}");
        }
    }
}
