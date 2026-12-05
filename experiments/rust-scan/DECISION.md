# Rust-native scanner: go/no-go

PP-17, December 5, 2026. Measurements are in [RESULTS.md](RESULTS.md).

**Recommendation: go, one check at a time, each behind a parity gate.** Do not rewrite the engine in one step. This is a proposal until it is approved in Linear.

## What the experiment showed

- **Size.** `debug_statements` with its file walk and helpers is about 1,590 lines of Go. The Rust port is 1,456 lines, plus 315 lines that port the doublestar glob matcher, which Go gets from a library.
- **Parity.** On 33 corpora the port produced the same check JSON, the same exit code and the same ordered list of findings as the Go engine. The corpora were 5 benchmark fixtures, 22 generated fixtures, 5 open-source repositories at pinned commits, and this repository. The harness fails on any difference, and on any crash except the known Go panic (gap 1).
- **Speed.** On the five real repositories the Rust tool was 1.6 to 3.4 times faster end to end. The smallest, next-commerce with 64 files, gave 1.6 times; the other four gave 2.9 to 3.4 times. On Mastodon it took 235 ms against 690 ms (median of 7 runs). On tiny fixtures both took 12 to 19 ms. Both measurements cover a whole process, and the Go time includes engine start-up, config loading and report writing. They compare the two tools, not the scan loops alone.
- **Memory.** On the real repositories peak memory was 21.1–27.1 MiB for Go and 6.2–19.4 MiB for Rust.
- **Effort.** The port took about 4 hours of agent time. This is a rough estimate, not a measurement.

## What it does not show

- It covers only offline code that walks files. The experiment never touched HTTP, DNS, TLS, HTML parsing of live pages, external audit tools, the interactive `init` or the service catalog.
- The real repositories gave only 10 findings in 6,288 files. The dev-guard logic was tested mostly by generated fixtures.
- It ran on macOS only. Linux, Windows, cancellation and file names that are not valid UTF-8 were not tested.

## Gaps to close before any check moves

1. **Go panic.** A `.rs` line that ends in an unclosed `#[cfg(`, followed later in the same file by a debug statement, makes the Go check panic and exit 2 (`engine/internal/checks/debug_statements.go:640-644`). The port reproduces it on purpose. Fix it in Go first, then port the fix, so that parity holds.
2. **Regex semantics.** Go's `\w`, `\s`, `\b` and `.` behave differently on non-ASCII text. Every check must use the shared translator in `src/text.rs`.
3. **String helpers.** Go's `TrimSpace` and `ToLower` and its JSON handling of invalid bytes need the shared Rust copies.
4. **Config.** The port reads only `ignore:` with a small YAML reader. A Rust loader with the same validation and exit code 64 must exist before checks can move.
5. **Globs.** Every check must match globs through the doublestar port in `src/glob.rs`. A general Rust glob library (`globset`) differed on non-ASCII file names.
6. **Platforms.** The port is Unix only. Windows support is needed before the Go engine can be removed.

## Migration order

The Go engine has about 25,700 lines outside tests. About 24,000 remain.

0. **Shared core in Rust.** Config loading and validation, the file walk policy, file coverage, schema-2 JSON and exit codes. The Rust CLI runs ported checks itself and asks the Go engine for the rest, then merges the results. A parity harness runs every ported check in `make test`.
1. **Offline file checks.** `debug_statements` (done), `env_parity`, `secrets`, `license`, `favicon`, the offline parts of the site-file checks (`robots_txt`, `sitemap`, `llms_txt`, `ads_txt`, `humans_txt`), `error_pages`, `legal_pages` and `image_optimization`.
2. **Layout parsing.** `seo_meta`, `canonical`, `structured_data`, `og_twitter`, `viewport` and `lang`, with the shared live-page fetch.
3. **Service catalog.** The 73 service entries and the source search behind them.
4. **Network checks.** `ssl`, `www_redirect`, `security_headers`, `health_endpoint`, `index_now`, the Stripe webhook probe and `email_auth`.
5. **Tools and setup.** `vulnerability`, which runs ecosystem audit tools, and the interactive `init`.

Launchkit does not use Preflight's hosted `auth`, `history` and `publish` commands. They can be left out of the port.

Remove the Go engine only when all 26 core checks and 73 service entries pass parity on macOS, Linux and Windows.

## Costs

- Build is simpler at the end: one toolchain instead of two.
- Fixes from upstream Preflight will need porting by hand once a check moves.
- While the migration runs, two engines exist and every ported check needs its parity test.

## When to stop

- A check cannot reach identical output without changing a verdict users see. Decide that check on its own.
- The hybrid Rust-plus-Go run becomes slower than the Go engine alone on the benchmark corpora.
