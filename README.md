# Launchkit

Check an app before its first launch and after each release. Use the terminal, ask a coding agent, or save a report for a release review. Scans work locally without an account.

## Build and use

Install Rust with Cargo, Go with automatic toolchain selection, and Make. From this directory run `make build`. Put both executables from `target/release` together on your PATH. On Windows you can run the two build commands from the Makefile directly and give the scanner the filename launchkit-engine.exe.

From an application directory:

```sh
launchkit init --yes
launchkit checks
launchkit review .
launchkit runs
```

Review prints the path to a standalone HTML report. Expand any check for evidence and suggested repairs. The adjoining scan.json is the machine-readable record. Compare with an earlier run using `launchkit review . --baseline PATH/scan.json`. Environment parity also identifies individual missing or undocumented variables in baseline comparisons. Checks omitted from a later run appear separately. Use a baseline from the same application and scope. Reports may contain local paths and diagnostic details. The default history is private to the local workflow and lives under your user data directory, grouped by project path. Use --history-dir to choose an artifact directory for CI.

Use `launchkit scan --ci --format json` for automation. Exit 0 means selected checks passed, 1 means warnings or incomplete coverage without errors, 2 means errors, 64 means invocation failure, and 130 means cancellation. The local review uses the same scan decision. To gate CI on changes, run `launchkit review . --baseline PATH/scan.json --gate-changes` with a trusted base-branch report. Newly failing or worsening checks and lost coverage fail the gate. Existing findings still appear in the HTML report. For environment parity, a newly missing or undocumented key fails the gate even when another key was repaired. Local reports store the variable name and mismatch type in `finding_ids`. Other checks and older baselines without finding IDs use check-level comparisons. When Go embeds version-control information, `engine_revision` identifies the scanner build. Run `launchkit scan --help` for all scanner options. Dependency checks run ecosystem tools from your machine. For untrusted repositories use `--skip vulnerability`.

## Agent skill

Run `launchkit skill` in your project to install the bundled agent skill into .agents/skills/launch-review. With the binaries on PATH, ask “Is this app ready to share?”, “What changed since the last release?”, or “Verify the fix for the missing payment configuration.” The skill reads the same structured results as CI.

## Implementation

Rust implements local review, release comparisons and history. The companion engine is the MIT-licensed Preflight scanner based on c077806375a66c0511ca8bd3c7ec19fcaeea0df2. Its 26 core checks, 73 service entries, YAML configuration and scan options remain available. Its auth, history and explicit publish commands use Preflight's hosted service. Launchkit's local workflow requires none of those commands. Launchkit adds core check coverage to local JSON and HTML reports. They list each catalog check and explain omissions, skips and inconclusive results. Terminal scans show the count and `--verbose` gives the breakdown. Upstream attribution is in engine/LICENSE.

Run `make test` for Rust and engine tests.

## License

Launchkit is released under the MIT License in LICENSE. Code from other projects keeps its original license in LICENSE-go, LICENSE-doublestar, LICENSE-yaml, engine/LICENSE and vendor/saphyr-parser.
