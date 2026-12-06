//! The Go tests of the debug_statements check, case for case:
//! debug_statements_test.go, debug_guards_test.go,
//! debug_statements_fixes_test.go, debug_statements_review_test.go and
//! TestDebugGuardPolarityScopeAndStrings in security_regression_test.go.

use super::debug_statements::{scan, Res};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

fn temp_dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "launchkit-debug-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_fixture(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn findings(root: &Path) -> Vec<String> {
    let found = scan(&Res::new(), root, &[], usize::MAX).findings;
    found
        .iter()
        .map(|f| String::from_utf8_lossy(f).into_owned())
        .collect()
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

fn finding_files(findings: &[String]) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for f in findings {
        let file = f.split(':').next().unwrap().to_string();
        if !files.contains(&file) {
            files.push(file);
        }
    }
    files.sort();
    files
}

// debug_statements_test.go

#[test]
fn scan_for_debug_statements() {
    let cases = [
        (
            "trailing comment mentioning a debug call",
            "app.js",
            "doSomethingReal(); // debug: console.log(response) if this breaks\n",
            false,
        ),
        (
            "whole-line comment",
            "app.js",
            "// console.log('left over')\nreal();\n",
            false,
        ),
        (
            "real debug statement",
            "app.js",
            "console.log('left over');\n",
            true,
        ),
        (
            "real debug statement with a trailing comment",
            "app.js",
            "console.log(x); // TODO remove before launch\n",
            true,
        ),
        (
            "debug statement after a URL on the same line",
            "app.js",
            "const u = \"https://api.example.com/v1\"; console.log(u);\n",
            true,
        ),
        (
            "clean file",
            "app.js",
            "export function add(a, b) { return a + b }\n",
            false,
        ),
    ];
    for (name, file, body, want_any) in cases {
        let root = temp_dir();
        write_fixture(&root, file, body);
        let got = findings(&root);
        assert_eq!(!got.is_empty(), want_any, "{name}: {got:?}");
    }
}

#[test]
fn skips_toolchain_and_worktree_dirs() {
    let root = temp_dir().join("deps");
    for (name, body) in [
        ("app.js", "console.log('real')\n"),
        ("target/debug/build/gen.rs", "dbg!(x);\n"),
        (".venv/lib/site.py", "breakpoint()\n"),
        ("_build/dev/lib/app.ex", "IO.inspect(x)\n"),
        (".claude/worktrees/agent-a1/app.js", "console.log('copy')\n"),
        ("packages/rust/target/release/gen.rs", "dbg!(y);\n"),
    ] {
        write_fixture(&root, name, body);
    }
    assert_eq!(findings(&root), vec!["app.js:1 - console.log"]);
}

// TestSearchForPatternsSkipsWorktreesButNotRoot tests searchForPatterns, the
// service search, which shares the walk policy but is not part of this port.

// debug_guards_test.go

#[test]
fn debug_guard_forms() {
    let cases: &[(&str, &str, &str, bool)] = &[
        ("node env not production", "a.js", "if (process.env.NODE_ENV !== 'production') {\n  console.log('x');\n}\n", false),
        ("node env development inline", "a.js", "if (process.env.NODE_ENV === 'development') console.log('x');\n", false),
        ("and guard", "a.js", "isDev && console.log('x');\n", false),
        ("parenthesized and guard", "a.js", "(process.env.NODE_ENV !== 'production') && console.log('x');\n", false),
        ("ternary guard", "a.js", "const x = isDev ? console.log('x') : null;\n", false),
        ("ternary else branch", "a.js", "const x = isDev ? null : console.log('x');\n", true),
        ("and guard on production", "a.js", "isProduction && console.log('x');\n", true),
        ("vite dev block", "a.js", "if (import.meta.env.DEV) {\n  console.log('x');\n}\n", false),
        ("not vite prod", "a.js", "if (!import.meta.env.PROD) {\n  console.log('x');\n}\n", false),
        ("not production", "a.js", "if (!isProduction) {\n  console.log('x');\n}\n", false),
        ("debug flag", "a.js", "if (DEBUG) {\n  console.log('x');\n}\n", false),
        ("dev global", "a.js", "if (__DEV__) {\n  console.log('x');\n}\n", false),
        ("dev and more", "a.js", "if (isDev && verbose) {\n  console.log('x');\n}\n", false),
        ("dev or other", "a.js", "if (isDev || user.isAdmin) {\n  console.log('x');\n}\n", true),
        ("nested block", "a.js", "if (isDev) {\n  for (const x of xs) {\n    console.log(x);\n  }\n}\n", false),
        ("braceless next line", "a.js", "if (isDev)\n  console.log('x');\n", false),
        ("braceless body then unguarded", "a.js", "if (isDev)\n  work();\nconsole.log('x');\n", true),
        ("allman brace", "a.js", "if (isDev)\n{\n  console.log('x');\n}\n", false),
        ("else if dev", "a.js", "if (a) {\n  work();\n} else if (isDev) {\n  console.log('x');\n}\n", false),
        ("else branch", "a.js", "if (isDev) {\n  work();\n} else {\n  console.log('x');\n}\n", true),
        ("same line else", "a.js", "if (isDev) work(); else console.log('x');\n", true),
        ("unguarded", "a.js", "console.log('x');\n", true),
        ("production block", "a.js", "if (process.env.NODE_ENV === 'production') {\n  console.log('x');\n}\n", true),
        ("device is not dev", "a.js", "if (isDeviceMobile) {\n  console.log('x');\n}\n", true),
        ("sveltekit dev", "a.js", "import { dev } from '$app/environment';\nif (dev) {\n  console.log('x');\n}\n", false),
        ("ejs block", "a.ejs", "<% if (isDev) { %>\n<script>console.log('x')</script>\n<% } %>\n", false),
        ("twig devMode same line", "a.twig", "<script>\n  {% if devMode %}console.log('x');{% endif %}\n</script>\n", false),
        ("twig devMode block", "a.twig", "{% if craft.app.config.general.devMode %}\n<script>console.log('x')</script>\n{% endif %}\n", false),
        ("twig app.debug", "a.twig", "{% if app.debug %}\n{{ dump(user) }}\n{% endif %}\n", false),
        ("twig after endif", "a.twig", "{% if devMode %}\n<p>x</p>\n{% endif %}\n<script>console.log('x')</script>\n", true),
        ("twig else", "a.twig", "{% if devMode %}\n<p>x</p>\n{% else %}\n<script>console.log('x')</script>\n{% endif %}\n", true),
        ("twig not devMode", "a.twig", "{% if not devMode %}\n<script>console.log('x')</script>\n{% endif %}\n", true),
        ("twig nested for", "a.twig", "{% if devMode %}\n{% for u in users %}\n{{ dump(u) }}\n{% endfor %}\n{% endif %}\n", false),
        ("erb development", "a.erb", "<% if Rails.env.development? %>\n<script>console.log('x')</script>\n<% end %>\n", false),
        ("erb unless production", "a.erb", "<% unless Rails.env.production? %>\n<script>console.log('x')</script>\n<% end %>\n", false),
        ("erb after end", "a.erb", "<% if Rails.env.development? %>\n<p>x</p>\n<% end %>\n<script>console.log('x')</script>\n", true),
        ("erb do block inside", "a.erb", "<% if Rails.env.development? %>\n<% @items.each do |i| %>\n<% end %>\n<script>console.log('x')</script>\n<% end %>\n", false),
        ("erb production", "a.erb", "<% if Rails.env.production? %>\n<script>console.log('x')</script>\n<% end %>\n", true),
        ("ruby block", "a.rb", "if Rails.env.development?\n  binding.pry\nend\n", false),
        ("ruby modifier", "a.rb", "binding.pry if Rails.env.development?\n", false),
        ("ruby modifier other", "a.rb", "binding.pry if ENV['X']\n", true),
        ("ruby after block", "a.rb", "if Rails.env.development?\n  work\nend\nbinding.pry\n", true),
        ("blade config debug", "a.blade.php", "@if(config('app.debug'))\n<script>console.log('x')</script>\n@endif\n", false),
        ("blade env local", "a.blade.php", "@env('local')\n<script>console.log('x')</script>\n@endenv\n", false),
        ("blade isLocal", "a.blade.php", "@if(app()->isLocal())\n{{ dd($user) }}\n@endif\n", false),
        ("blade unless production", "a.blade.php", "@unless(app()->environment('production'))\n<script>console.log('x')</script>\n@endunless\n", false),
        ("blade production", "a.blade.php", "@production\n<script>console.log('x')</script>\n@endproduction\n", true),
        ("blade after endif", "a.blade.php", "@if(config('app.debug'))\n<p>x</p>\n@endif\n<script>console.log('x')</script>\n", true),
        ("blade else", "a.blade.php", "@if(config('app.debug'))\n<p>x</p>\n@else\n<script>console.log('x')</script>\n@endif\n", true),
        ("php app debug", "a.php", "<?php\nif (config('app.debug')) {\n  dump($user);\n}\n", false),
        ("php environment local", "a.php", "<?php\nif (app()->environment('local')) {\n  dump($user);\n}\n", false),
        ("django debug", "a.html", "{% if debug %}\n<script>console.log('x')</script>\n{% endif %}\n", false),
        ("python settings debug", "a.py", "if settings.DEBUG:\n    breakpoint()\n", false),
        ("python not debug", "a.py", "if not settings.DEBUG:\n    breakpoint()\n", true),
        ("python after block", "a.py", "if settings.DEBUG:\n    work()\nbreakpoint()\n", true),
        ("rust cfg attribute", "a.rs", "#[cfg(debug_assertions)]\nfn dump(x: &X) {\n    dbg!(x);\n}\n", false),
        ("rust cfg macro", "a.rs", "fn f(x: &X) {\n    if cfg!(debug_assertions) {\n        dbg!(x);\n    }\n}\n", false),
        ("rust cfg not", "a.rs", "#[cfg(not(debug_assertions))]\nfn dump(x: &X) {\n    dbg!(x);\n}\n", true),
        ("hugo server", "a.html", "{{ if hugo.IsServer }}\n<script>console.log('x')</script>\n{{ end }}\n", false),
        ("hugo after end", "a.html", "{{ if hugo.IsServer }}\n{{ range .Pages }}{{ end }}\n{{ end }}\n<script>console.log('x')</script>\n", true),
        ("handlebars", "a.hbs", "{{#if isDev}}\n<script>console.log('x')</script>\n{{/if}}\n", false),
        ("svelte", "a.svelte", "{#if dev}\n<script>console.log('x')</script>\n{/if}\n", false),
    ];
    let mut failures = Vec::new();
    for &(name, file, body, found) in cases {
        let root = temp_dir();
        write_fixture(&root, file, body);
        let got = findings(&root);
        if got.is_empty() == found {
            failures.push(format!("{name}: findings={got:?} want found={found}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

// debug_statements_fixes_test.go

#[test]
fn debug_scan_is_linear() {
    let root = temp_dir();
    write_fixture(
        &root,
        "src/big.js",
        &"  console.log('line', i)\n".repeat(12000),
    );
    let start = std::time::Instant::now();
    let got = findings(&root);
    assert_eq!(got.len(), 12000);
    assert!(
        start.elapsed() < std::time::Duration::from_secs(15),
        "took {:?}",
        start.elapsed()
    );
}

#[test]
fn debug_guard_state_matches_replay() {
    let root = temp_dir();
    write_fixture(
        &root,
        "src/a.js",
        &[
            "if (process.env.NODE_ENV === 'development') {",
            "  console.log('guarded'); console.log('guarded too')",
            "}",
            "console.log('bare')",
            "if (isDev) console.log('inline')",
            "function f() {",
            "  if (import.meta.env.DEV) {",
            "    console.debug('nested')",
            "  } else {",
            "    console.log('else branch')",
            "  }",
            "}",
            "",
        ]
        .join("\n"),
    );
    assert_eq!(
        sorted(findings(&root)),
        vec!["src/a.js:10 - console.log", "src/a.js:4 - console.log"]
    );
}

#[test]
fn debug_statements_not_flagged() {
    let root = temp_dir();
    for (rel, body) in [
        (
            "src/dump.php",
            "<?php\n$s = print_r($data, TRUE);\n$t = print_r($data, True);\n",
        ),
        (
            "app/models/point.rb",
            "pp = Struct.new(:a)\nq = pp   .new(1)\nrender(pp: true)\n",
        ),
        ("app/models/note.rb", "x = 1 # pp x while debugging\n"),
        ("scripts/seed.js", "console.log('seeding')\n"),
        ("bin/release.js", "console.log('releasing')\n"),
        ("tests/unit/a.js", "console.log('t')\n"),
        ("src/__tests__/a.js", "console.log('t')\n"),
        ("spec/models/user_spec.rb", "binding.pry\n"),
        ("app/models/user_spec.rb", "binding.pry\n"),
        ("wp-admin/js/common.js", "console.log('core')\n"),
        ("wp-includes/js/api.js", "console.log('core')\n"),
        ("wp-content/plugins/akismet/a.php", "<?php\nvar_dump($x);\n"),
        ("web/core/misc/drupal.js", "console.log('core')\n"),
        (
            "web/modules/contrib/devel/devel.module",
            "<?php\ndpm($x);\n",
        ),
    ] {
        write_fixture(&root, rel, body);
    }
    assert_eq!(findings(&root), Vec::<String>::new());
}

#[test]
fn debug_statements_found() {
    let root = temp_dir();
    for (rel, body) in [
        (
            "src/prefs.ts",
            "const cache: Array<Preference> = []\n\n\nconsole.log(cache)\n",
        ),
        (
            "src/card.tsx",
            "export const C = () => <PreviewCard>\n  {console.log('x')}\n</PreviewCard>\n",
        ),
        (
            "src/block.tsx",
            "export const D = () => <CodeBlock lang=\"js\" />\nconsole.log('y')\n",
        ),
        ("app/logs/page.tsx", "console.log('route')\n"),
        ("assets/js/app.js", "console.log('phoenix')\n"),
        (
            "app/assets/javascripts/site.js",
            "console.log('sprockets')\n",
        ),
        ("src/scripts/menu.js", "console.log('shipped')\n"),
        (
            "web/modules/custom/shop/shop.module",
            "<?php\ndpm($order);\nkint($order);\nvar_dump($x);\n",
        ),
        (
            "lib/app/worker.ex",
            "x |> IO.inspect\ny |> IO.inspect(label: \"y\")\ndbg(z)\nw |> dbg()\n",
        ),
        ("src/doc.js", "const o = { example: console.log(1) }\n"),
        (
            "src/tpl.php",
            "<?php\n$s = <<<EOT\ntext\nEOT;\nvar_dump($s);\n",
        ),
        (
            "src/bits.js",
            "const mask = 1 << FLAG_BITS\nconsole.log(mask)\n",
        ),
    ] {
        write_fixture(&root, rel, body);
    }
    let want = [
        "app/assets/javascripts/site.js:1 - console.log",
        "app/logs/page.tsx:1 - console.log",
        "assets/js/app.js:1 - console.log",
        "lib/app/worker.ex:1 - IO.inspect()",
        "lib/app/worker.ex:2 - IO.inspect()",
        "lib/app/worker.ex:3 - dbg()",
        "lib/app/worker.ex:4 - dbg()",
        "src/bits.js:2 - console.log",
        "src/block.tsx:2 - console.log",
        "src/card.tsx:2 - console.log",
        "src/doc.js:1 - console.log",
        "src/prefs.ts:4 - console.log",
        "src/scripts/menu.js:1 - console.log",
        "src/tpl.php:5 - var_dump()",
        "web/modules/custom/shop/shop.module:2 - dpm()",
        "web/modules/custom/shop/shop.module:3 - kint()",
        "web/modules/custom/shop/shop.module:4 - var_dump()",
    ];
    assert_eq!(sorted(findings(&root)), want);
}

#[test]
fn debug_statements_output_dirs() {
    let root = temp_dir();
    write_fixture(&root, "public/js/main.js", "console.log('hand written')\n");
    write_fixture(&root, "public/build/app.js", "console.log('compiled')\n");
    write_fixture(
        &root,
        "storage/framework/views/a.php",
        "<?php\nvar_dump($x);\n",
    );
    write_fixture(&root, "log/dev.js", "console.log('data')\n");
    assert_eq!(findings(&root), Vec::<String>::new(), "outside git");

    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"]);
    write_fixture(&root, ".gitignore", "public/build/\nstorage/\nlog/\n");
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    assert_eq!(
        findings(&root),
        vec!["public/js/main.js:1 - console.log"],
        "inside git"
    );

    let bundle = format!(
        "!function(){{console.log(1)}}();{}\n",
        "var a=1;".repeat(400)
    );
    write_fixture(&root, "public/js/bundle.js", &bundle);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "bundle"]);
    assert_eq!(
        findings(&root),
        vec!["public/js/main.js:1 - console.log"],
        "with a committed bundle"
    );
}

// debug_statements_review_test.go

#[test]
fn debug_statements_false_positives() {
    let root = temp_dir();
    write_fixture(
        &root,
        "src/tools.ts",
        "export const tools = [{ slug: \"og-debugger\", title: \"OG Debugger\" }]\n",
    );
    write_fixture(
        &root,
        "templates/home.html",
        "<li><code>debugger</code> left behind</li>\n<p><code>console.log(x)</code> too</p>\n",
    );
    write_fixture(&root, "src/Config.php", "<?php\nuse Symfony\\Component\\Yaml\\Yaml;\n$out = Yaml::dump($config, 4);\n$d->dump($x);\n$s = print_r($x, true);\n");
    write_fixture(
        &root,
        "src/a.js",
        "function f() {\n  /*\n  console.log('old debugging');\n  debugger;\n  */\n  return 1\n}\n",
    );
    write_fixture(
        &root,
        "src/b.html",
        "<!--\n<script>console.log('x')</script>\n-->\n<p>hi</p>\n",
    );
    write_fixture(
        &root,
        "src/routes.js",
        "const r = \"/api/*\"\nconsole.log('real one')\n/* note */\n",
    );
    let got = findings(&root);
    assert!(
        got.len() == 1 && got[0].starts_with("src/routes.js:2"),
        "{got:?}"
    );
}

#[test]
fn debug_statements_real_ones_still_found() {
    let root = temp_dir();
    write_fixture(
        &root,
        "src/a.js",
        "function f(x) {\n  debugger\n  if (x) { debugger; }\n}\n",
    );
    write_fixture(&root, "app/x.rb", "def f\n  debugger if ENV['X']\nend\n");
    write_fixture(
        &root,
        "src/p.php",
        "<?php\ndump($user);\ndd($request);\nprint_r($rows);\n",
    );
    assert_eq!(findings(&root).len(), 6);
}

#[test]
fn debug_statements_skip_files_by_name() {
    let root = temp_dir();
    for n in [
        "members.ts",
        "RememberMe.tsx",
        "contest_entry.js",
        "piechart.tsx",
        "moments.ts",
        "control.ts",
        "jquery-3.7.1.js",
        "moment.js",
        "test_utils.py",
        ".eslintrc.js",
    ] {
        let body = if n.ends_with(".py") {
            "breakpoint()\n"
        } else {
            "export function f(x){ console.log(x) }\n"
        };
        write_fixture(&root, &format!("src/{n}"), body);
    }
    let want = [
        "src/RememberMe.tsx",
        "src/contest_entry.js",
        "src/control.ts",
        "src/members.ts",
        "src/moments.ts",
        "src/piechart.tsx",
    ];
    assert_eq!(finding_files(&findings(&root)), want);
}

#[test]
fn debug_statements_guard_needs_condition() {
    let root = temp_dir();
    write_fixture(
        &root,
        "src/a.ts",
        "const isDeviceMobile = window.innerWidth < 600\nconsole.log('leaked', user)\n",
    );
    write_fixture(
        &root,
        "src/b.ts",
        "const api = import.meta.env.VITE_API_URL\nconsole.log('token', token)\n",
    );
    write_fixture(
        &root,
        "src/c.ts",
        "if (import.meta.env.DEV) {\n  console.log('dev only')\n}\n",
    );
    write_fixture(&root, "src/d.ts", "if (isDev) console.log('dev only')\n");
    assert_eq!(finding_files(&findings(&root)), ["src/a.ts", "src/b.ts"]);
}

// security_regression_test.go

#[test]
fn debug_guard_polarity_scope_and_strings() {
    for (name, body, found) in [
        (
            "production",
            "if(process.env.NODE_ENV === 'production') { debugger; }",
            true,
        ),
        (
            "prod flag",
            "if(import.meta.env.PROD) { console.log('debug'); }",
            true,
        ),
        (
            "closed block",
            "if(isDev) { work(); }\nconsole.log('unguarded');",
            true,
        ),
        (
            "same line closed block",
            "if(isDev) { work(); } console.log('unguarded');",
            true,
        ),
        (
            "negated development",
            "if(!isDev) { console.log('production'); }",
            true,
        ),
        (
            "development block",
            "if(import.meta.env.DEV) {\nconsole.log('development');\n}",
            false,
        ),
        (
            "development inline",
            "if(isDev) console.log('development');",
            false,
        ),
        ("literal", "const hint = 'console.log(x)';", false),
    ] {
        let root = temp_dir();
        write_fixture(&root, "app.js", body);
        assert_eq!(!findings(&root).is_empty(), found, "{name}");
    }
}

/// Go matches `filepath.ToSlash(glob)`, so on Windows `src\*.js` is
/// `src/*.js`; elsewhere `\*` is a literal star.
#[test]
fn ignore_globs_use_windows_separators() {
    let root = temp_dir();
    write_fixture(&root, "src/app.js", "console.log(1)\n");
    let found = scan(&Res::new(), &root, &[br"src\*.js"[..].into()], usize::MAX).findings;
    let want: &[&[u8]] = if cfg!(windows) {
        &[]
    } else {
        &[b"src/app.js:1 - console.log"]
    };
    assert_eq!(found.iter().map(|f| &f[..]).collect::<Vec<_>>(), want);
}

/// A statement's own line is read on the file's guard and then undone, so
/// the brace it opens is counted once.
#[test]
fn statement_lines_leave_the_guard_unchanged() {
    let root = temp_dir();
    write_fixture(
        &root,
        "app.js",
        "if (process.env.NODE_ENV === 'development') { console.log(1)\n}\nconsole.log(2)\n",
    );
    assert_eq!(findings(&root), ["app.js:3 - console.log"]);
}
