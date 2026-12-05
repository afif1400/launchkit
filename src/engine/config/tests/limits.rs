use super::*;
use crate::engine::yaml::DECODED_BYTES;
use crate::engine::MAX_LIST_TEXT;
use std::time::{Duration, Instant};

/// A `<<` chain as long as 8 MiB allows, padded with plain entries so the
/// aliasing limit lets it run, decodes on a 1 MiB stack, the main thread's
/// size on Windows. Go overflows its 1 GB stack on this file; at 300,000
/// links it gives the same error.
#[test]
fn decodes_the_longest_merge_chain_on_a_small_stack() {
    const LINKS: usize = 420_000;
    let mut yaml = String::from("x:\n- &b {}\n");
    for i in 1..LINKS {
        yaml.push_str(if i % 2 == 1 {
            "- &a {<<: *b}\n"
        } else {
            "- &b {<<: *a}\n"
        });
    }
    yaml.push_str("services:\n");
    for i in 0..100_000 {
        yaml.push_str(&format!("  s{i}: {{}}\n"));
    }
    yaml.push_str("  z: *a\n");
    assert!(yaml.len() <= MAX_CONFIG_BYTES as usize, "{}", yaml.len());
    let got = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || load_bytes(yaml.as_bytes()).map_err(|e| e.to_string()))
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(
        got.unwrap_err(),
        format!("failed to parse preflight.yml: unknown top-level key \"x\" at line 1{NEWER}")
    );
}

fn capped(lines: impl Iterator<Item = String>) -> String {
    let mut bytes = 0;
    let mut kept = Vec::new();
    let mut left_out = 0;
    for line in lines {
        if bytes < MAX_LIST_TEXT {
            bytes += line.len();
            kept.push(line);
        } else {
            left_out += 1;
        }
    }
    if left_out > 0 {
        kept.push(format!("{left_out} more errors left out"));
    }
    kept.join("; ")
}

#[test]
fn caps_duplicate_key_errors() {
    let got = load_bytes("a: b\n".repeat(4000).as_bytes())
        .unwrap_err()
        .to_string();
    let pairs = (1..=4000).flat_map(|first| {
        (first + 1..=4000).map(move |later| {
            format!("line {later}: mapping key \"a\" already defined at line {first}")
        })
    });
    assert_eq!(
        got,
        format!("failed to parse preflight.yml: {}", capped(pairs))
    );
}

fn capped_unknown_keys(lines: impl Iterator<Item = String>) -> String {
    format!("failed to parse preflight.yml: {}{NEWER}", capped(lines))
}

#[test]
fn caps_type_error_and_note_text() {
    const N: usize = 100_000;
    let allowlist = format!("checks: {{secrets: {{allowlist: [{}]}}}}\n", "1,".repeat(N));
    let error = "line 1: cannot unmarshal !!int `1` into config.SecretAllowlistEntry";
    assert_eq!(
        load_quickly(&allowlist),
        format!(
            "failed to parse preflight.yml: {}",
            capped(std::iter::repeat_n(error.to_string(), N))
        )
    );

    let ignore = format!("ignore: [{}]\n", numbered("zq#, ", N));
    let notes = load_bytes(ignore.as_bytes()).unwrap().notes;
    let (last, kept) = notes.split_last().unwrap();
    assert_eq!(
        kept[0],
        "ignore entry \"zq0\" is not a check or service ID, so it only skips a file named \"zq0\" at the project root in source scans; use \"zq0/**\" to skip a directory"
    );
    let text: usize = kept.iter().map(String::len).sum();
    assert!(text >= MAX_LIST_TEXT && text - kept[kept.len() - 1].len() < MAX_LIST_TEXT);
    assert_eq!(*last, format!("{} more notes left out", N - kept.len()));
}

fn service_and_ignore_entry(binary: &str) -> String {
    format!("projectName: &a !!binary {binary}\nservices: {{*a : {{declared: false}}}}\nignore: [*a, e]\n")
}

/// The undeclared-service note and the ignore notes share one budget, so an
/// aliased ID that fills it in the first is not quoted again in the second,
/// and one that half fills it leaves room only for the note that crosses.
#[test]
fn notes_share_one_budget() {
    let notes = |n: usize| {
        let yaml = service_and_ignore_entry(&"AQEB".repeat(n));
        load_bytes(yaml.as_bytes()).unwrap().notes
    };
    let service = |n: usize| {
        format!(
            "skipping undeclared service IDs this version does not know: \"{}\" (a newer Preflight may support them).",
            "\\x01".repeat(3 * n)
        )
    };
    let ignore = |n: usize| {
        let e = "\\x01".repeat(3 * n);
        format!("ignore entry \"{e}\" is not a check or service ID, so it only skips a file named \"{e}\" at the project root in source scans; use \"{e}/**\" to skip a directory")
    };
    assert_eq!(
        notes(87_382),
        [service(87_382), "2 more notes left out".to_string()]
    );
    assert_eq!(
        notes(23_334),
        [
            service(23_334),
            ignore(23_334),
            "1 more notes left out".to_string()
        ]
    );
}

/// Appends `line(0)`, `line(1)`, ... and then `tail`, up to the 8 MiB cap;
/// returns the line count.
fn fill_to_cap(yaml: &mut String, tail: &str, line: impl Fn(usize) -> String) -> usize {
    let mut i = 0;
    loop {
        let next = line(i);
        if yaml.len() + next.len() + tail.len() > MAX_CONFIG_BYTES as usize {
            yaml.push_str(tail);
            return i;
        }
        yaml.push_str(&next);
        i += 1;
    }
}

/// Loads `yaml`, which must fail, and in a release build checks it took
/// under 30 s: hostile input must finish in 5 s, with room for a busy CI
/// runner.
fn load_quickly(yaml: &str) -> String {
    let start = std::time::Instant::now();
    let got = load_bytes(yaml.as_bytes()).unwrap_err().to_string();
    if !cfg!(debug_assertions) {
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(30), "took {took:?}");
    }
    got
}

/// Go looks up each unknown key's path with a walk of the whole tree, so
/// 8 MiB of them runs for minutes there.
#[test]
fn loads_8_mib_of_unknown_keys_quickly() {
    let mut top = String::new();
    let n = fill_to_cap(&mut top, "", |i| format!("k{i}: 1\n"));
    assert_eq!(
        load_quickly(&top),
        capped_unknown_keys(
            (0..n).map(|i| format!("unknown top-level key \"k{i}\" at line {}", i + 1))
        )
    );

    let mut checks = String::from("checks:\n");
    let n = fill_to_cap(&mut checks, "", |i| format!("  k{i}: 1\n"));
    assert_eq!(
        load_quickly(&checks),
        capped_unknown_keys(
            (0..n).map(|i| format!("unknown key \"k{i}\" under checks: at line {}", i + 2))
        )
    );
}

/// An alias to a mapping 9,000 levels deep repeats its 18 KB path for every
/// unknown key in it, gigabytes of error text in Go; the cap keeps about
/// 1 MiB. The `ignore` list before it keeps the aliasing limit quiet.
#[test]
fn caps_unknown_key_errors_under_a_deep_alias() {
    const DEPTH: usize = 9000;
    const KEYS: usize = 20_000;
    let mut yaml = format!("x: {}&m {{", "{a: ".repeat(DEPTH));
    for i in 0..KEYS {
        yaml.push_str(&format!("k{i}: 1, "));
    }
    yaml.push_str(&format!("}}{}\nignore: [", "}".repeat(DEPTH)));
    fill_to_cap(&mut yaml, "a]\nchecks: *m\n", |_| "a, ".into());
    let path = vec!["a"; DEPTH].join(".");
    let lines = (0..KEYS).map(|i| format!("unknown key \"k{i}\" under x.{path}: at line 1"));
    assert_eq!(
        load_quickly(&yaml),
        capped_unknown_keys(
            std::iter::once("unknown top-level key \"x\" at line 1".into()).chain(lines)
        )
    );
}

/// How long loading `yaml` took, and its stderr text, rendered after the
/// clock stops.
fn timed_load(yaml: &str) -> (Duration, String) {
    let start = Instant::now();
    let got = load_bytes(yaml.as_bytes());
    let took = start.elapsed();
    let stderr = match got {
        Ok(cfg) => render_notes(&cfg.notes),
        Err(e) => e.to_string(),
    };
    (took, stderr)
}

fn numbered(line: &str, uses: usize) -> String {
    (0..uses)
        .map(|i| line.replace('#', &i.to_string()))
        .collect()
}

type Shape = fn(usize, usize) -> String;
/// The stderr text of a shape, given the size of its aliased value.
type Outcome = fn(usize) -> String;

const ALIAS_SHAPES: [(&str, Shape, Outcome); 5] = [
    (
        "type error",
        |size, uses| {
            format!(
                "projectName: &a !!map {}\nservices: {{{}}}\n",
                "x".repeat(size),
                numbered("s#: *a, ", uses)
            )
        },
        |size| {
            format!(
                "failed to parse preflight.yml: line 1: cannot unmarshal !!map{} into config.ServiceConfig",
                "x".repeat(size)
            )
        },
    ),
    (
        "ignore entries",
        |size, uses| {
            format!(
                "urls: {{staging: &a {}}}\nignore: [{}*a]\n",
                "k".repeat(size),
                "*a, ".repeat(uses)
            )
        },
        |size| {
            let e = "k".repeat(size);
            format!("Note: ignore entry \"{e}\" is not a check or service ID, so it only skips a file named \"{e}\" at the project root in source scans; use \"{e}/**\" to skip a directory\n")
        },
    ),
    (
        "merge key",
        |size, uses| {
            format!(
                "x: &a\n  ? {}\n  : 1\nservices: {{<<: [{}*a]}}\n",
                "k".repeat(size),
                "*a, ".repeat(uses)
            )
        },
        |_| {
            format!("failed to parse preflight.yml: unknown top-level key \"x\" at line 1; line 3: cannot unmarshal !!int `1` into config.ServiceConfig{NEWER}")
        },
    ),
    (
        "binary bool",
        |size, uses| {
            format!(
                "projectName: &a !!binary {}\nservices: {{{}}}\n",
                "QUJD".repeat(size / 4),
                numbered("s#: {declared: *a}, ", uses)
            )
        },
        |_| {
            "failed to parse preflight.yml: line 1: cannot unmarshal !!binary `QUJDQUJ...` into bool".into()
        },
    ),
    (
        "allowlist path",
        |size, uses| {
            format!(
                "checks:\n  secrets:\n    allowlist:\n    - &e {{path: '{}', reason: r}}\n{}",
                "p".repeat(size),
                numbered("    - {<<: *e, reason: r#}\n", uses)
            )
        },
        |_| String::new(),
    ),
];

#[test]
#[cfg_attr(debug_assertions, ignore = "times a release build")]
fn alias_uses_cost_the_same_whatever_the_value_size() {
    let (small, large, uses) = (512, 512 << 10, 20_000);
    let slack = Duration::from_millis(100);
    for (name, shape, outcome) in ALIAS_SHAPES {
        let time = |size, uses| {
            let (took, stderr) = timed_load(&shape(size, uses));
            assert!(stderr == outcome(size), "{name} gave {stderr:.300}");
            took
        };
        let base = time(small, uses);
        let once = time(large, uses);
        let twice = time(large, 2 * uses);
        assert!(
            once < base * 4 + slack,
            "{name}: {uses} uses of a {small}-byte value took {base:?}, of a {large}-byte value {once:?}"
        );
        assert!(
            twice < once * 3 + slack,
            "{name}: {uses} uses took {once:?}, {} took {twice:?}",
            2 * uses
        );
        assert!(twice < Duration::from_secs(5), "{name} took {twice:?}");
    }
}

#[test]
#[ignore]
fn load_config_dir_from_env() {
    let dir = std::env::var_os("PREFLIGHT_CONFIG_DIR").expect("set PREFLIGHT_CONFIG_DIR");
    let stderr = match load_for_scan(Path::new(&dir), true) {
        Ok(cfg) => render_notes(&cfg.notes),
        Err(exit) => exit.stderr,
    };
    eprint!("{stderr}");
}

/// YAML-token soup: the fuzz seeds, each cut at every length, then
/// random runs of tokens until there are `count` inputs.
fn token_soup(count: usize) -> Vec<Vec<u8>> {
    const TOKENS: &[&str] = &[
        "projectName",
        "ignore",
        "checks",
        "services",
        "emailAuth",
        "enabled",
        "declared",
        "a",
        "b:c",
        "http://x",
        "é",
        "İ",
        ":",
        ": ",
        " ",
        "  ",
        "\t",
        "\n",
        "\r\n",
        "\r",
        "\u{85}",
        "\u{2028}",
        "\u{feff}",
        "- ",
        "-",
        "[",
        "]",
        "{",
        "}",
        ",",
        "?",
        "? ",
        "!",
        "!a",
        "!!str",
        "!!binary ",
        "!<x>",
        "&a ",
        "*a",
        "<<: ",
        "'",
        "\"",
        "\\",
        "\\/",
        "\\x4",
        "\\u12",
        "#",
        " # c",
        "|",
        "|-",
        ">+2",
        "---",
        "...",
        "%YAML 1.2",
        "%TAG ! !x",
        "~",
        "0x1f",
        "1e3",
        "2001-01-01",
        "\u{0}",
        "\u{7}",
        "\u{1b}",
    ];
    const SEEDS: &[&str] = &[
        "ignore: [!a, b]",
        "ignore: [!a,b]",
        "x: [!,b]",
        "x: {!a,b: 1}",
        "projectName: \"\\",
        "projectName: \"\\/\"",
        "ignore: [!a[b]",
        "services: {a?b: {declared: false}}",
    ];
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut inputs: Vec<Vec<u8>> = SEEDS
        .iter()
        .flat_map(|seed| (0..=seed.len()).map(|n| seed.as_bytes()[..n].to_vec()))
        .collect();
    while inputs.len() < count {
        let mut input = Vec::new();
        if next() % 4 == 0 {
            input.extend_from_slice(SEEDS[next() as usize % SEEDS.len()].as_bytes());
        }
        for _ in 0..next() % 24 {
            input.extend_from_slice(TOKENS[next() as usize % TOKENS.len()].as_bytes());
        }
        if next() % 16 == 0 {
            input.push(next() as u8);
        }
        inputs.push(input);
    }
    inputs
}

#[test]
fn loader_never_panics_on_token_soup() {
    let count = if cfg!(debug_assertions) {
        5_000
    } else {
        200_000
    };
    let panics: Vec<String> = token_soup(count)
        .iter()
        .filter(
            |input| match std::panic::catch_unwind(|| load_bytes(input)) {
                Ok(Ok(_)) => false,
                Ok(Err(e)) => e.to_string().contains("internal error"),
                Err(_) => true,
            },
        )
        .map(|input| String::from_utf8_lossy(input).into_owned())
        .collect();
    assert!(
        panics.is_empty(),
        "{} inputs panicked or hit an internal error: {panics:?}",
        panics.len()
    );
}

/// The stderr text and the decoded string bytes of one load.
fn costs(input: &[u8]) -> (usize, usize) {
    let before = DECODED_BYTES.get();
    let stderr = match load_bytes(input) {
        Ok(cfg) => render_notes(&cfg.notes).len(),
        Err(e) => e.to_string().len(),
    };
    (stderr, DECODED_BYTES.get() - before)
}

/// The most stderr text one input byte can ask for beyond the capped
/// lists, measured with the release build: an ignore entry's note quotes it
/// three times and Go's quoting writes `\x01` or `\u00ad` for each such
/// character, 9.0 bytes per input byte (1 MB in, 9.0 MB out).
const STDERR_PER_INPUT_BYTE: usize = 10;
/// Decoded strings per input byte: each scalar at most once where it is
/// written, once under an alias, and once more as a merge key.
const DECODED_PER_INPUT_BYTE: usize = 3;
const CAPPED_TEXT: usize = 4 * MAX_LIST_TEXT + 1024;

fn assert_proportional(name: &str, input: &[u8]) {
    assert_costs_proportional(name, input.len(), costs(input));
}

fn assert_costs_proportional(name: &str, input: usize, (stderr, decoded): (usize, usize)) {
    assert!(
        stderr <= STDERR_PER_INPUT_BYTE * input + CAPPED_TEXT,
        "{name}: {stderr} bytes of stderr from {input} bytes"
    );
    assert!(
        decoded <= DECODED_PER_INPUT_BYTE * input + 64,
        "{name}: {decoded} decoded bytes from {input} bytes"
    );
}

/// The audit's alias shapes, scaled down: each repeats a large key, value
/// or error through an alias or a repeated key, which Go copies at each
/// use. Their stderr and decoded strings stay in proportion to the file.
#[test]
fn output_stays_proportional_to_input() {
    let big = |c: &str, n: usize| c.repeat(n);
    let uses = |line: &str, n: usize| {
        (1..=n)
            .map(|i| line.replace('#', &i.to_string()))
            .collect::<String>()
    };
    let shapes = [
        (
            "unknown key under an alias",
            format!(
                "services:\n  s0: &a\n    ? {}\n    : 1\n{}",
                big("k", 100_000),
                uses("  s#: *a\n", 2000)
            ),
        ),
        (
            "key with a newline under an alias",
            format!(
                "services:\n  s0: &a\n    ? \"{}\\nk\"\n    : 1\n{}",
                big("k", 100_000),
                uses("  s#: *a\n", 2000)
            ),
        ),
        (
            "ignore entries from one alias",
            format!(
                "urls: {{staging: &a {}}}\nignore: [{}a]\n",
                big("s", 100_000),
                big("*a, ", 5000)
            ),
        ),
        (
            "type error under an alias",
            format!(
                "ignore: [&a !!map {}, {}a]\n",
                big("x", 100_000),
                big("*a, ", 5000)
            ),
        ),
        (
            "duplicate long keys",
            big(&format!("? {}\n: 1\n", big("\u{ad}", 20_000)), 45),
        ),
        (
            "duplicate keys in a merged alias",
            format!(
                "services:\n  s: &a {{x, x, {}}}\n  t: {{<<: [{}*a]}}\n",
                uses("k#, ", 1000),
                big("*a, ", 2000)
            ),
        ),
        (
            "allowlist entries merging one alias",
            format!(
                "checks:\n  secrets:\n    allowlist:\n    - &e {{path: '{}', reason: r}}\n{}",
                big("p", 100_000),
                uses("    - {<<: *e, reason: r#}\n", 2000)
            ),
        ),
        (
            "unknown keys whose path a deep key on their line names",
            format!(
                "{{x: {{? {} : {{{}}}}}, checks: {{{}}}}}\n",
                big("k", 100_000),
                uses("k#: 1, ", 100),
                uses("k#: 1, ", 100)
            ),
        ),
        ("4,000 copies of a key", "a: b\n".repeat(4000)),
        (
            "a type error every 2 bytes",
            format!(
                "checks: {{secrets: {{allowlist: [{}]}}}}\n",
                "1,".repeat(100_000)
            ),
        ),
        (
            "a note per unique ignore entry",
            format!("ignore: [{}]\n", uses("e#, ", 100_000)),
        ),
        (
            "an ignore entry of control bytes",
            format!("ignore: [!!binary {}]\n", "AQEB".repeat(50_000)),
        ),
        (
            "an ignore entry of soft hyphens",
            format!("ignore: [{}]\n", big("\u{ad}", 50_000)),
        ),
        (
            "a type error every 3 bytes",
            format!("ignore: [{}{{}}]\n", big("{}, ", 50_000)),
        ),
        (
            "a service and an ignore entry quoting one alias",
            service_and_ignore_entry(&big("AQEB", 786_432)),
        ),
    ];
    for (name, yaml) in shapes {
        if let Err(e) = load_bytes(yaml.as_bytes()) {
            let e = e.to_string();
            assert!(!e.contains(": yaml: "), "{name} does not parse: {e:.200}");
        }
        assert_proportional(name, yaml.as_bytes());
    }
    for input in token_soup(if cfg!(debug_assertions) {
        5_000
    } else {
        50_000
    }) {
        assert_proportional(&String::from_utf8_lossy(&input), &input);
    }
}

type Input = fn() -> String;

fn tag_prefix_shape(prefix: usize, tag: impl Fn(usize) -> String) -> String {
    let mut yaml = format!("%TAG !a! {}\n---\nignore: [", "p".repeat(prefix));
    fill_to_cap(&mut yaml, "]\n", |i| format!("{} z,", tag(i)));
    yaml
}

/// 671,088 unique tags, each copying a 100-byte prefix: 64 bytes under
/// the 64 MiB the parser allows.
fn prefixes_up_to_the_limit() -> String {
    tag_prefix_shape(100, |i| match i {
        ..671_088 => format!("!a!{i}"),
        _ => "y".into(),
    })
}

/// Go copies the prefix into every tag and passes 2 GiB within a second.
#[test]
fn stops_copying_tag_prefixes_past_64_mib() {
    let notes = load_bytes(prefixes_up_to_the_limit().as_bytes())
        .unwrap()
        .notes;
    let note = |e: &str| {
        format!("ignore entry \"{e}\" is not a check or service ID, so it only skips a file named \"{e}\" at the project root in source scans; use \"{e}/**\" to skip a directory")
    };
    assert_eq!(notes, [note("z"), note("y z")]);
    assert_eq!(
        load_quickly(&tag_prefix_shape(1 << 20, |_| "!a!y".into())),
        "failed to parse preflight.yml: yaml: line 2: exceeded max tag prefix bytes of 67108864"
    );
}

const HOSTILE: [(&str, Input); 24] = [
    ("type error under an alias", || {
        (ALIAS_SHAPES[0].1)(3_900_000, 340_000)
    }),
    ("ignore entries from an alias", || {
        (ALIAS_SHAPES[1].1)(1 << 20, 100_000)
    }),
    ("merge key from an alias", || {
        (ALIAS_SHAPES[2].1)(1 << 20, 100_000)
    }),
    ("binary bool from an alias", || {
        (ALIAS_SHAPES[3].1)(256 << 10, 100_000)
    }),
    ("allowlist path from an alias", || {
        (ALIAS_SHAPES[4].1)(1 << 20, 100_000)
    }),
    ("duplicate keys in a merged alias", || {
        let mut yaml = format!(
            "services:\n  s: &a {{x, x, {}}}\n  t: {{<<: [",
            numbered("k#, ", 20_000)
        );
        fill_to_cap(&mut yaml, "*a]}\n", |_| "*a, ".into());
        yaml
    }),
    ("a type error every 2 bytes", || {
        let mut yaml = String::from("checks: {secrets: {allowlist: [");
        fill_to_cap(&mut yaml, "]}}\n", |_| "1,".into());
        yaml
    }),
    ("a note per unique ignore entry", || {
        let mut yaml = String::from("ignore: [");
        fill_to_cap(&mut yaml, "]\n", |i| format!("e{i},"));
        yaml
    }),
    ("an ignore entry of control bytes", || {
        let mut yaml = String::from("ignore: [!!binary ");
        fill_to_cap(&mut yaml, "]\n", |_| "AQEB".into());
        yaml
    }),
    ("empty mappings in ignore", || {
        let mut yaml = String::from("ignore: [");
        fill_to_cap(&mut yaml, "]\n", |_| "{},".into());
        yaml
    }),
    ("a mapping of one-letter keys", || {
        let mut yaml = String::from("x: {");
        fill_to_cap(&mut yaml, "}\n", |_| "a,".into());
        yaml
    }),
    ("a mapping of null keys", || {
        let mut yaml = String::from("x: {");
        fill_to_cap(&mut yaml, "}\n", |_| "~,".into());
        yaml
    }),
    ("undeclared services", || {
        let mut yaml = String::from("services: {");
        fill_to_cap(&mut yaml, "}\n", |i| format!("s{i},"));
        yaml
    }),
    ("unknown top-level keys", || {
        let mut yaml = String::new();
        fill_to_cap(&mut yaml, "", |i| format!("k{i}: 1\n"));
        yaml
    }),
    ("copies of one key", || {
        let mut yaml = String::new();
        fill_to_cap(&mut yaml, "", |_| "a: b\n".into());
        yaml
    }),
    ("long duplicate keys", || {
        format!("? {}\n: 1\n", "\u{ad}".repeat(93_000)).repeat(45)
    }),
    ("deep flow nesting", || {
        let n = (MAX_CONFIG_BYTES as usize - 20) / 2;
        format!("ignore: {}{}\n", "[".repeat(n), "]".repeat(n))
    }),
    ("a merge chain", || {
        let mut yaml = String::from("x:\n- &a0 {declared: true}\n");
        let mut i = 0;
        while yaml.len() + 64 < MAX_CONFIG_BYTES as usize {
            yaml.push_str(&format!("- &a{} {{<<: *a{i}}}\n", i + 1));
            i += 1;
        }
        yaml + &format!("services:\n  z: *a{i}\n")
    }),
    ("a service and an ignore entry quoting one alias", || {
        let n = (MAX_CONFIG_BYTES as usize - service_and_ignore_entry("").len()) / 4;
        service_and_ignore_entry(&"AQEB".repeat(n))
    }),
    ("4-letter unknown urls keys beside an empty merge", || {
        const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        let mut yaml = String::from("urls: {");
        fill_to_cap(&mut yaml, "<<: {}}\n", |i| {
            let mut key: String = (0..4)
                .map(|place| LETTERS[i / 62usize.pow(place) % 62] as char)
                .collect();
            key.push(',');
            key
        });
        yaml
    }),
    ("unique %TAG directives", || {
        let mut yaml = String::new();
        fill_to_cap(&mut yaml, "---\nprojectName: x\n", |i| {
            format!("%TAG !h{i}! t\n")
        });
        yaml
    }),
    ("tags naming the last of 2,000 %TAG directives", || {
        let mut yaml = numbered("%TAG !h#! t\n", 2000) + "---\nignore: [";
        fill_to_cap(&mut yaml, "]\n", |_| "!h1999!x y,".into());
        yaml
    }),
    ("a 1 MiB %TAG prefix on every tag", || {
        tag_prefix_shape(1 << 20, |_| "!a!y".into())
    }),
    (
        "unique tags copying 100-byte prefixes up to the limit",
        prefixes_up_to_the_limit,
    ),
];

#[cfg(unix)]
fn peak_memory() -> u64 {
    // SAFETY: getrusage only writes the struct it is given.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        assert_eq!(libc::getrusage(libc::RUSAGE_SELF, &mut usage), 0);
        usage
    };
    let max = usage.ru_maxrss as u64;
    if cfg!(target_os = "macos") {
        max
    } else {
        max * 1024
    }
}

#[test]
#[ignore]
fn hostile_inputs_stay_within_limits() {
    let mut runs: Vec<(String, &str, String)> = HOSTILE
        .iter()
        .map(|(name, _)| {
            (
                name.to_string(),
                "PREFLIGHT_HOSTILE_SHAPE",
                name.to_string(),
            )
        })
        .collect();
    if let Ok(dirs) = std::env::var("PREFLIGHT_HOSTILE_DIRS") {
        for dir in dirs.split(':') {
            let mut files: Vec<PathBuf> = fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter_map(|path| match path.extension() {
                    Some(e) if e == "yml" => Some(path),
                    _ => Some(path.join("preflight.yml")).filter(|p| p.is_file()),
                })
                .collect();
            assert!(!files.is_empty(), "{dir} holds no .yml or */preflight.yml");
            files.sort();
            runs.extend(files.into_iter().map(|file| {
                let file = file.display().to_string();
                (file.clone(), "PREFLIGHT_HOSTILE_FILE", file)
            }));
        }
    }
    let mut failures = Vec::new();
    for (name, var, value) in runs {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "engine::config::tests::limits::hostile_input",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .env(var, value)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let report = stdout.lines().find(|l| l.starts_with("hostile\t"));
        eprintln!("{name}\t{}", report.unwrap_or("no report"));
        let peak = report.and_then(|l| l.rsplit('\t').next()?.parse::<u64>().ok());
        if !out.status.success() {
            failures.push(format!("{name}: {}", String::from_utf8_lossy(&out.stderr)));
        } else if cfg!(unix) && peak.is_none_or(|peak| peak >= 1 << 30) {
            failures.push(format!("{name}: peak memory {peak:?} bytes"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore]
fn hostile_input() {
    let input = match std::env::var("PREFLIGHT_HOSTILE_SHAPE") {
        Ok(name) => (HOSTILE.iter().find(|(n, _)| *n == name).unwrap().1)().into_bytes(),
        Err(_) => fs::read(std::env::var("PREFLIGHT_HOSTILE_FILE").unwrap()).unwrap(),
    };
    assert!(
        input.len() <= MAX_CONFIG_BYTES as usize,
        "{} bytes",
        input.len()
    );
    let start = Instant::now();
    let (stderr, decoded) = costs(&input);
    let took = start.elapsed();
    assert_costs_proportional("hostile input", input.len(), (stderr, decoded));
    #[cfg(unix)]
    let peak = peak_memory();
    #[cfg(not(unix))]
    let peak = 0;
    println!(
        "hostile\t{}\t{stderr}\t{decoded}\t{:.3}s\t{peak}",
        input.len(),
        took.as_secs_f64()
    );
    assert!(took < Duration::from_secs(5), "took {took:?}");
}
