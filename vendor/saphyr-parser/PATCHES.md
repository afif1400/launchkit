# Local patches to saphyr-parser 0.4.1

The previous commit holds the crates.io release unchanged. This commit
changes two lines in `src/scanner.rs`, so saphyr accepts the flow
collections the formatter dprint writes under a mapping key, with the
closing bracket at the key's own column:

```yaml
ignore: [
  "dist/**",
  "build/**",
]
```

Upstream treats that closing `]` or `}` as under-indented and rejects
the file ("invalid indentation"); see saphyr issue #55
(https://github.com/saphyr-rs/saphyr/issues/55). gopkg.in/yaml.v3, which
the Go engine uses, accepts it.

1. `fetch_next_token`: the "invalid indentation" check runs only in block
   context (`self.flow_level == 0`). Inside `[...]` or `{...}`, block
   indentation does not apply, so a closing bracket at a lower column is
   no longer an error.
2. `scan_plain_scalar`: the "invalid indentation in flow construct" check
   is turned off (`if false && ...`), so a plain entry inside a flow
   collection may also start left of the key's indentation.

To move to a fork or a fixed release later, change the `saphyr-parser`
line in the root `Cargo.toml` and delete this directory.
