use super::*;
use tempfile::TempDir;

fn project(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (rel, body) in files {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    dir
}

/// Runs init in `dir` on `input`, and returns its result and stdout.
fn run_init(dir: &Path, input: &str, yes: bool) -> (Result<u8, CommandError>, String) {
    let mut input = input.as_bytes();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let result = Init {
        root: dir.to_path_buf(),
        config: dir.join("launchkit.yml"),
        home: None,
        force: false,
        yes,
        ended: false,
        input: &mut input,
        out: &mut out,
        err: &mut err,
    }
    .run();
    (result, String::from_utf8(out).unwrap())
}

fn services(dir: &Path) -> Vec<&'static str> {
    detect_services(dir, &mut Vec::new())
}

/// A 32-hex key built at run time.
fn key() -> String {
    (0..32)
        .map(|i| b"0123456789abcdef"[(i * 7) % 16] as char)
        .collect()
}

#[test]
fn init_refuses_to_write_when_input_ends() {
    let dir = project(&[("index.html", "<html></html>")]);
    let (result, _) = run_init(dir.path(), "", false);
    assert_eq!(
        result,
        Err(CommandError::Failed("Error: input ended before every question was answered, so nothing was written; run 'launchkit init' in a terminal, or pass --yes to accept the detected defaults".into()))
    );
    assert!(!dir.path().join("launchkit.yml").exists());
    assert!(!dir.path().join(".gitignore").exists());
}

#[test]
fn a_last_answer_without_a_newline_still_counts() {
    let dir = project(&[]);
    let (result, _) = run_init(dir.path(), "demo\n\n\n\n\n\n\n\nn", false);
    assert_eq!(result, Ok(0));
    let text = fs::read_to_string(dir.path().join("launchkit.yml")).unwrap();
    assert!(text.starts_with("projectName: demo\nstack: unknown\nservices:\n"));
    assert!(!dir.path().join(".gitignore").exists());
}

#[test]
fn yes_keeps_an_existing_config_without_force() {
    let dir = project(&[("launchkit.yml", "projectName: mine\n")]);
    let (result, out) = run_init(dir.path(), "", true);
    assert_eq!(result, Ok(0));
    assert!(out.ends_with("Overwrite launchkit.yml? [y/N]: \nKept the existing launchkit.yml. Edit it directly, or use 'launchkit ignore'.\n"));
    assert_eq!(
        fs::read_to_string(dir.path().join("launchkit.yml")).unwrap(),
        "projectName: mine\n"
    );
}

#[test]
fn yes_writes_every_field_in_order() {
    let dir = project(&[
        ("package.json", r#"{"dependencies":{"stripe":"^14"}}"#),
        ("server.js", ""),
    ]);
    let (result, out) = run_init(dir.path(), "", true);
    assert_eq!(result, Ok(0));
    assert!(out.contains(
        "Detecting stack... detected: Node.js\nDetecting services...\n  ✓ Stripe detected\n\n"
    ));
    let text = fs::read_to_string(dir.path().join("launchkit.yml")).unwrap();
    let name = dir.path().file_name().unwrap().to_str().unwrap();
    assert!(text.starts_with(&format!(
        "projectName: {name}\nstack: node\nservices:\n  activecampaign:\n    declared: false\n"
    )));
    assert!(text.contains("  stripe:\n    declared: true\n"));
    assert!(!text.contains("indexnow:"));
    assert!(text.ends_with(concat!(
        "checks:\n",
        "  envParity:\n    enabled: true\n    envFile: .env\n    exampleFile: .env.example\n",
        "  healthEndpoint:\n    enabled: true\n    path: /health\n",
        "  stripeWebhook:\n    enabled: true\n    url: \"\"\n",
        "  security:\n    enabled: false\n",
        "  secrets:\n    enabled: true\n",
        "  adsTxt:\n    enabled: false\n",
        "  license:\n    enabled: false\n",
        "  indexNow:\n    enabled: false\n    key: \"\"\n",
        "  emailAuth:\n    enabled: false\n",
        "  humansTxt:\n    enabled: false\n",
    )));
    assert!(
        !dir.path().join(".gitignore").exists(),
        "CI needs the config in the repository"
    );
}

#[test]
fn a_review_without_a_config_uses_what_init_would_write() {
    let files = [
        (
            "package.json",
            r#"{"dependencies":{"next":"15.1.0","stripe":"^17"}}"#,
        ),
        ("app/layout.tsx", "export default function L() {}"),
    ];
    let dir = project(&files);
    let (config, found) = detected_config(dir.path(), &mut Vec::new()).unwrap();
    assert_eq!(found, "Next.js 15.1.0, Stripe");
    assert!(!dir.path().join("launchkit.yml").exists());
    assert_eq!(run_init(dir.path(), "", true).0, Ok(0));
    let written = fs::read_to_string(dir.path().join("launchkit.yml")).unwrap();
    assert_eq!(config, written);

    let notes = project(&[("notes.txt", "not an app")]);
    assert_eq!(detected_config(notes.path(), &mut Vec::new()), None);
}

#[test]
fn answers_are_quoted_only_when_yaml_needs_it() {
    for (name, written) in [
        ("yes", "\"yes\""),
        ("123", "\"123\""),
        ("a: b", "'a: b'"),
        ("it's", "it's"),
        ("my site", "my site"),
    ] {
        let dir = project(&[]);
        let input = format!("{name}\nstaging.example.com\n\n\n\n\n\n\n\n");
        assert_eq!(run_init(dir.path(), &input, false).0, Ok(0));
        let text = fs::read_to_string(dir.path().join("launchkit.yml")).unwrap();
        assert!(
            text.starts_with(&format!("projectName: {written}\nstack: unknown\nurls:\n  staging: https://staging.example.com\nservices:\n")),
            "{name}: {text}"
        );
    }
}

#[test]
fn a_bad_mail_domain_is_asked_again() {
    let dir = project(&[]);
    let input = "\n\n\n\nn\nn\ny\nhttp://x\nMail.Example.COM.\nn\nn\n";
    let (result, out) = run_init(dir.path(), input, false);
    assert_eq!(result, Ok(0));
    assert!(out.contains("Email sending domain (e.g. mail.example.com):   \"http://x\" is not a domain name: enter just the domain, such as mail.example.com, or leave it empty to skip.\nEmail sending domain (e.g. mail.example.com): "));
    let text = fs::read_to_string(dir.path().join("launchkit.yml")).unwrap();
    assert!(text.contains("  emailAuth:\n    enabled: true\n    domain: mail.example.com\n"));
}

#[test]
fn key_file_goes_where_each_stack_serves_its_root() {
    for (stack, files, want, absent) in [
        (
            "wordpress",
            &[("wp-config.php", "<?php\n")][..],
            ".",
            "public",
        ),
        (
            "jekyll",
            &[
                ("_config.yml", "title: x\n"),
                ("_layouts/default.html", "<html></html>"),
            ],
            ".",
            "_site",
        ),
        (
            "eleventy",
            &[
                (".eleventy.js", "module.exports = {}\n"),
                ("src/index.njk", "x"),
            ],
            "src",
            "_site",
        ),
        (
            "rails",
            &[
                ("Gemfile", "source 'https://rubygems.org'\n"),
                ("config/routes.rb", "\n"),
            ],
            "public",
            "",
        ),
    ] {
        let dir = project(files);
        assert_eq!(detect_stack(dir.path()), stack);
        let key = random_key();
        let (mut input, mut out, mut err) = (&b""[..], Vec::new(), Vec::new());
        Init {
            root: dir.path().to_path_buf(),
            config: dir.path().join("launchkit.yml"),
            home: None,
            force: false,
            yes: true,
            ended: false,
            input: &mut input,
            out: &mut out,
            err: &mut err,
        }
        .create_key_file(stack, &key);
        let path = dir.path().join(want).join(format!("{key}.txt"));
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            format!("{key}\n"),
            "{stack}"
        );
        if !absent.is_empty() {
            assert!(
                !dir.path().join(absent).exists(),
                "{stack} created {absent}/"
            );
        }
    }
}

#[test]
#[cfg_attr(not(unix), ignore = "Unix symlinks only")]
fn a_symlinked_web_root_gets_no_key_file() {
    #[cfg(unix)]
    {
        let dir = project(&[("Gemfile", "gem 'rails'\n"), ("config/routes.rb", "")]);
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), dir.path().join("public")).unwrap();
        let key = random_key();
        let (mut input, mut out, mut err) = (&b""[..], Vec::new(), Vec::new());
        Init {
            root: dir.path().to_path_buf(),
            config: dir.path().join("launchkit.yml"),
            home: None,
            force: false,
            yes: true,
            ended: false,
            input: &mut input,
            out: &mut out,
            err: &mut err,
        }
        .create_key_file("rails", &key);
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.starts_with("  ⚠️  Could not create key file: refusing to write ")
                && out.ends_with(&format!(
                    ": public is a symlink\n     Create public/{key}.txt containing: {key}\n"
                )),
            "{out}"
        );
        assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    }
}

#[test]
fn generated_keys_are_32_hex_and_differ() {
    let (a, b) = (random_key(), random_key());
    assert!(is_key_file_name(format!("{a}.txt").as_bytes()));
    assert_ne!(a, b);
}

#[test]
fn web_root_follows_the_stack() {
    let empty = tempfile::tempdir().unwrap();
    for (stack, want) in [
        ("wordpress", "."),
        ("jekyll", "."),
        ("rails", "public"),
        ("craft", "web"),
        ("hugo", "static"),
        ("gatsby", "static"),
        ("eleventy", "."),
        ("unknown", "public"),
    ] {
        assert_eq!(web_root(empty.path(), stack), want, "{stack}");
    }
    let dir = project(&[("static/x", "")]);
    assert_eq!(web_root(dir.path(), "unknown"), "static");
}

#[test]
fn gitignore_rules_decide_whether_the_config_is_listed() {
    for (content, want) in [
        ("", false),
        ("node_modules\n", false),
        ("launchkit.yml\n", true),
        ("/launchkit.yml\n", true),
        ("  launchkit.yml  \n", true),
        ("# launchkit.yml\n", false),
        ("*.yml\n", true),
        ("launchkit.*\n", true),
        ("*.yaml\n", false),
        ("launchkit.yml/\n", false),
        ("*.yml\n!launchkit.yml\n", false),
        ("!launchkit.yml\nlaunchkit.yml\n", true),
        ("launchkit.yml\r\n", true),
        ("launchkit.[x-z]ml\n", true),
        ("launchkit.[^y]ml\n", false),
        ("lau?chkit.yml\n", true),
        ("launchkit.yml[\n", false),
        ("lau*.y*\n", true),
        ("**/launchkit.yml\n", false),
    ] {
        assert_eq!(
            gitignore_covers_config(content.as_bytes()),
            want,
            "{content:?}"
        );
    }
}

#[test]
fn layouts_come_from_the_stack_then_monorepo_apps_then_fallbacks() {
    let dir = project(&[
        ("apps/web/next.config.js", "module.exports = {}\n"),
        ("apps/web/app/layout.tsx", "export default 1\n"),
    ]);
    assert_eq!(detect_stack(dir.path()), "next");
    assert_eq!(
        find_main_layout(dir.path(), "next"),
        "apps/web/app/layout.tsx"
    );

    let dir = project(&[
        ("wp-content/themes/zeta/header.php", ""),
        ("wp-content/themes/alpha/header.php", ""),
        ("index.php", ""),
    ]);
    assert_eq!(
        find_main_layout(dir.path(), "wordpress"),
        "wp-content/themes/alpha/header.php"
    );
    assert_eq!(find_main_layout(dir.path(), "vite"), "index.php");
    assert_eq!(find_main_layout(project(&[]).path(), "vite"), "");
}

#[test]
fn stack_detection_reads_dependencies_not_words() {
    for (files, want) in [
        (
            &[
                (
                    "package.json",
                    r#"{"scripts":{"sanity-check":"node x.js"},"dependencies":{"react":"^18"}}"#,
                ),
                ("vite.config.ts", "export default {}"),
            ][..],
            "vite",
        ),
        (
            &[
                (
                    "package.json",
                    r#"{"dependencies":{"react":"^18","contentful":"^10"}}"#,
                ),
                ("vite.config.ts", "export default {}"),
            ],
            "vite",
        ),
        (
            &[
                (
                    "package.json",
                    r#"{"dependencies":{"sanity":"^3","react":"^18"}}"#,
                ),
                ("sanity.config.ts", "export default {}"),
            ],
            "sanity",
        ),
        (
            &[("package.json", r#"{"dependencies":{"contentful":"^10"}}"#)],
            "contentful",
        ),
        (
            &[("craft/notes.txt", "hello"), ("index.php", "<?php echo 1;")],
            "php",
        ),
        (
            &[
                (
                    "craft",
                    "#!/usr/bin/env php\n<?php\n// Craft console application\n",
                ),
                ("index.php", "<?php echo 1;"),
            ],
            "craft",
        ),
        (
            &[
                (
                    "package.json",
                    r#"{"devDependencies":{"@sveltejs/kit":"^2","svelte":"^5","vite":"^5"}}"#,
                ),
                ("vite.config.ts", "export default {}"),
            ],
            "svelte",
        ),
        (
            &[
                (
                    "package.json",
                    r#"{"dependencies":{"@remix-run/react":"^2","react":"^18"}}"#,
                ),
                ("vite.config.ts", "export default {}"),
            ],
            "remix",
        ),
        (
            &[
                (
                    "package.json",
                    r#"{"dependencies":{"nuxt":"^3","vue":"^3"}}"#,
                ),
                ("vite.config.ts", "export default {}"),
            ],
            "nuxt",
        ),
        (
            &[
                ("package.json", r#"{"scripts":{"dev":"nuxi dev"}}"#),
                ("nuxt.config.ts", "export default defineNuxtConfig({})"),
            ],
            "nuxt",
        ),
        (
            &[
                (
                    "package.json",
                    r#"{"dependencies":{"react":"^18"},"devDependencies":{"vite":"^5"}}"#,
                ),
                ("vite.config.ts", "export default {}"),
                ("requirements.txt", "requests\n"),
            ],
            "vite",
        ),
        (
            &[
                ("package.json", r#"{"devDependencies":{"vite":"^5"}}"#),
                ("vite.config.ts", "export default {}"),
                ("requirements.txt", "flask\n"),
            ],
            "python",
        ),
        (
            &[
                ("package.json", r#"{"dependencies":{"react":"^18"}}"#),
                ("requirements.txt", "django\n"),
                ("manage.py", ""),
            ],
            "django",
        ),
        (
            &[
                (
                    "package.json",
                    r#"{"dependencies":{"next":"^15","react":"^19"}}"#,
                ),
                ("requirements.txt", "requests\n"),
            ],
            "next",
        ),
        (
            &[("package.json", r#"{"dependencies":{"react":"^19"}}"#)],
            "react",
        ),
        (
            &[
                (
                    "package.json",
                    r#"{"devDependencies":{"tailwindcss":"^3"}}"#,
                ),
                ("index.html", ""),
            ],
            "static",
        ),
        (
            &[("package.json", r#"{"scripts":{"start":"node server.js"}}"#)],
            "node",
        ),
        (
            &[
                ("package.json", r#"{"main":"index.d.ts"}"#),
                ("index.js", "module.exports = {}"),
            ],
            "node",
        ),
        (&[], "unknown"),
    ] {
        assert_eq!(detect_stack(project(files).path()), want, "{files:?}");
    }
}

#[test]
fn versions_come_from_lock_files_then_manifests() {
    let dir = project(&[
        ("package.json", r#"{"dependencies":{"next":"^15.1.0"}}"#),
        (
            "package-lock.json",
            r#"{"packages":{"node_modules/next":{"version":"15.1.3"}}}"#,
        ),
        (
            "composer.json",
            r#"{"require":{"laravel/framework":"^11.9"}}"#,
        ),
        ("Gemfile.lock", "GEM\n  specs:\n    rails (7.1.3)\n"),
    ]);
    assert_eq!(stack_version(dir.path(), "next"), "15.1.3");
    assert_eq!(stack_version(dir.path(), "laravel"), "11.9");
    assert_eq!(stack_version(dir.path(), "rails"), "7.1.3");
    assert_eq!(stack_version(dir.path(), "jekyll"), "");
}

#[test]
fn services_come_from_dependencies_only() {
    let dir = project(&[
        ("package.json", r#"{"name":"mixpanel-exporter","description":"take payments with stripe, report to bugsnag","keywords":["twilio"],"scripts":{"firebase":"echo"},"dependencies":{"left-pad":"^1"},"devDependencies":{"@sentry/cli":"^2"}}"#),
        ("composer.json", r#"{"description":"a mailgun and cloudinary bridge","require":{"php":"^8.2"},"require-dev":{"algolia/algoliasearch-client-php":"^4"}}"#),
        ("Gemfile", "source 'https://rubygems.org'\n# gem 'rollbar'\ngem 'rails' # replaces honeybadger\ngem 'sidekiq'\n"),
    ]);
    assert_eq!(services(dir.path()), ["algolia", "sentry", "sidekiq"]);

    let dir = project(&[("package.json", r#"{"dependencies":{"stripe" : "^1",}}"#)]);
    assert_eq!(services(dir.path()), ["stripe"]);
}

#[test]
fn services_come_from_env_keys() {
    let dir = project(&[
        (
            ".env",
            "\u{feff}export POSTHOG_KEY=x\n# SLACK_TOKEN=x\n  braintree_merchant_id=1\n",
        ),
        ("apps/web/.env.local", "TWILIO_SID=1\n"),
    ]);
    assert_eq!(services(dir.path()), ["braintree", "posthog", "twilio"]);
}

#[test]
fn source_scans_skip_dependency_and_build_directories() {
    let dir = project(&[
        (
            ".venv/lib/python3.12/site-packages/foo/a.py",
            "from openai import OpenAI\nimport redis\nr = 'redis://localhost'\n",
        ),
        (
            "venv/lib/b.py",
            "import sentry_sdk\nsentry_sdk.init(dsn='https://x@sentry.io/1')\n",
        ),
        (".svelte-kit/output/server/x.js", "posthog.init('k')\n"),
        ("web/assets/bundle.js", "mixpanel.init('k')\n"),
        ("public/build/app.js", "LogRocket.init('k')\n"),
        ("wp-content/plugins/mail/a.php", "postmarkapp.com\n"),
    ]);
    assert_eq!(services(dir.path()), Vec::<&str>::new());

    let dir = project(&[
        ("apps/web/src/layout.tsx", "Sentry.init({})\n"),
        ("apps/api/public/widget.js", "mixpanel.init('k')\n"),
        ("packages/ui/storage/index.ts", "posthog.init('k')\n"),
        ("src/app.py", "  from openai import OpenAI\n"),
    ]);
    assert_eq!(
        services(dir.path()),
        ["mixpanel", "openai", "posthog", "sentry"]
    );
}

#[test]
fn index_now_is_found_from_key_files_and_code() {
    let key = key();
    let cases: [(String, String, bool, &str); 6] = [
        (format!("public/{key}.txt"), format!("{key}\n"), true, &key),
        (format!("public/{key}.txt"), "other\n".into(), true, ""),
        ("internal/web/handlers.go".into(), format!("const indexNowKey = \"{key}\"\n// mux.HandleFunc(\"GET /\"+indexNowKey+\".txt\", s.indexNowVerify)\n"), true, &key),
        ("bin/deploy".into(), format!("INDEXNOW_KEY=\"{}\"\ncurl \"https://api.indexnow.org/indexnow?key=$INDEXNOW_KEY\"\n", key.to_uppercase()), true, &key),
        ("lib/indexnow.rb".into(), format!("class IndexNow\n  key = \"{key}-us6\"\nend\n"), true, ""),
        ("launchkit.yml".into(), format!("checks:\n  indexNow:\n    key: {key}\n"), false, ""),
    ];
    for (rel, body, found, want) in cases {
        let dir = project(&[(&rel, &body)]);
        assert_eq!(services(dir.path()).contains(&"indexnow"), found, "{rel}");
        assert_eq!(detect_index_now_key(dir.path()), want, "{rel}");
    }
}

#[test]
fn index_now_key_comes_from_env_files_first() {
    let key = key();
    let dir = project(&[
        (".env", "INDEXNOW_KEY=your_key_here\n"),
        (".env.local", &format!("  index_now_key='{key}'\n")),
    ]);
    assert_eq!(detect_index_now_key(dir.path()), key);
}

#[test]
fn manifests_keep_only_compacted_dependency_sections() {
    let raw =
        br#"{"name":"x","peerDependencies":{"a" : "1"},"dependencies":{ "b": "say \"hi\" " }}"#;
    assert_eq!(
        String::from_utf8(manifest_dependencies(
            raw,
            &["dependencies", "peerDependencies"]
        ))
        .unwrap(),
        r#"{"dependencies":{"b":"say \"hi\" "},"peerDependencies":{"a":"1"}}"#
    );
    assert_eq!(manifest_dependencies(b"null", &["dependencies"]), b"{}");
    assert_eq!(manifest_dependencies(b"[1]", &["dependencies"]), b"[1]");
    assert_eq!(
        strip_hash_comments(b"# gem 'a'\ngem 'b' # c\ngem 'd', git: \"x #1\" # e\n"),
        b"\ngem 'b'\ngem 'd', git: \"x #1\" # e\n"
    );
}
