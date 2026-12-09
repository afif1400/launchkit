use super::*;

const COMMENTED: &str = "# Config for Example
projectName: example
stack: rails
urls:
  production: https://example.com   # main site
services:
  stripe:
    declared: true   # we bill through Stripe
checks:
  secrets:
    enabled: true
  healthEndpoint:
    enabled: true
    path: /up      # Rails 7.1 default
";

fn project(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("preflight.yml"), config).unwrap();
    dir
}

fn read(dir: &tempfile::TempDir) -> String {
    std::fs::read_to_string(dir.path().join("preflight.yml")).unwrap()
}

fn run_ignore(dir: &tempfile::TempDir, args: &[&str]) -> Result<String, CommandError> {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let mut out = Vec::new();
    ignore(dir.path(), &args, &mut out)?;
    Ok(String::from_utf8(out).unwrap())
}

fn run_unignore(dir: &tempfile::TempDir, id: &str) -> Result<String, CommandError> {
    let mut out = Vec::new();
    unignore(dir.path(), id, &mut out)?;
    Ok(String::from_utf8(out).unwrap())
}

#[test]
fn ignore_and_unignore_change_only_the_list_lines() {
    let dir = project(COMMENTED);
    assert_eq!(
        run_ignore(&dir, &["sitemap"]).unwrap(),
        "Added 'sitemap' to ignore list\n"
    );
    assert_eq!(read(&dir), format!("{COMMENTED}ignore:\n  - sitemap\n"));
    run_ignore(&dir, &["llms_txt"]).unwrap();
    assert_eq!(
        read(&dir),
        format!("{COMMENTED}ignore:\n  - sitemap\n  - llms_txt\n")
    );
    assert_eq!(
        run_unignore(&dir, "sitemap").unwrap(),
        "Removed 'sitemap' from ignore list\n"
    );
    assert_eq!(read(&dir), format!("{COMMENTED}ignore:\n  - llms_txt\n"));
    run_unignore(&dir, "llms_txt").unwrap();
    assert_eq!(read(&dir), COMMENTED);
}

#[test]
fn edits_keep_indent_blank_lines_and_crlf() {
    let config = "projectName: example\r\n\r\n# skipped on purpose\r\nignore:\r\n    - sitemap\r\n    - seoMeta\r\n\r\nservices:\r\n    stripe: { declared: true }\r\n";
    let dir = project(config);
    run_ignore(&dir, &["llms_txt"]).unwrap();
    let want = config.replace("    - seoMeta\r\n", "    - seoMeta\r\n    - llms_txt\r\n");
    assert_eq!(read(&dir), want);
    assert_eq!(
        run_ignore(&dir, &["seo_meta"]).unwrap(),
        "Renamed 'seoMeta' to 'seo_meta' in the ignore list\n"
    );
    let want = want.replace("- seoMeta", "- seo_meta");
    assert_eq!(read(&dir), want);
    run_unignore(&dir, "sitemap").unwrap();
    assert_eq!(read(&dir), want.replace("    - sitemap\r\n", ""));
}

#[test]
fn flow_lists_are_edited_in_place() {
    let dir = project("projectName: example\nignore: [sitemap, 'llms_txt']\n");
    run_ignore(&dir, &["robots_txt"]).unwrap();
    assert_eq!(
        read(&dir),
        "projectName: example\nignore: [sitemap, 'llms_txt', robots_txt]\n"
    );
    run_unignore(&dir, "llms_txt").unwrap();
    assert_eq!(
        read(&dir),
        "projectName: example\nignore: [sitemap, robots_txt]\n"
    );
    run_unignore(&dir, "sitemap").unwrap();
    run_unignore(&dir, "robots_txt").unwrap();
    assert_eq!(read(&dir), "projectName: example\n");
}

#[test]
fn an_entry_that_needs_quotes_is_quoted_and_the_rest_keeps_its_layout() {
    let dir = project(&format!("{COMMENTED}ignore:\n  - sitemap\n"));
    run_ignore(&dir, &["*.min.js"]).unwrap();
    assert_eq!(
        read(&dir),
        format!("{COMMENTED}ignore:\n  - sitemap\n  - '*.min.js'\n")
    );
}

#[test]
fn a_second_document_is_refused_and_the_file_kept() {
    let config = "projectName: one\n---\nprojectName: two\n";
    let dir = project(config);
    for err in [
        run_ignore(&dir, &["sitemap"]).unwrap_err(),
        run_unignore(&dir, "sitemap").unwrap_err(),
    ] {
        let CommandError::Failed(message) = err else {
            panic!("want a failure, got {err:?}")
        };
        assert!(message.contains("more than one YAML document"), "{message}");
    }
    assert_eq!(read(&dir), config);
    let dir = project("---\nprojectName: one\n");
    run_ignore(&dir, &["sitemap"]).unwrap();
    assert_eq!(read(&dir), "---\nprojectName: one\nignore:\n  - sitemap\n");
}

#[test]
fn unknown_ids_are_refused_and_globs_accepted() {
    let dir = project(COMMENTED);
    assert_eq!(
        run_ignore(&dir, &["sitemapp"]).unwrap_err(),
        CommandError::Failed(
            "unknown check ID \"sitemapp\" (run 'preflight checks' to list IDs)".into()
        )
    );
    assert_eq!(read(&dir), COMMENTED);
    run_ignore(&dir, &["web/tools/**/*.php"]).unwrap();
    assert_eq!(
        read(&dir),
        format!("{COMMENTED}ignore:\n  - web/tools/**/*.php\n")
    );
}

#[test]
fn secrets_path_goes_to_the_allowlist_once() {
    let dir = project("projectName: demo\n");
    let added = run_ignore(&dir, &["secrets", "web/js/golden-hour.js"]).unwrap();
    assert_eq!(added, "Added 'web/js/golden-hour.js' to secrets allowlist. Consider adding a fingerprint to re-alert on key rotation (see README).\n");
    let want = "projectName: demo\nchecks:\n  secrets:\n    enabled: true\n    allowlist:\n      - path: web/js/golden-hour.js\n";
    assert_eq!(read(&dir), want);
    assert_eq!(
        run_ignore(&dir, &["secrets", "web/js/golden-hour.js"]).unwrap(),
        "'web/js/golden-hour.js' is already in the secrets allowlist\n"
    );
    assert_eq!(read(&dir), want);
    run_ignore(&dir, &["secrets", "a b.js"]).unwrap();
    assert_eq!(read(&dir), format!("{want}      - path: a b.js\n"));
}

#[test]
fn secrets_path_joins_an_existing_checks_block() {
    let dir = project(COMMENTED);
    run_ignore(&dir, &["secrets", "x.js"]).unwrap();
    let want = COMMENTED.replace(
        "    enabled: true\n  healthEndpoint",
        "    enabled: true\n    allowlist:\n      - path: x.js\n  healthEndpoint",
    );
    assert_eq!(read(&dir), want);
    let dir = project("checks:\n    healthEndpoint:\n        enabled: true\n");
    run_ignore(&dir, &["secrets", "x.js"]).unwrap();
    assert_eq!(
        read(&dir),
        "checks:\n    healthEndpoint:\n        enabled: true\n    secrets:\n      enabled: true\n      allowlist:\n        - path: x.js\n"
    );
    assert_eq!(
        run_ignore(&dir, &["sitemap", "x.js"]).unwrap_err(),
        CommandError::Failed(
            "per-path ignore is only supported for 'secrets' (got \"sitemap\")".into()
        )
    );
}

#[test]
fn a_comment_only_file_keeps_its_comment() {
    let dir = project("# nothing configured yet\n");
    run_ignore(&dir, &["sitemap"]).unwrap();
    assert_eq!(
        read(&dir),
        "# nothing configured yet\nignore:\n  - sitemap\n"
    );
}

#[test]
fn renamed_ids_are_refused_but_old_entries_are_fixed() {
    let dir = project("projectName: demo\nignore:\n  - seoMeta\n  - llmsTxt\n");
    assert_eq!(
        run_ignore(&dir, &["robotsTxt"]).unwrap_err(),
        CommandError::Failed(
            "unknown check ID \"robotsTxt\": renamed to \"robots_txt\" in v0.22.0".into()
        )
    );
    run_ignore(&dir, &["seo_meta"]).unwrap();
    assert_eq!(
        read(&dir),
        "projectName: demo\nignore:\n  - seo_meta\n  - llmsTxt\n"
    );
    run_unignore(&dir, "llms_txt").unwrap();
    assert_eq!(read(&dir), "projectName: demo\nignore:\n  - seo_meta\n");
}

#[test]
fn spellings_of_one_check_collapse_to_one_entry() {
    let dir = project("projectName: demo\nignore:\n  - indexNow\n");
    run_ignore(&dir, &["indexnow"]).unwrap();
    assert_eq!(read(&dir), "projectName: demo\nignore:\n  - index_now\n");
    let dir = project(
        "projectName: demo\nignore:\n  - indexNow\n  - sitemap\n  - indexnow\n  - index_now\n",
    );
    let said = run_ignore(&dir, &["index_now"]).unwrap();
    assert_eq!(said, "Renamed 'indexNow' to 'index_now' in the ignore list\nRemoved 2 duplicate spelling(s) of 'index_now' from the ignore list\n");
    assert_eq!(
        read(&dir),
        "projectName: demo\nignore:\n  - index_now\n  - sitemap\n"
    );
}

#[test]
fn a_null_or_scalar_list_is_written_again_at_the_end() {
    let dir = project("a: 1\nignore: ~\nb: 2\n");
    run_ignore(&dir, &["llms_txt"]).unwrap();
    assert_eq!(read(&dir), "a: 1\nb: 2\nignore:\n  - llms_txt\n");
    let dir = project("ignore:\n");
    run_ignore(&dir, &["llms_txt"]).unwrap();
    assert_eq!(read(&dir), "ignore:\n  - llms_txt\n");
    let dir = project("{a: 1}\n");
    run_ignore(&dir, &["llms_txt"]).unwrap();
    assert_eq!(read(&dir), "{a: 1, ignore: [llms_txt]}\n");
}

#[test]
fn files_that_are_not_mappings_are_refused() {
    for config in ["---\n", "~\n", "- a\n"] {
        let dir = project(config);
        assert_eq!(
            run_ignore(&dir, &["sitemap"]).unwrap_err(),
            CommandError::Failed("preflight.yml is not a mapping".into())
        );
    }
}

#[test]
fn scalars_are_quoted_only_when_needed() {
    let cases = [
        ("sitemap", "sitemap"),
        ("*.min.js", "'*.min.js'"),
        ("1.5", "\"1.5\""),
        ("yes", "\"yes\""),
        (".cache/**", ".cache/**"),
        ("it's", "it's"),
        ("it's #x", "'it''s #x'"),
        ("a #b", "'a #b'"),
        ("tab\there", "\"tab\\there\""),
        ("", "\"\""),
        ("_", "_"),
        ("src/[a-z]/{a,b}.js", "src/[a-z]/{a,b}.js"),
    ];
    for (value, want) in cases {
        assert_eq!(format_scalar(value, false).0, want, "{value:?}");
    }
    assert_eq!(format_scalar("a,b", true).0, "'a,b'");
    assert_eq!(format_scalar("a,b", false).0, "a,b");
}

#[cfg(unix)]
#[test]
fn a_symlinked_config_is_never_written_through() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target.yml");
    std::fs::write(&target, "projectName: x\n").unwrap();
    std::os::unix::fs::symlink(&target, dir.path().join("preflight.yml")).unwrap();
    let mut out = Vec::new();
    let err = ignore(dir.path(), &["sitemap".into()], &mut out).unwrap_err();
    let CommandError::Failed(message) = err else {
        panic!("want a failure")
    };
    assert!(message.starts_with("failed to read config: "), "{message}");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "projectName: x\n"
    );
}

#[test]
fn a_byte_order_mark_stays_and_does_not_count_as_indent() {
    let dir = project("\u{feff}a: 1\n");
    run_ignore(&dir, &["llms_txt"]).unwrap();
    assert_eq!(read(&dir), "\u{feff}a: 1\nignore:\n  - llms_txt\n");
}

#[test]
fn a_secrets_path_keeps_crlf_and_blank_lines() {
    let config = "projectName: example\r\n\r\nservices:\r\n    stripe: { declared: true }\r\n";
    let dir = project(config);
    run_ignore(&dir, &["secrets", "x.js"]).unwrap();
    assert_eq!(
        read(&dir),
        format!("{config}checks:\r\n  secrets:\r\n    enabled: true\r\n    allowlist:\r\n      - path: x.js\r\n")
    );
}

#[test]
fn removing_entries_keeps_the_comments_around_them() {
    let dir = project("projectName: demo\nignore:\n  # keep\n  - sitemap\n  - llms_txt\n");
    run_unignore(&dir, "sitemap").unwrap();
    assert_eq!(
        read(&dir),
        "projectName: demo\nignore:\n  # keep\n  - llms_txt\n"
    );
    let dir = project("projectName: demo\n# list\nignore:\n  - sitemap\n");
    run_unignore(&dir, "sitemap").unwrap();
    assert_eq!(read(&dir), "projectName: demo\n# list\n");
}

#[test]
fn a_flow_list_over_several_lines_keeps_its_lines() {
    let dir = project("ignore: [\n  sitemap,\n  robots_txt\n]\n");
    run_ignore(&dir, &["llms_txt"]).unwrap();
    assert_eq!(
        read(&dir),
        "ignore: [\n  sitemap,\n  robots_txt, llms_txt\n]\n"
    );
}

#[test]
fn syntax_errors_read_as_the_config_loader_words_them() {
    let dir = project("a: [\n");
    assert_eq!(
        run_ignore(&dir, &["sitemap"]).unwrap_err(),
        CommandError::Failed("failed to parse preflight.yml: line 2 column 1: while parsing a node, did not find expected node content (the [ at line 1 column 4 is still open here; is a ] or a comma missing?)".into())
    );
}

#[test]
fn a_value_that_cannot_be_edited_as_text_leaves_the_file_alone() {
    let config = "base: &c {healthEndpoint: {enabled: true}}\nchecks: *c\n";
    let dir = project(config);
    assert_eq!(
        run_ignore(&dir, &["secrets", "x.js"]).unwrap_err(),
        CommandError::Failed("preflight.yml could not be edited in place (checks holds a value that cannot be replaced); edit the file by hand".into())
    );
    assert_eq!(read(&dir), config);
}

#[test]
fn multi_byte_text_before_the_edit_is_kept() {
    let dir = project("checks:\n  healthEndpoint:\n    path: /caf\u{e9}\n");
    run_ignore(&dir, &["secrets", "x.js"]).unwrap();
    assert_eq!(
        read(&dir),
        "checks:\n  healthEndpoint:\n    path: /caf\u{e9}\n  secrets:\n    enabled: true\n    allowlist:\n      - path: x.js\n"
    );
    let dir = project("projectName: demo\nignore: caf\u{e9}\n");
    run_ignore(&dir, &["sitemap"]).unwrap();
    assert_eq!(read(&dir), "projectName: demo\nignore:\n  - sitemap\n");
}

#[test]
fn globs_with_brackets_and_braces_stay_plain_in_block_lists() {
    let dir = project("a: 1\n");
    run_ignore(&dir, &["secrets", "app/posts/[slug]/page.tsx"]).unwrap();
    run_ignore(&dir, &["src/[a-z]/*.js"]).unwrap();
    run_ignore(&dir, &["src/{a,b}.js"]).unwrap();
    assert_eq!(
        read(&dir),
        "a: 1\nchecks:\n  secrets:\n    enabled: true\n    allowlist:\n      - path: app/posts/[slug]/page.tsx\nignore:\n  - src/[a-z]/*.js\n  - src/{a,b}.js\n"
    );
}

#[test]
fn secrets_path_fills_in_every_shape_of_secrets_block() {
    let cases = [
        (
            "checks:\n  secrets:\n    allowlist:\n      - path: a.js\n",
            "checks:\n  secrets:\n    allowlist:\n      - path: a.js\n      - path: b.js\n    enabled: true\n",
        ),
        (
            "checks:\n  secrets:\n    allowlist: ~\n",
            "checks:\n  secrets:\n    enabled: true\n    allowlist:\n      - path: b.js\n",
        ),
        (
            "checks:\n  secrets: {}\n",
            "checks:\n  secrets: {enabled: true, allowlist: [{path: b.js}]}\n",
        ),
        (
            "checks:\n  secrets: {a: 1}\n",
            "checks:\n  secrets: {a: 1, enabled: true, allowlist: [{path: b.js}]}\n",
        ),
    ];
    for (config, want) in cases {
        let dir = project(config);
        run_ignore(&dir, &["secrets", "b.js"]).unwrap();
        assert_eq!(read(&dir), want, "{config:?}");
    }
}

#[test]
fn removing_the_only_key_leaves_an_empty_mapping() {
    let cases = [
        ("ignore:\n  - sitemap\n", "{}\n"),
        ("ignore: [sitemap]\n", "{}\n"),
        ("# my config\nignore:\n  - sitemap\n", "# my config\n{}\n"),
    ];
    for (config, want) in cases {
        let dir = project(config);
        assert_eq!(
            run_unignore(&dir, "sitemap").unwrap(),
            "Removed 'sitemap' from ignore list\n"
        );
        assert_eq!(read(&dir), want, "{config:?}");
    }
}

#[test]
fn removing_the_last_flow_entries_takes_their_commas() {
    let dir = project("ignore: [sitemap, indexnow, index_now]\n");
    run_unignore(&dir, "index_now").unwrap();
    assert_eq!(read(&dir), "ignore: [sitemap]\n");
    let dir = project("ignore: [sitemap, indexNow, indexnow, index_now]\n");
    run_ignore(&dir, &["index_now"]).unwrap();
    assert_eq!(read(&dir), "ignore: [sitemap, index_now]\n");
    let dir = project("ignore: [indexnow, index_now]\n");
    run_unignore(&dir, "index_now").unwrap();
    assert_eq!(read(&dir), "{}\n");
}
