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
            1, 2, 4, 8, 18, 37, 75, 151, 341, 625, 1024, 1479, 2048, 2787, 3697, 4835, 6257, 8021,
            10240, 13027, 16497, 20821, 26225, 32995, 41472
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
