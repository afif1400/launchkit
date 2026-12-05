"""Differential test of rust-scan against the pinned Go engine's debug_statements check.

For every corpus directory it runs

    launchkit-engine scan --ci --format json --only debug_statements   (cwd = corpus)
    rust-scan --root CORPUS

and compares the check object (passed, severity, inconclusive, message, suggestions,
file_coverage) and the exit code. The engine caps suggestions at 5, so the full,
ordered finding lists are compared too: rust-scan --findings against a dump helper
built from a temporary copy of engine/ (the repository's engine is not modified).
Wall time is the median of --runs fresh processes per tool, in alternating order;
peak RSS comes from os.wait4, as in benchmarks/parity.py.

Run from the repository root after `make build` and
`cargo build --release --manifest-path experiments/rust-scan/Cargo.toml`:

    python3 experiments/rust-scan/compare.py [--runs 7] [--repos-dir DIR] [--skip-repos]
"""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from statistics import median
from tempfile import TemporaryDirectory, TemporaryFile
from time import perf_counter_ns

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
CONFIG = "projectName: fixture\nstack: static\n"

# (c) Real repositories, shallow-fetched at a pinned commit.
REPOS = [
    ("next-commerce", "https://github.com/vercel/commerce", "f7521d57d29f0eb3d23c1399cf9bb299d61fcd21"),
    ("rails-maybe", "https://github.com/maybe-finance/maybe", "77b5469832758d1cbee1a940f3012a1ae1c74cd3"),
    ("laravel-koel", "https://github.com/koel/koel", "b5a0069bcc20c67ba6aff429e7c59b4db7f8c73e"),
    ("django-djangoproject", "https://github.com/django/djangoproject.com", "4a4d61c8c9b93806bb27e3bfc5f14e81f8303dde"),
    ("rails-mastodon", "https://github.com/mastodon/mastodon", "230877f62396a1fdc0b0f71fa6fd56a0f56e1ef8"),
]

DUMP_HELPER = '''package checks

// PP17DebugFindings exposes the uncapped finding list for the PP-17 harness.
func PP17DebugFindings(root string, ignore []string) (out []string, panicked bool) {
	defer func() {
		if r := recover(); r != nil {
			out, panicked = nil, true
		}
	}()
	return scanForDebugStatements(root, ignore), false
}
'''
DUMP_MAIN = '''package main

import (
	"encoding/json"
	"os"

	"github.com/preflightsh/preflight/internal/checks"
	"github.com/preflightsh/preflight/internal/config"
)

func main() {
	root, _ := os.Getwd()
	var ignore []string
	if cfg, err := config.Load(root); err == nil {
		ignore = cfg.Ignore
	}
	out, panicked := checks.PP17DebugFindings(root, ignore)
	if panicked {
		os.Stdout.WriteString("null\\n")
		return
	}
	if out == nil {
		out = []string{}
	}
	_ = json.NewEncoder(os.Stdout).Encode(out)
}
'''


def write(root, rel, body, mode=None):
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    (path.write_bytes if isinstance(body, bytes) else path.write_text)(body)
    if mode is not None:
        path.chmod(mode)


def tree(root, files, config=CONFIG):
    root.mkdir(parents=True)
    write(root, "preflight.yml", config)
    for rel, body in files.items():
        write(root, rel, body)
    return root


def git(root, *args):
    subprocess.run(["git", "-C", str(root), "-c", "user.name=t", "-c", "user.email=t@example.invalid", *args],
                   check=True, capture_output=True)


# Every case of debug_guards_test.go and TestDebugGuardPolarityScopeAndStrings, each in its own directory.
GUARD_CASES = [
    ("a.js", "if (process.env.NODE_ENV !== 'production') {\n  console.log('x');\n}\n"),
    ("a.js", "if (process.env.NODE_ENV === 'development') console.log('x');\n"),
    ("a.js", "isDev && console.log('x');\n"),
    ("a.js", "(process.env.NODE_ENV !== 'production') && console.log('x');\n"),
    ("a.js", "const x = isDev ? console.log('x') : null;\n"),
    ("a.js", "const x = isDev ? null : console.log('x');\n"),
    ("a.js", "isProduction && console.log('x');\n"),
    ("a.js", "if (import.meta.env.DEV) {\n  console.log('x');\n}\n"),
    ("a.js", "if (!import.meta.env.PROD) {\n  console.log('x');\n}\n"),
    ("a.js", "if (!isProduction) {\n  console.log('x');\n}\n"),
    ("a.js", "if (DEBUG) {\n  console.log('x');\n}\n"),
    ("a.js", "if (__DEV__) {\n  console.log('x');\n}\n"),
    ("a.js", "if (isDev && verbose) {\n  console.log('x');\n}\n"),
    ("a.js", "if (isDev || user.isAdmin) {\n  console.log('x');\n}\n"),
    ("a.js", "if (isDev) {\n  for (const x of xs) {\n    console.log(x);\n  }\n}\n"),
    ("a.js", "if (isDev)\n  console.log('x');\n"),
    ("a.js", "if (isDev)\n  work();\nconsole.log('x');\n"),
    ("a.js", "if (isDev)\n{\n  console.log('x');\n}\n"),
    ("a.js", "if (a) {\n  work();\n} else if (isDev) {\n  console.log('x');\n}\n"),
    ("a.js", "if (isDev) {\n  work();\n} else {\n  console.log('x');\n}\n"),
    ("a.js", "if (isDev) work(); else console.log('x');\n"),
    ("a.js", "console.log('x');\n"),
    ("a.js", "if (process.env.NODE_ENV === 'production') {\n  console.log('x');\n}\n"),
    ("a.js", "if (isDeviceMobile) {\n  console.log('x');\n}\n"),
    ("a.js", "import { dev } from '$app/environment';\nif (dev) {\n  console.log('x');\n}\n"),
    ("a.ejs", "<% if (isDev) { %>\n<script>console.log('x')</script>\n<% } %>\n"),
    ("a.twig", "<script>\n  {% if devMode %}console.log('x');{% endif %}\n</script>\n"),
    ("a.twig", "{% if craft.app.config.general.devMode %}\n<script>console.log('x')</script>\n{% endif %}\n"),
    ("a.twig", "{% if app.debug %}\n{{ dump(user) }}\n{% endif %}\n"),
    ("a.twig", "{% if devMode %}\n<p>x</p>\n{% endif %}\n<script>console.log('x')</script>\n"),
    ("a.twig", "{% if devMode %}\n<p>x</p>\n{% else %}\n<script>console.log('x')</script>\n{% endif %}\n"),
    ("a.twig", "{% if not devMode %}\n<script>console.log('x')</script>\n{% endif %}\n"),
    ("a.twig", "{% if devMode %}\n{% for u in users %}\n{{ dump(u) }}\n{% endfor %}\n{% endif %}\n"),
    ("a.erb", "<% if Rails.env.development? %>\n<script>console.log('x')</script>\n<% end %>\n"),
    ("a.erb", "<% unless Rails.env.production? %>\n<script>console.log('x')</script>\n<% end %>\n"),
    ("a.erb", "<% if Rails.env.development? %>\n<p>x</p>\n<% end %>\n<script>console.log('x')</script>\n"),
    ("a.erb", "<% if Rails.env.development? %>\n<% @items.each do |i| %>\n<% end %>\n<script>console.log('x')</script>\n<% end %>\n"),
    ("a.erb", "<% if Rails.env.production? %>\n<script>console.log('x')</script>\n<% end %>\n"),
    ("a.rb", "if Rails.env.development?\n  binding.pry\nend\n"),
    ("a.rb", "binding.pry if Rails.env.development?\n"),
    ("a.rb", "binding.pry if ENV['X']\n"),
    ("a.rb", "if Rails.env.development?\n  work\nend\nbinding.pry\n"),
    ("a.blade.php", "@if(config('app.debug'))\n<script>console.log('x')</script>\n@endif\n"),
    ("a.blade.php", "@env('local')\n<script>console.log('x')</script>\n@endenv\n"),
    ("a.blade.php", "@if(app()->isLocal())\n{{ dd($user) }}\n@endif\n"),
    ("a.blade.php", "@unless(app()->environment('production'))\n<script>console.log('x')</script>\n@endunless\n"),
    ("a.blade.php", "@production\n<script>console.log('x')</script>\n@endproduction\n"),
    ("a.blade.php", "@if(config('app.debug'))\n<p>x</p>\n@endif\n<script>console.log('x')</script>\n"),
    ("a.blade.php", "@if(config('app.debug'))\n<p>x</p>\n@else\n<script>console.log('x')</script>\n@endif\n"),
    ("a.php", "<?php\nif (config('app.debug')) {\n  dump($user);\n}\n"),
    ("a.php", "<?php\nif (app()->environment('local')) {\n  dump($user);\n}\n"),
    ("a.html", "{% if debug %}\n<script>console.log('x')</script>\n{% endif %}\n"),
    ("a.py", "if settings.DEBUG:\n    breakpoint()\n"),
    ("a.py", "if not settings.DEBUG:\n    breakpoint()\n"),
    ("a.py", "if settings.DEBUG:\n    work()\nbreakpoint()\n"),
    ("a.rs", "#[cfg(debug_assertions)]\nfn dump(x: &X) {\n    dbg!(x);\n}\n"),
    ("a.rs", "fn f(x: &X) {\n    if cfg!(debug_assertions) {\n        dbg!(x);\n    }\n}\n"),
    ("a.rs", "#[cfg(not(debug_assertions))]\nfn dump(x: &X) {\n    dbg!(x);\n}\n"),
    ("a.html", "{{ if hugo.IsServer }}\n<script>console.log('x')</script>\n{{ end }}\n"),
    ("a.html", "{{ if hugo.IsServer }}\n{{ range .Pages }}{{ end }}\n{{ end }}\n<script>console.log('x')</script>\n"),
    ("a.hbs", "{{#if isDev}}\n<script>console.log('x')</script>\n{{/if}}\n"),
    ("a.svelte", "{#if dev}\n<script>console.log('x')</script>\n{/if}\n"),
    ("a.svelte", "{#if dev}\n<p/>\n{:else}\n<script>console.log('x')</script>\n{/if}\n"),
    ("app.js", "if(process.env.NODE_ENV === 'production') { debugger; }"),
    ("app.js", "if(import.meta.env.PROD) { console.log('debug'); }"),
    ("app.js", "if(isDev) { work(); }\nconsole.log('unguarded');"),
    ("app.js", "if(isDev) { work(); } console.log('unguarded');"),
    ("app.js", "if(!isDev) { console.log('production'); }"),
    ("app.js", "if(import.meta.env.DEV) {\nconsole.log('development');\n}"),
    ("app.js", "if(isDev) console.log('development');"),
    ("app.js", "const hint = 'console.log(x)';"),
    ("app.js", "doSomethingReal(); // debug: console.log(response) if this breaks\n"),
    ("app.js", "// console.log('left over')\nreal();\n"),
    ("app.js", "console.log(x); // TODO remove before launch\n"),
    ("app.js", "const u = \"https://api.example.com/v1\"; console.log(u);\n"),
    ("app.js", "export function add(a, b) { return a + b }\n"),
]

# Language and text situations beyond the Go tests.
TEXT_CASES = {
    "heredoc.rb": "x = <<~SQL\n  binding.pry\nSQL\nbinding.pry\n",
    "heredoc.php": "<?php\n$s = <<<'EOT'\nvar_dump($x);\nEOT;\nvar_dump($y);\n",
    "fence.html": "<div>\n```\nconsole.log('doc')\n```\n</div>\n<script>console.log('real')</script>\n",
    "pre.html": "<pre>\nconsole.log('doc')\n</pre>\n<script>console.log('real')</script>\n",
    "inline.html": "<p><code>console.log(1)</code> <pre>debugger;</pre></p>\n",
    "block.js": "/*\n console.log(1)\n*/\nconst g = '/api/*'; console.log(2)\n  /* one */ console.log(3)\n",
    "comments.twig": "{#\n{{ dump(x) }}\n#}\n{{ dump(y) }}\n",
    "comments.erb": "<%#\n binding.pry\n%>\n<% binding.pry %>\n",
    "printr.php": "<?php\nprint_r($a, true);\nprint_r($a);\n$x = print_r($a , TRUE );\nprint_r(f($a), true);\n",
    "hash.py": "x = 1  # breakpoint()\nimport pdb; pdb.set_trace()\nimport ipdb\n",
    "main.go": "package main\nfunc f() {\n\tfmt.Println(\"DEBUG\", x)\n\tfmt.Printf(\"x\")\n\tspew.Dump(x)\n}\n",
    "lib.rs": "fn f() {\n    todo!();\n    unimplemented!()\n}\n",
    "App.java": "class A { void f() { System.out.println(1); } }\n",
    "a.kt": "fun f() { System.out.print(1) }\n",
    "w.exs": "IEx.pry\nx |> dbg\n",
    "example.js": "console.log(1) // example\n",
    "unicode-nbsp.js": "\u00a0// console.log('nbsp comment')\n\u00a0console.log('nbsp code')\n",
    "unicode-fold.js": "if (env === 'TE\u017fT') {\n  console.log('long s')\n}\nif (\u212aind) { console.log('kelvin') }\n",
    "unicode-ident.php": "<?php\nif ($isDev && \u00e9dd(1)) {}\n\u00e9dump($x);\n",
    "crlf.js": "if (isDev) {\r\n  console.log('x')\r\n}\r\nconsole.log('y')\r\n",
    "ternary.ts": "const a = isDev ?? console.log(1)\nconst b = flag == 'dev' && console.log(2)\nconst c = env eq 'dev' and console.log(3)\n",
    "unless.rb": "pp x unless Rails.env.production?\npp(y) if is_debug\ndebugger unless ENV['CI']\n",
    "devpy.py": "if DEBUG or settings.DEBUG:\n    breakpoint()\nelif x:\n    breakpoint()\n",
    "go-tmpl.html": "{{- if .Site.IsServer -}}\n<script>console.log(1)</script>\n{{- else -}}\n<script>console.log(2)</script>\n{{- end -}}\n",
}


def build_generated(root):
    corpora = {}

    def add(name, files, config=CONFIG):
        corpora[name] = tree(root / name, files, config)
        return corpora[name]

    add("gen-guards", {f"c{i:02d}/{f}": body for i, (f, body) in enumerate(GUARD_CASES)})
    add("gen-text", {f"src/{k}": v for k, v in TEXT_CASES.items()})
    # A root named like a skipped directory is still scanned.
    add("gen-toolchain/deps", {
        "app.js": "console.log('real')\n", "target/debug/build/gen.rs": "dbg!(x);\n",
        ".venv/lib/site.py": "breakpoint()\n", "_build/dev/lib/app.ex": "IO.inspect(x)\n",
        ".claude/worktrees/agent-a1/app.js": "console.log('copy')\n",
        "packages/rust/target/release/gen.rs": "dbg!(y);\n"})
    add("gen-not-flagged", {
        "src/dump.php": "<?php\n$s = print_r($data, TRUE);\n$t = print_r($data, True);\n",
        "app/models/point.rb": "pp = Struct.new(:a)\nq = pp   .new(1)\nrender(pp: true)\n",
        "app/models/note.rb": "x = 1 # pp x while debugging\n",
        "scripts/seed.js": "console.log('seeding')\n", "bin/release.js": "console.log('releasing')\n",
        "tests/unit/a.js": "console.log('t')\n", "src/__tests__/a.js": "console.log('t')\n",
        "spec/models/user_spec.rb": "binding.pry\n", "app/models/user_spec.rb": "binding.pry\n",
        "wp-admin/js/common.js": "console.log('core')\n", "wp-includes/js/api.js": "console.log('core')\n",
        "wp-content/plugins/akismet/a.php": "<?php\nvar_dump($x);\n",
        "web/core/misc/drupal.js": "console.log('core')\n",
        "web/modules/contrib/devel/devel.module": "<?php\ndpm($x);\n",
        "site/core/lib/Drupal.php": "<?php\nvar_dump($x);\n",
        "web/libraries/x/a.js": "console.log(1)\n"})
    add("gen-found", {
        "src/prefs.ts": "const cache: Array<Preference> = []\n\n\nconsole.log(cache)\n",
        "src/card.tsx": "export const C = () => <PreviewCard>\n  {console.log('x')}\n</PreviewCard>\n",
        "src/block.tsx": "export const D = () => <CodeBlock lang=\"js\" />\nconsole.log('y')\n",
        "app/logs/page.tsx": "console.log('route')\n", "assets/js/app.js": "console.log('phoenix')\n",
        "app/assets/javascripts/site.js": "console.log('sprockets')\n",
        "src/scripts/menu.js": "console.log('shipped')\n",
        "web/modules/custom/shop/shop.module": "<?php\ndpm($order);\nkint($order);\nvar_dump($x);\n",
        "lib/app/worker.ex": "x |> IO.inspect\ny |> IO.inspect(label: \"y\")\ndbg(z)\nw |> dbg()\n",
        "src/doc.js": "const o = { example: console.log(1) }\n",
        "src/tpl.php": "<?php\n$s = <<<EOT\ntext\nEOT;\nvar_dump($s);\n",
        "src/bits.js": "const mask = 1 << FLAG_BITS\nconsole.log(mask)\n"})
    add("gen-review", {
        "src/tools.ts": "export const tools = [{ slug: \"og-debugger\", title: \"OG Debugger\" }]\n",
        "templates/home.html": "<li><code>debugger</code> left behind</li>\n<p><code>console.log(x)</code> too</p>\n",
        "src/Config.php": "<?php\nuse Symfony\\Component\\Yaml\\Yaml;\n$out = Yaml::dump($config, 4);\n$d->dump($x);\n$s = print_r($x, true);\n",
        "src/a.js": "function f() {\n  /*\n  console.log('old debugging');\n  debugger;\n  */\n  return 1\n}\n",
        "src/b.html": "<!--\n<script>console.log('x')</script>\n-->\n<p>hi</p>\n",
        "src/routes.js": "const r = \"/api/*\"\nconsole.log('real one')\n/* note */\n",
        "src/real.js": "function f(x) {\n  debugger\n  if (x) { debugger; }\n}\n",
        "app/x.rb": "def f\n  debugger if ENV['X']\nend\n",
        "src/p.php": "<?php\ndump($user);\ndd($request);\nprint_r($rows);\n"})
    names = ["members.ts", "RememberMe.tsx", "contest_entry.js", "piechart.tsx", "moments.ts", "control.ts",
             "jquery-3.7.1.js", "moment.js", "test_utils.py", ".eslintrc.js", "vite.config.ts", "a.min.js",
             "a.stories.tsx", "turbocharge.ts", "htmx_ext.js", "conftest.py", "JQUERY.JS", "Gulpfile.js"]
    add("gen-skip-names", {f"src/{n}": "breakpoint()\n" if n.endswith(".py") else "export function f(x){ console.log(x) }\n"
                           for n in names})
    add("gen-replay", {"src/a.js": "\n".join([
        "if (process.env.NODE_ENV === 'development') {", "  console.log('guarded'); console.log('guarded too')",
        "}", "console.log('bare')", "if (isDev) console.log('inline')", "function f() {",
        "  if (import.meta.env.DEV) {", "    console.debug('nested')", "  } else {",
        "    console.log('else branch')", "  }", "}", ""]),
        "src/c.ts": "const isDeviceMobile = window.innerWidth < 600\nconsole.log('leaked', user)\n",
        "src/d.ts": "const api = import.meta.env.VITE_API_URL\nconsole.log('token', token)\n"})

    # Output directories without and with git, plus a monorepo.
    output_files = {"public/js/main.js": "console.log('hand written')\n",
                    "public/build/app.js": "console.log('compiled')\n",
                    "storage/framework/views/a.php": "<?php\nvar_dump($x);\n", "log/dev.js": "console.log('data')\n",
                    "dist/a.js": "console.log('dist')\n", "out/x.js": "console.log('out')\n",
                    "web/assets/a.js": "console.log('web assets')\n", "src/tmp/a.js": "console.log('nested tmp')\n",
                    "apps/web/scripts/build.js": "console.log('build')\n",
                    "apps/web/src/scripts/menu.js": "console.log('shipped')\n",
                    "apps/web/public/js/a.js": "console.log('tracked')\n",
                    "apps/web/public/gen/b.js": "console.log('untracked')\n",
                    "packages/ui/bin/cli.js": "console.log('cli')\n",
                    "packages/ui/lib/bin/x.js": "console.log('deep bin')\n"}
    add("gen-output-nogit", output_files)
    g = add("gen-output-git", output_files)
    write(g, ".gitignore", "public/build/\nstorage/\nlog/\nout/\napps/web/public/gen/\n")
    git(g, "init", "-q")
    git(g, "add", "-A")
    git(g, "commit", "-qm", "init")
    write(g, "public/js/bundle.js", "!function(){console.log(1)}();" + "var a=1;" * 400 + "\n")
    write(g, "public/js/untracked.js", "console.log('untracked in tracked dir')\n")
    git(g, "add", "public/js/bundle.js")
    git(g, "commit", "-qm", "bundle")
    # A subdirectory of a repository: ls-files paths are relative to it.
    corpora["gen-output-git-subdir"] = g / "apps" / "web"
    write(g / "apps" / "web", "preflight.yml", CONFIG)

    ignore_files = {"legacy/a.js": "console.log(1)\n", "legacy/deep/b.js": "console.log(2)\n",
                    "src/x.generated.js": "console.log(3)\n", "src/deep/y.generated.js": "console.log(4)\n",
                    "src/a/one.ts": "console.log(5)\n", "src/b/two.ts": "console.log(6)\n",
                    "src/c/three.ts": "console.log(7)\n", "src/q.debug.js": "console.log(8)\n",
                    "src/sub/q.debug.js": "console.log(9)\n", "keep.js": "console.log(10)\n",
                    "src/[x].js": "console.log(11)\n", "Upper.JS": "console.log(12)\n"}
    add("gen-ignore", ignore_files, CONFIG + "ignore:\n  - legacy/**\n  - \"**/*.generated.js\"\n"
        "  - src/{a,b}/*.ts\n  - src/*.debug.js\n  - license\n  - 'src/\\[x\\].js'\n")
    # Patterns where doublestar and globset may disagree.
    add("gen-ignore-edge", ignore_files, CONFIG + "ignore:\n  - legacy**\n  - src/**.js\n  - \"{src/{a,c},x}/*.ts\"\n"
        "  - \"[!k]*.JS\"\n  - ./keep.js\n")
    add("gen-ignore-flow", ignore_files, CONFIG + "ignore: [legacy/**, \"src/*.debug.js\"]\n")
    # doublestar reads runes: ? and [!a] take one é. [/] can match a slash.
    rune_files = {"src/\u00e9.js": "console.log(1)\n", "src/a.js": "console.log(2)\n",
                  "src/\u00e9\u00e9.js": "console.log(3)\n", "lib/x.js": "console.log(4)\n",
                  "lib/x's.js": "console.log(5)\n"}
    add("gen-ignore-rune", rune_files, CONFIG + "ignore:\n  - src/?.js\n")
    add("gen-ignore-class", rune_files, CONFIG + "ignore:\n  - src/[!a].js\n  - lib[/]x.js\n")
    # Quoted globs followed by a YAML comment.
    add("gen-ignore-comment", rune_files, CONFIG + "ignore:\n  - \"src/*.js\" # sources\n"
        "  - 'lib/x''s.js' # quote\n")

    # Coverage: bundles, size limit, symlinks, unreadable paths, FIFOs, suggestion cap.
    c = add("gen-coverage", {"src/many.js": "console.log(1)\n" * 7, "src/bundle.js": "x;" * 1200 + "\n",
                             "src/bundle.mjs": "y;" * 1100 + "\nconsole.log(1)\n",
                             "src/long.ts": "z;" * 1200 + "\nconsole.log(1)\n",
                             "src/ok.js": "console.log('ok')\n"})
    for i in range(6):
        write(c, f"src/big{i}.ts", "// pad\n" * 75000)
    os.symlink(c / "src" / "ok.js", c / "src" / "link.js")
    (c / "linked").mkdir()
    os.symlink(c / "src", c / "linked" / "dir")
    write(c, "src/locked.js", "console.log('locked')\n", 0o000)
    write(c, "locked-dir/a.js", "console.log('x')\n")
    (c / "locked-dir").chmod(0o000)
    os.mkfifo(c / "src" / "pipe.js")
    write(c, "src/bad-utf8-\xe9.js", "console.log(1)\n")
    write(c, "src/invalid.js", b"const s = '\xff\xfe';\nconsole.log(\xe2\x82)\n")
    add("gen-incomplete", {"src/big.ts": "// pad\n" * 75000, "src/a.js": "export const a = 1\n"})
    add("gen-bundled-only", {"src/bundle.js": "x;" * 1200 + "\n"})
    add("gen-cfg-panic", {"src/lib.rs": "#[cfg(\n    debug_assertions\n)]\nfn f() {}\ndbg!(x);\n"})
    add("gen-empty", {})
    return corpora


def build_parity(root):
    sys.dont_write_bytecode = True  # keep benchmarks/ free of __pycache__
    spec = importlib.util.spec_from_file_location("parity", REPO / "benchmarks" / "parity.py")
    parity = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(parity)
    root.mkdir(parents=True, exist_ok=True)
    corpora = {}
    for case in ("clean", "broken", "literal", "oversized"):
        parity.fixture(root / f"parity-{case}", case)
        corpora[f"parity-{case}"] = root / f"parity-{case}"
    parity.fixture(root / "parity-perf-201", "clean", files=200)
    corpora["parity-perf-201"] = root / "parity-perf-201"
    return corpora


def build_repos(repos_dir):
    corpora = {}
    for name, url, sha in REPOS:
        path = repos_dir / name
        if not (path / ".git").exists():
            path.mkdir(parents=True, exist_ok=True)
            for args in (["init", "-q"], ["remote", "add", "origin", url],
                         ["fetch", "-q", "--depth", "1", "origin", sha], ["checkout", "-q", "FETCH_HEAD"]):
                subprocess.run(["git", "-C", str(path), *args], check=True)
        head = subprocess.run(["git", "-C", str(path), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
        if head != sha:
            raise RuntimeError(f"{name}: HEAD {head}, want {sha}")
        if not (path / "preflight.yml").exists():
            write(path, "preflight.yml", CONFIG)
        corpora[f"repo-{name}"] = path
    return corpora


def build_self(root):
    path = root / "self-launchkit"
    subprocess.run(["git", "clone", "-q", "--no-hardlinks", str(REPO), str(path)], check=True)
    write(path, "preflight.yml", CONFIG)
    sha = subprocess.run(["git", "-C", str(path), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
    return {"self-launchkit": path}, sha


def build_dump(tmp):
    """The Go side of the uncapped comparison, built from a copy of engine/."""
    src = tmp / "engine-copy"
    shutil.copytree(REPO / "engine", src, ignore=shutil.ignore_patterns(".git"))
    write(src, "internal/checks/zz_pp17_dump.go", DUMP_HELPER)
    write(src, "pp17dump/main.go", DUMP_MAIN)
    out = tmp / "go-debug-dump"
    subprocess.run(["go", "build", "-trimpath", "-o", str(out), "./pp17dump"], cwd=src, check=True)
    return out


def run(args, cwd):
    env = {**os.environ, "PREFLIGHT_NO_UPDATE_CHECK": "1"}
    with TemporaryFile() as out, TemporaryFile() as err:
        start = perf_counter_ns()
        with subprocess.Popen(args, cwd=cwd, stdout=out, stderr=err, env=env) as proc:
            _, status, usage = os.wait4(proc.pid, 0)
        ms = (perf_counter_ns() - start) / 1e6
        out.seek(0)
        err.seek(0)
        code = os.waitstatus_to_exitcode(status)
        proc.returncode = code
        rss = usage.ru_maxrss / (1024 ** 2 if sys.platform == "darwin" else 1024)
        return code, out.read().decode(), err.read().decode(), ms, rss


# Go's check panics here (PP-28); the port matches it on purpose. Any other
# panic, or this one going away, stops the harness.
EXPECTED_PANIC = {"gen-cfg-panic"}


def check_of(name, tool, code, out, err):
    """The validated check object from one run of the engine or rust-scan."""
    try:
        check = json.loads(out)
        if tool == "go":
            check = check["checks"][0]
    except (ValueError, IndexError, KeyError, TypeError):
        raise RuntimeError(f"{name}: unreadable {tool} output, exit {code}: {err}")
    if code not in (0, 1, 2):
        raise RuntimeError(f"{name}: {tool} exit {code}: {err}")
    ok = (isinstance(check, dict) and check.get("id") == "debug_statements"
          and isinstance(check.get("passed"), bool) and check.get("severity") in ("info", "warn", "error")
          and isinstance(check.get("message"), str) and check["message"])
    # A panicking check has no file coverage; every other result has one.
    # Exact types: Python treats True == 1, so a bool count would compare equal.
    is_int = lambda v: type(v) is int
    cov = check.get("file_coverage") if ok else None
    if ok and not (cov is None and check["severity"] == "error"):
        ok = (isinstance(cov, dict)
              and all(is_int(cov.get(k)) for k in ("scanned", "oversized", "unreadable_paths", "size_limit_bytes"))
              and is_int(cov.get("bundled", 0))
              and isinstance(cov.get("examples", []), list))
    ok = ok and type(check.get("inconclusive", False)) is bool
    ok = ok and isinstance(check.get("suggestions", []), list) and all(isinstance(x, str) for x in check.get("suggestions", []))
    if not ok:
        raise RuntimeError(f"{name}: malformed {tool} check: {check!r}")
    return check


def compare(name, path, engine, rust, dump, runs):
    cmds = {"go": [str(engine), "scan", "--ci", "--format", "json", "--only", "debug_statements"],
            "rust": [str(rust), "--root", str(path)]}
    base = {}
    for tool, cmd in cmds.items():
        code, out, err, _, _ = run(cmd, path)
        base[tool] = (code, check_of(name, tool, code, out, err))
    (go_code, go_check), (rs_code, rs_check) = base["go"], base["rust"]
    full = {}
    for tool, cmd in (("go", [str(dump)]), ("rust", [str(rust), "--findings", "--root", str(path)])):
        code, out, err, _, _ = run(cmd, path)
        if code != 0:
            raise RuntimeError(f"{name}: {tool} finding dump exit {code}: {err}")
        try:
            full[tool] = json.loads(out)  # null: the scan panicked
        except ValueError:
            raise RuntimeError(f"{name}: unreadable {tool} finding dump: {out[:200]!r}")
        if full[tool] is not None and not (isinstance(full[tool], list) and all(isinstance(f, str) for f in full[tool])):
            raise RuntimeError(f"{name}: malformed {tool} finding dump: {out[:200]!r}")
    go_full, rs_full = full["go"], full["rust"]
    panicked = go_full is None or rs_full is None
    if panicked != (name in EXPECTED_PANIC):
        raise RuntimeError(f"{name}: finding dump panicked go={go_full is None} rust={rs_full is None}, "
                           f"expected {name in EXPECTED_PANIC}")
    if panicked and not (go_full is None and rs_full is None and go_code == rs_code == 2):
        raise RuntimeError(f"{name}: expected both tools to panic with exit 2, got go={go_code} rust={rs_code}")
    fields = ["passed", "severity", "inconclusive", "message", "suggestions", "file_coverage"]
    diff = {f: [go_check.get(f), rs_check.get(f)] for f in fields if go_check.get(f) != rs_check.get(f)}
    if go_check != rs_check and not diff:
        diff["other"] = [go_check, rs_check]
    if go_code != rs_code:
        diff["exit_code"] = [go_code, rs_code]
    if go_full != rs_full:
        go_set, rs_set = set(go_full or []), set(rs_full or [])
        diff["findings"] = {"go_only": sorted(go_set - rs_set), "rust_only": sorted(rs_set - go_set),
                            "same_set_other_order": go_set == rs_set}

    times = {"go": [], "rust": []}
    rss = {"go": [], "rust": []}
    for i in range(runs):
        order = list(cmds.items())
        for tool, cmd in (order if i % 2 == 0 else order[::-1]):
            code, out, err, ms, peak = run(cmd, path)
            if (code, check_of(name, tool, code, out, err)) != base[tool]:
                raise RuntimeError(f"{name}: timed {tool} run differs from the checked run")
            times[tool].append(ms)
            rss[tool].append(peak)
    cov = go_check.get("file_coverage") or {}
    return {
        "corpus": name, "identical": not diff, "differences": diff,
        "scanned": cov.get("scanned"), "findings_go": None if go_full is None else len(go_full),
        "findings_rust": None if rs_full is None else len(rs_full),
        "exit_go": go_code, "exit_rust": rs_code,
        "median_ms_go": round(median(times["go"]), 1) if runs else None,
        "median_ms_rust": round(median(times["rust"]), 1) if runs else None,
        "peak_rss_mib_go": round(max(rss["go"]), 1) if runs else None,
        "peak_rss_mib_rust": round(max(rss["rust"]), 1) if runs else None,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--engine", type=Path, default=REPO / "target/release/launchkit-engine")
    parser.add_argument("--rust", type=Path, default=HERE / "target/release/rust-scan")
    parser.add_argument("--runs", type=int, default=7, help="timed runs per tool per corpus")
    parser.add_argument("--repos-dir", type=Path, help="where real repositories are fetched (kept between runs)")
    parser.add_argument("--skip-repos", action="store_true")
    parser.add_argument("--out", type=Path, default=HERE / "results.json")
    opts = parser.parse_args()

    with TemporaryDirectory() as temp:
        tmp = Path(temp).resolve()
        dump = build_dump(tmp)
        corpora = {**build_parity(tmp / "corpus"), **build_generated(tmp / "corpus")}
        self_corpus, self_sha = build_self(tmp)
        repos_dir = (opts.repos_dir or tmp / "repos").resolve()
        if not opts.skip_repos:
            corpora.update(build_repos(repos_dir))
        corpora.update(self_corpus)
        rows = []
        try:
            for name, path in corpora.items():
                rows.append(compare(name, path, opts.engine.resolve(), opts.rust.resolve(), dump, opts.runs))
                r = rows[-1]
                print(f"{name:26} {'same' if r['identical'] else 'DIFF':4} scanned={r['scanned']} "
                      f"findings go={r['findings_go']} rust={r['findings_rust']} exit go={r['exit_go']} rust={r['exit_rust']} "
                      f"ms go={r['median_ms_go']} rust={r['median_ms_rust']} "
                      f"rss go={r['peak_rss_mib_go']} rust={r['peak_rss_mib_rust']}", flush=True)
                if r["differences"]:
                    print("    " + json.dumps(r["differences"])[:2000], flush=True)
        finally:
            # chmod 000 paths would stop TemporaryDirectory's cleanup.
            for p in tmp.rglob("locked*"):
                p.chmod(0o755)
    result = {"engine": str(opts.engine), "rust_scan": str(opts.rust), "runs": opts.runs, "self_commit": self_sha,
              "repos": [{"name": n, "url": u, "commit": s} for n, u, s in REPOS], "rows": rows}
    opts.out.write_text(json.dumps(result, indent=2) + "\n")
    same = sum(r["identical"] for r in rows)
    print(f"identical: {same}/{len(rows)}; wrote {opts.out}")
    if same != len(rows):
        sys.exit(1)


if __name__ == "__main__":
    main()
