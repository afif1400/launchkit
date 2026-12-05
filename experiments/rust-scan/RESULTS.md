# PP-17: Rust port of `debug_statements`, results

The port is experimental. It is a standalone crate and nothing in `launchkit` or the Makefile builds it. This file records facts only. It makes no go/no-go recommendation.

## What was ported

The Go engine check `debug_statements` was ported to Rust as `rust-scan`. `rust-scan [--root DIR]` prints the same check object that `launchkit-engine scan --ci --format json --only debug_statements` prints, and it exits with the same code: 0 pass, 1 warn or inconclusive, 2 error. `rust-scan --findings --root DIR` prints every finding without the 5-item cap, which `compare.py` uses.

Line counts use `wc -l` and exclude tests:

| Go source (engine/, pinned at master 39b73cc) | Lines |
|---|---|
| internal/checks/debug_statements.go | 1125 |
| internal/checks/source_walk.go | 245 |
| internal/checks/file_coverage.go (uses `example`; `RunServiceCheck` not ported) | 39 |
| internal/checks/readfile.go | 42 |
| internal/checks/strings.go | 31 |
| internal/checks/checks.go lines 585–688 (`toolchainDirs`, comment strippers) | 104 |
| internal/fsutil/fsutil.go + open_unix.go (only `ReadFile`/`OpenRegularFile` used, ~50 lines of them) | 201 |
| internal/gitutil/gitutil.go (`Command` hardening) | 105 |
| **Total, whole files** | **1892** (core check + walk + helpers ≈ 1590) |

| Rust source (experiments/rust-scan/src) | Lines |
|---|---|
| debug.rs (patterns, walk, guard scanner, code examples) | 819 |
| walk.rs (walk policy, git tracked set, coverage, safe read) | 239 |
| text.rs (Go regexp translation, TrimSpace/ToLower, comment helpers) | 244 |
| glob.rs (doublestar v4.10.4 `Match`, a dependency on the Go side) | 315 |
| main.rs (CLI, `ignore:` reader, result/JSON, exit code) | 154 |
| **Total** | **1771** (1456 without glob.rs) |

Tests: the Go tests cover 517 lines in the four `debug_*_test.go` files, plus 24 lines of `TestDebugGuardPolarityScopeAndStrings`. Their Rust ports in `src/tests.rs` are 368 lines. The Rust lines are formatted up to about 120 columns, so line counts are only a rough size comparison.

## Dependencies (pinned in Cargo.lock)

- `regex` 1.13.2, which pulls in `regex-automata` 0.4.19, `regex-syntax` 0.8.12, `aho-corasick` 1.1.5 and `memchr` 2.8.3.
- `serde_json` 1.0.154, which pulls in `serde` 1.0.229, `itoa` 1.0.19 and `ryu`.
- No `libc`. The open flags O_NONBLOCK and O_NOFOLLOW are hard-coded per OS in `walk.rs`.

The Go side uses `github.com/bmatcuk/doublestar/v4` v4.10.4 and the standard library `regexp`.

## Test parity

`cargo test` in `experiments/rust-scan` gives 13 passed, 0 failed and 1 ignored.

| Go test | Rust test | Result |
|---|---|---|
| TestScanForDebugStatements (6 cases) | scan_for_debug_statements | pass |
| TestScanForDebugStatementsSkipsToolchainAndWorktreeDirs | skips_toolchain_and_worktree_dirs | pass |
| TestSearchForPatternsSkipsWorktreesButNotRoot | not ported | It tests the service search (`searchForPatterns`), which is out of scope |
| TestDebugGuardForms (62 cases) | debug_guard_forms | pass |
| TestDebugScanIsLinear | debug_scan_is_linear | pass |
| TestDebugScanHonorsCancellation | debug_scan_honors_cancellation | `#[ignore]`: the port has no cancellation context, because it is a one-shot CLI |
| TestDebugGuardStateMatchesReplay | debug_guard_state_matches_replay | pass |
| TestDebugStatementsNotFlagged | debug_statements_not_flagged | pass |
| TestDebugStatementsFound | debug_statements_found | pass |
| TestDebugStatementsOutputDirs (with git) | debug_statements_output_dirs | pass |
| TestDebugStatementsFalsePositives | debug_statements_false_positives | pass |
| TestDebugStatementsRealOnesStillFound | debug_statements_real_ones_still_found | pass |
| TestDebugStatementsSkipFilesByName | debug_statements_skip_files_by_name | pass |
| TestDebugStatementsGuardNeedsCondition | debug_statements_guard_needs_condition | pass |
| TestDebugGuardPolarityScopeAndStrings | debug_guard_polarity_scope_and_strings | pass |

The 14 Go counterparts were run on the engine with `go test -count=1 -run 'TestScanForDebugStatements|TestDebug' ./internal/checks`. All 14 pass.

## Differential results

The table comes from `results.json`, produced by `compare.py --runs 7`. For each corpus, the engine and rust-scan each ran 7 times, every run a fresh process, alternating which tool went first.

Each corpus was compared on the check JSON fields (passed, severity, inconclusive, message, suggestions, file_coverage including examples), the process exit code, and the full ordered finding list. The Go side of that list comes from a dump helper built from a temporary copy of `engine/`.

The "ms" columns are the median wall time of the whole process. For the engine that includes CLI startup and config loading. Peak RSS is `ru_maxrss` from `os.wait4`, maximum over the 7 runs.

| Corpus | Files scanned | Findings Go / Rust | Identical | Exit Go / Rust | Median ms Go / Rust | Peak RSS MiB Go / Rust |
|---|---|---|---|---|---|---|
| parity-clean | 1 | 0 / 0 | yes | 0 / 0 | 15.5 / 13.4 | 18.3 / 5.6 |
| parity-broken | 1 | 1 / 1 | yes | 1 / 1 | 15.3 / 13.3 | 18.3 / 5.7 |
| parity-literal | 1 | 0 / 0 | yes | 0 / 0 | 15.7 / 13.5 | 18.2 / 5.7 |
| parity-oversized | 0 | 0 / 0 | yes | 1 / 1 | 15.5 / 13.4 | 18.2 / 5.6 |
| parity-perf-201 | 201 | 0 / 0 | yes | 0 / 0 | 67.9 / 30.1 | 22.9 / 5.9 |
| gen-guards (every guard case, one dir each) | 76 | 31 / 31 | yes | 1 / 1 | 18.7 / 15.9 | 18.5 / 6.1 |
| gen-text (heredocs, fences, `<pre>`/`<code>`, block comments, print_r, Unicode, CRLF, …) | 24 | 27 / 27 | yes | 1 / 1 | 16.2 / 14.2 | 18.4 / 6.1 |
| gen-toolchain/deps | 1 | 1 / 1 | yes | 1 / 1 | 15.1 / 13.3 | 18.6 / 5.7 |
| gen-not-flagged | 3 | 0 / 0 | yes | 0 / 0 | 14.5 / 12.2 | 18.4 / 5.7 |
| gen-found | 12 | 17 / 17 | yes | 1 / 1 | 15.7 / 13.9 | 18.5 / 5.8 |
| gen-review | 9 | 7 / 7 | yes | 1 / 1 | 15.6 / 13.6 | 18.4 / 5.8 |
| gen-skip-names | 7 | 7 / 7 | yes | 1 / 1 | 15.6 / 13.5 | 18.3 / 5.7 |
| gen-replay | 3 | 4 / 4 | yes | 1 / 1 | 15.7 / 13.8 | 18.2 / 5.7 |
| gen-output-nogit | 3 | 3 / 3 | yes | 1 / 1 | 15.1 / 13.3 | 18.4 / 5.7 |
| gen-output-git (tracked vs untracked public/, dist/, out/, monorepo apps/*) | 6 | 6 / 6 | yes | 1 / 1 | 15.5 / 13.4 | 18.4 / 5.7 |
| gen-output-git-subdir (scan root inside a repo) | 2 | 2 / 2 | yes | 1 / 1 | 15.8 / 13.4 | 18.4 / 5.7 |
| gen-ignore | 3 | 3 / 3 | yes | 1 / 1 | 15.3 / 13.5 | 18.5 / 5.7 |
| gen-ignore-edge | 6 | 6 / 6 | yes | 1 / 1 | 15.8 / 13.6 | 18.6 / 5.7 |
| gen-ignore-flow | 8 | 8 / 8 | yes | 1 / 1 | 15.8 / 13.7 | 18.3 / 5.7 |
| gen-ignore-rune (`?` on `é`) | 3 | 3 / 3 | yes | 1 / 1 | 14.3 / 11.9 | 18.5 / 5.7 |
| gen-ignore-class (`[!a]` on `é`, `[/]` on a slash) | 3 | 3 / 3 | yes | 1 / 1 | 15.2 / 13.2 | 18.4 / 5.7 |
| gen-ignore-comment (quoted globs before `# comment`) | 1 | 1 / 1 | yes | 1 / 1 | 16.9 / 15.2 | 18.4 / 5.7 |
| gen-coverage (bundles, 6 oversized, symlinks, chmod 000 file and dir, FIFO, invalid UTF-8, 7-finding cap) | 5 | 11 / 11 | yes | 1 / 1 | 15.9 / 13.7 | 18.4 / 5.7 |
| gen-incomplete | 1 | 0 / 0 | yes | 1 / 1 | 15.2 / 13.4 | 18.1 / 5.7 |
| gen-bundled-only | 0 | 0 / 0 | yes | 1 / 1 | 16.1 / 13.9 | 18.3 / 5.6 |
| gen-cfg-panic (see gap 1) | n/a | panic / panic | yes | 2 / 2 | 14.5 / 13.2 | 18.4 / 5.8 |
| gen-empty | 0 | 0 / 0 | yes | 0 / 0 | 15.5 / 13.4 | 18.5 / 5.6 |
| repo-next-commerce | 64 | 5 / 5 | yes | 1 / 1 | 28.0 / 18.0 | 21.1 / 6.2 |
| repo-rails-maybe | 974 | 0 / 0 | yes | 0 / 0 | 214.7 / 67.8 | 24.3 / 7.2 |
| repo-laravel-koel | 1899 | 2 / 2 | yes | 1 / 1 | 430.1 / 125.9 | 24.4 / 7.6 |
| repo-django-djangoproject | 375 | 2 / 2 | yes | 1 / 1 | 189.3 / 64.7 | 25.2 / 8.5 |
| repo-rails-mastodon | 2976 | 1 / 1 | yes | 1 / 1 | 690.4 / 234.6 | 27.1 / 19.4 |
| self-launchkit (clone of 7f3fa67) | 97 | 0 / 0 | yes | 0 / 0 | 86.9 / 37.7 | 23.4 / 7.3 |

All 33 of 33 corpora were identical on every compared field. No mismatch was seen in the final run.

`compare.py` exits 1 if any corpus differs. It stops with an error if either tool prints a malformed check object or finding list, exits with a code other than 0, 1 or 2, if a finding dump fails, if a timed run's exit code or check object differs from the checked run, or if a scan panics anywhere except `gen-cfg-panic`. There both tools must panic and exit 2.

Four findings came up during development and all were fixed in the port. The first was a lossy double-quoted YAML string in the `ignore:` reader. The second was a missing directory in `build_parity`, which was a harness bug. The third was that `globset` matched bytes where doublestar matches runes, so `src/?.js` and `src/[!a].js` did not match `src/é.js`. The port now uses `glob.rs`, a line-for-line port of doublestar's `Match`. The fourth was that the `ignore:` reader dropped a quoted glob followed by a `# comment`. The last two were found in review and are covered by the `gen-ignore-rune`, `gen-ignore-class` and `gen-ignore-comment` corpora.

Caveats on the evidence:

- The real repos produced few findings: 10 in total across 6,288 scanned files. They mostly exercise the walk, skip rules, coverage counting and pattern matching on code with no findings. They do not exercise the guard scanner on real findings. The generated corpora carry the guard coverage.
- Timings are whole processes on one machine. The two tools do not do the same amount of non-scan work: the engine also loads config, builds its catalog and writes the full report JSON. The numbers measure end-to-end CLI time, not the scan loop alone.

### Ignore-glob probe (doublestar v4.10.4 vs globset 0.4.22, before the switch to `glob.rs`)

35 patterns were run one at a time against the same 15-file tree. Each pattern sat in its own `ignore:` list, and the engine's scanned count was compared with rust-scan's. The patterns were:

`legacy**`, `src/**.js`, `{src/{a,c},x}/*.ts`, `[!k]*.JS`, `./keep.js`, `**`, `*`, `**/*`, `legacy/**`, `legacy/**/`, `**/deep/**`, `src/**/q.debug.js`, `**/q.debug.js`, `src/*/`, `a/**/d.js`, `a/**/**/d.js`, `a/*/c/**`, `{legacy,src/b}/**`, `src/[a-b]/*.ts`, `src/[^a]/*.ts`, `src/\[x\].js`, `src/[[]x].js`, `*.JS`, `*.js`, `**/.dot.js`, `src/*.js`, `/keep.js`, `keep.js/`, `src/{}/x`, `src/{a,}/one.ts`, `legacy/*/`, `a/**/c/d.js`, `**/b/**`, `*/a/*.ts`, `src/?/*.ts`.

All 35 matched. The first probe run showed one difference, `"src/\\[x\\].js"`. It came from the YAML reader, not globset, and was fixed. This probe is an ad-hoc script and is not part of `compare.py`. Only the gen-ignore* corpora are part of `compare.py`. The probe used ASCII names only, which is why it missed the rune difference.

## Machine and toolchains

- Apple M4 Pro, 14 cores, 48 GiB RAM, macOS 27.2 (build 26B5101f).
- Go toolchain go1.26.11: go.mod says `go 1.26.0` and `toolchain go1.26.11`, and `go version -m target/release/launchkit-engine` reports `go1.26.11`. The engine was built with `make build`, which runs `go build -trimpath`.
- rustc 1.93.0 (254b59607 2026-01-19) and cargo 1.93.0. rust-scan was built with `cargo build --release`, using the default release profile.
- git 2.54.0 (Apple Git-157) and Python 3.14.3.

## Reproduce

```sh
cd <launchkit checkout>
make build
cargo build --release --manifest-path experiments/rust-scan/Cargo.toml
(cd experiments/rust-scan && cargo test)
python3 experiments/rust-scan/compare.py --runs 7 --repos-dir /some/cache/dir   # writes experiments/rust-scan/results.json
```

`compare.py` needs network access the first time, to shallow-fetch the pinned repos. It also needs `go` on PATH to build the uncapped Go dump helper from a temporary copy of `engine/`. `--skip-repos` runs the offline corpora only.

Real repos, each fetched with `git fetch --depth 1 origin <sha>`:

| Name | URL | Commit |
|---|---|---|
| next-commerce | https://github.com/vercel/commerce | f7521d57d29f0eb3d23c1399cf9bb299d61fcd21 |
| rails-maybe | https://github.com/maybe-finance/maybe | 77b5469832758d1cbee1a940f3012a1ae1c74cd3 |
| laravel-koel | https://github.com/koel/koel | b5a0069bcc20c67ba6aff429e7c59b4db7f8c73e |
| django-djangoproject | https://github.com/django/djangoproject.com | 4a4d61c8c9b93806bb27e3bfc5f14e81f8303dde |
| rails-mastodon | https://github.com/mastodon/mastodon | 230877f62396a1fdc0b0f71fa6fd56a0f56e1ef8 |

`compare.py` writes a minimal untracked `preflight.yml` (`projectName`, `stack`) into each corpus root, because the engine refuses to run without one.

## Compatibility gaps

1. **Panic in the Go engine, reproduced on purpose.** A line whose masked code ends exactly in `#[cfg(` panics the Go check. This is the opening line of a multi-line `#[cfg(\n debug_assertions\n)]`. The guard scanner only replays that line when a later debug statement exists in the same `.rs` file.
   - Cause: `engine/internal/checks/debug_statements.go:640-644` sets `end = len(code)-1` when no closing paren is found. The code then slices `raw[open+1:end]` with `open+1 > end`.
   - Effect: `runOneCheck` (`engine/cmd/scan.go:526-529`) turns the panic into `severity: error`, with the message `Check failed: panic: runtime error: slice bounds out of range [6:5]`, and the exit code is 2.
   - In the port: `debug.rs` `go_slice` re-raises the same panic text, and `main.rs` catches it the way `runOneCheck` does.
   - Evidence: corpus `gen-cfg-panic`.
   - Any migration has to choose between keeping this bug and fixing it in both engines.
2. **Regex semantics.** Every Go pattern is compiled through `text.rs` `go_re`, and none was hand-rewritten. The translator makes these changes:
   - `\w`, `\s` and `\b` become Go's ASCII forms. The Rust `\s` includes `\v`; Go's does not.
   - `.` and negated classes also accept a single invalid UTF-8 byte. Go matches such a byte as U+FFFD.
   - Unicode mode stays on, so `(?i)` folds like Go: `s`/`ſ` and `k`/`K` (the Kelvin sign).

   `regex::bytes` is used throughout, so file bytes are never converted to UTF-8. The translator only handles the syntax these patterns use. It does not cover Go-only syntax such as `\Q...\E` or `\C`, and the patterns contain neither. No match difference was observed, including in the Unicode and invalid UTF-8 fixtures in `gen-text` and `gen-coverage`.
3. **Go string functions re-implemented by hand.**
   - `strings.TrimSpace` uses Unicode White_Space, so a leading NBSP counts as indentation. The fixture `unicode-nbsp.js` covers this.
   - `strings.ToLower` uses the simple per-rune mapping, and an invalid byte becomes U+FFFD.
   - `encoding/json` replaces each invalid byte with its own U+FFFD. Rust's `from_utf8_lossy` replaces a maximal invalid subsequence with a single U+FFFD, so the port uses `go_lossy` instead.

   Each of these needed explicit code in `text.rs`. A naive Rust port would differ on non-ASCII input.
4. **Config.** rust-scan reads only the top-level `ignore:` list (`main.rs` `read_ignore`). It handles block lists and simple flow lists, decodes double-quoted values as JSON strings, reads `''` in single-quoted values, and drops a `# comment` after a value.
   - A flow list with commas inside braces (`[src/{a,b}/*.ts]`) is split wrongly.
   - A flow list followed by a comment (`ignore: [src/*.js] # sources`) is read wrongly.
   - Double-quoted values are decoded as JSON, so YAML-only escapes such as `\xE9` make the value empty. Go reads `"src/\xE9.js"` as `src/é.js` and ignores it; rust-scan scans it, and the verdict changes.
   - A Rust config loader must cover both before any check moves.
   - Anchors, multi-document YAML and block scalars are not supported.
   - rust-scan does no validation. The engine exits 64 for a missing, symlinked or invalid `preflight.yml`, or an invalid glob (`engine/internal/config/config.go:143-215`). rust-scan scans anyway.
   - If `ignore:` lists `debug_statements` itself, the engine drops the check entirely. rust-scan does not.
5. **Globs.** `glob.rs` is a line-for-line port of doublestar v4.10.4 `Match`, including rune decoding, `[...]` matching `/`, and a bad pattern counting as no match. `globset` was used first and differed on non-ASCII names, because it matches bytes. The engine's config validation rejects invalid patterns with exit 64 before the walk runs; rust-scan does no validation (gap 4).
6. **No cancellation.** `scanForDebugStatementsCtx` stops the walk when the scan context is cancelled (`debug_statements.go:399-401`). The port has no context, so its test is `#[ignore]`.
7. **Platform.** The port is unix-only: it uses `OsStrExt` and hard-coded open flags for macOS and Linux. The Go engine also builds for Windows (`open_other.go`). Not tested: Linux, and file names that are invalid UTF-8, which APFS refuses to create.
8. **Output shape.**
   - rust-scan prints only the check object, not the full report (`core_coverage`, `summary`, `schema_version`, …).
   - Its JSON keys are sorted alphabetically, because `serde_json` is used without `preserve_order`. Go emits struct order.
   - Go HTML-escapes `<`, `>` and `&` in strings.

   Parsed values are equal, which is what `compare.py` compares.
9. **git timeout.** `load_tracked` polls `try_wait` every 1 ms up to 5 s, then kills git. Go uses `exec.CommandContext` with a 5 s timeout (`source_walk.go:28-34`). The environment and `-c` hardening flags match `gitutil.go`. A hung git was not tested.

## Effort (rough estimate)

These numbers are my rough estimate, not measured. Reading the Go sources and tests took about 1 hour. Writing the port and porting the tests took about 1.5 hours. The harness, fixtures and investigation took about 1.5 hours.

The port compiled, and its tests passed, on the first full build. The parts that needed care were Go regexp and string semantics on raw bytes, plus walk order and coverage details.

This covers one check of about 1,100 core lines. The engine has about 26k lines of non-test Go, and most other checks also need HTTP, YAML config, catalog and output layers that this experiment did not touch.
