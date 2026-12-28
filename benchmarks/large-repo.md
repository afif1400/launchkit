# File coverage on large repositories

On Vite v6.0.0 (2,231 tracked files), Launchkit inspected 1,018 shipped-source files for debug statements. The other tracked files include unsupported extensions, tests, tooling and other out-of-scope paths. The debug check recorded zero oversized or unreadable paths on this checkout.

| Debug scan scope | Files inspected | Statements found before / after | Median time before / after | Peak RSS before / after |
| --- | ---: | ---: | ---: | ---: |
| Repository root | 1,018 | 170 / 170 | 202.6 / 200.9 ms | 25.0 / 24.6 MiB |
| `packages/vite` | 136 | 11 / 11 | 120.7 / 121.0 ms | 23.7 / 23.6 MiB |

The counts describe scanner findings and do not classify them as defects in Vite. Measurements used an Apple M4 Pro on macOS arm64, Go 1.26.11, five fresh engine processes per binary and scope, alternating which binary ran first. Median elapsed time includes process startup. Peak memory is the maximum resident set from the OS across those five runs. Before is Launchkit commit `03f2b80`. The timing differences are small on this workload.

## What the limits mean

- **Debug statements.** Eligible source up to and including 500 KiB is checked. Larger files and read errors count as gaps. A check with only gaps and no findings is inconclusive. A confirmed finding retains its warning alongside the coverage counts. JavaScript-family bundles detected by the existing heuristic (a line longer than 2,000 bytes) have a separate exclusion count. Counts are taken after filename, directory, file-type and configured ignore rules.
- **Service source detection.** The shared search reads up to 2 MiB per source file, manifest or layout. A negative source search reports its counts and gaps. A missing service with inconclusive source coverage is unverified when there is no independent evidence. Positive matches can finish early. The numbers apply to this shared search, not every provider-specific probe.
- **Secrets.** The 2 MiB cap applies after normal path filtering. The report distinguishes oversized files from excluded `.lock` files such as `yarn.lock`; the latter are outside the extension allowlist at any size. Existing secret verdict rules for generated data, tracked source and git status still apply.
- **Reading a report.** The local JSON check includes `file_coverage` where available. `scanned` counts successfully inspected files and `unreadable_paths` may include directories whose contents could not be enumerated. Up to five example paths accompany the totals. Older reports can still be used as baselines.

## Reproduce

Build with `make build` and save the absolute path to `target/release/launchkit`. Clone [Vite at the measured revision](https://github.com/vitejs/vite/tree/814120f2ad387ca3d1e16c7dd403b04ca4b97f75) into a temporary directory. Place the following `launchkit.yml` in both the root and `packages/vite` of that copy:

```yaml
projectName: vite
stack: static
```

Run `launchkit scan --ci --only debug_statements --format json` from each directory. No project install is needed. The findings give exit 1 in both scopes, with the counts in the table above. The times and memory in the table come from the earlier Go engine.

The CLI workflow test in `make test` creates two nested applications, plants a statement at the 500 KiB boundary and one a byte beyond it, and rescans a sibling application. It also checks two declared services against a source file above 2 MiB and an unreadable manifest, and verifies the secret report identifies an excluded lockfile. The separate 2.89 MB reproduction returned exit 0 before the change and an inconclusive warning (exit 1) afterward.
