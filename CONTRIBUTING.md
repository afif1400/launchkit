# Contributing to Launchkit

Thanks for helping. Launchkit is a single-binary Rust CLI (`src/`) with an agent skill (`skills/launch-review/`) and a static site (`site/`).

## Setup

You need Rust 1.87+ (`cargo`) and Python 3 for the integration test suite.

```sh
make build    # release binary at target/release/launchkit
make test     # workflow, unit, limit, and golden regression tests
```

For the landing page in `site/`, you need [Bun](https://bun.sh) or Node.js:

```sh
cd site
bun install
bun run dev
```

## Before opening a pull request

Run `make test` from the repository root. Every check must pass:

```sh
make test
```

If you changed the site in `site/`, also run:

```sh
cd site && bun run typecheck && bun run build
```

## Branches, commits, and pull requests

- **Branches:** `type/short-description`, for example `feat/new-check` or `fix/env-parity-quotes`.
- **Commits:** Write concise, imperative subjects; explain why in the body when non-obvious.
- **Pull requests** target `master`. Keep each change focused and include regression tests for bug fixes or new checks.

## License

By contributing, you agree that your contributions are licensed under the MIT License in [LICENSE](LICENSE).
