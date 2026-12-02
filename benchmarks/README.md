# Launchkit and Preflight baseline

Measured December 2, 2026. This baseline compares the shipped Launchkit engine at `03f2b80` with upstream Preflight at `4778a82119a991406a28bd1a1a13ccf32bc9a259`. The sample covers five check IDs. The catalog comparison covers every entry.

## Feature parity

| Area | What we verified |
| --- | --- |
| Catalog | The two public CLIs returned byte-identical `checks` output. It lists 26 core checks and 73 service entries, with 98 distinct runnable IDs because `indexnow` aliases `index_now`. |
| Configuration | In fresh empty directories with the same project name, both `init --yes` commands generated identical YAML. Both accepted the same fixture configurations and check selections. |
| Scan output | Both support terminal output and schema-2 JSON. Launchkit adds structured core coverage, evidence levels and live probe outcomes. The two engines can give different verdicts on the same live response. |
| Repeat deployments | Launchkit adds local HTML reports, saved JSON, local history and a check-level baseline gate. The public `review` and `runs` commands implement these in Rust. |
| Hosted features | The `auth`, `history` and `scan` help output matched byte for byte. Launchkit delegates these commands, including explicit publishing, to the bundled engine. Hosted history and generated fixes depend on Preflight's service. Verification covered the CLI surface and source. No hosted account or publish flow was exercised. |
| Distribution and skills | Upstream documents Homebrew, npm, Go, container and release archives, plus a skills.sh agent skill. This Launchkit revision documents building both binaries from source and installing its local launch-review skill with `launchkit skill`. |

Sources: [upstream documentation at the measured revision](https://github.com/preflightsh/preflight/blob/4778a82119a991406a28bd1a1a13ccf32bc9a259/README.md) and [Launchkit at the measured revision](https://github.com/afif1400/launchkit/tree/03f2b807b8e91b7f0fde1ec6bf7676acd7af2555).

## Accuracy on seven labeled fixtures

A label applies to one check in one project. Four offline projects exercise environment parity, debug statements, license presence and Resend configuration. They include a clean project, a broken project, a debug call inside a documentation string and an executable debug call after 2.89 MB of padding. Three loopback HTTP fixtures exercise IndexNow with a served key, a 404, and a bot challenge. These labels assess configuration and observable responses. They make no claim about the validity of a provider credential.

| Expected outcome | Upstream | Launchkit |
| --- | --- | --- |
| 12 clean checks | 12 passes, 0 false positives | 12 passes, 0 false positives |
| 6 actionable findings | 5 detected, 1 missed | 5 detected, 1 missed |
| 1 unavailable live observation | Reported key missing | Reported inconclusive |

Both engines passed the oversized JavaScript file with a real debug statement at the end. The result is a missed finding and a coverage gap. The challenge produced a separate error of interpretation upstream because the page did not reveal whether the key existed. Counting it as a known-positive or known-negative case would distort the accuracy figures.

## Engine performance

| Workload | Upstream Preflight | Launchkit engine |
| --- | ---: | ---: |
| First scan of fresh fixture, median of 6 | 66.91 ms | 67.58 ms |
| Repeat scan, median of 18 | 66.83 ms | 68.48 ms |
| Highest peak resident memory across 24 scans | 23.77 MiB | 23.23 MiB |

Each sample launches a new engine process and scans 201 JavaScript files with four offline checks. Each engine gets its own identical directory per block. Execution order alternates across six blocks. The first scan measures application cold start on freshly written inputs. Filesystem caches were warm and the OS cache was never flushed. Elapsed time includes process launch and JSON emission. Memory is per-process peak RSS from `wait4`. These figures exclude the Rust wrapper, history writes and HTML rendering. The engines use different Go toolchains. This run establishes a baseline for one workload and cannot establish a general speed advantage.

Machine: Apple M4 Pro, macOS 27.2 arm64, Python 3.14.3, Rust 1.93.0. Launchkit CLI 0.1.0, bundled Go engine reporting `dev` built with Go 1.26.11. Upstream CLI 1.2.0 built with Go 1.27.4. Use the commits above to identify the builds.

## Reproduce

From a checkout containing this benchmark, with Python 3.10+, Rust, Go, Make and Git installed on macOS or Linux:

```sh
bench_dir=$(mktemp -d)
git clone https://github.com/preflightsh/preflight.git "$bench_dir/upstream"
git -C "$bench_dir/upstream" checkout --detach 4778a82119a991406a28bd1a1a13ccf32bc9a259
go -C "$bench_dir/upstream" build -trimpath -o "$bench_dir/preflight" .
git worktree add --detach "$bench_dir/launchkit" 03f2b807b8e91b7f0fde1ec6bf7676acd7af2555
make -C "$bench_dir/launchkit" build
python3 benchmarks/parity.py "$bench_dir/preflight" "$bench_dir/launchkit/target/release/launchkit-engine"
```

The runner prints the confusion counts, every mismatched label, and timing and memory statistics. It creates disposable fixtures, serves live cases on loopback and disables the update check. To repeat the catalog comparison, run `checks` on the upstream binary and the Rust `launchkit` binary alongside its engine. Run `init --yes` in separate empty directories with the same basename to compare generated configuration.
