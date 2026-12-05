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

/// The lines Go would write, kept while their text stays under the cap
/// (the line that crosses it is kept too), then a count of the rest.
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

/// A type error for each of 100,000 allowlist entries, or a note for each
/// of 100,000 ignore entries, keeps about 1 MiB of text and counts the rest.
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
    assert_eq!(
        *last,
        format!(
            "{} more notes about ignore entries left out",
            N - kept.len()
        )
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

/// How long loading `yaml` takes.
fn load_time(yaml: &str) -> Duration {
    let start = Instant::now();
    let _ = load_bytes(yaml.as_bytes());
    start.elapsed()
}

/// `uses` copies of `line`, with `#` replaced by the copy's index.
fn numbered(line: &str, uses: usize) -> String {
    (0..uses)
        .map(|i| line.replace('#', &i.to_string()))
        .collect()
}

/// A file built from a value size and a use count.
type Shape = fn(usize, usize) -> String;

/// The audit's alias shapes, each a file where `uses` aliases reach one
/// `size`-byte value: a type error under `!!map`, ignore entries, a `<<`
/// merge key, `!!binary` decoded as a bool, and an allowlist path.
const ALIAS_SHAPES: [(&str, Shape); 5] = [
    ("type error", |size, uses| {
        format!(
            "projectName: &a !!map {}\nservices: {{{}}}\n",
            "x".repeat(size),
            numbered("s#: *a, ", uses)
        )
    }),
    ("ignore entries", |size, uses| {
        format!(
            "urls: {{staging: &a {}}}\nignore: [{}a]\n",
            "k".repeat(size),
            "*a, ".repeat(uses)
        )
    }),
    ("merge key", |size, uses| {
        format!(
            "x: &a\n  ? {}\n  : 1\nservices: {{<<: [{}*a]}}\n",
            "k".repeat(size),
            "*a, ".repeat(uses)
        )
    }),
    ("binary bool", |size, uses| {
        format!(
            "projectName: &a !!binary {}\nservices: {{{}}}\n",
            "QUJD".repeat(size / 4),
            numbered("s#: {declared: *a}, ", uses)
        )
    }),
    ("allowlist path", |size, uses| {
        format!(
            "checks:\n  secrets:\n    allowlist:\n    - &e {{path: '{}', reason: r}}\n{}",
            "p".repeat(size),
            numbered("    - {<<: *e, reason: r#}\n", uses)
        )
    }),
];

/// Each further use of an alias costs the same however large its value
/// is: a 512 KiB value loads about as fast as a 512-byte one, twice the
/// uses take about twice the time, and each file loads within 5 s.
#[test]
fn alias_uses_cost_the_same_whatever_the_value_size() {
    let (small, large, uses) = if cfg!(debug_assertions) {
        (64, 4 << 10, 500)
    } else {
        (512, 512 << 10, 20_000)
    };
    let slack = Duration::from_millis(100);
    for (name, shape) in ALIAS_SHAPES {
        let base = load_time(&shape(small, uses));
        let once = load_time(&shape(large, uses));
        let twice = load_time(&shape(large, 2 * uses));
        if cfg!(debug_assertions) {
            continue;
        }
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
/// What the four capped lists let through on top, plus fixed text.
const CAPPED_TEXT: usize = 4 * MAX_LIST_TEXT + 1024;

fn assert_proportional(name: &str, input: &[u8]) {
    let (stderr, decoded) = costs(input);
    assert!(
        stderr <= STDERR_PER_INPUT_BYTE * input.len() + CAPPED_TEXT,
        "{name}: {stderr} bytes of stderr from {} bytes",
        input.len()
    );
    assert!(
        decoded <= DECODED_PER_INPUT_BYTE * input.len() + 64,
        "{name}: {decoded} decoded bytes from {} bytes",
        input.len()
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

/// `assert_proportional` and a 5 s limit over every `.yml` file and
/// `*/preflight.yml` under the directories in PREFLIGHT_HOSTILE_DIRS
/// (`:`-separated), with a line per file.
#[test]
#[ignore]
fn hostile_files_stay_proportional() {
    let dirs = std::env::var("PREFLIGHT_HOSTILE_DIRS").expect("set PREFLIGHT_HOSTILE_DIRS");
    let mut files = Vec::new();
    for dir in dirs.split(':') {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "yml") {
                files.push(path);
            } else if path.join("preflight.yml").is_file() {
                files.push(path.join("preflight.yml"));
            }
        }
    }
    files.sort();
    for file in files {
        let input = fs::read(&file).unwrap();
        let start = std::time::Instant::now();
        let (stderr, decoded) = costs(&input);
        let took = start.elapsed();
        eprintln!(
            "{}\t{}\t{stderr}\t{decoded}\t{:.2}\t{:.3}s",
            file.display(),
            input.len(),
            stderr as f64 / input.len().max(1) as f64,
            took.as_secs_f64()
        );
        assert_proportional(&file.display().to_string(), &input);
        assert!(
            took < std::time::Duration::from_secs(5),
            "{} took {took:?}",
            file.display()
        );
    }
}
