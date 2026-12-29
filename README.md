<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/Built_with-Rust-09090b" alt="Built with Rust">
  <img src="https://img.shields.io/badge/Checks-26_core_%2B_73_services-111111" alt="26 core checks and 73 service integrations">
</p>

# Launchkit

**Local launch-readiness reviews for web apps and coding agents.**
Run one command — or ask your coding agent — before your first share and after each release. Everything runs locally as a single Rust binary with no account and no upload.

<p>
  <a href="https://launchkit.afifish.dev"><strong>Website</strong></a> ·
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#compare-runs-and-gate-ci">CI Gating</a> ·
  <a href="#agent-skill">Agent Skill</a>
</p>

<p align="center">
  <a href="https://launchkit.afifish.dev/#film"><img src=".github/assets/launch-film.png" width="800" alt="Watch the 34-second Launchkit film: strangers find a leaked Stripe key, then Launchkit finds it first"></a>
</p>

---

## Install

On macOS (Apple Silicon or Intel) and Linux (`x86_64` or `arm64`):

```sh
curl -fsSL https://launchkit.afifish.dev/install.sh | bash
```

This downloads the latest GitHub release, verifies `SHA256SUMS`, installs `launchkit` to `~/.local/bin`, and adds it to your `PATH`. Pass `-s -- --uninstall` to remove it. See [install.sh](install.sh) for `--version`, `--prefix`, and `--no-modify-path`.

To build from source instead (requires Rust 1.87+):

```sh
git clone https://github.com/afif1400/launchkit.git && cd launchkit
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
```

## Quick Start

In your app's folder:

```sh
launchkit review . --open
```

No setup needed. Launchkit detects your stack and services, sums up the result in the terminal, and opens a standalone HTML report. The report's **Copy prompt** button turns every finding into one prompt for Claude Code, Cursor, or any coding agent.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/report-dark.png">
  <img alt="A Launchkit report: launch blockers found, with 1 failed check, 13 warnings and a button that copies one fix prompt for a coding agent" src=".github/assets/report-light.png">
</picture>

Then make it yours:

- `launchkit init` saves the detected settings to `launchkit.yml`, where you add your site URL and pick checks. Commit the file so CI and your team run the same checks.
- `launchkit checks` lists all **26 core checks** and **73 service checks**.
- `launchkit runs` lists this project's saved reports, newest first. Each one has a machine-readable `scan.json` beside it.

Every check carries its evidence, file coverage, and suggested repairs. An unverified or incomplete check is reported as **Unverified** (`inconclusive`), never silently passed. If an incomplete check still found a problem, the report shows it as **Failed** or **Warning** and says what was not checked.

## What It Checks

- **Security & hygiene:** committed secrets, `.env` / `.env.example` parity, debug statements, dependency vulnerabilities, TLS certificates, security headers, `www` redirect, health endpoint, SPF and DMARC.
- **Metadata & discovery:** SEO metadata, canonical URLs, Open Graph & Twitter cards, JSON-LD structured data, viewport, HTML `lang`, IndexNow, favicon & app icons, custom 404/500 pages, privacy & terms pages, oversized images, `robots.txt`, `sitemap.xml`, `llms.txt`, `ads.txt`, `humans.txt`, and `LICENSE`.
- **73 service integrations:** payments (Stripe, Paddle, Lemon Squeezy, PayPal, Braintree), error tracking (Sentry, Datadog, Bugsnag, LogRocket), email (Resend, Postmark, SendGrid, Mailgun, SES), analytics (PostHog, Plausible, Fathom, Mixpanel, Amplitude), auth (Clerk, Auth0, Supabase, Firebase, WorkOS), AI SDKs, cookie consent, search, and infrastructure.

Use `launchkit ignore <id>` and `launchkit unignore <id>` to manage `launchkit.yml`, or allowlist an individual file from the secrets scan with `launchkit ignore secrets path/to/file`.

## Compare Runs and Gate CI

Save a baseline report from your base branch and compare a later run against it:

```sh
launchkit review . --baseline path/to/base/scan.json --gate-changes --history-dir ./launchkit-report
```

- Existing findings still appear in the HTML report, but `--gate-changes` fails CI only on **newly failing or worsening checks, new findings, and lost coverage**.
- A second leaked key fails the gate even if you already knew about the first. `secrets`, `env_parity`, `debug_statements`, `image_optimization`, `seo_meta`, `og_twitter`, `favicon` and `legal_pages` compare every finding. On a live site, so do `canonical`, `lang`, `viewport` and `structured_data`; there, production decides whether the check passes. `vulnerability` compares by folder: a newly risky folder fails the gate, one more risky package in a folder you already knew about does not. Other checks compare their overall result.
- `finding_ids` in `scan.json` names each finding. A leaked key is named by its file, type and a short hash, never the key itself. A password in a URL is left out of the hash, so changing only that password is not a new finding.
- Baselines from v0.1.0 name findings for `env_parity` only. Save a new baseline after you update Launchkit or add a site URL.
- For pure JSON output without saving HTML history, use `launchkit scan --ci --format json`.

### Exit codes

| Exit | Meaning |
| ---: | --- |
| `0` | Selected checks passed (or `--gate-changes` found no regressions) |
| `1` | Warnings or incomplete coverage, with no errors |
| `2` | One or more error-severity findings |
| `64` | Invocation error (bad path, invalid `launchkit.yml`, unknown check ID) |
| `130` | Scan cancelled (`Ctrl-C`) |

## Agent Skill

Install the bundled skill in your project, for Claude Code (`.claude/skills`) and other coding agents (`.agents/skills`):

```sh
launchkit skill
```

Or install it via `skills`:

```sh
npx skills add afif1400/launchkit --skill launch-review
```

With `launchkit` on `PATH`, ask your coding agent:
- *"Is this app ready to share?"*
- *"What changed since the last release?"*
- *"Verify the fix for the missing Stripe configuration."*

The skill reads the exact same `scan.json` structure used by the HTML report and CI.

## Shell Completions

```sh
launchkit completion zsh > "${fpath[1]}/_launchkit"
launchkit completion bash > /etc/bash_completion.d/launchkit
launchkit completion fish > ~/.config/fish/completions/launchkit.fish
```

## Privacy & Limits

- **Local first:** Scans run on your machine with no account and no telemetry. Default run history is stored locally under your user data directory, grouped by project path (override with `--history-dir`).
- **Untrusted repositories:** Dependency vulnerability checks run ecosystem audit tools already installed on your machine (`npm`, `yarn`, `govulncheck`, `pip-audit`, `bundle-audit`, `composer`, `cargo-audit`). When scanning an untrusted repository, pass `--skip vulnerability`.
- **Reports may contain local paths:** Avoid publishing raw `report.html` or `scan.json` artifacts without reviewing them first.

## Platform Support

| Platform | Status |
| --- | --- |
| macOS (`arm64`) | Tested, prebuilt releases |
| macOS (`x86_64`) | Prebuilt releases, not yet tested on an Intel Mac |
| Linux (`x86_64`, `arm64`) | Tested, prebuilt releases |
| Windows (`x86_64`) | Built in CI (experimental) |

## Development

```sh
make build    # builds target/release/launchkit
make test     # runs workflow, unit, limit, and golden regression suites
```

See [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md).

## License & Credits

Launchkit is released under the MIT License in [LICENSE](LICENSE).

Launchkit's Rust scanner engine was ported from the MIT-licensed [Preflight](https://github.com/preflightsh/preflight) scanner (commit `c077806375a66c0511ca8bd3c7ec19fcaeea0df2`); its original copyright notice is preserved in [LICENSE-preflight](LICENSE-preflight). Additional third-party licenses live in [LICENSE-go](LICENSE-go), [LICENSE-doublestar](LICENSE-doublestar), [LICENSE-yaml](LICENSE-yaml), and [vendor/saphyr-parser](vendor/saphyr-parser).
