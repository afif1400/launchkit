# Security policy

## Supported versions

Launchkit is pre-1.0. Security fixes land on `master` and are shipped in the next release.

## Reporting a vulnerability

Please do not open a public issue for a security problem.

Report it privately through GitHub: open the repository's **Security** tab and choose **Report a vulnerability**. Include:

- what is affected (CLI, HTTP/DNS scanner, YAML config parser, report renderer, installer, or site),
- steps to reproduce or a minimal proof of concept,
- the impact you expect.

You should get a first response within 7 days.

## Scope

In scope: code in this repository, including SSRF/redirect guards, symlink/path-traversal boundaries, command execution in dependency audits, HTML escaping in generated reports, and the installer script.

Note: dependency vulnerability checks execute ecosystem audit tools already installed on your machine. When scanning an untrusted repository, pass `--skip vulnerability`.
