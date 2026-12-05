use super::*;
use crate::engine::yaml::{DECODED_BYTES, MAX_TAG_PREFIX_BYTES};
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
    let fills = MAX_LIST_TEXT / 12 + 1;
    assert_eq!(
        notes(fills),
        [service(fills), "2 more notes left out".to_string()]
    );
    let partly = MAX_LIST_TEXT / 40;
    assert_eq!(
        notes(partly),
        [
            service(partly),
            ignore(partly),
            "1 more notes left out".to_string()
        ]
    );
}

/// Appends `line(0)`, `line(1)`, ... and then `tail`, up to `size` bytes;
/// returns the line count.
fn fill_to(yaml: &mut String, size: usize, tail: &str, line: impl Fn(usize) -> String) -> usize {
    let mut i = 0;
    loop {
        let next = line(i);
        if yaml.len() + next.len() + tail.len() > size {
            yaml.push_str(tail);
            return i;
        }
        yaml.push_str(&next);
        i += 1;
    }
}

const CAP: usize = MAX_CONFIG_BYTES as usize;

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
    let n = fill_to(&mut top, CAP, "", |i| format!("k{i}: 1\n"));
    assert_eq!(
        load_quickly(&top),
        capped_unknown_keys(
            (0..n).map(|i| format!("unknown top-level key \"k{i}\" at line {}", i + 1))
        )
    );

    let mut checks = String::from("checks:\n");
    let n = fill_to(&mut checks, CAP, "", |i| format!("  k{i}: 1\n"));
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
    fill_to(&mut yaml, CAP, "a]\nchecks: *m\n", |_| "a, ".into());
    let path = vec!["a"; DEPTH].join(".");
    let lines = (0..KEYS).map(|i| format!("unknown key \"k{i}\" under x.{path}: at line 1"));
    assert_eq!(
        load_quickly(&yaml),
        capped_unknown_keys(
            std::iter::once("unknown top-level key \"x\" at line 1".into()).chain(lines)
        )
    );
}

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

/// The longer of the CI and local stderr, and the decoded string bytes, of
/// one load.
fn costs(input: &[u8]) -> (usize, usize) {
    let before = DECODED_BYTES.get();
    let stderr = match load_bytes(input) {
        Ok(cfg) => render_notes(&cfg.notes).len(),
        Err(e) => [true, false]
            .map(|ci| config_exit(&e, ci).stderr.len())
            .into_iter()
            .max()
            .unwrap(),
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
const CAPPED_TEXT: usize = 4 << 20;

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
        (
            "every error list at its cap",
            format!(
                "{}{}checks: {{secrets: {{allowlist: [{}]}}}}\n",
                "a: b\n".repeat(4000),
                uses("k#: 1\n", 100_000),
                "1,".repeat(100_000)
            ),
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

/// A hostile input of at most the given size in bytes, with every
/// dimension that drives the work proportional to the size, so the
/// scaling check sees a quadratic loop as quadratic. A shape that a limit
/// cuts short at every size, such as deep flow nesting, is checked only at
/// 8 MiB.
type Input = fn(usize) -> String;

fn tag_prefix_shape(size: usize, prefix: usize, tag: impl Fn(usize) -> String) -> String {
    let mut yaml = format!("%TAG !a! {}\n---\nignore: [", "p".repeat(prefix));
    fill_to(&mut yaml, size, "]\n", |i| format!("{} z,", tag(i)));
    yaml
}

fn prefixes_up_to_the_limit(size: usize) -> String {
    tag_prefix_shape(size, 100, |i| {
        if i < MAX_TAG_PREFIX_BYTES / 100 {
            format!("!a!{i}")
        } else {
            "y".into()
        }
    })
}

/// Tags whose `%TAG` prefixes add up to exactly the 64 MiB limit, then
/// `extra`.
fn prefixes_to_the_byte(extra: &str) -> String {
    format!(
        "%TAG !a! {}\n%TAG !b! p\n---\nignore: [{}{extra}z]\n",
        "p".repeat(64),
        "!a!y z,".repeat(MAX_TAG_PREFIX_BYTES / 64)
    )
}

#[test]
fn stops_copying_tag_prefixes_past_64_mib() {
    assert_eq!(MAX_TAG_PREFIX_BYTES, 64 << 20);
    let notes = load_bytes(prefixes_to_the_byte("").as_bytes())
        .unwrap()
        .notes;
    assert_eq!(
        notes,
        ["ignore entry \"z\" is not a check or service ID, so it only skips a file named \"z\" at the project root in source scans; use \"z/**\" to skip a directory"]
    );
    assert_eq!(
        load_quickly(&prefixes_to_the_byte("!b!y z,")),
        "failed to parse preflight.yml: yaml: line 3: exceeded max tag prefix bytes of 67108864"
    );
}

/// `size / 840` nested block sequences, 9,986 at 8 MiB, just under the
/// scanner's 10,000, then `unit` repeated, then a token at column 0 that
/// closes every level.
fn comments_after_deep_nesting(size: usize, unit: &str) -> String {
    let mut yaml = "- ".repeat(size / 840) + "a\n";
    fill_to(&mut yaml, size, "b\n", |_| unit.into());
    yaml
}

const HOSTILE: [(&str, Input); 31] = [
    ("type error under an alias", |size| {
        (ALIAS_SHAPES[0].1)(size * 15 / 32, size / 25)
    }),
    ("ignore entries from an alias", |size| {
        (ALIAS_SHAPES[1].1)(size / 8, size / 84)
    }),
    ("merge key from an alias", |size| {
        (ALIAS_SHAPES[2].1)(size / 8, size / 84)
    }),
    ("binary bool from an alias", |size| {
        (ALIAS_SHAPES[3].1)(size / 32, size / 84)
    }),
    ("allowlist path from an alias", |size| {
        (ALIAS_SHAPES[4].1)(size / 8, size / 84)
    }),
    ("duplicate keys in a merged alias", |size| {
        let mut yaml = format!(
            "services:\n  s: &a {{x, x, {}}}\n  t: {{<<: [",
            numbered("k#, ", size / 420)
        );
        fill_to(&mut yaml, size, "*a]}\n", |_| "*a, ".into());
        yaml
    }),
    ("a type error every 2 bytes", |size| {
        let mut yaml = String::from("checks: {secrets: {allowlist: [");
        fill_to(&mut yaml, size, "]}}\n", |_| "1,".into());
        yaml
    }),
    ("a note per unique ignore entry", |size| {
        let mut yaml = String::from("ignore: [");
        fill_to(&mut yaml, size, "]\n", |i| format!("e{i},"));
        yaml
    }),
    ("an ignore entry of control bytes", |size| {
        let mut yaml = String::from("ignore: [!!binary ");
        fill_to(&mut yaml, size, "]\n", |_| "AQEB".into());
        yaml
    }),
    ("empty mappings in ignore", |size| {
        let mut yaml = String::from("ignore: [");
        fill_to(&mut yaml, size, "]\n", |_| "{},".into());
        yaml
    }),
    ("a mapping of one-letter keys", |size| {
        let mut yaml = String::from("x: {");
        fill_to(&mut yaml, size, "}\n", |_| "a,".into());
        yaml
    }),
    ("a mapping of null keys", |size| {
        let mut yaml = String::from("x: {");
        fill_to(&mut yaml, size, "}\n", |_| "~,".into());
        yaml
    }),
    ("undeclared services", |size| {
        let mut yaml = String::from("services: {");
        fill_to(&mut yaml, size, "}\n", |i| format!("s{i},"));
        yaml
    }),
    ("unknown top-level keys", |size| {
        let mut yaml = String::new();
        fill_to(&mut yaml, size, "", |i| format!("k{i}: 1\n"));
        yaml
    }),
    ("copies of one key", |size| {
        let mut yaml = String::new();
        fill_to(&mut yaml, size, "", |_| "a: b\n".into());
        yaml
    }),
    ("long duplicate keys", |size| {
        format!("? {}\n: 1\n", "\u{ad}".repeat(size / 91)).repeat(45)
    }),
    ("deep flow nesting", |size| {
        let n = (size - 20) / 2;
        format!("ignore: {}{}\n", "[".repeat(n), "]".repeat(n))
    }),
    ("a merge chain", |size| {
        let mut yaml = String::from("x:\n- &a0 {declared: true}\n");
        let mut i = 0;
        while yaml.len() + 64 < size {
            yaml.push_str(&format!("- &a{} {{<<: *a{i}}}\n", i + 1));
            i += 1;
        }
        yaml + &format!("services:\n  z: *a{i}\n")
    }),
    ("a service and an ignore entry quoting one alias", |size| {
        let n = (size - service_and_ignore_entry("").len()) / 4;
        service_and_ignore_entry(&"AQEB".repeat(n))
    }),
    ("4-letter unknown urls keys beside an empty merge", |size| {
        const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        let mut yaml = String::from("urls: {");
        fill_to(&mut yaml, size, "<<: {}}\n", |i| {
            let mut key: String = (0..4)
                .map(|place| LETTERS[i / 62usize.pow(place) % 62] as char)
                .collect();
            key.push(',');
            key
        });
        yaml
    }),
    ("unique %TAG directives", |size| {
        let mut yaml = String::new();
        fill_to(&mut yaml, size, "---\nprojectName: x\n", |i| {
            format!("%TAG !h{i}! t\n")
        });
        yaml
    }),
    ("tags naming the last of many %TAG directives", |size| {
        let mut yaml = String::new();
        let last = fill_to(&mut yaml, size / 64, "", |i| format!("%TAG !h{i}! t\n")) - 1;
        yaml.push_str("---\nignore: [");
        fill_to(&mut yaml, size, "]\n", |_| format!("!h{last}!x y,"));
        yaml
    }),
    ("a large %TAG prefix on every tag", |size| {
        tag_prefix_shape(size, size / 8, |_| "!a!y".into())
    }),
    (
        "unique tags copying 100-byte prefixes up to the limit",
        prefixes_up_to_the_limit,
    ),
    ("two-column comments after deep nesting", |size| {
        comments_after_deep_nesting(size, "#\n #\n")
    }),
    ("comments two columns apart after deep nesting", |size| {
        comments_after_deep_nesting(size, "#\n  #\n")
    }),
    ("three-column comments after deep nesting", |size| {
        comments_after_deep_nesting(size, "#\n #\n  #\n")
    }),
    ("tab-indented comments after deep nesting", |size| {
        comments_after_deep_nesting(size, "#\n\t#\n")
    }),
    ("a line comment on every key", |size| {
        let mut yaml = String::new();
        fill_to(&mut yaml, size, "", |i| format!("k{i}: 1 # c\n"));
        yaml
    }),
    ("foot comments at three columns", |size| {
        let mut yaml = String::from("a:\n  b:\n    c: 1\n");
        fill_to(&mut yaml, size, "d: 1\n", |_| {
            "    # x\n  # y\n# z\n".into()
        });
        yaml
    }),
    ("a comment after every flow entry", |size| {
        let mut yaml = String::from("[\n");
        fill_to(&mut yaml, size, "]\n", |_| "a, # c\n".into());
        yaml
    }),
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

/// Runs `test` in its own process with `var` set to `value`, killed after
/// 30 s so a regression fails instead of hanging. Returns the child's
/// stdout, or why it failed.
fn run_child(test: &str, var: &str, value: &str) -> Result<String, String> {
    let mut out = tempfile::tempfile().unwrap();
    let mut err = tempfile::tempfile().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            &format!("engine::config::tests::limits::{test}"),
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(var, value)
        .stdout(out.try_clone().unwrap())
        .stderr(err.try_clone().unwrap())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(30) {
            child.kill().unwrap();
            child.wait().unwrap();
            return Err(format!("{test} killed after 30 s"));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let read = |file: &mut fs::File| {
        use std::io::{Read, Seek};
        let mut text = String::new();
        file.rewind().unwrap();
        file.read_to_string(&mut text).unwrap();
        text
    };
    if status.success() {
        Ok(read(&mut out))
    } else {
        Err(read(&mut err))
    }
}

/// Every shape must scale linearly from 1 MiB to 4 MiB and, at 8 MiB,
/// load in 5 s, under 1 GiB, with output in proportion. Every file gets
/// the 8 MiB checks.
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
        let scaled = match var {
            "PREFLIGHT_HOSTILE_SHAPE" => run_child("hostile_shape_scales_linearly", var, &value),
            _ => Ok(String::new()),
        };
        let limits = run_child("hostile_input", var, &value);
        let report = match (scaled, limits) {
            (Ok(scaled), Ok(limits)) => {
                let line = |out: &str| {
                    let line = out.lines().find_map(|l| l.strip_prefix("hostile\t"));
                    line.unwrap_or("-").to_string()
                };
                Ok(format!("{}\t{}", line(&scaled), line(&limits)))
            }
            (scaled, limits) => Err([scaled.err(), limits.err()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n")),
        };
        eprintln!("{name}\t{}", report.as_deref().unwrap_or("failed"));
        match report {
            Err(e) => failures.push(format!("{name}: {e}")),
            Ok(report) => {
                let peak = report
                    .rsplit('\t')
                    .next()
                    .and_then(|p| p.parse::<u64>().ok());
                if cfg!(unix) && peak.is_none_or(|peak| peak >= 1 << 30) {
                    failures.push(format!("{name}: peak memory {peak:?} bytes"));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The fastest of three loads and renders of `input`, or the first that
/// takes over 5 s.
fn fastest_of_3(input: &[u8]) -> Duration {
    let mut fastest = Duration::MAX;
    for _ in 0..3 {
        let start = Instant::now();
        costs(input);
        let took = start.elapsed();
        fastest = fastest.min(took);
        if took > Duration::from_secs(5) {
            break;
        }
    }
    fastest
}

/// Quadrupling a shape's size may at most multiply its load time by 8,
/// plus 20 ms for timer and allocator noise: linear work grows 4 times,
/// quadratic work 16 times, so this fails once a third of the 1 MiB time
/// is quadratic. Linear shapes measured up to 5.0 on an M-series Mac.
const QUADRUPLING_BOUND: u32 = 8;
const SCALING_SLACK: Duration = Duration::from_millis(20);

#[test]
#[ignore]
fn hostile_shape_scales_linearly() {
    let name = std::env::var("PREFLIGHT_HOSTILE_SHAPE").unwrap();
    let shape = HOSTILE.iter().find(|(n, _)| *n == name).unwrap().1;
    let once = fastest_of_3(shape(1 << 20).as_bytes());
    let four = fastest_of_3(shape(4 << 20).as_bytes());
    println!("hostile\t{once:.3?}\t{four:.3?}");
    assert!(
        four <= once * QUADRUPLING_BOUND + SCALING_SLACK,
        "1 MiB took {once:?}, 4 MiB took {four:?}"
    );
}

#[test]
#[ignore]
fn hostile_input() {
    let input = match std::env::var("PREFLIGHT_HOSTILE_SHAPE") {
        Ok(name) => (HOSTILE.iter().find(|(n, _)| *n == name).unwrap().1)(CAP).into_bytes(),
        Err(_) => fs::read(std::env::var("PREFLIGHT_HOSTILE_FILE").unwrap()).unwrap(),
    };
    assert!(input.len() <= CAP, "{} bytes", input.len());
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
