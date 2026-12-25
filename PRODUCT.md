# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Stack

Static HTML/CSS/JS, one self-contained page. Inferred from every earlier page in `design/`; not asked. No deploy target is decided.

## Users

People who built a web app fast with an AI coding agent (Claude Code, Cursor and similar) and are about to share it. They are not sure what they forgot: a leaked key, a missing variable, no 404 page, no security headers. They want one command, or one question to their agent, that tells them. Confirmed by Afif, 2026-12-10.

Experienced developers who want the same checks in a terminal or CI are a second audience, served lower on the page.

## Product Purpose

Launchkit checks an app before its first launch and after each release. It runs on the user's machine with no account and no upload, writes a report, and shows what changed since the last run. Success: the user finds the gaps before a stranger does.

## Positioning

A local launch review that a coding agent can read. The same structured result feeds the terminal, the saved HTML report, CI, and the agent skill, and a later run can be compared against an earlier one to prove a fix.

## Operating Context

- Run in an app folder: `launchkit init`, `launchkit checks`, `launchkit review .`, `launchkit runs`.
- `launchkit review .` prints the path to a standalone HTML report and writes `scan.json` beside it.
- `launchkit review . --baseline PATH/scan.json` compares with an earlier run; `--gate-changes` fails CI on new problems.
- `launchkit scan --ci --format json` for automation. Exit 0 pass, 1 warnings or incomplete coverage, 2 errors, 64 bad invocation, 130 cancelled.
- `launchkit skill` installs an agent skill, so the user can ask "Is this app ready to share?".
- Config file: `launchkit.yml` (renamed from `preflight.yml` in the last engine change, not merged yet).

## Capabilities and Constraints

- 26 core checks (counted in `src/engine/catalog.rs` on master aeb2171): secrets, env parity, debug statements, dependency vulnerabilities, TLS certificate, www redirect, security headers, health endpoint, SPF and DMARC, SEO metadata, canonical URL, social cards, structured data, viewport, lang, IndexNow, favicon, error pages, legal pages, image optimization, robots.txt, sitemap, llms.txt, ads.txt, humans.txt, license.
- 71 service checks (counted in `src/engine/catalog_services.rs`), for example Stripe and Sentry.
- Written in Rust.
- Tested on macOS and Linux. Windows is linted only, never run. Do not claim Windows support.
- Not yet true, do not claim: a published install command (crates.io, Homebrew), a hosted service, benchmarks, user counts, testimonials.
- Undecided: the license (no LICENSE file in the repo yet), the public repo URL, the X handle.

## Brand Commitments

- Name: Launchkit, lowercase `launchkit` for the command.
- Public text never names the engine it was derived from, except one credit line in the README's License section.
- Plain voice: short sentences, no hype words.
- The page's main action is the GitHub repo. Afif, 2026-12-10: "Will make it public". The page ships when the repo is public.

## Evidence on Hand

- Real report screenshots and terminal output from three runs on a sample Next.js store: `design/rex/` (`report-light.png`, `shot-n1.png` to `shot-n3.png`, `shot-full.png`).
- App icon and mark: `design/rex/icon.png`, `design/rex/mark.png`, `design/keycap/launchkit-icon.png`.
- Earlier landing attempts, for reference only: `design/landing-concepts.html`, `palletism-launch.html`, `studio-launch.html`, `magic-launch.html`, `flight-deck-light.html`, `keycap/`, `rex/`.
- No testimonials, customers, press or benchmarks exist. Do not invent any.

## Product Principles

1. Local first: nothing leaves the machine, no account.
2. Evidence beside the verdict: every result says where and why.
3. One result, many readers: terminal, report, CI and agent see the same thing.
4. Prove the fix: compare a run with the one before it.
5. Say only what was checked: an unverified check is reported as unverified, never as a pass.
